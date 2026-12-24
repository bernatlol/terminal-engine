//! Fetching: one request at a time, redirects followed here so that the rules apply to every hop.

mod cache;
mod charset;
mod cookies;
mod peer;
mod proxy;
mod resolver;

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{Connector, DefaultConnector};
use url::Url;

use crate::address::{self, How, Refused};
use crate::limits::Limits;

use cache::Cache;
pub(crate) use charset::decode;
use cookies::{Context, Jar, site};
use peer::Mark;
pub use proxy::Proxies;
pub use resolver::{Classifier, Lookup, Space, classify};
use resolver::{Guard, LocalAddress};

const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; TerminalEngine/",
    env!("CARGO_PKG_VERSION"),
    "; text browser)"
);

/// What a request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A whole page.
    Page,
    /// A style sheet of a page.
    Style,
    /// A picture of a page.
    Image,
}

/// The page on whose behalf something is requested.
#[derive(Debug, Clone)]
pub(crate) struct Origin {
    pub(crate) url: Url,
    pub(crate) space: Space,
}

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub(crate) url: Url,
    pub(crate) how: How,
    pub(crate) kind: Kind,
    /// `None` for what the user asks for.
    pub(crate) from: Option<Origin>,
    /// Skip the cache: the user asked to load again.
    pub(crate) reload: bool,
    /// What a form sends with `POST`.
    pub(crate) post: Option<Arc<Post>>,
    /// Only public addresses may be reached, whatever `how` and `from` say: a page that a chain of
    /// redirects led to from the internet is held to it when it is asked for again.
    pub(crate) restricted: bool,
    /// The same for a chain that left the site: the cookies of `SameSite` stay held back.
    pub(crate) cross_site: bool,
}

impl Request {
    /// Whether only public addresses may be reached: what a page from the internet asks for by itself
    /// does not reach this computer or the local network.
    pub(crate) fn held_to_public(&self) -> bool {
        let automatic = matches!(self.how, How::Resource | How::Redirect | How::Form);
        self.restricted || automatic && self.from.as_ref().is_some_and(|f| f.space == Space::Public)
    }
}

/// The body of a `POST` request.
#[derive(Debug)]
pub(crate) struct Post {
    pub(crate) content_type: String,
    pub(crate) body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct Response {
    /// Where the redirects ended.
    pub(crate) url: Url,
    pub(crate) status: u16,
    /// The media type, lower case, without parameters.
    pub(crate) mime: Option<String>,
    pub(crate) charset: Option<String>,
    pub(crate) body: Vec<u8>,
    /// The body was cut at its limit, or the connection ended early.
    pub(crate) truncated: bool,
    pub(crate) space: Space,
    /// The `Refresh` header.
    pub(crate) refresh: Option<String>,
    /// How the last exchange was made, after any redirect: whether it was held to public addresses,
    /// whether the chain left its site, and whether it still sent what the form holds.
    pub(crate) restricted: bool,
    pub(crate) cross_site: bool,
    pub(crate) posted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NetError {
    Refused(Refused),
    Local,
    TooManyRedirects,
    /// A redirect would send what a form holds somewhere the user was not asked about.
    Resend(String),
    Timeout,
    Cancelled,
    NotFound,
    Connect,
    /// The server could not prove who it is, or the secure connection failed.
    Tls(String),
    Other(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Refused(why) => why.fmt(f),
            NetError::Local => LocalAddress.fmt(f),
            NetError::TooManyRedirects => f.write_str("too many redirects"),
            NetError::Resend(to) => write!(
                f,
                "the form was not sent on to {to}: it is another server, without encryption"
            ),
            NetError::Timeout => f.write_str("the server took too long"),
            NetError::Cancelled => f.write_str("cancelled"),
            NetError::NotFound => f.write_str("the server was not found"),
            NetError::Connect => f.write_str("could not connect to the server"),
            NetError::Tls(why) => write!(f, "the secure connection failed: {why}"),
            NetError::Other(why) => f.write_str(why),
        }
    }
}

impl From<Refused> for NetError {
    fn from(why: Refused) -> Self {
        NetError::Refused(why)
    }
}

/// An error message without anything that could move the cursor.
fn clean(text: impl std::fmt::Display) -> String {
    text.to_string()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

fn from_ureq(error: ureq::Error) -> NetError {
    match error {
        ureq::Error::Timeout(_) => NetError::Timeout,
        ureq::Error::HostNotFound => NetError::NotFound,
        ureq::Error::ConnectionFailed => NetError::Connect,
        ureq::Error::Rustls(e) => NetError::Tls(secure_failure(&e)),
        ureq::Error::Tls(e) => NetError::Tls(clean(e)),
        ureq::Error::Io(e) => from_io(&e),
        e => NetError::Other(clean(e)),
    }
}

fn from_io(error: &std::io::Error) -> NetError {
    use std::io::ErrorKind;
    let inner = error.get_ref();
    if inner.is_some_and(|e| e.is::<LocalAddress>()) {
        return NetError::Local;
    }
    if let Some(e) = inner.and_then(|e| e.downcast_ref::<rustls::Error>()) {
        return NetError::Tls(secure_failure(e));
    }
    if let Some(ureq::Error::Timeout(_)) = inner.and_then(|e| e.downcast_ref::<ureq::Error>()) {
        return NetError::Timeout;
    }
    match error.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => NetError::Timeout,
        ErrorKind::ConnectionRefused => NetError::Connect,
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof => {
            NetError::Other("the connection was lost".into())
        }
        _ => NetError::Other(clean(error)),
    }
}

/// Why a secure connection failed, in plain words for the usual reasons.
fn secure_failure(error: &rustls::Error) -> String {
    use rustls::{CertificateError, Error};

    let why = match error {
        Error::InvalidMessage(_) => {
            "the server did not answer as a secure one does: it may only have an http address"
        }
        Error::InvalidCertificate(certificate) => match certificate {
            CertificateError::UnknownIssuer => {
                "its certificate is not signed by anyone this computer trusts"
            }
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
                "its certificate has expired"
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                "its certificate is for another name"
            }
            _ => return clean(error),
        },
        _ => return clean(error),
    };
    why.into()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The cryptography of TLS. ring is called deprecated for having no post-quantum key exchange; the
/// alternative needs CMake and an assembler to build.
#[allow(deprecated)]
pub(crate) fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// What a browser is told about the network it is on.
#[derive(Clone, Default)]
pub(crate) struct Network {
    /// Says which addresses are local; `None` goes by [`classify`].
    pub(crate) classifier: Option<Classifier>,
    /// Looks names up in place of the system.
    pub(crate) lookup: Option<Lookup>,
    pub(crate) proxies: Proxies,
}

/// What one browser shares between its requests: connections, cookies and cache.
pub(crate) struct Client {
    /// Connects directly, anywhere.
    open: Agent,
    /// Only reaches public addresses, directly. Its connections are its own, so none it reuses was made
    /// without the check.
    public: Agent,
    /// Connects through the proxy, if there is one to use.
    proxied: Option<Agent>,
    proxies: Proxies,
    jar: Mutex<Jar>,
    cache: Mutex<Cache>,
    classify: Classifier,
    pub(crate) limits: Limits,
    /// Whether `file:` addresses may be opened at all.
    pub(crate) files: bool,
}

impl Client {
    pub(crate) fn new(limits: Limits, files: bool, network: Network) -> Self {
        let classify: Classifier = network.classifier.unwrap_or_else(|| Arc::new(classify));
        let lookup = network.lookup;
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            // The certificates the operating system trusts.
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(provider()))
            .build();
        let agent = |public_only: bool, proxy: Option<ureq::Proxy>| {
            let config = Agent::config_builder()
                // Always said: left unsaid, the environment would be read for it.
                .proxy(proxy)
                .tls_config(tls.clone())
                .http_status_as_error(false)
                // Followed here, so that every hop passes the same rules.
                .max_redirects(0)
                .max_redirects_will_error(false)
                .max_response_header_size(limits.header_bytes)
                .timeout_connect(Some(limits.connect_timeout))
                .timeout_resolve(Some(limits.connect_timeout))
                .timeout_per_read(Some(limits.read_timeout))
                .timeout_per_write(Some(limits.read_timeout))
                .user_agent(USER_AGENT)
                .build();
            let guard = Guard {
                inner: DefaultResolver::default(),
                lookup: lookup.clone(),
                public_only,
                classify: classify.clone(),
            };
            let connector = DefaultConnector::default().chain(Mark(classify.clone()));
            Agent::with_parts(config, connector, guard)
        };
        Client {
            open: agent(false, None),
            public: agent(true, None),
            proxied: network
                .proxies
                .proxy()
                .map(|proxy| agent(false, Some(proxy.clone()))),
            proxies: network.proxies,
            jar: Mutex::new(Jar::default()),
            cache: Mutex::new(Cache::default()),
            classify,
            limits,
            files,
        }
    }

    /// Takes in the cookies saved in `path`.
    pub(crate) fn read_cookies(&self, path: &std::path::Path) {
        if let Some(text) = crate::store::read_small(path) {
            lock(&self.jar).read(&text, SystemTime::now(), &self.limits);
        }
    }

    /// Saves the cookies to `path` if they changed, keeping those another browser saved there.
    pub(crate) fn write_cookies(&self, path: &std::path::Path) {
        let mut jar = lock(&self.jar);
        if !jar.changed {
            return;
        }
        if let Some(text) = crate::store::read_small(path) {
            jar.read(&text, SystemTime::now(), &self.limits);
        }
        crate::store::write_private(path, jar.write().as_bytes());
        jar.changed = false;
    }

    /// Where an address points, judging by what it says: for when no name was resolved.
    fn literal_space(&self, url: &Url) -> Space {
        let port = url.port_or_known_default().unwrap_or(80);
        match url.host() {
            Some(url::Host::Ipv4(ip)) => (self.classify)((ip, port).into()),
            Some(url::Host::Ipv6(ip)) => (self.classify)((ip, port).into()),
            _ if address::is_loopback_host(url) => Space::Loopback,
            _ => Space::Public,
        }
    }

    /// Loads what `request` asks for, following redirects.
    pub(crate) fn fetch(
        &self,
        request: &Request,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<Response, NetError> {
        let from = request.from.as_ref();
        let mut url = request.url.clone();
        secure(request, &mut url);
        address::allowed(
            from.map(|f| &f.url),
            &url,
            request.how,
            self.files,
            self.limits.url_length,
        )?;
        if url.scheme() == "file" {
            return self.read_file(&url, request.kind);
        }
        // What the server that sent the browser here is, once there is one.
        let mut sender: Option<Space> = None;
        let mut cross_site = request.cross_site || from.is_some_and(|f| site(&f.url) != site(&url));
        let mut post = request.post.as_deref();
        for _ in 0..=self.limits.redirects {
            let restricted = match sender {
                Some(space) => request.restricted || space == Space::Public,
                None => request.held_to_public(),
            };
            let hop = Hop {
                url: &url,
                post,
                restricted,
                cross_site,
            };
            let (mut response, location) = self.one(request, &hop, cancel, deadline)?;
            let Some(location) = location else {
                response.restricted = restricted;
                response.cross_site = cross_site;
                response.posted = post.is_some();
                return Ok(response);
            };
            // After these the form has been sent: what follows only asks for the answer.
            if matches!(response.status, 301..=303) {
                post = None;
            }
            let mut next = address::resolve(&url, &location)
                .ok_or_else(|| NetError::Other("the server sent a broken redirect".into()))?;
            // A redirect never leads to a local file or an internal page.
            address::allowed(
                Some(&url),
                &next,
                How::Redirect,
                self.files,
                self.limits.url_length,
            )?;
            if next.scheme() == "about" {
                return Err(Refused::Scheme.into());
            }
            secure(request, &mut next);
            // A redirect that keeps the body sends the form again. It may go on to a secure address,
            // or stay where it was sent.
            if post.is_some() && next.scheme() != "https" && next.origin() != url.origin() {
                return Err(NetError::Resend(clean(&next)));
            }
            sender = Some(response.space);
            cross_site |= site(&next) != site(&url);
            url = next;
        }
        Err(NetError::TooManyRedirects)
    }

    /// One exchange. Gives the response and, if it is a redirect, where to.
    fn one(
        &self,
        request: &Request,
        hop: &Hop,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<(Response, Option<String>), NetError> {
        let Hop {
            url,
            post,
            restricted,
            cross_site,
        } = *hop;
        if cancel.load(Ordering::Relaxed) {
            return Err(NetError::Cancelled);
        }
        // Decided once: what is checked and what connects go the same way.
        let proxied = self
            .proxies
            .route(url.host_str().unwrap_or(""))
            .map_err(|why| NetError::Other(why.to_string()))?
            .and(self.proxied.as_ref());
        // Through a proxy names are looked up elsewhere: only the address as written can be checked.
        if restricted && proxied.is_some() && self.literal_space(url) != Space::Public {
            return Err(NetError::Local);
        }
        let from = request.from.as_ref();
        let resource = request.kind != Kind::Page;
        // First party only: a resource of another site gets and sets no cookies.
        let cookies = !resource || from.is_some_and(|f| site(&f.url) == site(url));
        let key = format!(
            "{}\n{url}",
            from.filter(|_| resource)
                .map_or_else(String::new, |f| site(&f.url))
        );
        if !request.reload
            && post.is_none()
            && let Some((response, space)) = lock(&self.cache).get(&key, Instant::now())
        {
            if restricted && space != Space::Public {
                return Err(NetError::Local);
            }
            return Ok((response, None));
        }

        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(NetError::Timeout);
        }
        let agent = proxied.unwrap_or(if restricted { &self.public } else { &self.open });
        let accept = match request.kind {
            Kind::Page => {
                "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.8,*/*;q=0.5"
            }
            Kind::Style => "text/css,*/*;q=0.1",
            Kind::Image => "image/png,image/jpeg,image/gif,image/webp,image/bmp,*/*;q=0.5",
        };
        let mut headers: Vec<(&str, String)> = vec![
            ("Accept", accept.to_string()),
            ("Accept-Language", "en-US,en;q=0.8".to_string()),
        ];
        if let Some(referer) = from.and_then(|f| referer(&f.url, url)) {
            headers.push(("Referer", referer));
        }
        if cookies {
            let context = Context {
                same_site: !cross_site,
                // `SameSite=Lax` cookies follow links, not forms posted from other sites.
                navigation: !resource && post.is_none(),
            };
            if let Some(value) = lock(&self.jar).header(url, context, SystemTime::now()) {
                headers.push(("Cookie", value));
            }
        }
        tracing::debug!(url = ?loggable(url), restricted, post = post.is_some(), "request");
        peer::forget();
        let sent = match post {
            None => with_headers(agent.get(url.as_str()), &headers)
                .config()
                .timeout_global(Some(left))
                .build()
                .call(),
            Some(post) => {
                headers.push(("Content-Type", post.content_type.clone()));
                if let Some(from) = from {
                    headers.push(("Origin", from.url.origin().ascii_serialization()));
                }
                with_headers(agent.post(url.as_str()), &headers)
                    .config()
                    .timeout_global(Some(left))
                    .build()
                    .send(&post.body[..])
            }
        };
        let response = sent.map_err(|e| {
            let error = from_ureq(e);
            tracing::debug!(url = ?loggable(url), %error, "request failed");
            error
        })?;

        let status = response.status().as_u16();
        let headers = response.headers();
        let text = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let all = |name: &'static str| headers.get_all(name).iter().filter_map(|v| v.to_str().ok());
        if cookies {
            let mut jar = lock(&self.jar);
            for value in headers.get_all("set-cookie") {
                // Values outside ASCII are kept as the bytes they are when they are UTF-8.
                if let Ok(value) = std::str::from_utf8(value.as_bytes()) {
                    jar.store(url, value, SystemTime::now(), &self.limits);
                }
            }
        }
        let content_type = text("content-type").unwrap_or_default();
        let mut parts = content_type.split(';');
        let mime = parts
            .next()
            .map(|m| m.trim().to_ascii_lowercase())
            .filter(|m| !m.is_empty());
        let charset = parts.find_map(|p| {
            let (name, value) = p.split_once('=')?;
            name.trim()
                .eq_ignore_ascii_case("charset")
                .then(|| value.trim().trim_matches('"').to_string())
        });
        // Servers write addresses outside ASCII as they are, which browsers follow.
        let address = |name: &str| headers.get(name).map(|v| header_address(v.as_bytes()));
        let location = matches!(status, 301 | 302 | 303 | 307 | 308)
            .then(|| address("location"))
            .flatten();
        let fresh = cache::freshness(all("cache-control"), all("vary"));
        let refresh = address("refresh");
        let sets_cookie = headers.contains_key("set-cookie");
        // By the connection that answered, not by what the name means by now.
        let space = if restricted {
            Space::Public
        } else if proxied.is_some() {
            self.literal_space(url)
        } else {
            peer::reached()
        };

        let mut result = Response {
            url: url.clone(),
            status,
            mime,
            charset,
            body: Vec::new(),
            truncated: false,
            space,
            refresh,
            restricted: false,
            cross_site: false,
            posted: false,
        };
        if location.is_some() {
            return Ok((result, location));
        }
        let limit = self.limit_of(request.kind);
        let reader = response.into_body().into_reader();
        (result.body, result.truncated) = read_body(reader, limit, cancel, deadline)?;
        if let Some(age) = fresh
            && post.is_none()
            && status == 200
            && !result.truncated
            && !sets_cookie
        {
            let expires = Instant::now() + Duration::from_secs(age.min(86_400));
            lock(&self.cache).put(key, &result, expires, self.limits.cache_bytes);
        }
        Ok((result, None))
    }

    /// The largest body of a request of this kind.
    fn limit_of(&self, kind: Kind) -> usize {
        match kind {
            Kind::Page => self.limits.html_bytes,
            Kind::Style => self.limits.css_bytes,
            Kind::Image => self.limits.image_bytes,
        }
    }

    fn read_file(&self, url: &Url, kind: Kind) -> Result<Response, NetError> {
        let path = address::file_path(url)?;
        let fail = |e: std::io::Error| {
            NetError::Other(match e.kind() {
                std::io::ErrorKind::NotFound => "there is no file at this address".into(),
                std::io::ErrorKind::PermissionDenied => "the file may not be read".into(),
                _ => clean(e),
            })
        };
        let meta = std::fs::metadata(&path).map_err(fail)?;
        if !meta.is_file() {
            return Err(Refused::FilePath.into());
        }
        let limit = self.limit_of(kind);
        let file = std::fs::File::open(&path).map_err(fail)?;
        let mut body = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut body)
            .map_err(fail)?;
        let truncated = body.len() > limit;
        body.truncate(limit);
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        let mime = match extension.as_deref() {
            Some("html" | "htm" | "xhtml") => Some("text/html"),
            Some("css") => Some("text/css"),
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp") => Some("image/unknown"),
            Some("txt" | "md" | "json" | "xml" | "toml" | "rs" | "py" | "tern" | "js" | "csv") => {
                Some("text/plain")
            }
            _ => None,
        };
        Ok(Response {
            url: url.clone(),
            status: 200,
            mime: mime.map(str::to_string),
            charset: None,
            body,
            truncated,
            space: Space::Loopback,
            refresh: None,
            restricted: false,
            cross_site: false,
            posted: false,
        })
    }
}

/// One exchange of a chain of redirects.
#[derive(Clone, Copy)]
struct Hop<'a> {
    url: &'a Url,
    post: Option<&'a Post>,
    /// Only public addresses may be reached.
    restricted: bool,
    cross_site: bool,
}

fn with_headers<B>(
    mut request: ureq::RequestBuilder<B>,
    headers: &[(&str, String)],
) -> ureq::RequestBuilder<B> {
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    request
}

/// Reads a body up to `limit` bytes, as decompressed. An early end keeps what arrived.
fn read_body(
    mut reader: impl Read,
    limit: usize,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(Vec<u8>, bool), NetError> {
    let mut body = Vec::new();
    let mut buffer = vec![0; 16 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(NetError::Cancelled);
        }
        let failed = if Instant::now() >= deadline {
            NetError::Timeout
        } else {
            match reader.read(&mut buffer) {
                Ok(0) => return Ok((body, false)),
                Ok(n) => {
                    body.extend_from_slice(&buffer[..n]);
                    if body.len() > limit {
                        body.truncate(limit);
                        return Ok((body, true));
                    }
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => from_io(&e),
            }
        };
        return if body.is_empty() {
            Err(failed)
        } else {
            Ok((body, true))
        };
    }
}

/// The text of a header that holds an address. Bytes that are not UTF-8 stay the bytes they are.
fn header_address(value: &[u8]) -> String {
    match std::str::from_utf8(value) {
        Ok(text) => text.to_string(),
        Err(_) => value
            .iter()
            .map(|&b| {
                if b.is_ascii() {
                    char::from(b).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect(),
    }
}

/// Pages served securely load their resources securely, wherever a redirect sends them for one.
fn secure(request: &Request, url: &mut Url) {
    if request.kind != Kind::Page
        && url.scheme() == "http"
        && request
            .from
            .as_ref()
            .is_some_and(|f| f.url.scheme() == "https")
        && !address::is_loopback_host(url)
    {
        let _ = url.set_scheme("https");
    }
}

/// What the `Referer` header says: the whole address within a site, only the origin to others, and
/// nothing from a secure page to an insecure one.
fn referer(from: &Url, to: &Url) -> Option<String> {
    if !matches!(from.scheme(), "http" | "https")
        || (from.scheme() == "https" && to.scheme() != "https")
    {
        return None;
    }
    if from.origin() == to.origin() {
        let mut full = from.clone();
        full.set_fragment(None);
        let _ = full.set_username("");
        let _ = full.set_password(None);
        Some(full.into())
    } else {
        Some(format!("{}/", from.origin().ascii_serialization()))
    }
}

/// An address as written in the log: without the query, which may hold secrets.
fn loggable(url: &Url) -> String {
    let mut url = url.clone();
    url.set_query(None);
    url.set_fragment(None);
    url.into()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn with_a_proxy_what_goes_direct_is_still_checked() {
        let proxies = Proxies::from_variables(|name| match name {
            "HTTP_PROXY" => Some(OsString::from("http://127.0.0.1:3128")),
            "NO_PROXY" => Some(OsString::from("127.0.0.1,proxy.test")),
            _ => None,
        });
        // A name of this machine that does not go through the proxy, on the port of the proxy.
        let lookup: Lookup = Arc::new(|name, port| {
            (name == "proxy.test").then(|| vec![([127, 0, 0, 1], port).into()])
        });
        let client = Client::new(
            Limits::default(),
            false,
            Network {
                proxies,
                lookup: Some(lookup),
                classifier: None,
            },
        );
        for address in ["http://127.0.0.1:8080/", "http://proxy.test:3128/"] {
            let request = Request {
                url: Url::parse(address).unwrap(),
                how: How::Redirect,
                kind: Kind::Page,
                from: None,
                reload: false,
                post: None,
                restricted: true,
                cross_site: false,
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            let got = client.fetch(&request, &AtomicBool::new(false), deadline);
            assert_eq!(got.err(), Some(NetError::Local), "{address}");
        }
    }

    #[test]
    fn a_redirect_does_not_take_a_resource_of_a_secure_page_off_tls() {
        use std::io::{BufRead, BufReader, Write};

        let listen = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // One server sends on to the other, which says what reached it first.
        let (redirecting, target) = (listen(), listen());
        let from = redirecting.local_addr().unwrap();
        let to = target.local_addr().unwrap();
        let sender = std::thread::spawn(move || {
            let (mut stream, _) = redirecting.accept().unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            while lines.next().unwrap().unwrap() != "" {}
            let reply = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://elsewhere.test:{}/s.css\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n",
                to.port()
            );
            stream.write_all(reply.as_bytes()).unwrap();
        });
        let receiver = std::thread::spawn(move || {
            let (mut stream, _) = target.accept().unwrap();
            let mut first = [0; 1];
            stream.read_exact(&mut first).unwrap();
            first[0]
        });
        let lookup: Lookup = Arc::new(move |name, _| (name == "elsewhere.test").then(|| vec![to]));
        let client = Client::new(
            Limits::default(),
            false,
            Network {
                lookup: Some(lookup),
                ..Network::default()
            },
        );
        let request = Request {
            // This machine is asked without encryption, so that there is a redirect to follow.
            url: Url::parse(&format!("http://{from}/s.css")).unwrap(),
            how: How::Resource,
            kind: Kind::Style,
            from: Some(Origin {
                url: Url::parse("https://page.test/").unwrap(),
                space: Space::Loopback,
            }),
            reload: false,
            post: None,
            restricted: false,
            cross_site: false,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        assert!(
            client
                .fetch(&request, &AtomicBool::new(false), deadline)
                .is_err()
        );
        sender.join().unwrap();
        // The start of a TLS handshake, not of a request.
        assert_eq!(receiver.join().unwrap(), 22);
    }

    #[test]
    fn referer_rules() {
        let url = |t: &str| Url::parse(t).unwrap();
        let page = url("https://a.org/x?q=1#f");
        assert_eq!(
            referer(&page, &url("https://a.org/y")).as_deref(),
            Some("https://a.org/x?q=1")
        );
        assert_eq!(
            referer(&page, &url("https://b.org/")).as_deref(),
            Some("https://a.org/")
        );
        assert_eq!(referer(&page, &url("http://a.org/")), None);
        assert_eq!(referer(&url("file:///C:/a"), &page), None);
    }
}
