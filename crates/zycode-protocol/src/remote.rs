//! Paired devices: the wire types of `zycode/remote/*` (Phase 4 design,
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §4 and §6).
//!
//! Only a local client may call the methods. The two notifications go the other way: the daemon
//! sends one of them to a device through the encrypted channel, and then closes the connection.

use serde::{Deserialize, Serialize};

/// `zycode/remote/pair_start` response.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PairStartResponse {
    /// `zycode://pair?...`, for a QR code or to paste. It lets one device pair, once.
    pub link: String,
    pub expires_at_ms: u64,
    /// The link as a QR code, so that no client needs a library for it: one text for each row, `1`
    /// for a dark square and `0` for a light one. The empty border that a camera needs (4 squares)
    /// is not in it. It is as secret as the link. Empty: an older daemon, or a link too long.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qr: Vec<String>,
}

/// Without the link and its QR code: they are a secret, and a log must not hold them.
impl std::fmt::Debug for PairStartResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairStartResponse")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

/// One paired device, as `zycode/remote/devices` lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteDevice {
    pub id: String,
    /// What the device calls itself. The daemon took out the characters that a terminal acts on.
    pub name: String,
    pub created_at_ms: u64,
    /// When it last connected; none: not since it paired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at_ms: Option<u64>,
    /// It has a connection now.
    pub connected: bool,
}

/// `zycode/remote/devices` response. With the devices alone, remote access is off.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteDevicesResponse {
    pub devices: Vec<RemoteDevice>,
    /// `<address>:<port>` where the daemon takes connections from devices now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<String>,
    /// Why it takes none, although the configuration asks for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The relay to which the daemon is connected now (0.2.5): `wss://<host>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// Why it is not, although the configuration asks for it (0.2.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_problem: Option<String>,
}

/// `zycode/remote/revoke` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevokeDeviceRequest {
    pub id: String,
}

/// `zycode/remote/revoke` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevokeDeviceResponse {
    /// `false`: no device has this id.
    pub revoked: bool,
}

/// `zycode/remote/paired` notification: the pairing is done. The device connects again to work.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PairedNotification {
    pub device_id: String,
}

/// `zycode/remote/refused` notification: the device proved its key, and the daemon does not let
/// it in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RefusedNotification {
    /// One of the `REFUSED_*` constants. A device shows a reason that it does not know as a
    /// general refusal.
    pub reason: String,
}

/// The daemon does not know this device: it was revoked, or it never paired. Pair again.
pub const REFUSED_DEVICE_UNKNOWN: &str = "device_unknown";
/// The daemon cannot read its list of devices, so it refuses all of them. To pair again does not
/// help: the user must look at the computer.
pub const REFUSED_DEVICES_UNREADABLE: &str = "devices_unreadable";
/// The pairing link expired, or something used it, while this device was pairing.
pub const REFUSED_LINK_NOT_VALID: &str = "link_not_valid";
/// The daemon could not write the new device to its list.
pub const REFUSED_NOT_SAVED: &str = "not_saved";

/// `data.reason` of the error of `zycode/remote/pair_start` when remote access is off.
pub const REMOTE_OFF_REASON: &str = "remote_off";
/// `data.reason` of the error of `zycode/remote/pair_start` when the configuration asks for remote
/// access, and the daemon cannot listen: the message says why.
pub const REMOTE_NOT_LISTENING_REASON: &str = "remote_not_listening";
/// `data.reason` of an error of `zycode/remote/*` when the daemon cannot use one of its files
/// (`remote.key`, `relay.token`, `devices.json`).
pub const REMOTE_FILE_REASON: &str = "remote_file";
