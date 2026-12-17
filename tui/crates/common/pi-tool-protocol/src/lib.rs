//! pi Computer Hub — wire-protocol types.
//!
//! Identifier newtypes, registration payloads, capabilities, hook events,
//! handshake messages, the JSON-RPC 2.0 envelope and method catalog, the
//! `ToolErrorWire` / `ToolOutputWire` / `WireToolNotification` wire enums,
//! every method's `params` / `result` payload struct, and the numeric ↔
//! string error-code mapping.

#![forbid(unsafe_code)]

mod capabilities;
mod connection;
pub(crate) mod envelope;
pub mod error_codes;
pub(crate) mod error_wire;
pub(crate) mod frames;
mod handshake;
mod hook;
mod ids;
pub(crate) mod methods;
pub(crate) mod notification_wire;
pub(crate) mod output_wire;
mod registration;
mod registry_error;
pub(crate) mod session_event;
pub(crate) mod turn_hook;

pub use capabilities::HookKind;

pub use capabilities::NotificationSchemas;

pub use capabilities::StreamingSpec;

pub use capabilities::ToolCapabilities;

pub use capabilities::ToolScope;
pub use connection::ConnectionKind;
pub use connection::ToolDefinitionMode;
pub use envelope::JsonRpcError;
pub use envelope::JsonRpcId;
pub use envelope::JsonRpcNotification;
pub use envelope::JsonRpcRequest;
pub use envelope::JsonRpcResponse;
pub use envelope::JsonRpcVersion;
pub use envelope::ResponseOutcome;
pub use error_codes::ERROR_CODES;
pub use error_wire::ToolErrorWire;
pub use frames::AttachRoute;
pub use frames::HookFrame;
pub use frames::IMAGE_CAPABILITIES_V1;
pub use frames::LastSeq;
pub use frames::NotificationFilter;
pub use frames::PingFrame;
pub use frames::PongFrame;
pub use frames::ServerBindAck;
pub use frames::ServerBindOutcome;
pub use frames::SessionAttachServerParams;
pub use frames::SessionAttachServerResult;
pub use frames::SessionBindResult;
pub use frames::SessionBindServerParams;
pub use frames::SessionBindServerResult;
pub use frames::SessionCloseParams;
pub use frames::SessionOpenParams;
pub use frames::SessionUnbindServerParams;
pub use frames::SubscribeAck;
pub use frames::SubscribeNotificationsParams;
pub use frames::SubscribeOutcome;
pub use frames::ToolCallParams;
pub use frames::ToolCallProgressFrame;
pub use frames::ToolCallResult;
pub use frames::ToolNotificationFrame;
pub use frames::ToolSearchResult;
pub use frames::ToolsChanged;
pub use frames::ToolsListParams;
pub use frames::ToolsListResult;
pub use frames::ToolsSearchParams;
pub use frames::ToolsSearchResultBody;
pub use frames::UnsubscribeAck;
pub use frames::UnsubscribeNotificationsParams;
pub use frames::UnsubscribeOutcome;
pub use handshake::HelloAckMsg;
pub use handshake::HelloMsg;
pub use hook::HookEvent;
pub use ids::ConnectionId;
pub use ids::FrameSeq;
pub use ids::IdError;
pub use ids::RequestId;
pub use ids::ServerId;
pub use ids::SessionId;
pub use ids::ToolCallId;
pub use ids::ToolId;
pub use ids::UserId;
pub use methods::Method;
pub use notification_wire::KNOWN_NOTIFICATION_KINDS;
pub use notification_wire::WireCustomNotification;
pub use notification_wire::WireToolNotification;
pub use output_wire::McpBlock;
pub use output_wire::ToolOutputWire;
pub use registration::RegistrationOutcome;
pub use registration::ToolDescriptionWithSchema;
pub use registration::ToolRegistration;
pub use registration::ToolServerRegistration;
pub use registration::TransportKind;
pub use registry_error::RegistryError;
pub use session_event::SessionEvent;
pub use session_event::SessionPhase;
pub use session_event::ToolCallOutcome;
