//! A small cookie jar. Cookies are first party only: a resource from another site neither gets them nor
//! sets them.

use std::time::{SystemTime, UNIX_EPOCH};

use url::{Host, Url};

use crate::limits::Limits;

/// The site of an address: its registrable domain, or the host itself when it has none.
pub(crate) fn site(url: &Url) -> String {
    match url.host() {
        Some(Host::Domain(host)) => {
            let host = host.trim_end_matches('.');
            psl::domain_str(host).unwrap_or(host).to_string()
        }
        Some(host) => host.to_string(),
        None => String::new(),
    }
}

/// Whether the name is one under which anybody can register, such as `co.uk`.
fn is_public_suffix(domain: &str) -> bool {
    psl::suffix_str(domain) == Some(domain)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SameSite {
    Strict,
    Lax,
    None,
}

#[derive(Debug, Clone)]
struct Cookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    same_site: SameSite,
    /// Seconds since 1970. `None` lasts until the browser closes.
    expires: Option<u64>,
    created: u64,
}

impl Cookie {
    fn matches_host(&self, host: &str) -> bool {
        host == self.domain || (!self.host_only && domain_match(host, &self.domain))
    }
}

fn domain_match(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

fn path_match(path: &str, cookie: &str) -> bool {
    path.strip_prefix(cookie)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || cookie.ends_with('/'))
}

/// How a request relates to the page that makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Context {
    /// The request comes from a page of the same site, or from the user.
    pub(crate) same_site: bool,
    /// The request loads a whole page with `GET`.
    pub(crate) navigation: bool,
}

/// Most cookies remembered as deleted, so that they are not taken back from the file.
const REMOVED: usize = 1000;

#[derive(Debug, Default)]
pub(crate) struct Jar {
    cookies: Vec<Cookie>,
    counter: u64,
    /// Something that is kept between runs changed since it was last written.
    pub(crate) changed: bool,
    /// The names, domains and paths of the cookies deleted in this run.
    removed: std::collections::HashSet<(String, String, String)>,
}

/// One line of the cookie file: the fields separated by tabs.
fn parse_line(line: &str, now: u64) -> Option<Cookie> {
    let fields: Vec<&str> = line.split('\t').collect();
    let &[
        domain,
        host_only,
        path,
        secure,
        same_site,
        expires,
        name,
        value,
    ] = fields.as_slice()
    else {
        return None;
    };
    let flag = |f: &str| f == "1";
    let expires: u64 = expires.parse().ok()?;
    if expires <= now || domain.is_empty() || !path.starts_with('/') {
        return None;
    }
    Some(Cookie {
        name: name.to_string(),
        value: value.to_string(),
        domain: domain.to_string(),
        host_only: flag(host_only),
        path: path.to_string(),
        secure: flag(secure),
        same_site: match same_site {
            "strict" => SameSite::Strict,
            "none" => SameSite::None,
            _ => SameSite::Lax,
        },
        expires: Some(expires),
        created: 0,
    })
}

fn seconds(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Jar {
    /// The value of the `Cookie` header of a request.
    pub(crate) fn header(
        &mut self,
        url: &Url,
        context: Context,
        now: SystemTime,
    ) -> Option<String> {
        let host = url.host_str()?;
        let now = seconds(now);
        self.cookies.retain(|c| c.expires.is_none_or(|e| e > now));
        let mut chosen: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| {
                c.matches_host(host)
                    && path_match(url.path(), &c.path)
                    && (!c.secure || url.scheme() == "https")
                    && match c.same_site {
                        SameSite::Strict => context.same_site,
                        SameSite::Lax => context.same_site || context.navigation,
                        SameSite::None => true,
                    }
            })
            .collect();
        chosen.sort_by_key(|c| (usize::MAX - c.path.len(), c.created));
        let header: Vec<String> = chosen
            .iter()
            .map(|c| {
                if c.name.is_empty() {
                    c.value.clone()
                } else {
                    format!("{}={}", c.name, c.value)
                }
            })
            .collect();
        (!header.is_empty()).then(|| header.join("; "))
    }

    /// Stores one `Set-Cookie` header of a response from `url`.
    pub(crate) fn store(&mut self, url: &Url, header: &str, now: SystemTime, limits: &Limits) {
        let Some(host) = url.host_str() else {
            return;
        };
        let secure_origin = url.scheme() == "https";
        let mut parts = header.split(';');
        let pair = parts.next().unwrap_or("");
        let (name, value) = match pair.split_once('=') {
            Some((name, value)) => (name.trim(), value.trim()),
            None => ("", pair.trim()),
        };
        if (name.is_empty() && value.is_empty())
            || name.len() + value.len() > limits.cookie_bytes
            || header.chars().any(|c| c.is_control() && c != '\t')
        {
            return;
        }
        let now_s = seconds(now);
        let mut domain = None;
        let mut path = None;
        let mut secure = false;
        let mut same_site = SameSite::Lax;
        let mut expires = None;
        let mut max_age = None;
        for part in parts {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            match key.as_str() {
                "domain" if !value.is_empty() => {
                    domain = Some(value.trim_start_matches('.').to_ascii_lowercase());
                }
                "path" => path = value.starts_with('/').then(|| value.to_string()),
                "secure" => secure = true,
                "samesite" => {
                    same_site = match value.to_ascii_lowercase().as_str() {
                        "strict" => SameSite::Strict,
                        "none" => SameSite::None,
                        _ => SameSite::Lax,
                    }
                }
                "expires" => expires = parse_date(value).or(expires),
                "max-age" => {
                    let digits = value.strip_prefix('-').unwrap_or(value);
                    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                        max_age = Some(if value.starts_with('-') {
                            0
                        } else {
                            now_s.saturating_add(value.parse().unwrap_or(u64::MAX))
                        });
                    }
                }
                _ => {}
            }
        }
        let expires = max_age.or(expires);
        let (domain, host_only) = match domain {
            Some(domain) => {
                if !domain_match(host, &domain) {
                    return;
                }
                let ip = !matches!(url.host(), Some(Host::Domain(_)));
                if ip || is_public_suffix(&domain) {
                    // Accepted only as a cookie of this very host.
                    if domain != host {
                        return;
                    }
                    (domain, true)
                } else {
                    (domain, false)
                }
            }
            None => (host.to_string(), true),
        };
        // What a cookie says of itself must be true.
        let needs_secure = same_site == SameSite::None || name.starts_with("__Secure-");
        let host_prefix = name.starts_with("__Host-");
        if (secure && !secure_origin)
            || (needs_secure && !secure)
            || (host_prefix && !(secure && host_only && path.as_deref() == Some("/")))
        {
            return;
        }
        let path = path.unwrap_or_else(|| {
            let directory = url.path().rsplit_once('/').map_or("", |(d, _)| d);
            if directory.is_empty() {
                "/".to_string()
            } else {
                directory.to_string()
            }
        });
        let previous = self
            .cookies
            .iter()
            .position(|c| c.name == name && c.domain == domain && c.path == path);
        let mut created = None;
        if let Some(i) = previous {
            // An insecure page cannot replace a secure cookie.
            if self.cookies[i].secure && !secure_origin {
                return;
            }
            let old = self.cookies.remove(i);
            created = Some(old.created);
            self.changed |= old.expires.is_some();
        }
        if expires.is_some_and(|e| e <= now_s) {
            if self.removed.len() < REMOVED {
                self.removed.insert((name.to_string(), domain, path));
            }
            self.changed = true;
            return;
        }
        self.changed |= expires.is_some();
        self.removed
            .remove(&(name.to_string(), domain.clone(), path.clone()));
        self.counter += 1;
        let cookie = Cookie {
            name: name.to_string(),
            value: value.to_string(),
            domain,
            host_only,
            path,
            secure,
            same_site,
            expires,
            created: created.unwrap_or(self.counter),
        };
        self.cookies.push(cookie);
        self.trim(url, limits);
    }

    /// Takes in the cookies of a file that are not already here.
    pub(crate) fn read(&mut self, text: &str, now: SystemTime, limits: &Limits) {
        let now = seconds(now);
        for line in text.lines() {
            if self.cookies.len() >= limits.cookies {
                break;
            }
            let Some(mut cookie) = parse_line(line, now) else {
                continue;
            };
            let key = (
                cookie.name.clone(),
                cookie.domain.clone(),
                cookie.path.clone(),
            );
            let here = self
                .cookies
                .iter()
                .any(|c| c.name == key.0 && c.domain == key.1 && c.path == key.2);
            if here
                || self.removed.contains(&key)
                || cookie.name.len() + cookie.value.len() > limits.cookie_bytes
            {
                continue;
            }
            self.counter += 1;
            cookie.created = self.counter;
            self.cookies.push(cookie);
        }
    }

    /// The cookies that outlive the browser, as the file has them.
    pub(crate) fn write(&self) -> String {
        let mut out = String::new();
        for c in &self.cookies {
            let Some(expires) = c.expires else { continue };
            if [&c.name, &c.value, &c.domain, &c.path]
                .iter()
                .any(|f| f.contains(['\t', '\n', '\r']))
            {
                continue;
            }
            let same_site = match c.same_site {
                SameSite::Strict => "strict",
                SameSite::Lax => "lax",
                SameSite::None => "none",
            };
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{same_site}\t{expires}\t{}\t{}\n",
                c.domain,
                u8::from(c.host_only),
                c.path,
                u8::from(c.secure),
                c.name,
                c.value
            ));
        }
        out
    }

    /// Drops the oldest cookies beyond the limits.
    fn trim(&mut self, url: &Url, limits: &Limits) {
        let this = site(url);
        let of_site = |c: &Cookie| c.domain == this || c.domain.ends_with(&format!(".{this}"));
        while self.cookies.iter().filter(|c| of_site(c)).count() > limits.cookies_per_site {
            let oldest = self.cookies.iter().position(&of_site);
            let Some(i) = oldest else { break };
            self.cookies.remove(i);
        }
        while self.cookies.len() > limits.cookies {
            self.cookies.remove(0);
        }
    }
}

/// Days since 1970-01-01 of a date of the Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = (month + 9) % 12;
    let day_of_year = (153 * month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date of an `Expires` attribute, in seconds since 1970, read the lenient way RFC 6265 asks for.
fn parse_date(text: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == ':')) {
        if token.is_empty() {
            continue;
        }
        let number = || token.parse::<i64>().ok().filter(|_| token.len() <= 4);
        if time.is_none() && token.contains(':') {
            let mut fields = token.split(':').map(|f| f.parse::<i64>().ok());
            if let (Some(Some(h)), Some(Some(m)), Some(Some(s))) =
                (fields.next(), fields.next(), fields.next())
                && h < 24
                && m < 60
                && s < 60
            {
                time = Some(h * 3600 + m * 60 + s);
            }
        } else if day.is_none() && token.len() <= 2 && number().is_some() {
            day = number();
        } else if month.is_none()
            && let Some(i) = token
                .get(..3)
                .and_then(|p| MONTHS.iter().position(|m| p.eq_ignore_ascii_case(m)))
        {
            month = Some(i as i64 + 1);
        } else if year.is_none() && token.len() >= 2 && number().is_some() {
            year = number().map(|y| match y {
                70..=99 => y + 1900,
                0..=69 => y + 2000,
                _ => y,
            });
        }
    }
    let (time, day, month, year) = (time?, day?, month?, year?);
    if !(1..=31).contains(&day) || year < 1601 {
        return None;
    }
    Some((days_from_civil(year, month, day) * 86_400 + time).max(0) as u64)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const NAVIGATION: Context = Context {
        same_site: true,
        navigation: true,
    };

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn at(s: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(s)
    }

    fn store(jar: &mut Jar, from: &str, header: &str) {
        jar.store(&url(from), header, at(1_000_000), &Limits::default());
    }

    fn sent(jar: &mut Jar, to: &str, context: Context) -> String {
        jar.header(&url(to), context, at(1_000_001))
            .unwrap_or_default()
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("Thu, 01 Jan 1970 00:00:10 GMT"), Some(10));
        assert_eq!(
            parse_date("Wed, 09 Jun 2021 10:18:14 GMT"),
            Some(1_623_233_894)
        );
        assert_eq!(
            parse_date("Wednesday, 09-Jun-21 10:18:14 GMT"),
            Some(1_623_233_894)
        );
        assert_eq!(parse_date("soon"), None);
        assert_eq!(parse_date("99 Zzz 2021 00:00:00"), None);
    }

    #[test]
    fn domain_and_path_rules() {
        let mut jar = Jar::default();
        store(&mut jar, "https://a.example.org/x/y", "host=1");
        store(
            &mut jar,
            "https://a.example.org/x/y",
            "wide=2; Domain=.example.org; Path=/",
        );
        store(
            &mut jar,
            "https://a.example.org/",
            "other=3; Domain=other.org",
        );
        store(&mut jar, "https://a.example.org/", "suffix=4; Domain=org");
        store(&mut jar, "https://a.example.co.uk/", "uk=5; Domain=co.uk");
        assert_eq!(
            sent(&mut jar, "https://a.example.org/x/z", NAVIGATION),
            "host=1; wide=2"
        );
        assert_eq!(
            sent(&mut jar, "https://a.example.org/xz", NAVIGATION),
            "wide=2"
        );
        assert_eq!(
            sent(&mut jar, "https://b.example.org/x/z", NAVIGATION),
            "wide=2"
        );
        assert_eq!(sent(&mut jar, "https://example.co.uk/", NAVIGATION), "");
        store(&mut jar, "http://127.0.0.1/", "ip=1; Domain=127.0.0.1");
        store(&mut jar, "http://localhost/", "lh=1; Domain=localhost");
        assert_eq!(sent(&mut jar, "http://127.0.0.1/", NAVIGATION), "ip=1");
        assert_eq!(sent(&mut jar, "http://localhost/", NAVIGATION), "lh=1");
    }

    #[test]
    fn secure_same_site_and_expiry() {
        let mut jar = Jar::default();
        store(&mut jar, "http://example.org/", "a=1; Secure");
        assert_eq!(sent(&mut jar, "https://example.org/", NAVIGATION), "");
        store(
            &mut jar,
            "https://example.org/",
            "s=1; Secure; SameSite=Strict",
        );
        store(&mut jar, "https://example.org/", "l=2");
        store(
            &mut jar,
            "https://example.org/",
            "n=3; SameSite=None; Secure",
        );
        store(&mut jar, "https://example.org/", "bad=4; SameSite=None");
        store(
            &mut jar,
            "https://example.org/",
            "__Host-h=5; Path=/x; Secure",
        );
        assert_eq!(
            sent(&mut jar, "https://example.org/", NAVIGATION),
            "s=1; l=2; n=3"
        );
        assert_eq!(sent(&mut jar, "http://example.org/", NAVIGATION), "l=2");
        let cross_get = Context {
            same_site: false,
            navigation: true,
        };
        assert_eq!(
            sent(&mut jar, "https://example.org/", cross_get),
            "l=2; n=3"
        );
        let cross_post = Context {
            same_site: false,
            navigation: false,
        };
        assert_eq!(sent(&mut jar, "https://example.org/", cross_post), "n=3");
        // A plain page cannot replace a secure cookie.
        store(&mut jar, "http://example.org/", "s=evil; Path=/");
        assert!(sent(&mut jar, "https://example.org/", NAVIGATION).contains("s=1"));
        store(&mut jar, "https://example.org/", "l=2; Max-Age=0");
        store(
            &mut jar,
            "https://example.org/",
            "n=3; Expires=Thu, 01 Jan 1970 00:00:10 GMT",
        );
        assert_eq!(sent(&mut jar, "https://example.org/", NAVIGATION), "s=1");
    }

    #[test]
    fn what_is_kept_between_runs() {
        let mut jar = Jar::default();
        store(&mut jar, "https://example.org/", "session=1");
        assert!(!jar.changed);
        store(&mut jar, "https://example.org/", "kept=2; Max-Age=60");
        store(&mut jar, "https://example.org/", "gone=3; Max-Age=60");
        assert!(jar.changed);
        let file = jar.write();
        assert!(file.contains("kept\t2"), "{file}");
        assert!(!file.contains("session"), "{file}");
        store(&mut jar, "https://example.org/", "gone=; Max-Age=0");
        // What the file still has of a deleted cookie does not come back.
        jar.read(&file, at(1_000_001), &Limits::default());
        assert_eq!(
            sent(&mut jar, "https://example.org/", NAVIGATION),
            "session=1; kept=2"
        );
        let mut other = Jar::default();
        other.read(&jar.write(), at(1_000_001), &Limits::default());
        other.read("broken\nline\t\t", at(1_000_001), &Limits::default());
        assert_eq!(
            sent(&mut other, "https://example.org/", NAVIGATION),
            "kept=2"
        );
        // Expired ones are not read.
        let mut late = Jar::default();
        late.read(&file, at(2_000_000), &Limits::default());
        assert_eq!(late.write(), "");
    }

    #[test]
    fn limits_are_kept() {
        let mut jar = Jar::default();
        let limits = Limits {
            cookies: 5,
            cookies_per_site: 3,
            cookie_bytes: 16,
            ..Limits::default()
        };
        for i in 0..10 {
            jar.store(&url("https://a.org/"), &format!("c{i}=1"), at(1), &limits);
        }
        jar.store(
            &url("https://a.org/"),
            "big=0123456789abcdef",
            at(1),
            &limits,
        );
        assert_eq!(
            sent(&mut jar, "https://a.org/", NAVIGATION),
            "c7=1; c8=1; c9=1"
        );
        for host in ["b.org", "c.org", "d.org"] {
            jar.store(&url(&format!("https://{host}/")), "x=1", at(1), &limits);
        }
        assert_eq!(jar.cookies.len(), 5);
    }
}
