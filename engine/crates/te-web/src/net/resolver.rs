//! Name resolution that knows where an address is, so that a public page cannot make the browser talk to
//! the machine it runs on or to the local network.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

/// Where an address is. The order goes from the least to the most sensitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Space {
    /// The internet.
    Public,
    /// A local network, or an address with a special use.
    Private,
    /// The machine the browser runs on.
    Loopback,
}

/// Says where an address is.
pub type Classifier = Arc<dyn Fn(SocketAddr) -> Space + Send + Sync>;

fn classify_v4(ip: Ipv4Addr) -> Space {
    let [a, b, c, _] = ip.octets();
    if ip.is_loopback() || a == 0 {
        Space::Loopback
    } else if ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
    {
        Space::Private
    } else {
        Space::Public
    }
}

/// Where an address is, by the ranges set aside for special uses.
pub fn classify(address: SocketAddr) -> Space {
    match address.ip() {
        IpAddr::V4(ip) => classify_v4(ip),
        IpAddr::V6(ip) => {
            let s = ip.segments();
            if ip.is_loopback() || ip.is_unspecified() {
                Space::Loopback
            } else if let Some(v4) = ip.to_ipv4_mapped() {
                classify_v4(v4)
            } else if s[0] == 0x64 && s[1] == 0xff9b {
                // NAT64: the IPv4 address is at the end.
                let [a, b] = s[6].to_be_bytes();
                let [c, d] = s[7].to_be_bytes();
                classify_v4(Ipv4Addr::new(a, b, c, d))
            } else if s[0] == 0x2002 {
                // 6to4: the IPv4 address follows the prefix.
                let [a, b] = s[1].to_be_bytes();
                let [c, d] = s[2].to_be_bytes();
                classify_v4(Ipv4Addr::new(a, b, c, d))
            } else if (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xff00) == 0xff00
                // IPv4-compatible and other addresses in ::/96.
                || s[..6] == [0, 0, 0, 0, 0, 0]
            {
                Space::Private
            } else {
                Space::Public
            }
        }
    }
}

/// The error of a request that may only reach the internet and was going elsewhere.
#[derive(Debug)]
pub(crate) struct LocalAddress;

impl std::fmt::Display for LocalAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a web page may not reach this computer or the local network")
    }
}

impl std::error::Error for LocalAddress {}

/// Where each host that was resolved turned out to be, by `host:port`.
pub(crate) type Seen = Arc<Mutex<HashMap<String, Space>>>;

pub(crate) struct Guard {
    pub(crate) inner: DefaultResolver,
    pub(crate) public_only: bool,
    pub(crate) classify: Classifier,
    pub(crate) seen: Seen,
}

impl std::fmt::Debug for Guard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Guard")
            .field("public_only", &self.public_only)
            .finish()
    }
}

/// The key of [`Seen`] for an address.
pub(crate) fn host_port(host: &str, port: u16) -> String {
    format!("{}:{port}", host.to_ascii_lowercase())
}

impl Resolver for Guard {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        // Through a proxy the names are resolved elsewhere, and what is looked up here is the proxy
        // itself. Only what `NO_PROXY` sends direct is looked up to be connected to.
        let direct = config
            .proxy()
            .is_none_or(|p| p.is_no_proxy(uri) && uri.authority() != p.uri().authority());
        let addresses = self
            .inner
            .resolve(uri, config, timeout)
            .map_err(|e| match e {
                ureq::Error::Io(_) if direct => ureq::Error::HostNotFound,
                e => e,
            })?;
        let space = addresses
            .iter()
            .map(|&a| (self.classify)(a))
            .max()
            .unwrap_or(Space::Public);
        // One private address among public ones is enough: the connection could use it.
        if self.public_only && direct && space != Space::Public {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                LocalAddress,
            )));
        }
        if let Some(host) = uri.host() {
            let port = uri
                .port_u16()
                .unwrap_or(if uri.scheme_str() == Some("https") {
                    443
                } else {
                    80
                });
            let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
            if seen.len() > 4096 {
                seen.clear();
            }
            seen.insert(host_port(host, port), space);
        }
        Ok(addresses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_a_proxy_what_goes_direct_is_still_checked() {
        use ureq::unversioned::transport::time::Duration;

        let proxy = ureq::Proxy::builder(ureq::ProxyProtocol::Http)
            .host("127.0.0.1")
            .port(3128)
            .no_proxy("127.0.0.1")
            .build()
            .unwrap();
        let config = ureq::Agent::config_builder().proxy(Some(proxy)).build();
        let guard = Guard {
            inner: DefaultResolver::default(),
            public_only: true,
            classify: Arc::new(classify),
            seen: Seen::default(),
        };
        let resolve = |uri: &str| {
            let timeout = NextTimeout {
                after: Duration::from_secs(5),
                reason: ureq::Timeout::Resolve,
                per_read: None,
                per_write: None,
            };
            guard.resolve(&uri.parse().unwrap(), &config, timeout)
        };
        // The proxy is where it is.
        assert!(resolve("http://127.0.0.1:3128/").is_ok());
        // A host that does not go through it is one the browser connects to itself.
        assert!(resolve("http://127.0.0.1:8080/").is_err());
    }

    #[test]
    fn address_classes() {
        let of = |a: &str| classify(SocketAddr::new(a.parse().unwrap(), 80));
        for a in [
            "127.0.0.1",
            "127.255.0.1",
            "0.0.0.0",
            "::1",
            "::",
            "::ffff:127.0.0.1",
        ] {
            assert_eq!(of(a), Space::Loopback, "{a}");
        }
        for a in [
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "::ffff:192.168.0.1",
            "64:ff9b::a00:1",
            "2002:c0a8:1::1",
        ] {
            assert_eq!(of(a), Space::Private, "{a}");
        }
        for a in [
            "1.1.1.1",
            "172.32.0.1",
            "100.128.0.1",
            "192.169.0.1",
            "2606:4700::1111",
        ] {
            assert_eq!(of(a), Space::Public, "{a}");
        }
    }
}
