//! Addresses: what the user types, how a link resolves, and which page may reach what.

use std::path::{Component, Path, PathBuf};

use url::{Host, Url};

/// Where a search typed in the address bar goes.
const SEARCH: &str = "https://html.duckduckgo.com/html/";

/// Why the browser is about to load an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum How {
    /// The user wrote it (address bar or command line).
    Typed,
    /// The user followed a link.
    Link,
    /// The server or the page sent the browser there on its own.
    Redirect,
    /// The page needs it: a style sheet or an image.
    Resource,
    /// The user sent a form of the page.
    Form,
}

/// Why an address is not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Longer than the limit.
    TooLong,
    /// A scheme the browser does not load, such as `javascript:` or `mailto:`.
    Scheme,
    /// A local file asked for by a web page, or with files turned off.
    File,
    /// A file address that does not name a plain file on this machine.
    FilePath,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::TooLong => "the address is too long",
            Refused::Scheme => "this kind of address cannot be opened",
            Refused::File => "local files cannot be opened from here",
            Refused::FilePath => "not a plain file on this computer",
        })
    }
}

/// Whether `from` may make the browser load `to`. `from` is the page that asks, `None` when the user
/// does.
pub(crate) fn allowed(
    from: Option<&Url>,
    to: &Url,
    how: How,
    files: bool,
    limit: usize,
) -> Result<(), Refused> {
    if to.as_str().len() > limit {
        return Err(Refused::TooLong);
    }
    let from_scheme = from.map(Url::scheme);
    match to.scheme() {
        "http" | "https" => Ok(()),
        "file" => {
            let local = how == How::Typed || (from_scheme == Some("file") && how != How::Redirect);
            if !files || !local {
                return Err(Refused::File);
            }
            file_path(to).map(|_| ())
        }
        "about" => {
            let internal = how == How::Typed || from_scheme.is_none_or(|s| s == "about");
            if internal || to.path() == "blank" {
                Ok(())
            } else {
                Err(Refused::Scheme)
            }
        }
        _ => Err(Refused::Scheme),
    }
}

/// Names that Windows opens as devices, in any folder and with any extension.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || ((upper.starts_with("COM") || upper.starts_with("LPT"))
        && upper.chars().count() == 4
        && upper.chars().last().is_some_and(|c| c.is_ascii_digit()))
}

/// The path of a `file:` address, if it names something on a local drive. Network shares are refused
/// before anything touches them: opening one sends the user's credentials to its server.
pub(crate) fn file_path(url: &Url) -> Result<PathBuf, Refused> {
    if url.host_str().is_some_and(|h| h != "localhost") {
        return Err(Refused::FilePath);
    }
    let path = url.to_file_path().map_err(|()| Refused::FilePath)?;
    for component in path.components() {
        match component {
            #[cfg(windows)]
            Component::Prefix(prefix) => {
                use std::path::Prefix;
                if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
                    return Err(Refused::FilePath);
                }
            }
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                if cfg!(windows) && (is_device_name(&name) || name.contains(':')) {
                    return Err(Refused::FilePath);
                }
            }
            _ => {}
        }
    }
    Ok(path)
}

/// `reference` as written in a page whose address is `base`.
pub(crate) fn resolve(base: &Url, reference: &str) -> Option<Url> {
    let reference = reference.trim_matches(|c: char| c <= ' ');
    let mut url = base.join(reference).ok()?;
    without_credentials(&mut url);
    Some(url)
}

/// Removes `user:password@`: it is used to disguise where an address leads.
fn without_credentials(url: &mut Url) {
    if !url.username().is_empty() || url.password().is_some() {
        let _ = url.set_username("");
        let _ = url.set_password(None);
    }
}

/// Whether the host of the address is this machine.
pub(crate) fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// The address for what the user wrote: an address, a host name, a file that exists, or words to search.
pub(crate) fn from_input(text: &str) -> Option<Url> {
    let text = text.trim();
    if text.is_empty() {
        return Url::parse("about:home").ok();
    }
    let lower = text.to_ascii_lowercase();
    let schemes = [
        "http:",
        "https:",
        "file:",
        "about:",
        "data:",
        "javascript:",
        "mailto:",
    ];
    if schemes.iter().any(|s| lower.starts_with(s)) {
        let mut url = Url::parse(text).ok()?;
        without_credentials(&mut url);
        return Some(url);
    }
    // A path to a file that exists. Network paths are never even looked at.
    let network = text.starts_with("\\\\") || text.starts_with("//");
    if !network && Path::new(text).is_file() {
        let full = std::path::absolute(text).ok()?;
        return Url::from_file_path(full).ok();
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or(text);
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) if !name.ends_with(':') => (name, Some(port)),
        _ => (host, None),
    };
    let looks_like_host = !text.contains(char::is_whitespace)
        && port.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && (name == "localhost"
            || name.starts_with('[')
            || (name.contains('.') && !name.starts_with('.') && !name.ends_with('.')));
    if looks_like_host && let Ok(mut url) = Url::parse(&format!("https://{text}")) {
        without_credentials(&mut url);
        if is_loopback_host(&url) {
            let _ = url.set_scheme("http");
        }
        return Some(url);
    }
    let mut url = Url::parse(SEARCH).ok()?;
    url.query_pairs_mut().append_pair("q", text);
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn what_is_typed_becomes_an_address() {
        let typed = |t: &str| from_input(t).unwrap().to_string();
        assert_eq!(typed("example.org"), "https://example.org/");
        assert_eq!(
            typed(" example.org/a b"),
            format!("{SEARCH}?q=example.org%2Fa+b")
        );
        assert_eq!(
            typed("example.org:8443/x?y=1"),
            "https://example.org:8443/x?y=1"
        );
        assert_eq!(typed("localhost:8000"), "http://localhost:8000/");
        assert_eq!(typed("127.0.0.1"), "http://127.0.0.1/");
        assert_eq!(typed("[::1]:81/a"), "http://[::1]:81/a");
        assert_eq!(typed("http://user:pw@example.org/"), "http://example.org/");
        assert_eq!(
            typed("terminal emulator"),
            format!("{SEARCH}?q=terminal+emulator")
        );
        assert_eq!(typed("what:is"), format!("{SEARCH}?q=what%3Ais"));
        assert_eq!(typed(""), "about:home");
        assert_eq!(typed("javascript:alert(1)"), "javascript:alert(1)");
        // A file that exists, given as a path.
        let file = typed(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        assert!(
            file.starts_with("file:///") && file.ends_with("Cargo.toml"),
            "{file}"
        );
    }

    #[test]
    fn web_pages_cannot_reach_files_or_internal_pages() {
        let web = url("https://example.org/");
        let local = url("file:///C:/pages/a.html");
        let other = if cfg!(windows) {
            url("file:///C:/pages/b.html")
        } else {
            url("file:///tmp/b.html")
        };
        let check = |from: Option<&Url>, to: &Url, how| allowed(from, to, how, true, 8192);
        for how in [How::Link, How::Redirect, How::Resource] {
            assert_eq!(check(Some(&web), &other, how), Err(Refused::File));
        }
        assert_eq!(check(Some(&local), &other, How::Link), Ok(()));
        assert_eq!(check(Some(&local), &other, How::Resource), Ok(()));
        assert_eq!(check(None, &other, How::Typed), Ok(()));
        assert_eq!(
            allowed(None, &other, How::Typed, false, 8192),
            Err(Refused::File)
        );
        let about = url("about:history");
        assert_eq!(check(Some(&web), &about, How::Link), Err(Refused::Scheme));
        assert_eq!(check(Some(&web), &url("about:blank"), How::Link), Ok(()));
        assert_eq!(check(None, &about, How::Typed), Ok(()));
        for bad in [
            "javascript:alert(1)",
            "mailto:a@example.org",
            "data:text/html,x",
            "ftp://a/",
        ] {
            assert_eq!(
                check(Some(&web), &url(bad), How::Link),
                Err(Refused::Scheme),
                "{bad}"
            );
        }
        let long = url(&format!("https://example.org/{}", "a".repeat(9000)));
        assert_eq!(check(None, &long, How::Typed), Err(Refused::TooLong));
    }

    #[test]
    fn network_and_device_paths_are_refused() {
        let base = url("file:///C:/pages/a.html");
        for reference in [
            "file://server/share/x.html",
            "//server/share/x.html",
            "\\\\server\\share\\x.html",
        ] {
            let to = resolve(&base, reference).unwrap();
            assert_eq!(
                file_path(&to),
                Err(Refused::FilePath),
                "{reference} -> {to}"
            );
        }
        if cfg!(windows) {
            for name in ["NUL", "com1.txt", "lpt9", "CON .html", "a.html:stream"] {
                let to = resolve(&base, &format!("file:///C:/pages/{name}")).unwrap();
                assert_eq!(file_path(&to), Err(Refused::FilePath), "{name}");
            }
            assert!(file_path(&url("file:///C:/pages/console.html")).is_ok());
        }
    }

    #[test]
    fn loopback_hosts() {
        for yes in [
            "http://localhost/",
            "http://a.localhost./",
            "http://127.9.9.9/",
            "http://[::1]/",
        ] {
            assert!(is_loopback_host(&url(yes)), "{yes}");
        }
        for no in [
            "http://localhost.example.org/",
            "http://10.0.0.1/",
            "https://example.org/",
        ] {
            assert!(!is_loopback_host(&url(no)), "{no}");
        }
    }
}
