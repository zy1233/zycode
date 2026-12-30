//! The keys: X25519 for the daemon and each device, and the one-time secret of a pairing link.
//! `Debug` shows no private key and no secret, so a log cannot hold one.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use snow::params::DHChoice;
use snow::resolvers::{CryptoResolver, DefaultResolver};
use subtle::ConstantTimeEq;
use thiserror::Error;

/// Each key and the pairing secret have 32 bytes: 43 characters in base64url.
pub const KEY_BYTES: usize = 32;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum KeyError {
    #[error("a key must be {KEY_BYTES} bytes in base64url (43 characters, no padding)")]
    Malformed,
    #[error("the system gave no random bytes: {0}")]
    Entropy(String),
}

pub(crate) fn random() -> Result<[u8; KEY_BYTES], KeyError> {
    let mut bytes = [0u8; KEY_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| KeyError::Entropy(e.to_string()))?;
    Ok(bytes)
}

pub(crate) fn encode(bytes: &[u8; KEY_BYTES]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn decode(text: &str) -> Result<[u8; KEY_BYTES], KeyError> {
    URL_SAFE_NO_PAD
        .decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(KeyError::Malformed)
}

/// The public key of the daemon or of a device. It names its owner; it is not secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey([u8; KEY_BYTES]);

impl PublicKey {
    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }

    /// Read the base64url form that [`fmt::Display`] writes.
    pub fn parse(text: &str) -> Result<Self, KeyError> {
        decode(text).map(Self)
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&encode(&self.0))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

/// The static key pair of the daemon or of a device.
#[derive(Clone)]
pub struct Keypair {
    private: [u8; KEY_BYTES],
    public: PublicKey,
}

impl Keypair {
    pub fn generate() -> Result<Self, KeyError> {
        Ok(Self::from_private(random()?))
    }

    pub fn from_private(private: [u8; KEY_BYTES]) -> Self {
        let mut dh = DefaultResolver
            .resolve_dh(&DHChoice::Curve25519)
            .expect("this crate turns on X25519 in snow");
        dh.set(&private);
        let mut public = [0u8; KEY_BYTES];
        public.copy_from_slice(dh.pubkey());
        Self {
            private,
            public: PublicKey(public),
        }
    }

    /// Read the form that [`Self::private_text`] writes.
    pub fn parse_private(text: &str) -> Result<Self, KeyError> {
        decode(text).map(Self::from_private)
    }

    /// The private key in base64url, for the owner's private file.
    pub fn private_text(&self) -> String {
        encode(&self.private)
    }

    pub fn public(&self) -> &PublicKey {
        &self.public
    }

    pub(crate) fn private(&self) -> &[u8; KEY_BYTES] {
        &self.private
    }
}

impl fmt::Debug for Keypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Keypair({}, private key hidden)", self.public)
    }
}

/// The one-time secret of a pairing link. It has 256 random bits: Noise (§14) asks for that, and
/// a shorter code that a person types would need another protocol.
#[derive(Clone)]
pub struct PairingSecret([u8; KEY_BYTES]);

impl PairingSecret {
    pub fn generate() -> Result<Self, KeyError> {
        random().map(Self)
    }

    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn parse(text: &str) -> Result<Self, KeyError> {
        decode(text).map(Self)
    }

    pub(crate) fn text(&self) -> String {
        encode(&self.0)
    }

    pub(crate) fn bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }
}

/// In constant time.
impl PartialEq for PairingSecret {
    fn eq(&self, other: &Self) -> bool {
        self.0.ct_eq(&other.0).into()
    }
}

impl Eq for PairingSecret {}

impl fmt::Debug for PairingSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingSecret(hidden)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_43_characters_and_reads_back() {
        let keys = Keypair::generate().unwrap();
        let text = keys.public().to_string();
        assert_eq!(text.len(), 43, "{text}");
        assert_eq!(PublicKey::parse(&text).unwrap(), *keys.public());
        let again = Keypair::parse_private(&keys.private_text()).unwrap();
        assert_eq!(again.public(), keys.public());
    }

    #[test]
    fn text_that_is_no_key_is_refused() {
        let good = Keypair::generate().unwrap().public().to_string();
        for bad in [
            "",
            "AAAA",
            &good[..42],
            &format!("{good}="),
            &format!("{good}A"),
            &format!("+{}", &good[1..]),
        ] {
            assert_eq!(PublicKey::parse(bad), Err(KeyError::Malformed), "{bad:?}");
        }
    }

    #[test]
    fn debug_shows_no_private_key_and_no_secret() {
        let keys = Keypair::generate().unwrap();
        let secret = PairingSecret::generate().unwrap();
        let shown = format!("{keys:?} {secret:?}");
        assert!(!shown.contains(&keys.private_text()), "{shown}");
        assert!(!shown.contains(&secret.text()), "{shown}");
    }
}
