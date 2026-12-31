//! Where a relay is, and the tokens of a room.

use std::fmt;
use std::net::IpAddr;

use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio_tungstenite::tungstenite::http::Uri;

use crate::keys::{KEY_BYTES, KeyError, decode, encode, random};

/// `SHA-256(label, 0, bytes)`. The label keeps the uses of one token apart.
fn derive(label: &str, bytes: &[u8; KEY_BYTES]) -> [u8; KEY_BYTES] {
    let mut hash = Sha256::new();
    hash.update(label.as_bytes());
    hash.update([0]);
    hash.update(bytes);
    hash.finalize().into()
}

/// The secret with which the desk owns its room. It stays on the desk and goes to the relay only.
#[derive(Clone)]
pub struct DeskToken([u8; KEY_BYTES]);

impl DeskToken {
    pub fn generate() -> Result<Self, KeyError> {
        random().map(Self)
    }

    /// Read the form that [`Self::text`] writes.
    pub fn parse(text: &str) -> Result<Self, KeyError> {
        decode(text).map(Self)
    }

    /// The token as text: for the private file of the desk, and for the relay.
    pub fn text(&self) -> String {
        encode(&self.0)
    }

    /// The token for the devices of this desk.
    pub fn device(&self) -> DeviceToken {
        DeviceToken(derive("zycode relay device v1", &self.0))
    }

    pub fn room(&self) -> RoomId {
        self.device().room()
    }
}

impl fmt::Debug for DeskToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeskToken(hidden, {:?})", self.room())
    }
}

/// The secret with which a device may knock at the room. All devices of a desk have the same one.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceToken([u8; KEY_BYTES]);

impl DeviceToken {
    /// Read the form that [`Self::text`] writes.
    pub fn parse(text: &str) -> Result<Self, KeyError> {
        decode(text).map(Self)
    }

    /// The token as text: for the pairing link, the private file of the device, and the relay.
    pub fn text(&self) -> String {
        encode(&self.0)
    }

    pub fn room(&self) -> RoomId {
        RoomId(derive("zycode relay room v1", &self.0))
    }
}

impl fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceToken(hidden, {:?})", self.room())
    }
}

/// The name of a room. It is not secret: a log can have it, and the owner of a relay can write a
/// list of the rooms that they allow.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoomId([u8; KEY_BYTES]);

impl fmt::Display for RoomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&encode(&self.0))
    }
}

impl fmt::Debug for RoomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RoomId({self})")
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RelayUrlError {
    #[error("the address of a relay looks like wss://relay.example.com")]
    NotARelay,
    #[error("a relay needs wss:// (ws:// works for a relay on this computer only)")]
    NotEncrypted,
}

/// The address of a relay: `wss://<host>`, with a port if it is not 443.
///
/// `ws://` is for a relay on this computer, that is for tests. On a network, the tokens and who
/// talks to whom would be readable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayUrl {
    encrypted: bool,
    host: String,
    port: Option<u16>,
}

impl RelayUrl {
    pub fn parse(text: &str) -> Result<Self, RelayUrlError> {
        let uri: Uri = text.trim().parse().map_err(|_| RelayUrlError::NotARelay)?;
        let encrypted = match uri.scheme_str() {
            Some("wss") => true,
            Some("ws") => false,
            _ => return Err(RelayUrlError::NotARelay),
        };
        let authority = uri.authority().ok_or(RelayUrlError::NotARelay)?;
        let (host, rest) = (uri.host().unwrap_or_default(), authority.as_str());
        // What stands around the host must be a port and nothing else: no `user@`.
        let port = match rest.strip_prefix(host) {
            Some("") => None,
            Some(port) => {
                let port = port.strip_prefix(':').and_then(|p| p.parse().ok());
                Some(port.filter(|p| *p != 0).ok_or(RelayUrlError::NotARelay)?)
            }
            None => return Err(RelayUrlError::NotARelay),
        };
        let only_a_host = matches!(uri.path(), "" | "/") && uri.query().is_none();
        if host.is_empty() || !only_a_host || text.contains('#') {
            return Err(RelayUrlError::NotARelay);
        }
        let url = Self {
            encrypted,
            host: host.to_ascii_lowercase(),
            port,
        };
        if !encrypted && !url.is_on_this_computer() {
            return Err(RelayUrlError::NotEncrypted);
        }
        Ok(url)
    }

    fn is_on_this_computer(&self) -> bool {
        self.host == "localhost"
            || self
                .name()
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        self.encrypted
    }

    /// The host, without the brackets of an IPv6 address.
    pub(crate) fn name(&self) -> &str {
        self.host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&self.host)
    }

    pub(crate) fn port(&self) -> u16 {
        self.port.unwrap_or(if self.encrypted { 443 } else { 80 })
    }
}

impl fmt::Display for RelayUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = if self.encrypted { "wss" } else { "ws" };
        write!(f, "{scheme}://{}", self.host)?;
        self.port.map_or(Ok(()), |port| write!(f, ":{port}"))
    }
}

/// How a device reaches one desk through a relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayRoute {
    pub relay: RelayUrl,
    pub token: DeviceToken,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_has_a_host_and_nothing_else() {
        for (text, url) in [
            ("wss://relay.example.com", "wss://relay.example.com"),
            (" wss://Relay.Example.com/ ", "wss://relay.example.com"),
            (
                "wss://relay.example.com:8443",
                "wss://relay.example.com:8443",
            ),
            ("wss://[2001:db8::1]:8443", "wss://[2001:db8::1]:8443"),
            ("ws://127.0.0.1:9", "ws://127.0.0.1:9"),
            ("ws://[::1]:9", "ws://[::1]:9"),
            ("ws://localhost:9", "ws://localhost:9"),
        ] {
            let read = RelayUrl::parse(text).map(|u| u.to_string());
            assert_eq!(read.as_deref(), Ok(url), "{text}");
        }
        for text in [
            "",
            "relay.example.com",
            "https://relay.example.com",
            "wss://",
            "wss://relay.example.com/room",
            "wss://relay.example.com?x=1",
            "wss://relay.example.com#x",
            "wss://me@relay.example.com",
            "wss://relay.example.com:0",
            "wss://relay.example.com:99999",
        ] {
            assert_eq!(
                RelayUrl::parse(text),
                Err(RelayUrlError::NotARelay),
                "{text}"
            );
        }
    }

    /// Without TLS, someone on the way reads the tokens.
    #[test]
    fn a_relay_on_a_network_needs_tls() {
        for text in [
            "ws://relay.example.com",
            "ws://192.168.1.20:80",
            "ws://localhost.example.com",
        ] {
            assert_eq!(
                RelayUrl::parse(text),
                Err(RelayUrlError::NotEncrypted),
                "{text}"
            );
        }
    }

    /// The relay computes the same (`relay/`), so the values are part of the protocol. They come
    /// from `printf 'zycode relay device v1\0' | cat - <32 bytes of 7> | sha256sum` and the same
    /// with `room` and the result.
    #[test]
    fn the_tokens_and_the_room_of_a_desk() {
        let desk = DeskToken([7; KEY_BYTES]);
        assert_eq!(desk.text(), "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc");
        assert_eq!(
            desk.device().text(),
            "ENeUGd80EJvoXu_vXwejS5aDzdxJ5PDh06ntoCsbGko"
        );
        assert_eq!(
            desk.room().to_string(),
            "so28CnwNd5v-DeJulEEk7_AGfpjLNDrWclDS9JfzpMw"
        );
        assert_eq!(desk.device().room(), desk.room());
        let read = DeviceToken::parse(&desk.device().text());
        assert_eq!(read, Ok(desk.device()));
    }

    #[test]
    fn no_log_shows_a_token() {
        let desk = DeskToken([7; KEY_BYTES]);
        let shown = format!("{desk:?} {:?}", desk.device());
        assert!(!shown.contains(&desk.text()[..8]), "{shown}");
        assert!(!shown.contains(&desk.device().text()[..8]), "{shown}");
    }
}
