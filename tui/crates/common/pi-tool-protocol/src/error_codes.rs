//! Numeric ↔ string error-code mapping.
//!
//! Receivers SHOULD switch on `data.code` (the snake_case string) rather
//! than the numeric JSON-RPC `error.code`. The numeric is the JSON-RPC
//! envelope code; the string is the Grok stable identifier.
//!
//! Implemented as a `&'static [(i32, &'static str)]` table; the table is
//! a small fixed set so a linear scan is faster than any
//! `HashMap`/`OnceLock`-shaped alternative.

use crate::error_wire::ToolErrorWire;

/// `(numeric_code, string_code)` pairs. Both columns are unique.
pub const ERROR_CODES: &[(i32, &str)] = &[
    (-32700, "parse_error"),
    (-32600, "invalid_request"),
    (-32601, "method_not_found"),
    (-32602, "invalid_params"),
    (-32603, "internal_error"),
    (-32605, "unsupported_protocol_version"),
    (-32001, "timeout"),
    (-32002, "unauthorized"),
    (-32003, "forbidden"),
    (-32004, "connection_lost"),
    (-32005, "tool_server_gone"),
    (-32006, "session_not_found"),
    (-32008, "session_draining"),
    (-32011, "tool_not_found"),
    (-32012, "tool_already_registered"),
    (-32013, "tool_unavailable"),
    (-32014, "stale_generation"),
    (-32015, "duplicate_client_name"),
    (-32016, "tool_busy"),
    (-32017, "notification_schema_violation"),
    (-32018, "frame_too_large"),
    (-32019, "schema_unknown_kind"),
    (-32020, "behavior_version_unsupported"),
    (-32021, "server_id_in_use"),
    (-32022, "invalid_description"),
    (-32023, "render_limited"),
    (-32024, "terminal_error"),
    (-32099, "rate_limited"),
];

/// Returns `None` for strings not in the table. Receivers should fall
/// back to `-32603 internal_error` for unknown strings.
pub fn numeric_for(code_str: &str) -> Option<i32> {
    ERROR_CODES
        .iter()
        .find_map(|(n, s)| (*s == code_str).then_some(*n))
}

/// Returns `None` for codes not in the table.
pub fn string_for(code: i32) -> Option<&'static str> {
    ERROR_CODES
        .iter()
        .find_map(|(n, s)| (*n == code).then_some(*s))
}

/// Numeric code most-appropriate for a [`ToolErrorWire`] variant.
/// `Custom` always maps to `-32603 internal_error` since its `code`
/// string is not in the table by definition.
pub fn from_tool_error_wire(err: &ToolErrorWire) -> i32 {
    match err {
        ToolErrorWire::ToolNotFound { .. } => -32011,
        ToolErrorWire::SessionMismatch => -32600,
        ToolErrorWire::PermissionDenied { .. } => -32003,
        ToolErrorWire::TransportClosed { .. } => -32004,
        ToolErrorWire::Timeout { .. } => -32001,
        ToolErrorWire::Cancelled { .. } => -32603,
        ToolErrorWire::InvalidArguments { .. } => -32602,
        ToolErrorWire::Execution { .. } => -32603,
        ToolErrorWire::UnsupportedProtocolVersion { .. } => -32605,
        ToolErrorWire::PayloadTooLarge { .. } => -32018,
        ToolErrorWire::BehaviorVersionUnsupported { .. } => -32020,
        ToolErrorWire::Internal { .. } => -32603,
        ToolErrorWire::RenderLimited { .. } => -32023,
        ToolErrorWire::TerminalError { .. } => -32024,
        ToolErrorWire::Custom { .. } => -32603,
    }
}








#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;









    #[test]
    fn custom_variant_tolerates_unknown_future_details_shape() {
        // An unknown subcode + richer future details must still deserialize rather than failing the frame.
        let future = json!({
            "code": "custom",
            "subcode": "some_future_subcode",
            "message": "from a newer peer",
            "details": {
                "code": "some_future_subcode",
                "extra_new_field": {"nested": [1, 2, 3]},
            },
        });
        let wire: ToolErrorWire =
            serde_json::from_value(future).expect("custom variant deserializes");
        let ToolErrorWire::Custom {
            subcode, details, ..
        } = &wire
        else {
            panic!("expected Custom variant");
        };
        assert_eq!(subcode, "some_future_subcode");
        assert!(
            details
                .as_ref()
                .and_then(|d| d.get("extra_new_field"))
                .is_some(),
            "unknown details fields are preserved",
        );
        // Re-serialization preserves the unknown fields.
        let reser = serde_json::to_value(&wire).unwrap();
        assert_eq!(
            reser["details"]["extra_new_field"]["nested"],
            json!([1, 2, 3])
        );
    }
}
