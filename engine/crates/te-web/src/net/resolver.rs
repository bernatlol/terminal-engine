//! Name resolution that knows where an address is, so that a public page cannot make the browser talk to
//! the machine it runs on or to the local network.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;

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

/// Says which addresses a name and a port have; `None` for those the system is to be asked about.
pub type Lookup = Arc<dyn Fn(&str, u16) -> Option<Vec<SocketAddr>> + Send + Sync>;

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
        || a >= 240
    {
        Space::Private
    } else {
        Space::Public
    }
}

/// Where an address is: by the ranges set aside for special uses, and for the others by whether it is an
/// address of this computer or on its link, which a public one may be.
///
/// The ranges that VPN and DNS tools make up addresses in (`198.18.0.0/15` and `fc00::/18`) count as
/// public: under such a tool every site of the internet seems to be there.
pub fn classify(address: SocketAddr) -> Space {
    let ip = address.ip().to_canonical();
    match by_range(address.ip()) {
        _ if made_up(ip) => near(ip, address.port()),
        Space::Public => near(ip, address.port()),
        space => space,
    }
}

/// Whether the address is in a range where tools make addresses up, to stand for names they look up
/// themselves. No network gives these out: the first was set aside for measuring equipment, and the
/// second is the half of the private range of IPv6 that was never put to use.
fn made_up(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => matches!(ip.octets(), [198, 18 | 19, ..]),
        IpAddr::V6(ip) => ip.segments()[0] == 0xfc00 && ip.segments()[1] < 0x4000,
    }
}

/// What `to`, of no special range or of a made up one, is to this computer.
fn near(to: IpAddr, port: u16) -> Space {
    let any: IpAddr = if to.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    // Connecting a UDP socket sends nothing: the system only chooses the address it would send from.
    let from = UdpSocket::bind((any, 0)).and_then(|socket| {
        socket.connect((to, port.max(1)))?;
        socket.local_addr()
    });
    // A system lets a socket listen only on its own addresses, unless told otherwise.
    let holds = |address: IpAddr| UdpSocket::bind((address, 0)).is_ok();
    standing(to, from.ok().map(|from| from.ip()), holds)
}

/// What `to` is, when this computer would send to it from `from`, if it has a way to it at all, and can
/// listen on the addresses `holds` says.
fn standing(to: IpAddr, from: Option<IpAddr>, holds: impl Fn(IpAddr) -> bool) -> Space {
    if made_up(to) {
        // Only an address given to this computer by itself. A tool that takes in a whole range makes
        // the system hold, and send from, every address of it.
        let next = match to {
            IpAddr::V4(ip) => {
                let [a, b, c, d] = ip.octets();
                IpAddr::from([a, b, c, if d == 254 { 253 } else { 254 }])
            }
            IpAddr::V6(ip) => IpAddr::from(Ipv6Addr::from(u128::from(ip) ^ 0xfffe)),
        };
        return if holds(to) && !holds(next) {
            Space::Loopback
        } else {
            Space::Public
        };
    }
    // An address nobody is to be given. A system that can listen on it can listen on anything, and
    // then listening says nothing.
    let nobody: IpAddr = if to.is_ipv4() {
        Ipv4Addr::new(192, 0, 2, 1).into()
    } else {
        Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into()
    };
    match (to, from) {
        _ if from == Some(to) || holds(to) && !holds(nobody) => Space::Loopback,
        // The first half of an IPv6 address names the link: who shares it is on the local network.
        (IpAddr::V6(to), Some(IpAddr::V6(from))) if to.segments()[..4] == from.segments()[..4] => {
            Space::Private
        }
        _ => Space::Public,
    }
}

fn by_range(ip: IpAddr) -> Space {
    match ip {
        IpAddr::V4(ip) => classify_v4(ip),
        IpAddr::V6(ip) => {
            let s = ip.segments();
            if ip.is_loopback() || ip.is_unspecified() {
                Space::Loopback
            } else if let Some(v4) = ip.to_ipv4_mapped() {
                classify_v4(v4)
            } else if s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1 {
                // NAT64 for the use of one network.
                Space::Private
            } else if s[0] == 0x64 && s[1] == 0xff9b || s[..6] == [0, 0, 0, 0, 0xffff, 0] {
                // NAT64 and translated addresses: the IPv4 address is at the end.
                let [a, b] = s[6].to_be_bytes();
                let [c, d] = s[7].to_be_bytes();
                classify_v4(Ipv4Addr::new(a, b, c, d))
            } else if s[0] == 0x2002 {
                // 6to4: the IPv4 address follows the prefix.
                let [a, b] = s[1].to_be_bytes();
                let [c, d] = s[2].to_be_bytes();
                classify_v4(Ipv4Addr::new(a, b, c, d))
            } else if (s[0] & 0xfe00) == 0xfc00
                // Link local, the old site local, and multicast.
                || (s[0] & 0xff80) == 0xfe80
                || (s[0] & 0xff00) == 0xff00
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

pub(crate) struct Guard {
    pub(crate) inner: DefaultResolver,
    pub(crate) lookup: Option<Lookup>,
    pub(crate) public_only: bool,
    pub(crate) classify: Classifier,
}

impl std::fmt::Debug for Guard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Guard")
            .field("public_only", &self.public_only)
            .finish()
    }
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
        let port = uri
            .port_u16()
            .unwrap_or(if uri.scheme_str() == Some("https") {
                443
            } else {
                80
            });
        let named = self
            .lookup
            .as_ref()
            .zip(uri.host())
            .and_then(|(lookup, host)| lookup(host, port));
        let addresses = match named {
            Some(named) => {
                let mut addresses = self.empty();
                for address in named.into_iter().take(16) {
                    addresses.push(address);
                }
                if addresses.is_empty() {
                    return Err(ureq::Error::HostNotFound);
                }
                addresses
            }
            None => self
                .inner
                .resolve(uri, config, timeout)
                .map_err(|e| match e {
                    ureq::Error::Io(_) if direct => ureq::Error::HostNotFound,
                    e => e,
                })?,
        };
        // One private address among public ones is enough: the connection could use it.
        if self.public_only
            && direct
            && addresses
                .iter()
                .any(|&a| (self.classify)(a) != Space::Public)
        {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                LocalAddress,
            )));
        }
        Ok(addresses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            "64:ff9b:1::101:101",
            "::ffff:0:a00:1",
            "fec0::1",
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

    #[test]
    fn what_shares_an_address_or_a_link_with_this_computer() {
        let ip = |a: &str| a.parse::<IpAddr>().unwrap();
        // A computer with these addresses, that sends from the first.
        let of = |to: &str, own: &[&str]| {
            standing(ip(to), Some(ip(own[0])), |a| own.iter().any(|o| ip(o) == a))
        };
        let two = ["203.0.114.7", "203.0.114.9"];
        assert_eq!(of("203.0.114.7", &two), Space::Loopback);
        assert_eq!(of("203.0.114.9", &two), Space::Loopback);
        assert_eq!(of("203.0.114.8", &two), Space::Public);
        let two = ["2a00:1:2:3::7", "2a00:9::1"];
        assert_eq!(of("2a00:1:2:3::7", &two), Space::Loopback);
        assert_eq!(of("2a00:9::1", &two), Space::Loopback);
        assert_eq!(of("2a00:1:2:3:aaaa::1", &two), Space::Private);
        assert_eq!(of("2a00:1:2:4::1", &two), Space::Public);
        // A system told to let sockets listen on any address.
        let any = |to: &str, from: &str| standing(ip(to), Some(ip(from)), |_| true);
        assert_eq!(any("203.0.114.8", "203.0.114.7"), Space::Public);
        assert_eq!(any("203.0.114.7", "203.0.114.7"), Space::Loopback);
        // No way to it at all, but listening works: still its own.
        assert_eq!(
            standing(ip("203.0.114.9"), None, |a| a == ip("203.0.114.9")),
            Space::Loopback
        );
    }

    #[test]
    fn made_up_addresses_are_public_unless_given_to_this_computer() {
        let ip = |a: &str| a.parse::<IpAddr>().unwrap();
        for to in ["198.18.0.34", "198.19.255.1", "fc00::22"] {
            // A tunnel: the computer has one address in the range.
            let tunnel = |a: IpAddr| a == ip("198.18.0.1") || a == ip("fc00::1");
            assert_eq!(standing(ip(to), None, tunnel), Space::Public, "{to}");
            // A tool that takes in the whole range: sent from itself, and every one can be listened on.
            let got = standing(ip(to), Some(ip(to)), |_| true);
            assert_eq!(got, Space::Public, "{to}");
        }
        let tunnel = |a: IpAddr| a == ip("198.18.0.1");
        assert_eq!(standing(ip("198.18.0.1"), None, tunnel), Space::Loopback);
        // The same when the address is what the classifier is given.
        let of = |a: &str| classify(SocketAddr::new(ip(a), 80));
        for a in [
            "198.18.0.34",
            "198.19.1.2",
            "::ffff:198.18.0.34",
            "fc00::22",
        ] {
            assert_eq!(of(a), Space::Public, "{a}");
        }
        assert_eq!(of("fc00:4000::1"), Space::Private);
        assert_eq!(of("fd00::1"), Space::Private);
    }
}
