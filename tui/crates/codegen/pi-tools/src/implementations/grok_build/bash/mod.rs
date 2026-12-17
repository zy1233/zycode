//! `run_terminal_cmd` (Bash) tool — new architecture (`Tool` trait).
//!
//! Executes bash commands with optional timeout. Whether shell state (cwd,
//! env vars, aliases) persists between calls depends on the `Terminal`
//! backend: the local backend emulates persistence by capturing and
//! replaying state across commands (see [`crate::computer::local::shell_state`]);
//! other backends may run each command in a fresh session.
//! Supports both foreground (blocking) and background (returns task_id) execution.
//!
//! Optional `find`→`bfs` / `grep`→`ugrep` shadows: see
//! [`crate::computer::local::embedded_search_tools`].
//!
//! ## Resources
//!
//! - `Terminal` — terminal backend for running commands (required)
//! - `Cwd` — working directory (required)
//! - `ToolCallId` — notification correlation + output file naming (required)
//! - `SessionFolder` — output file path prefix (required)
//! - `SessionEnv` — environment variables (optional, defaults empty)
//! - `NotificationHandle` — bash execution notifications (optional, noop fallback)
//! - `TruncationCfg` — max output bytes override (optional)
//! - `TemplateRenderer` — resolve client-facing tool/param names in hints/errors (optional)
//! - `Params<BashParams>` — timeout, output_byte_limit, cmd_prefix (optional, all have defaults)
use std::time::Duration;
use crate::types::output::{BackgroundTaskStarted, BashOutput};
#[allow(unused_imports)]
use crate::types::template_renderer::TemplateRenderer;


fn default_true() -> bool {
    true
}





// ───────────────────────────────────────────────────────────────────────────
// Params
// ───────────────────────────────────────────────────────────────────────────

/// Configuration for the bash tool, stored as `Params<BashParams>` in Resources.
///
/// All fields are optional — `None` means "use the built-in default".
///
/// **Backwards compatibility:** new optional fields use `#[serde(default)]` so
/// older clients that omit them keep working on new servers.
///
/// **Unknown fields are ignored** (no `deny_unknown_fields`): clients may send
/// newer keys to older *or* newer servers without finalize failures. Typos in
/// `params_json` will silently no-op — prefer pin-matched servers in CI.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct BashParams {
    /// Default command timeout in seconds. None → 120s.
    pub timeout_secs: Option<f64>,
    /// **Foreground-only** ceiling for model-provided `timeout` (seconds).
    /// None → built-in [`DEFAULT_MAX_TIMEOUT_MS`] (5 minutes); production
    /// grok-build opts up to 10h via pi-shell's `BashToolConfig`.
    ///
    /// When set:
    /// - Positive model `timeout` values are clamped to this ceiling (ms).
    /// - The foreground omit-default is capped by it.
    /// - The model-facing schema description advertises this max (plus an
    ///   optional JSON Schema `maximum`).
    ///
    /// This never bounds background tasks: `timeout: 0` / omitted in background
    /// mode always resolves to `Duration::MAX` regardless of this value (the
    /// model owns their lifetime via the background-task tooling; the terminal
    /// backend's own hard cap is the only backstop). Unset reproduces prior
    /// behavior with a 5-minute foreground default.
    #[serde(default)]
    pub max_timeout_secs: Option<f64>,
    /// Max output chars. None → DEFAULT_TOOL_OUTPUT_CHARS (20k).
    pub output_byte_limit: Option<usize>,
    /// Command prefix to prepend to all bash commands.
    pub cmd_prefix: Option<String>,
    #[serde(default = "default_true")]
    pub enabled_background: bool,
    /// When true (and [`Self::enabled_background`]), a foreground command that
    /// hits its FG wait deadline is **moved to the background** instead of killed.
    ///
    /// The FG wait deadline is `min(resolved_timeout, foreground_block_budget)`:
    /// - resolved timeout: model `timeout` or [`Self::timeout_secs`] (default 120s),
    ///   clamped by [`Self::max_timeout_secs`] (default 5m).
    /// - short budget: [`Self::foreground_block_budget_ms`] (default 15s).
    ///
    /// Set `foreground_block_budget_ms: 0` to disable the short budget so only
    /// the resolved timeout triggers auto-bg (reference-compatible).
    #[serde(default)]
    pub auto_background_on_timeout: bool,
    /// Max FG block before auto-bg when [`Self::auto_background_on_timeout`] is
    /// true (milliseconds). Independent of model `timeout`.
    ///
    /// - `None` → 15_000 (default short budget).
    /// - `Some(0)` → no short budget; auto-bg only when model/default timeout elapses.
    /// - `Some(ms)` → auto-bg after `ms` if still running.
    #[serde(default)]
    pub foreground_block_budget_ms: Option<u64>,
    /// Ceiling for `Shell` model `block_until_ms` (and OLD-variant
    /// `timeout`) in **milliseconds**.
    ///
    /// - `None` or `Some(0)` → no dedicated block_until ceiling (omit still
    ///   defaults to 30s; bash FG still respects [`Self::max_timeout_secs`]).
    /// - `Some(ms)` with `ms > 0` → clamp positive block waits to `ms`.
    ///   Model `block_until_ms: 0` (immediate background) is never clamped.
    #[serde(default)]
    pub max_block_until_ms: Option<u64>,
    /// Allow a background `&` operator in foreground commands (default `true`).
    /// Defaults `true` at the struct level so hosts that reuse `BashParams`
    /// without a client config resolver keep the `&` rejection off
    /// (toolsets that disable backgrounding still reject `&` via the
    /// `enabled_background` coupling in `should_reject_background_op`).
    #[serde(default = "default_true")]
    pub allow_background_operator: bool,
    /// Surface a `<system-reminder>` block listing newly-completed
    /// background tasks at the top of the next tool result (default
    /// `true`). Set to `false` in toolsets whose retrieval flow does
    /// not match the reminder wording.
    #[serde(default = "default_true")]
    pub surface_bg_completion_reminders: bool,
}

impl Default for BashParams {
    fn default() -> Self {
        Self {
            timeout_secs: None,
            max_timeout_secs: None,
            output_byte_limit: None,
            cmd_prefix: None,
            enabled_background: true,
            auto_background_on_timeout: false,
            foreground_block_budget_ms: None,
            max_block_until_ms: None,
            allow_background_operator: true,
            surface_bg_completion_reminders: true,
        }
    }
}


// ───────────────────────────────────────────────────────────────────────────
// Input
// ───────────────────────────────────────────────────────────────────────────

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Product default advertised in the model-facing schema (FG). Not applied as a
/// serde default: omit/`None` must remain "use host/FG policy, BG unbounded".
fn schema_default_timeout_ms() -> Option<u64> {
    Some(120_000)
}

/// Input for the bash/terminal command tool.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BashToolInput {
    #[cfg_attr(unix, schemars(description = "The bash command to run."))]
    #[cfg_attr(not(unix), schemars(description = "The command to run."))]
    pub command: String,

    /// Optional timeout in milliseconds (max 300000). Default: 120000
    /// (2 minutes), enforced for foreground commands only. Background
    /// semantics live in the tool-description usage notes.
    // keep in sync with the rustdoc above
    #[schemars(
        description = "Optional timeout in milliseconds (max 300000). Default: 120000 (2 minutes), enforced for foreground commands only.",
        default = "schema_default_timeout_ms"
    )]
    // Some models serialize numeric tool args
    // as JSON strings (`"120000"`), which a plain `Option<u64>` rejects. Accept
    // string-or-number here; the schema still advertises an integer.
    // Serde default stays None so omit ≠ Some(120000): background omit must stay
    // unbounded (see resolve_effective_timeout). Schema still advertises 120000.
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub timeout: Option<u64>,

    /// One sentence explanation as to why this command needs to be run and how it contributes to the goal.
    #[schemars(
        description = "One sentence explanation as to why this command needs to be run and how it contributes to the goal."
    )]
    pub description: String,

    /// Set to true for long-running commands that should run in the background (e.g., dev servers, long builds).
    /// Returns a task id immediately while the command keeps running in the background; you are notified on completion, so do not poll or sleep-wait for it.
    // "task id" stays plain English: the kill/get-output input params are
    // renameable, so naming a literal key here goes stale after randomization.
    // The notification sentence renders only when the client delivers system
    // reminders (`system_reminders_enabled` template flag); otherwise it
    // points at the get-output tool when one is served.
    #[schemars(
        description = "Set to true for long-running commands that should run in the background (e.g., dev servers, long builds). Returns a task id immediately while the command keeps running in the background${%- if system_reminders_enabled %}; you are notified on completion, so do not poll or sleep-wait for it${%- elif tools.by_kind.background_task_action %}; check on it later with the ${{ tools.by_kind.background_task_action }} tool${%- endif %}."
    )]
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    pub is_background: bool,
}

// ───────────────────────────────────────────────────────────────────────────
// Output
// ───────────────────────────────────────────────────────────────────────────

/// The bash tool can produce either a foreground result or a background task handle.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "type")]
pub(crate) enum BashToolOutput {
    Foreground(BashOutput),
    Background(BackgroundTaskStarted),
}

impl pi_tool_runtime::ToolOutput for BashToolOutput {
    fn chat_completion_output(&self) -> Option<pi_tool_runtime::ToolChatCompletionResponse> {
        match self {
            Self::Foreground(bash) => pi_tool_runtime::ToolOutput::chat_completion_output(bash),
            Self::Background(_) => None,
        }
    }
}

impl From<BashToolOutput> for crate::types::output::ToolOutput {
    fn from(o: BashToolOutput) -> Self {
        match o {
            BashToolOutput::Foreground(b) => crate::types::output::ToolOutput::Bash(b),
            BashToolOutput::Background(b) => {
                crate::types::output::ToolOutput::BackgroundTaskStarted(b)
            }
        }
    }
}

// ───────────────────────────────────────────────────────────────────────────
// DEFAULT prompt formatting
// ───────────────────────────────────────────────────────────────────────────






// ───────────────────────────────────────────────────────────────────────────
// Constants
// ───────────────────────────────────────────────────────────────────────────

// Default upper bound for model-provided *foreground* command timeouts when
// `BashParams.max_timeout_secs` is unset: a transport-safe **5 minutes**.
// Consumers that want longer opt in per session via `max_timeout_secs` — in
// particular production grok-build sets it to 10h in pi-shell's
// `BashToolConfig`. `max_timeout_secs` only lowers/raises this *foreground*
// ceiling; background tasks (`timeout: 0` / omitted in background mode) are
// always unbounded regardless of this value — the model owns their lifetime via
// the background-task tooling. Absolute safety clamp for configured maxes: 10h.
pub(crate) const DEFAULT_MAX_TIMEOUT_MS: u64 = 300_000; // 5 minutes
const ABSOLUTE_MAX_TIMEOUT_MS: u64 = 36_000_000;
/// Default short FG block before auto-bg when auto_background_on_timeout is on.
/// Matches terminal `FOREGROUND_BLOCK_BUDGET`.
///
/// Currently used by tests / `effective_auto_bg_wait_ms` (description follow-up);
/// production runtime uses the terminal backend default when budget is unset.
#[allow(dead_code)] // description follow-up + tests (not yet model-facing)
pub(crate) const DEFAULT_FOREGROUND_BLOCK_BUDGET_MS: u64 = 15_000;



// ───────────────────────────────────────────────────────────────────────────
// Background operator detection
// ───────────────────────────────────────────────────────────────────────────











// ───────────────────────────────────────────────────────────────────────────
// Self-matching pkill/pgrep detection
// ───────────────────────────────────────────────────────────────────────────






const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);




// ───────────────────────────────────────────────────────────────────────────
// Bare `echo "<msg>"` detection (for statistics + hints in grok_build bash)
// ───────────────────────────────────────────────────────────────────────────





#[cfg(test)]
mod bare_echo_tests {








    // ── is_bare_printf tests ──





}

// ───────────────────────────────────────────────────────────────────────────
// Tool implementation
// ───────────────────────────────────────────────────────────────────────────

/// Bash tool — new architecture.
///
/// Executes bash commands via the `Terminal` backend. Supports foreground
/// (blocking) and background (returns task_id) execution modes.
#[derive(Debug, Default)]
pub(crate) struct BashTool;

impl BashTool {
    /// Resolve the effective ceiling (ms) for model-provided timeouts.
    ///
    /// `BashParams.max_timeout_secs` when set (floored to 1ms and clamped to
    /// [`ABSOLUTE_MAX_TIMEOUT_MS`]); otherwise [`DEFAULT_MAX_TIMEOUT_MS`].
    ///
    /// The `.max(1)` floor matters: a sub-millisecond positive `max_timeout_secs`
    /// (e.g. `0.0004`) rounds to 0ms, but `max_timeout_configured` stays true, so
    /// without the floor the schema would advertise `max 0` while timeout
    /// resolution enforces a 1ms ceiling — a model-visible mismatch. Flooring
    /// here keeps the advertised max equal to the enforced max (≥1ms).
    ///
    /// `pub` (not `pub(crate)`): the cursor `Shell` adapter
    /// (pi-cursor) uses this ceiling to report the true FG wait in
    /// its auto-background template.
    pub(crate) fn effective_max_timeout_ms(params: &BashParams) -> u64 {
        let configured = params
            .max_timeout_secs
            .filter(|s| *s > 0.0)
            .map(|s| ((s * 1000.0).round() as u64).max(1))
            .map(|ms| ms.min(ABSOLUTE_MAX_TIMEOUT_MS));
        configured.unwrap_or(DEFAULT_MAX_TIMEOUT_MS)
    }


    /// Effective FG omit-default (ms): [`BashParams::timeout_secs`] or 120s,
    /// always **≤** [`Self::effective_max_timeout_ms`].
    pub(crate) fn effective_default_timeout_ms(params: &BashParams) -> u64 {
        let configured = params
            .timeout_secs
            .filter(|s| *s > 0.0)
            .map(|s| (s * 1000.0).round() as u64);
        let default_ms = configured
            .unwrap_or(DEFAULT_TIMEOUT.as_millis() as u64)
            .max(1);
        let max_ms = Self::effective_max_timeout_ms(params).max(1);
        default_ms.min(max_ms)
    }



    fn background_enabled(params: &BashParams) -> bool {
        params.enabled_background
    }

    fn auto_background_on_timeout_enabled(params: &BashParams) -> bool {
        params.auto_background_on_timeout && Self::background_enabled(params)
    }


    /// Effective auto-bg wait: min(default_timeout, budget) when auto_bg is on
    /// and budget is finite; otherwise default_timeout.
    ///
    /// When the session does not set `foreground_block_budget_ms`, assumes the
    /// backend's documented default (15s) for this helper — the real process
    /// still honors `GROK_FOREGROUND_BLOCK_BUDGET_MS` via `None` on the request.
    ///
    /// Not yet used in model-facing descriptions (historical auto-bg copy only).
    #[allow(dead_code)] // description follow-up + unit tests
    pub(crate) fn effective_auto_bg_wait_ms(params: &BashParams) -> Option<u64> {
        if !Self::auto_background_on_timeout_enabled(params) {
            return None;
        }
        let default_ms = Self::effective_default_timeout_ms(params);
        let budget_ms = match params.foreground_block_budget_ms {
            Some(0) => return Some(default_ms),
            Some(ms) => ms,
            None => DEFAULT_FOREGROUND_BLOCK_BUDGET_MS,
        };
        Some(default_ms.min(budget_ms).max(1))
    }









}



// ───────────────────────────────────────────────────────────────────────────
// Tests
// ───────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// Models occasionally serialize numeric tool args as JSON strings. The
    /// `timeout` field must accept both `120000` and `"120000"`, stay `None`
    /// when omitted or null (FG host policy / BG unbounded).
    #[test]
    fn timeout_accepts_string_or_integer() {
        let from_int: BashToolInput =
            serde_json::from_str(r#"{"command":"echo hi","description":"test","timeout":120000}"#)
                .unwrap();
        assert_eq!(from_int.timeout, Some(120_000));

        let from_str: BashToolInput = serde_json::from_str(
            r#"{"command":"echo hi","description":"test","timeout":"120000"}"#,
        )
        .unwrap();
        assert_eq!(from_str.timeout, Some(120_000));

        let absent: BashToolInput =
            serde_json::from_str(r#"{"command":"echo hi","description":"test"}"#).unwrap();
        assert_eq!(absent.timeout, None);

        let null: BashToolInput =
            serde_json::from_str(r#"{"command":"echo hi","description":"test","timeout":null}"#)
                .unwrap();
        assert_eq!(null.timeout, None);
    }

    #[test]
    fn is_background_accepts_lenient_bool_forms() {
        let parse = |json: &str| -> BashToolInput { serde_json::from_str(json).unwrap() };

        assert!(
            parse(r#"{"command":"x","description":"test","is_background":true}"#).is_background
        );
        assert!(
            parse(r#"{"command":"x","description":"test","is_background":"true"}"#).is_background
        );
        assert!(
            parse(r#"{"command":"x","description":"test","is_background":"yes"}"#).is_background
        );
        assert!(parse(r#"{"command":"x","description":"test","is_background":"1"}"#).is_background);
        assert!(parse(r#"{"command":"x","description":"test","is_background":1}"#).is_background);

        assert!(
            !parse(r#"{"command":"x","description":"test","is_background":false}"#).is_background
        );
        assert!(
            !parse(r#"{"command":"x","description":"test","is_background":"false"}"#).is_background
        );
        assert!(
            !parse(r#"{"command":"x","description":"test","is_background":"NO"}"#).is_background
        );
        assert!(!parse(r#"{"command":"x","description":"test","is_background":0}"#).is_background);
        assert!(
            !parse(r#"{"command":"x","description":"test","is_background":null}"#).is_background
        );
        assert!(!parse(r#"{"command":"x","description":"test"}"#).is_background);

        assert!(
            serde_json::from_str::<BashToolInput>(
                r#"{"command":"x","description":"test","is_background":"maybe"}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<BashToolInput>(r#"{"command":"x"}"#).is_err());
    }


    // ─── Mock terminal ───





    // ─── Test helpers ───






    // ─── Streaming (BashTool::execute) test scaffolding ───
    //
    // `test_ctx` stamps `WorkspaceViewerContext { stream_tool_progress:
    // true }` by default, so these tests exercise the streaming path.



    // ─── Streaming tests ───







    // ─── Tests ───
















    // -----------------------------------------------------------------------
    // format_default_prompt tests
    // -----------------------------------------------------------------------



    #[test]
    fn background_chat_completion_is_none() {
        let out = BashToolOutput::Background(BackgroundTaskStarted {
            task_id: "t1".into(),
            task_type: "bash".into(),
            output_file: "/tmp/out".into(),
            status: "running".into(),
            command: "sleep 99".into(),
            summary: "running".into(),
            retrieval_hint: String::new(),
            pre_formatted: None,
            pid: None,
        });
        assert!(pi_tool_runtime::ToolOutput::chat_completion_output(&out).is_none());
    }







    // ─── contains_background_operator unit tests ───

    mod background_operator_tests {

        // ── Should detect (true) ──










        // ── Should NOT detect (false) ──

















        // ── Mixed cases ──




        // ── contains_unwaited_background_operator (combined check) ──











        // ── Heredoc: `&` inside heredoc bodies must not be detected ──













    }

    // ─── resolve_effective_timeout unit tests ───

    mod resolve_effective_timeout_tests {
        use super::super::{BashParams, BashTool, DEFAULT_MAX_TIMEOUT_MS};












        #[test]
        fn unset_max_uses_default_ceiling() {
            assert_eq!(
                BashTool::effective_max_timeout_ms(&BashParams::default()),
                DEFAULT_MAX_TIMEOUT_MS,
            );
            let json = r#"{"timeout_secs":null,"enabled_background":true}"#;
            let p: BashParams = serde_json::from_str(json).unwrap();
            assert!(p.max_timeout_secs.is_none());
        }

    }

    // ─── FG block budget + schema description unit tests ───

    mod foreground_block_budget_tests {
        use super::*;








        #[test]
        fn budget_larger_than_default_timeout_uses_timeout() {
            let params = BashParams {
                auto_background_on_timeout: true,
                foreground_block_budget_ms: Some(600_000),
                timeout_secs: Some(10.0),
                ..BashParams::default()
            };
            assert_eq!(BashTool::effective_auto_bg_wait_ms(&params), Some(10_000));
        }





        #[test]
        fn serde_accepts_foreground_block_budget_ms() {
            let p: BashParams = serde_json::from_str(
                r#"{"enabled_background":true,"auto_background_on_timeout":true,"foreground_block_budget_ms":0}"#,
            )
            .unwrap();
            assert_eq!(p.foreground_block_budget_ms, Some(0));
            // Omitted → None (server default)
            let p2: BashParams = serde_json::from_str(r#"{"enabled_background":true}"#).unwrap();
            assert!(p2.foreground_block_budget_ms.is_none());
        }
    }

    // ─── self_matching_pkill_pattern unit tests ───

    mod self_matching_pkill_tests {


        // ── Should detect (Some) ──







        // ── Should NOT detect (None) ──










    }

    // ─── Legacy trailing-only `&` detection ───

    mod legacy_trailing_ampersand {}

    // ─── PowerShell `&` detection + remediation ───

    mod powershell_background_check {}

    // ─── Shell-aware gate decision (pure, all platforms) ───

    mod gate_decision {
        use super::*;


        /// The flag ships on by default — via both the `Default` impl and,
        /// critically, the serde default: hosts that omit the key from
        /// `params_json` rely on the serde default (not `Default`) to keep
        /// the `&` rejection off on backgrounding-enabled surfaces
        /// (no-background toolsets still reject it).
        #[test]
        fn allow_background_operator_defaults_true() {
            assert!(BashParams::default().allow_background_operator);
            assert!(
                serde_json::from_str::<BashParams>("{}")
                    .unwrap()
                    .allow_background_operator
            );
        }

    }

    // ─── Versioned `&` detection integration ───

    mod versioned_background_check {}

    // ─── Description template shell-awareness tests ───
    //
    // Exercises the `${%- if has_unix_utilities %}` branch — fix for
    // `'grep' is not recognized` on PowerShell / cmd.exe. We can't
    // toggle the host shell from a unit test, so we render the template
    // directly with `render_with_extra` and a forced flag value.

    mod description_shell_branches {}
}
