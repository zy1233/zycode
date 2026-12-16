//! Telemetry engine for Grok Build sessions: product events + tracing +
//! structured unified log. zycode removed the Sentry error reporting and the
//! Mixpanel emission (Phase 3 prerequisite P2), then the external OTLP export
//! (`GROK_EXTERNAL_OTEL`, `[telemetry] otel_*`): nothing in this crate sends
//! telemetry to a collector.
//!
//! Extracted from `pi-file-utils` per review feedback so telemetry has
//! its own ownership boundary (see CODEOWNERS) and so downstream consumers
//! that only want event tracking + inference metrics no longer pull in
//! Mixpanel/HTTP/identity dependencies.

pub mod activity;
mod appender;
pub mod client;
pub mod config;
pub mod context;
pub mod debug_log;
pub mod enums;
pub mod events;
pub mod hooks_log;
pub mod http;
pub mod id;
pub mod instrumentation;
pub mod memory_log;
pub mod memory_telemetry;
pub mod process_info;
pub mod process_metrics;
pub mod prompt_timing;
pub mod sampling_log;
pub mod session_ctx;
pub mod session_metrics;
pub mod startup;
pub mod subagent_spawn;
pub mod unified_log;

pub use client::{
    Metadata, TelemetryClient, UserContext, init, init_if_needed, is_enabled,
    is_session_metrics_enabled,
};
pub use events::TelemetryEvent;
pub use session_ctx::{
    EmitterOrigin, TelemetryCtx, emit_event, emit_event_with_origin, log_event, log_session_event,
    log_session_event_with_origin, with_session_ctx,
};
