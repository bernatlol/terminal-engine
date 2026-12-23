//! Loading a page: the document, its style sheets and what they come to.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use url::Url;

use crate::address::{self, How};
use crate::css::{Media, Rules, Screen, parse_media, parse_sheet};
use crate::dom::{self, Dom, ROOT};
use crate::layout::{self, CELL_WIDTH, Layout};
use crate::net::{self, Client, Kind, Origin, Request, Response, Space};
use crate::pages;
use crate::style::cascade;

/// Threads that fetch the style sheets of a page.
const FETCHERS: usize = 4;

/// A loaded document with what is needed to lay it out at any width.
#[derive(Debug)]
pub(crate) struct Page {
    /// Where it came from, after redirects, with the fragment asked for.
    pub(crate) url: Url,
    /// The address that relative links start from.
    pub(crate) base: Url,
    pub(crate) space: Space,
    pub(crate) title: String,
    pub(crate) dom: Dom,
    pub(crate) rules: Rules,
    /// Why this is an error page.
    pub(crate) failed: Option<String>,
    /// Something was cut off.
    pub(crate) truncated: bool,
}

impl Page {
    /// Styles the document and lays it out for `cols` columns.
    pub(crate) fn render(&self, client: &Client, cols: u16, cancel: &AtomicBool) -> Layout {
        let screen = Screen {
            width: f32::from(layout::page_width(cols)) * CELL_WIDTH,
            dark: false,
        };
        let styles = cascade(&self.dom, &self.rules, screen, client.limits.style_work);
        if styles.gave_up {
            tracing::warn!("styling took too long, the style sheets of the page are not used");
        }
        layout::layout(&self.dom, &styles, &self.base, cols, &client.limits, cancel)
    }
}

/// A document before its style sheets are read.
struct Document {
    url: Url,
    space: Space,
    dom: Dom,
    failed: Option<String>,
    truncated: bool,
}

fn parse(client: &Client, html: &str, cancel: &AtomicBool) -> Dom {
    dom::parse(html, &client.limits, || cancel.load(Ordering::Relaxed))
}

fn is_markup(mime: &str) -> bool {
    matches!(mime, "text/html" | "application/xhtml+xml")
}

fn is_text(mime: &str) -> bool {
    mime.starts_with("text/")
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
        || matches!(
            mime,
            "application/json" | "application/xml" | "application/javascript" | "application/toml"
        )
}

/// The document of a response, by its type.
fn document(client: &Client, response: Response, cancel: &AtomicBool) -> Document {
    let mime = match &response.mime {
        Some(mime) => mime.clone(),
        None => {
            let start = response.body.trim_ascii_start();
            if start.starts_with(b"<") {
                "text/html".into()
            } else if response.body.iter().take(1024).any(|&b| b == 0) {
                "application/octet-stream".into()
            } else {
                "text/plain".into()
            }
        }
    };
    let name = response
        .url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|s| !s.is_empty())
        .unwrap_or("file")
        .to_string();
    let charset = response.charset.as_deref();
    let mut failed = None;
    let html = if response.body.is_empty() && response.status >= 400 {
        let why = format!("The server answered with error {}.", response.status);
        let page = pages::error(response.url.as_str(), &why);
        failed = Some(why);
        page
    } else if is_markup(&mime) {
        net::decode(&response.body, charset, true)
    } else if is_text(&mime) {
        pages::plain(&name, &net::decode(&response.body, charset, false))
    } else {
        pages::unsupported(&name, &mime, response.body.len())
    };
    Document {
        dom: parse(client, &html, cancel),
        url: response.url,
        space: response.space,
        failed,
        truncated: response.truncated,
    }
}

/// The delay and address of a `Refresh` header or `<meta http-equiv=refresh>`.
fn refresh(value: &str, base: &Url) -> Option<(u32, Url)> {
    let value = value.trim();
    let digits = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    let delay = value[..digits].parse().ok()?;
    let rest = value[digits..].trim_start_matches(|c: char| {
        c == '.' || c.is_ascii_digit() || c == ';' || c == ',' || c.is_ascii_whitespace()
    });
    let rest = match rest.get(..3) {
        Some(prefix) if prefix.eq_ignore_ascii_case("url") => rest[3..]
            .trim_start()
            .strip_prefix('=')
            .map_or(rest, str::trim_start),
        _ => rest,
    };
    let target = rest.trim_matches(['\'', '"']);
    if target.is_empty() {
        return None;
    }
    Some((delay, address::resolve(base, target)?))
}

fn meta_refresh(dom: &Dom, base: &Url) -> Option<(u32, Url)> {
    let meta = dom.descendants(ROOT).find(|&n| {
        dom.tag(n) == "meta"
            && dom
                .attr(n, "http-equiv")
                .is_some_and(|v| v.eq_ignore_ascii_case("refresh"))
    })?;
    refresh(dom.attr(meta, "content")?, base)
}

fn base_of(dom: &Dom, url: &Url) -> Url {
    dom.find("base")
        .and_then(|b| address::resolve(url, dom.attr(b, "href")?))
        .filter(|b| {
            // A page cannot move its relative links into local files.
            matches!(b.scheme(), "http" | "https") || b.scheme() == url.scheme()
        })
        .unwrap_or_else(|| url.clone())
}

/// Loads what `request` asks for. It always gives a page: errors are pages too.
pub(crate) fn load(client: &Client, mut request: Request, cancel: &AtomicBool) -> Page {
    let deadline = Instant::now() + client.limits.page_timeout;
    let mut hops = 0;
    loop {
        let fragment = request.url.fragment().map(str::to_string);
        let mut refresh_header = None;
        let mut document = if request.url.scheme() == "about" {
            let html = pages::about(request.url.path())
                .unwrap_or_else(|| pages::error(request.url.as_str(), "There is no such page."));
            Document {
                url: request.url.clone(),
                space: Space::Loopback,
                dom: parse(client, &html, cancel),
                failed: None,
                truncated: false,
            }
        } else {
            match client.fetch(&request, cancel, deadline) {
                Ok(response) => {
                    refresh_header.clone_from(&response.refresh);
                    document(client, response, cancel)
                }
                Err(error) => {
                    let why = error.to_string();
                    let html = pages::error(request.url.as_str(), &why);
                    Document {
                        url: request.url.clone(),
                        space: Space::Public,
                        dom: parse(client, &html, cancel),
                        failed: Some(why),
                        truncated: false,
                    }
                }
            }
        };
        if document.url.fragment().is_none() {
            document.url.set_fragment(fragment.as_deref());
        }
        let base = base_of(&document.dom, &document.url);
        let next = refresh_header
            .and_then(|v| refresh(&v, &base))
            .or_else(|| meta_refresh(&document.dom, &base));
        if let Some((delay, url)) = next
            && url != document.url
            && document.failed.is_none()
        {
            let permitted = address::allowed(
                Some(&document.url),
                &url,
                How::Redirect,
                client.files,
                client.limits.url_length,
            )
            .is_ok()
                && url.scheme() != "about";
            if permitted && delay == 0 && hops < client.limits.redirects {
                hops += 1;
                request = Request {
                    url,
                    how: How::Redirect,
                    kind: Kind::Page,
                    from: Some(Origin {
                        url: document.url,
                        space: document.space,
                    }),
                    reload: request.reload,
                };
                continue;
            }
            if permitted {
                let text = format!("This page leads on to {url}");
                document.dom.add_notice(&text, url.as_str());
            }
        }
        return finish(client, document, base, request.reload, cancel, deadline);
    }
}

fn finish(
    client: &Client,
    document: Document,
    base: Url,
    reload: bool,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Page {
    let rules = style_sheets(client, &document, &base, reload, cancel, deadline);
    let title: String = document
        .dom
        .find("title")
        .map(|t| document.dom.text(t, 1000))
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    Page {
        truncated: document.truncated || document.dom.truncated,
        url: document.url,
        base,
        space: document.space,
        title,
        dom: document.dom,
        rules,
        failed: document.failed,
    }
}

/// A style sheet named by the document.
enum Sheet {
    Inline(String),
    External(Url),
}

struct Sheets<'a> {
    client: &'a Client,
    origin: Origin,
    reload: bool,
    cancel: &'a AtomicBool,
    deadline: Instant,
    rules: Rules,
    /// Sheets and bytes still allowed.
    sheets: usize,
    bytes: usize,
}

impl Sheets<'_> {
    fn fetch(&self, url: &Url) -> Option<String> {
        let request = Request {
            url: url.clone(),
            how: How::Resource,
            kind: Kind::Style,
            from: Some(self.origin.clone()),
            reload: self.reload,
        };
        match self.client.fetch(&request, self.cancel, self.deadline) {
            Ok(response) if response.status == 200 => {
                if response.mime.as_deref().is_some_and(is_markup) {
                    return None;
                }
                Some(net::decode(
                    &response.body,
                    response.charset.as_deref(),
                    false,
                ))
            }
            Ok(_) => None,
            Err(error) => {
                tracing::debug!(%error, "style sheet not loaded");
                None
            }
        }
    }

    /// Adds the rules of a sheet, those it imports first.
    fn add(&mut self, css: &str, base: &Url, media: &[std::sync::Arc<Media>], depth: usize) {
        if css.len() > self.bytes || self.cancel.load(Ordering::Relaxed) {
            return;
        }
        self.bytes -= css.len();
        let mut own = Rules {
            rules: Vec::new(),
            limit: self.rules.limit.saturating_sub(self.rules.rules.len()),
        };
        let imports = parse_sheet(css, media, &mut own);
        for import in imports {
            if depth >= self.client.limits.import_depth || self.sheets == 0 {
                break;
            }
            let Some(url) = address::resolve(base, &import.url) else {
                continue;
            };
            self.sheets -= 1;
            if let Some(css) = self.fetch(&url) {
                let mut media = media.to_vec();
                media.push(import.media);
                self.add(&css, &url, &media, depth + 1);
            }
        }
        let room = self.rules.limit.saturating_sub(self.rules.rules.len());
        own.rules.truncate(room);
        self.rules.rules.append(&mut own.rules);
    }
}

fn style_sheets(
    client: &Client,
    document: &Document,
    base: &Url,
    reload: bool,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Rules {
    let dom = &document.dom;
    let mut list = Vec::new();
    for node in dom.descendants(ROOT) {
        if list.len() >= client.limits.stylesheets {
            break;
        }
        let media = || {
            dom.attr(node, "media")
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        };
        let sheet = match dom.tag(node) {
            "style" => Sheet::Inline(dom.text(node, client.limits.css_bytes)),
            "link" => {
                let rel = dom.attr(node, "rel").unwrap_or("").to_ascii_lowercase();
                let rel: Vec<&str> = rel.split_ascii_whitespace().collect();
                if !rel.contains(&"stylesheet") || rel.contains(&"alternate") {
                    continue;
                }
                match dom
                    .attr(node, "href")
                    .and_then(|h| address::resolve(base, h))
                {
                    Some(url) => Sheet::External(url),
                    None => continue,
                }
            }
            _ => continue,
        };
        if media() == "print" || dom.attr(node, "disabled").is_some() {
            continue;
        }
        list.push((sheet, media()));
    }

    let mut sheets = Sheets {
        client,
        origin: Origin {
            url: document.url.clone(),
            space: document.space,
        },
        reload,
        cancel,
        deadline,
        rules: Rules {
            rules: Vec::new(),
            limit: client.limits.css_rules,
        },
        sheets: client.limits.stylesheets - list.len(),
        bytes: client.limits.css_total_bytes,
    };

    // The external ones are fetched together.
    let waiting: Vec<(usize, &Url)> = list
        .iter()
        .enumerate()
        .filter_map(|(i, (sheet, _))| match sheet {
            Sheet::External(url) => Some((i, url)),
            Sheet::Inline(_) => None,
        })
        .collect();
    let next = Mutex::new(waiting.iter());
    let fetched = Mutex::new(vec![None; list.len()]);
    std::thread::scope(|scope| {
        for _ in 0..FETCHERS.min(waiting.len()) {
            scope.spawn(|| {
                loop {
                    let Some(&(i, url)) =
                        next.lock().unwrap_or_else(PoisonError::into_inner).next()
                    else {
                        break;
                    };
                    let css = te_core::panic::contain(|| sheets.fetch(url)).flatten();
                    fetched.lock().unwrap_or_else(PoisonError::into_inner)[i] = css;
                }
            });
        }
    });
    let mut fetched = fetched.into_inner().unwrap_or_else(PoisonError::into_inner);

    for (i, (sheet, media)) in list.iter().enumerate() {
        let media = [std::sync::Arc::new(parse_media(media))];
        match sheet {
            Sheet::Inline(css) => sheets.add(css, base, &media, 0),
            Sheet::External(url) => {
                if let Some(css) = fetched[i].take() {
                    sheets.add(&css, url, &media, 0);
                }
            }
        }
    }
    sheets.rules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_values() {
        let base = Url::parse("http://a.org/x/y").unwrap();
        let of = |v: &str| refresh(v, &base).map(|(d, u)| (d, u.to_string()));
        assert_eq!(of("0; url=z"), Some((0, "http://a.org/x/z".into())));
        assert_eq!(of("5;URL='/q'"), Some((5, "http://a.org/q".into())));
        assert_eq!(
            of("0,url = \"http://b.org/\""),
            Some((0, "http://b.org/".into()))
        );
        assert_eq!(of("3"), None);
        assert_eq!(of("soon"), None);
    }
}
