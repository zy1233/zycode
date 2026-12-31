//! The way through a relay (design §12): for a device that cannot reach the desk itself.
//!
//! A relay is a program on the internet that both sides connect to. It passes bytes on, and it
//! cannot read them: the encrypted channel of this crate goes through it from end to end, with
//! the same keys as on a direct connection. Nobody has to open a port on the desk.
//!
//! | Who | Path of the WebSocket | What for |
//! |---|---|---|
//! | the desk | `/v1/desk` | [`DeskLine`]: the relay says which device waits |
//! | the desk | `/v1/desk/<id>` | [`accept_device`]: the bytes of that device |
//! | a device | `/v1/device` | [`reach_desk`]: the bytes to the desk |
//!
//! **Which desk a device gets.** Each desk has a room at the relay, and its tokens lead there:
//!
//! ```text
//! DeskToken (random) --SHA-256--> DeviceToken --SHA-256--> RoomId
//! ```
//!
//! The one who connects shows a token, and the relay computes the room from it. So the relay has
//! no secret to keep, and nobody can go this way back: a device, which has its token from the
//! pairing link, cannot take the place of the desk, and the name of a room opens nothing. The
//! tokens do not say who a device is. The encrypted channel does that, as always.

mod address;
mod dial;
mod pipe;
#[cfg(feature = "test-relay")]
pub mod test_relay;

pub use address::{DeskToken, DeviceToken, RelayRoute, RelayUrl, RelayUrlError, RoomId};
pub use dial::{DeskLine, RelayError, accept_device, reach_desk};
pub use pipe::RelayStream;

use std::time::Duration;

/// The most bytes of the stream in one message.
pub const MAX_DATA: usize = 64 * 1024;
/// The longest message: [`MAX_DATA`] and the byte that says what it is.
pub const MAX_MESSAGE: usize = MAX_DATA + 1;
/// The most bytes that one side sends before the other side took some of them.
///
/// The relay cannot slow a sender down: it holds what a slow phone did not take yet. So each side
/// stops by itself, and the relay ends a connection that does not.
pub const WINDOW: usize = 1024 * 1024;
/// A side says how much it took after this many bytes.
pub const ACK_EVERY: usize = WINDOW / 4;
/// The least time between two messages with data. What comes in between goes out in one message:
/// a relay counts messages, and an answer of a model comes in many small parts. The first part
/// after a pause does not wait.
pub const MERGE: Duration = Duration::from_millis(50);

/// The first byte of a message between the two sides.
pub(crate) const DATA: u8 = 0;
/// Then 4 bytes, big endian: how many bytes of the stream this side took since the last one.
pub(crate) const ACK: u8 = 1;
/// What the relay says to a device when the desk is there. A device sends nothing before it.
pub(crate) const OPEN: &str = "open";

/// The header of an answer that is no WebSocket, with one of the reasons below.
pub(crate) const REASON_HEADER: &str = "zycode-relay-reason";
/// No desk is connected to this room.
pub(crate) const DESK_OFFLINE: &str = "desk-offline";
/// The owner of the relay did not allow this room.
pub(crate) const ROOM_NOT_ALLOWED: &str = "room-not-allowed";
/// The room has as many devices as the relay allows.
pub(crate) const ROOM_FULL: &str = "room-full";
/// The device that the desk wants to talk to went away.
pub(crate) const DEVICE_GONE: &str = "device-gone";
/// The relay closes the connection of a desk with this code when a newer one takes the room.
pub(crate) const REPLACED: u16 = 4001;
