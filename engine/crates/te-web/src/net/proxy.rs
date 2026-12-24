//! Which requests go through a proxy. It is decided here and nowhere else: the client is told what to do
//! with each request and reads nothing of the environment by itself, so that the check of addresses and
//! the connection always agree on the way taken.

use std::ffi::OsString;

use ureq::{Proxy, ProxyProtocol};

/// The variables that name the proxy of everything: the first that is not empty.
const NAMING: [&str; 6] = [
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
];
/// The variables that list what goes direct.
const BYPASSING: [&str; 2] = ["NO_PROXY", "no_proxy"];

/// The proxy settings a browser goes by.
#[derive(Debug, Clone, Default)]
pub struct Proxies {
    /// The proxy, or why the one that is named cannot be used.
    named: Option<Result<Proxy, String>>,
    /// What is not sent through it, in lower case.
    bypass: Vec<String>,
}

impl Proxies {
    /// No proxy: every connection is direct.
    pub fn none() -> Proxies {
        Proxies::default()
    }

    /// Those of the environment: `ALL_PROXY`, `HTTPS_PROXY` or `HTTP_PROXY`, and `NO_PROXY`.
    pub fn from_env() -> Proxies {
        Proxies::from_variables(|name| std::env::var_os(name))
    }

    /// The same from variables that `variable` gives.
    pub fn from_variables(variable: impl Fn(&str) -> Option<OsString>) -> Proxies {
        let set = |names: &[&'static str]| {
            names.iter().find_map(|&name| {
                let value = variable(name)?;
                let blank = value.to_str().is_some_and(|v| v.trim().is_empty());
                (!blank).then_some((name, value))
            })
        };
        let named = set(&NAMING).map(|(name, value)| read(name, value.to_str()));
        let bypass = set(&BYPASSING).map_or_else(Vec::new, |(_, list)| {
            list.to_string_lossy()
                .split(',')
                .map(|entry| entry.trim().to_ascii_lowercase())
                .filter(|entry| !entry.is_empty())
                .collect()
        });
        Proxies { named, bypass }
    }

    /// Whether `host`, as an address writes it, is not sent through the proxy.
    fn bypasses(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        self.bypass.iter().any(|entry| {
            if entry == "*" {
                true
            } else if let Some(end) = entry.strip_prefix('*') {
                bare.ends_with(end)
            } else if entry.starts_with('.') {
                bare.ends_with(entry.as_str())
            } else if let Some(start) = entry.strip_suffix('*') {
                bare.starts_with(start)
            } else if entry.ends_with('.') {
                bare.starts_with(entry.as_str())
            } else {
                entry == bare || *entry == host
            }
        })
    }

    /// The proxy a request to `host` goes through, `None` if it goes direct, or why it cannot be made.
    pub(super) fn route(&self, host: &str) -> Result<Option<&Proxy>, &str> {
        match &self.named {
            _ if self.bypasses(host) => Ok(None),
            None => Ok(None),
            Some(Ok(proxy)) => Ok(Some(proxy)),
            Some(Err(why)) => Err(why),
        }
    }

    /// The proxy there is to use, if any.
    pub(super) fn proxy(&self) -> Option<&Proxy> {
        self.named.as_ref()?.as_ref().ok()
    }
}

/// The proxy that the variable `name` holds. The message never repeats the value, which may hold a
/// password.
fn read(name: &str, value: Option<&str>) -> Result<Proxy, String> {
    let unreadable = || format!("the proxy named in {name} cannot be read");
    let value = value.ok_or_else(unreadable)?.trim();
    let written = if value.contains("://") {
        value.to_string()
    } else {
        format!("http://{value}")
    };
    let proxy = Proxy::new(&written).map_err(|_| unreadable())?;
    match proxy.protocol() {
        ProxyProtocol::Http | ProxyProtocol::Https => Ok(proxy),
        _ => Err(format!(
            "{name} names a SOCKS proxy, which the browser cannot use"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxies(variables: &[(&str, &str)]) -> Proxies {
        Proxies::from_variables(|name| {
            variables
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| OsString::from(v))
        })
    }

    #[test]
    fn what_the_variables_say() {
        let way = |p: &Proxies, host: &str| match p.route(host) {
            Ok(None) => "direct".to_string(),
            Ok(Some(proxy)) => format!("{}:{}", proxy.host(), proxy.port()),
            Err(why) => why.to_string(),
        };
        assert_eq!(way(&proxies(&[]), "a.org"), "direct");
        assert_eq!(way(&proxies(&[("HTTP_PROXY", "  ")]), "a.org"), "direct");
        for value in ["p.test:3128", " http://p.test:3128/ ", "HTTP://p.test:3128"] {
            let got = way(&proxies(&[("http_proxy", value)]), "a.org");
            assert_eq!(got, "p.test:3128", "{value}");
        }
        for value in ["socks://h", "socks4://h", "Socks5://h", "socks5h://h:1"] {
            let got = way(&proxies(&[("ALL_PROXY", value)]), "a.org");
            assert!(got.contains("SOCKS"), "{value}: {got}");
        }
        for value in ["ftp://h", "http://", "://", "a b", "http://user:secret@"] {
            let got = way(&proxies(&[("HTTPS_PROXY", value)]), "a.org");
            assert!(
                got.contains("HTTPS_PROXY") && !got.contains("secret"),
                "{value}: {got}"
            );
        }
        let listed = proxies(&[
            ("ALL_PROXY", "p.test:1"),
            (
                "no_proxy",
                "Exact.org, .sub.org,*.star.org,10.*,[::1],fd00::1",
            ),
        ]);
        for host in [
            "exact.org",
            "a.sub.org",
            "a.star.org",
            "10.0.0.1",
            "[::1]",
            "[fd00::1]",
        ] {
            assert_eq!(way(&listed, host), "direct", "{host}");
        }
        for host in ["a.exact.org", "sub.org", "star.org", "110.0.0.1"] {
            assert_eq!(way(&listed, host), "p.test:1", "{host}");
        }
        assert_eq!(
            way(
                &proxies(&[("ALL_PROXY", "socks5://h"), ("NO_PROXY", "*")]),
                "a.org"
            ),
            "direct"
        );
    }
}
