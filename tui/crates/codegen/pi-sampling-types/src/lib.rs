//! Pure data types for the pi sampling / chat-completion API layer.
//!
//! This crate contains the API-agnostic conversation types, chat completion
//! request/response types, streaming types, and error types used across the
//! pi agent stack.  It intentionally contains **no I/O** (no HTTP clients,
//! no file system access) so it can be depended on by downstream crates
//! (e.g., `pi-chat-state`) without pulling in the full `pi-shell`.

pub mod conversation;
pub(crate) mod messages;
pub(crate) mod serde_helpers;
pub(crate) mod tool_overrides;
pub mod types;

pub use self::conversation::*;
pub use self::types::*;

pub mod rs;
