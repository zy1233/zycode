//! The pairing link, which the computer shows as a QR code:
//!
//! ```text
//! zycode://pair?v=1&k=<daemon key>&s=<pairing secret>&d=<host:port>&r=<relay>&t=<token>&n=<computer>
//! ```
//!
//! `d` can come more than once, or not at all when the link has a relay. `r` and `t` come together
//! ([`RelayRoute`]). A reader ignores a parameter that it does not know, so that a later version
//! can add one.

use std::fmt::Write as _;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use thiserror::Error;

use crate::keys::{PairingSecret, PublicKey};
use crate::name::clean_device_name;
use crate::relay::{DeviceToken, RelayRoute, RelayUrl};

const VERSION: &str = "1";
/// A QR code holds about 2,300 bytes at error correction level M; a link has about 150, and 250 with a
/// relay.
const MAX_LINK_BYTES: usize = 4096;
/// `-._~` are the marks that a URL never needs to encode; `:` and `/` keep addresses readable.
const ENCODE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b':')
    .remove(b'/');

/// What a device needs to pair. The link is a secret until it is used or it expires, so no error
/// and no `Debug` output holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub daemon: PublicKey,
    pub secret: PairingSecret,
    /// `host:port`, in the order to try them.
    pub addresses: Vec<String>,
    /// The way for a device that reaches none of `addresses`.
    pub relay: Option<RelayRoute>,
    /// The name of the computer, for the user of the device.
    pub computer: String,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LinkError {
    #[error("this is not a zycode pairing link")]
    NotALink,
    #[error("this pairing link is from a newer version of zycode: update this app")]
    NewerVersion,
    #[error("the pairing link is damaged: `{0}` is missing, double or not valid")]
    Damaged(&'static str),
}

impl PairingLink {
    /// The link as text. It holds the secret: show it to the user only, and do not log it.
    pub fn to_text(&self) -> String {
        let mut link = format!(
            "zycode://pair?v={VERSION}&k={}&s={}",
            self.daemon,
            self.secret.text()
        );
        for address in &self.addresses {
            let _ = write!(link, "&d={}", utf8_percent_encode(address, ENCODE));
        }
        if let Some(RelayRoute { relay, token }) = &self.relay {
            let relay = relay.to_string();
            let _ = write!(link, "&r={}", utf8_percent_encode(&relay, ENCODE));
            let _ = write!(link, "&t={}", token.text());
        }
        let _ = write!(link, "&n={}", utf8_percent_encode(&self.computer, ENCODE));
        link
    }

    /// Read a link that a camera or the clipboard gave. White space around it does not matter.
    pub fn parse(text: &str) -> Result<Self, LinkError> {
        let text = text.trim();
        if text.len() > MAX_LINK_BYTES {
            return Err(LinkError::NotALink);
        }
        let (head, query) = text.split_once('?').ok_or(LinkError::NotALink)?;
        // Some systems write the host in capitals or add the `/` of an empty path.
        if !matches!(
            head.to_ascii_lowercase().as_str(),
            "zycode://pair" | "zycode://pair/"
        ) {
            return Err(LinkError::NotALink);
        }
        let query = query.split('#').next().unwrap_or_default();
        let (mut version, mut daemon, mut secret, mut computer) = (None, None, None, None);
        let (mut relay, mut token) = (None, None);
        let mut addresses = Vec::new();
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = percent_decode_str(value).decode_utf8();
            let (slot, name) = match key {
                "v" => (&mut version, "v"),
                "k" => (&mut daemon, "k"),
                "s" => (&mut secret, "s"),
                "n" => (&mut computer, "n"),
                "r" => (&mut relay, "r"),
                "t" => (&mut token, "t"),
                "d" => {
                    let address = value.map_err(|_| LinkError::Damaged("d"))?.into_owned();
                    if !is_address(&address) {
                        return Err(LinkError::Damaged("d"));
                    }
                    addresses.push(address);
                    continue;
                }
                _ => continue,
            };
            let value = value.map_err(|_| LinkError::Damaged(name))?.into_owned();
            if slot.replace(value).is_some() {
                return Err(LinkError::Damaged(name));
            }
        }
        match version.as_deref() {
            Some(VERSION) => {}
            Some(other) if other.parse::<u32>().is_ok_and(|v| v > 1) => {
                return Err(LinkError::NewerVersion);
            }
            _ => return Err(LinkError::Damaged("v")),
        }
        let relay = match (relay, token) {
            (None, None) => None,
            (Some(relay), Some(token)) => Some(RelayRoute {
                relay: RelayUrl::parse(&relay).map_err(|_| LinkError::Damaged("r"))?,
                token: DeviceToken::parse(&token).map_err(|_| LinkError::Damaged("t"))?,
            }),
            (Some(_), None) => return Err(LinkError::Damaged("t")),
            (None, Some(_)) => return Err(LinkError::Damaged("r")),
        };
        Ok(Self {
            daemon: daemon
                .and_then(|text| PublicKey::parse(&text).ok())
                .ok_or(LinkError::Damaged("k"))?,
            secret: secret
                .and_then(|text| PairingSecret::parse(&text).ok())
                .ok_or(LinkError::Damaged("s"))?,
            addresses,
            relay,
            // It is text from outside that the app shows.
            computer: clean_device_name(&computer.unwrap_or_default()),
        })
    }
}

/// `host:port`, with a port that is not 0. An IPv6 address stands in brackets.
fn is_address(text: &str) -> bool {
    let Some((host, port)) = text.rsplit_once(':') else {
        return false;
    };
    let host_ok = match host.strip_prefix('[') {
        Some(rest) => rest
            .strip_suffix(']')
            .is_some_and(|ip| ip.parse::<std::net::Ipv6Addr>().is_ok()),
        None => {
            !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        }
    };
    host_ok && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    // 32 bytes of 0xFB and of 0x01.
    const KEY: &str = "-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_s";
    const SECRET: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
    // 32 bytes of 0x02.
    const TOKEN: &str = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI";

    fn link() -> PairingLink {
        PairingLink {
            daemon: PublicKey::from_bytes([0xFB; 32]),
            secret: PairingSecret::from_bytes([1; 32]),
            addresses: vec!["100.64.0.10:47800".into(), "[fd7a::1]:47800".into()],
            relay: None,
            computer: "书房 & Mac".into(),
        }
    }

    #[test]
    fn the_text_of_the_design() {
        assert_eq!(
            link().to_text(),
            format!(
                "zycode://pair?v=1&k={KEY}&s={SECRET}&d=100.64.0.10:47800\
                 &d=%5Bfd7a::1%5D:47800&n=%E4%B9%A6%E6%88%BF%20%26%20Mac"
            )
        );
        assert_eq!(PairingLink::parse(&link().to_text()), Ok(link()));
    }

    fn through(relay: &str) -> RelayRoute {
        RelayRoute {
            relay: RelayUrl::parse(relay).unwrap(),
            token: DeviceToken::parse(TOKEN).unwrap(),
        }
    }

    #[test]
    fn a_link_with_a_relay() {
        let mut link = link();
        link.addresses.truncate(1);
        link.relay = Some(through("wss://relay.example.com"));
        let text = link.to_text();
        let relay = format!("&d=100.64.0.10:47800&r=wss://relay.example.com&t={TOKEN}&n=");
        assert!(text.contains(&relay), "{text}");
        assert_eq!(PairingLink::parse(&text), Ok(link.clone()));
        // A desk that no device can reach by itself.
        link.addresses.clear();
        assert_eq!(PairingLink::parse(&link.to_text()), Ok(link.clone()));
        assert!(!format!("{link:?}").contains(&TOKEN[..8]), "{link:?}");

        for (bad, error) in [
            (text.replace("wss:", "ws:"), LinkError::Damaged("r")),
            (text.replace("wss:", "https:"), LinkError::Damaged("r")),
            (text.replace("&r=", "&later="), LinkError::Damaged("r")),
            (text.replace("&t=", "&later="), LinkError::Damaged("t")),
            (text.replace(TOKEN, "x"), LinkError::Damaged("t")),
            (format!("{text}&t={TOKEN}"), LinkError::Damaged("t")),
            (format!("{text}&r=wss://b.example"), LinkError::Damaged("r")),
        ] {
            assert_eq!(PairingLink::parse(&bad), Err(error), "{bad}");
        }
    }

    #[test]
    fn a_reader_accepts_what_a_camera_or_a_clipboard_changes() {
        let text = link().to_text();
        for changed in [
            format!("  {text}\n"),
            text.replace("zycode://pair?", "ZYCODE://Pair/?"),
            format!("{text}&later=1&x"),
            format!("{text}#top"),
        ] {
            assert_eq!(PairingLink::parse(&changed), Ok(link()), "{changed}");
        }
    }

    #[test]
    fn a_damaged_link_says_what_is_wrong_and_not_the_secret() {
        let good = link().to_text();
        for (bad, error) in [
            (String::new(), LinkError::NotALink),
            ("https://example.com/?v=1".into(), LinkError::NotALink),
            (good.replace("pair", "open"), LinkError::NotALink),
            (format!("{good}{}", "x".repeat(4096)), LinkError::NotALink),
            (good.replace("v=1", "v=2"), LinkError::NewerVersion),
            (good.replace("v=1&", ""), LinkError::Damaged("v")),
            (good.replace("v=1", "v=one"), LinkError::Damaged("v")),
            (good.replace(KEY, &KEY[1..]), LinkError::Damaged("k")),
            (good.replace(SECRET, ""), LinkError::Damaged("s")),
            (format!("{good}&s={SECRET}"), LinkError::Damaged("s")),
            (format!("{good}&k={KEY}"), LinkError::Damaged("k")),
            (format!("{good}&d=host"), LinkError::Damaged("d")),
            (format!("{good}&d=host:0"), LinkError::Damaged("d")),
            (format!("{good}&d=host:+80"), LinkError::Damaged("d")),
            (format!("{good}&d=a%20b:80"), LinkError::Damaged("d")),
            (format!("{good}&d=fd7a::1:80"), LinkError::Damaged("d")),
        ] {
            let got = PairingLink::parse(&bad).expect_err(&bad);
            assert_eq!(got, error, "{bad}");
            assert!(!format!("{got} {got:?}").contains(&SECRET[..8]), "{got}");
        }
        assert!(!format!("{:?}", link()).contains(SECRET));
    }

    proptest! {
        #[test]
        fn a_link_reads_back(
            key in any::<[u8; 32]>(),
            secret in any::<[u8; 32]>(),
            hosts in prop::collection::vec(("[a-z0-9.-]{1,40}", 1u16..), 0..4),
            relay in prop::option::of("wss://[a-z0-9]{1,40}(:[1-9][0-9]{0,3})?"),
            computer in any::<String>(),
        ) {
            let link = PairingLink {
                daemon: PublicKey::from_bytes(key),
                secret: PairingSecret::from_bytes(secret),
                addresses: hosts.iter().map(|(h, p)| format!("{h}:{p}")).collect(),
                relay: relay.map(|relay| through(&relay)),
                computer: clean_device_name(&computer),
            };
            prop_assert_eq!(PairingLink::parse(&link.to_text()), Ok(link));
        }

        #[test]
        fn no_text_makes_the_reader_panic(text in "(zycode://pair\\?)?\\PC{0,200}") {
            let _ = PairingLink::parse(&text);
        }
    }
}
