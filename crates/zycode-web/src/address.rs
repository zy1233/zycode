//! Which addresses are on the public internet (`fetch_url.py` `_is_public`, `_embedded_ipv4`,
//! `_check_host`), by the tables of Python 3.13's `ipaddress`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::Host;

/// `ipaddress._IPv4Constants._private_networks`.
const V4_PRIVATE: [(u32, u32); 14] = [
    (0x0000_0000, 8),  // 0.0.0.0/8
    (0x0A00_0000, 8),  // 10.0.0.0/8
    (0x7F00_0000, 8),  // 127.0.0.0/8
    (0xA9FE_0000, 16), // 169.254.0.0/16
    (0xAC10_0000, 12), // 172.16.0.0/12
    (0xC000_0000, 24), // 192.0.0.0/24
    (0xC000_00AA, 31), // 192.0.0.170/31
    (0xC000_0200, 24), // 192.0.2.0/24
    (0xC0A8_0000, 16), // 192.168.0.0/16
    (0xC612_0000, 15), // 198.18.0.0/15
    (0xC633_6400, 24), // 198.51.100.0/24
    (0xCB00_7100, 24), // 203.0.113.0/24
    (0xF000_0000, 4),  // 240.0.0.0/4
    (0xFFFF_FFFF, 32), // 255.255.255.255/32
];
/// `_private_networks_exceptions`: inside a private network, but global.
const V4_PRIVATE_EXCEPTIONS: [(u32, u32); 2] = [(0xC000_0009, 32), (0xC000_000A, 32)];
/// `_public_network`: carrier-grade NAT, neither private nor global.
const V4_SHARED: (u32, u32) = (0x6440_0000, 10);
const V4_MULTICAST: (u32, u32) = (0xE000_0000, 4);
const V4_RESERVED: (u32, u32) = (0xF000_0000, 4);

/// `ipaddress._IPv6Constants._private_networks`.
const V6_PRIVATE: [(u128, u32); 11] = [
    (0x0000_0000_0000_0000_0000_0000_0000_0001, 128), // ::1/128
    (0, 128),                                         // ::/128
    (0x0000_0000_0000_0000_0000_ffff_0000_0000, 96),  // ::ffff:0:0/96
    (0x0064_ff9b_0001_0000_0000_0000_0000_0000, 48),  // 64:ff9b:1::/48
    (0x0100_0000_0000_0000_0000_0000_0000_0000, 64),  // 100::/64
    (0x2001_0000_0000_0000_0000_0000_0000_0000, 23),  // 2001::/23
    (0x2001_0db8_0000_0000_0000_0000_0000_0000, 32),  // 2001:db8::/32
    (0x2002_0000_0000_0000_0000_0000_0000_0000, 16),  // 2002::/16
    (0x3fff_0000_0000_0000_0000_0000_0000_0000, 20),  // 3fff::/20
    (0xfc00_0000_0000_0000_0000_0000_0000_0000, 7),   // fc00::/7
    (0xfe80_0000_0000_0000_0000_0000_0000_0000, 10),  // fe80::/10
];
const V6_PRIVATE_EXCEPTIONS: [(u128, u32); 6] = [
    (0x2001_0001_0000_0000_0000_0000_0000_0001, 128), // 2001:1::1/128
    (0x2001_0001_0000_0000_0000_0000_0000_0002, 128), // 2001:1::2/128
    (0x2001_0003_0000_0000_0000_0000_0000_0000, 32),  // 2001:3::/32
    (0x2001_0004_0112_0000_0000_0000_0000_0000, 48),  // 2001:4:112::/48
    (0x2001_0020_0000_0000_0000_0000_0000_0000, 28),  // 2001:20::/28
    (0x2001_0030_0000_0000_0000_0000_0000_0000, 28),  // 2001:30::/28
];
/// `_reserved_networks`.
const V6_RESERVED: [(u128, u32); 15] = [
    (0x0000 << 112, 8),
    (0x0100 << 112, 8),
    (0x0200 << 112, 7),
    (0x0400 << 112, 6),
    (0x0800 << 112, 5),
    (0x1000 << 112, 4),
    (0x4000 << 112, 3),
    (0x6000 << 112, 3),
    (0x8000 << 112, 3),
    (0xa000 << 112, 3),
    (0xc000 << 112, 3),
    (0xe000 << 112, 4),
    (0xf000 << 112, 5),
    (0xf800 << 112, 6),
    (0xfe00 << 112, 9),
];
const V6_MULTICAST: (u128, u32) = (0xff00 << 112, 8);
const V6_SITE_LOCAL: (u128, u32) = (0xfec0 << 112, 10);
const V6_NAT64: (u128, u32) = (0x0064_ff9b << 96, 96);

fn in_v4(ip: u32, (net, prefix): (u32, u32)) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    ip & mask == net
}

fn in_v6(ip: u128, (net, prefix): (u128, u32)) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - prefix)
    };
    ip & mask == net
}

/// `IPv4Address.is_global`.
fn v4_is_global(ip: u32) -> bool {
    let private = V4_PRIVATE.iter().any(|&net| in_v4(ip, net))
        && !V4_PRIVATE_EXCEPTIONS.iter().any(|&net| in_v4(ip, net));
    !in_v4(ip, V4_SHARED) && !private
}

/// `IPv6Address.is_global` of an address that is not IPv4-mapped.
fn v6_is_global(ip: u128) -> bool {
    let private = V6_PRIVATE.iter().any(|&net| in_v6(ip, net))
        && !V6_PRIVATE_EXCEPTIONS.iter().any(|&net| in_v6(ip, net));
    !private
}

/// The IPv4 address an IPv6 one stands for (mapped, 6to4, NAT64), if it stands for one.
pub fn embedded_ipv4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let n = u128::from(ip);
    if n >> 32 == 0xFFFF {
        return Some(Ipv4Addr::from(n as u32));
    }
    if n >> 112 == 0x2002 {
        return Some(Ipv4Addr::from((n >> 80) as u32));
    }
    if in_v6(n, V6_NAT64) {
        return Some(Ipv4Addr::from(n as u32));
    }
    None
}

/// `_is_public`: global, and neither multicast nor reserved. For an IPv6 address that stands
/// for an IPv4 one, what matters is where the IPv4 side leads.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let n = u32::from(v4);
            v4_is_global(n) && !in_v4(n, V4_MULTICAST) && !in_v4(n, V4_RESERVED)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = embedded_ipv4(v6) {
                return is_public(IpAddr::V4(v4));
            }
            let n = u128::from(v6);
            if in_v6(n, V6_SITE_LOCAL) {
                return false;
            }
            v6_is_global(n)
                && !in_v6(n, V6_MULTICAST)
                && !V6_RESERVED.iter().any(|&net| in_v6(n, net))
        }
    }
}

/// Names that are local by convention.
const LOCAL_SUFFIXES: [&str; 5] = [
    ".localhost",
    ".local",
    ".internal",
    ".localdomain",
    ".home.arpa",
];

/// What a host is, once it passed [`check_host`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckedHost {
    /// An address written in the URL: nothing to look up.
    Literal(IpAddr),
    /// A name (punycode for an international one).
    Name(String),
}

/// `_check_host`: refuse a host that is not public. The URL parser already reads every form of
/// an IPv4 address that a resolver would accept (`127.1`, `2130706433`, `0x7f.1`) as one.
pub fn check_host(host: Host<&str>) -> Result<CheckedHost, &'static str> {
    let address = match host {
        Host::Ipv4(ip) => IpAddr::V4(ip),
        Host::Ipv6(ip) => IpAddr::V6(ip),
        Host::Domain(name) => {
            if name.contains('%') {
                return Err("the host name is not valid");
            }
            let bare = name.strip_suffix('.').unwrap_or(name);
            match bare.parse::<IpAddr>() {
                Ok(ip) => ip,
                Err(_) => {
                    let lower = bare.to_ascii_lowercase();
                    if !lower.contains('.') || LOCAL_SUFFIXES.iter().any(|s| lower.ends_with(s)) {
                        return Err("that name is not on the public internet");
                    }
                    return Ok(CheckedHost::Name(name.to_string()));
                }
            }
        }
    };
    if is_public(address) {
        Ok(CheckedHost::Literal(address))
    } else {
        Err("that address is not on the public internet")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public(text: &str) -> bool {
        is_public(text.parse().unwrap())
    }

    #[test]
    fn ranges_match_python() {
        for (address, expected) in [
            ("93.184.216.34", true),
            ("8.8.8.8", true),
            ("100.64.0.1", false),
            ("192.0.0.9", true),
            ("192.0.0.8", false),
            ("224.0.0.1", false),
            ("255.255.255.255", false),
            ("2606:4700::1111", true),
            ("2001:4:112::1", true),
            ("2001:4:113::1", false),
            ("fec0::1", false),
            ("ff02::1", false),
            ("::7f00:1", false),
            ("::ffff:8.8.8.8", true),
            ("::ffff:127.0.0.1", false),
            ("64:ff9b::808:808", true),
            ("64:ff9b::a00:1", false),
            ("2002:808:808::", true),
            ("2002:7f00:1::", false),
        ] {
            assert_eq!(public(address), expected, "{address}");
        }
    }

    #[test]
    fn names_local_by_convention_are_refused() {
        for name in [
            "localhost",
            "localhost.",
            "app.localhost",
            "printer.local",
            "jira",
        ] {
            assert!(check_host(Host::Domain(name)).is_err(), "{name}");
        }
        assert_eq!(
            check_host(Host::Domain("local.dev")),
            Ok(CheckedHost::Name("local.dev".into()))
        );
    }
}
