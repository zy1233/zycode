//! The encrypted channel between `zycode-daemon` and a paired device (a phone, or `zypi` on
//! another computer): Phase 4, step B1 of
//! `docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md`. The design is
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md`.
//!
//! The device starts each connection. The first 5 bytes say what it wants
//! ([`Mode`]); a Noise handshake follows, then [`SecureStream`], a byte stream that carries the
//! same `zycode/*` lines as the local socket. This crate knows no `zycode/*` method, opens no
//! port and keeps no file: the daemon does.
//!
//! - [`pair`]: a new device, with the secret of a [`PairingLink`] (`Noise_XKpsk3`).
//! - [`connect`]: a device that is paired (`Noise_XK`).
//! - [`accept`]: the daemon's side of both.
//!
//! [`relay`] is another way to carry the same bytes, for a device that cannot reach the computer.

mod handshake;
mod keys;
mod link;
mod name;
pub mod relay;
mod stream;

pub use handshake::{
    Accepted, HANDSHAKE_TIMEOUT, HandshakeError, MAX_HANDSHAKE_MESSAGE, Mode, accept, connect, pair,
};
pub use keys::{KEY_BYTES, KeyError, Keypair, PairingSecret, PublicKey};
pub use link::{LinkError, PairingLink};
pub use name::{MAX_NAME_CHARS, clean_device_name};
pub use stream::{MAX_PLAINTEXT, SecureStream};
