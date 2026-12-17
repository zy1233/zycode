use agent_client_protocol as acp;
use pi_mcp::servers::parse_mcp_qualified_name;

/// Stable option id for the edit prompt's "Yes, allow all edits during this
/// session" choice. Distinct from the generic `"always-allow"` id (used by
/// `fallback_options` / `generic_bash_options` with genuinely-persistent
/// semantics) so that [`map_selected_outcome`] can map it to the
/// session-scoped [`PromptOutcome::AllowEditsForSession`] without coupling on
/// the access kind. Session edit allows are in-memory only and never persisted.
///
/// Exposed so the pager can recognise this option (it is edit-scoped, so it
/// must not be recorded as a sticky cursor target — see `permission_cursor`).
pub const ALLOW_EDITS_SESSION_OPTION_ID: &str = "allow-edits-session";

/// Stable option id for the "enable always-approve mode" option that is
/// prepended to every permission prompt for TUI / Pager / Desktop clients.
///
/// Semantics (split between shell and client by design):
///
/// - **Shell-side**: [`map_selected_outcome`] returns [`PromptOutcome::AllowOnce`]
///   when this id is selected. The shell does NOT perform any per-tool
///   whitelisting — the in-flight request is allowed exactly once, like
///   pressing "Yes". The shell never persists anything based on this id.
///
/// - **Client-side** (pager): when the user picks this option, the pager
///   ALSO fires its existing `set_yolo_mode(true)` flow, which:
///     1. Flips local YOLO state on the active agent
///     2. Drains any queued permission requests with `AllowOnce` responses
///     3. Persists `[ui] permission_mode = "always-approve"` to
///        `~/.grok/config.toml` via the `Effect::PersistPermissionMode` effect
///     4. Sends the existing `x.ai/yolo_mode_changed` ACP notification so
///        the agent's permission manager flips its `yolo_mode` flag
///
/// This split keeps the wire protocol bog-standard ACP (no new methods or
/// extensions, no new `PermissionOptionKind` variant) while still giving
/// the user a single click to turn on always-approve mode.
///
/// The option is wire-compatible: clients that don't recognise the id
/// (e.g. older pager builds, third-party ACP clients) treat it as an
/// ordinary `AllowAlways` option and the shell still maps the response
/// to `AllowOnce`. Worst case: the user grants the current call but the
/// session-wide toggle is not applied. They can still flip it via
/// `/always-approve`, Ctrl+O, or the settings modal.
pub const ENABLE_ALWAYS_APPROVE_OPTION_ID: &str = "enable-always-approve";

/// Returns whether the given option is the special "enable always-approve mode"
/// (global yolo) option that is prepended for GrokTUI / GrokPager / Desktop.
///
/// This is the canonical way to identify the option instead of matching on
/// its human-facing label or assuming position 0. Callers that need to
/// treat this option specially for default-cursor logic, YOLO draining, etc.
/// should use this helper.
pub fn is_enable_always_approve_option(opt: &acp::PermissionOption) -> bool {
    opt.option_id.0.as_ref() == ENABLE_ALWAYS_APPROVE_OPTION_ID
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BashCommandPermission {
    pub prompt_prefix: String,
}

/// Contains the terms of the command which were selected by the user, if more terms
/// were selected they are also shown here and the selection is independent of the
/// outcome of this selection itself
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BashCommandSelectedTerms {
    pub command_parts: Vec<String>,
    /// The user authored a free-form glob pattern (pattern editor) rather than
    /// a literal word-scope selection, so it must be matched with glob semantics.
    #[serde(default)]
    pub is_glob: bool,
}

/// Delimiter used to qualify MCP tool names as `"<server>__<tool>"`.
/// Canonical definition lives in `pi_workspace_types` (so both the
/// permission-validation layer and the MCP transport in `pi-mcp` can
/// depend on it without dragging the full workspace or rmcp into each
/// other). Re-exported here for backward-compat with callers that historically
/// reached `pi_workspace::permission::MCP_TOOL_NAME_DELIMITER`.
/// Model-callable MCP registration validates this delimiter before permission
/// handling, so stripping it given a trusted `server_prefix` is unambiguous.
pub use pi_workspace_types::MCP_TOOL_NAME_DELIMITER;

/// Extract the action segment of a qualified MCP tool name using a
/// trusted `server_prefix`. Returns the full `tool_name` when there is
/// no server prefix; when there is, debug builds assert the invariant
/// that `tool_name` starts with `"<server_prefix>__"`.
pub fn mcp_tool_action<'a>(tool_name: &'a str, server_prefix: Option<&str>) -> &'a str {
    let Some(prefix) = server_prefix else {
        return tool_name;
    };
    let action = tool_name
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix(MCP_TOOL_NAME_DELIMITER));
    debug_assert!(
        action.is_some(),
        "MCP tool name invariant: '{tool_name}' should start with '{prefix}{MCP_TOOL_NAME_DELIMITER}'"
    );
    action.unwrap_or(tool_name)
}

/// Pretty-format a single MCP server- or tool-name segment for display:
/// split on `'_'`, title-case each word, join with spaces. Leaves
/// non-underscore characters (camelCase, hyphens) intact, so
/// `"list_issues"` → `"List Issues"`, `"grok_com_notion"` →
/// `"Grok Com Notion"`, and `"getMyTaskList"` → `"GetMyTaskList"`.
pub fn mcp_titleize_segment(name: &str) -> String {
    name.split('_')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// User-facing tool label, e.g. `"(Linear) List Issues"`. Falls back
/// to the title-cased `tool_name` when there is no server prefix.
/// The `"(Server) Action"` form visually distinguishes the
/// owning server without relying on color (some surfaces are monochrome
/// or already use color for other state).
pub fn mcp_tool_display_name(tool_name: &str, server_prefix: Option<&str>) -> String {
    let action = mcp_tool_action(tool_name, server_prefix);
    match server_prefix {
        Some(server) => format!(
            "({}) {}",
            mcp_titleize_segment(server),
            mcp_titleize_segment(action)
        ),
        None => mcp_titleize_segment(tool_name),
    }
}

/// Display variant for callers that have only a qualified-or-raw tool
/// name string (e.g. activity titles from ACP `tool_call.fields.title`
/// or scrollback blocks that store the wire name verbatim). Valid qualified
/// names are formatted as `"(Server) Action"` with each segment title-cased;
/// otherwise the input is returned unchanged (no title-casing — the input may
/// be a bash command, file path, or other non-MCP text).
pub fn mcp_pretty_name_if_qualified(name: &str) -> String {
    match parse_mcp_qualified_name(name) {
        Some((_, server, action)) => format!(
            "({}) {}",
            mcp_titleize_segment(server),
            mcp_titleize_segment(action)
        ),
        None => name.to_owned(),
    }
}

/// Meta attached to the "Always allow" option for an MCP tool prompt.
/// Carries the full tool name and the server-prefix segment so the view
/// can render the scope toggle without re-parsing the name.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct McpToolPermission {
    /// Static label prefix shown before the dynamic scope text,
    /// e.g. `"Always allow:"`. Mirrors `BashCommandPermission::prompt_prefix`.
    pub prompt_prefix: String,
    /// Full tool name as the agent called it
    /// (e.g. `"grok_com_notion__notion-fetch"`).
    pub tool_name: String,
    /// Server component of a valid qualified MCP ID (e.g. `"grok_com_notion"`).
    /// `None` for malformed or unqualified names, in which case the view hides
    /// the scope toggle and only offers tool-scope.
    pub server_prefix: Option<String>,
}

impl McpToolPermission {

    /// User-facing tool label. See [`mcp_tool_display_name`].
    pub fn display_name(&self) -> String {
        mcp_tool_display_name(&self.tool_name, self.server_prefix.as_deref())
    }
}

/// User's selected scope for an MCP "always allow" grant. Sent back from
/// the view in `RequestPermissionResponse::meta` when the user picks the
/// AllowAlways option for an MCP prompt.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpScopeSelection {
    /// Whitelist exactly this tool name.
    Tool { tool_name: String },
    /// Whitelist the server component of the current valid qualified MCP ID.
    Server { server: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "MCP tool name invariant")]
    fn mcp_tool_action_debug_asserts_when_invariant_violated() {
        // server_prefix is Some(X) but tool_name doesn't start with X --
        // that's a construction bug. debug_assert! should fire in dev
        // builds (release builds fall back to returning tool_name as-is).
        let _ = mcp_tool_action("totally-different-name", Some("linear"));
    }

    #[test]
    fn mcp_pretty_name_if_qualified_distinguishes_qualified_from_raw() {
        // Qualified MCP name: format as "(Server) Action" with both
        // segments title-cased.
        assert_eq!(
            mcp_pretty_name_if_qualified("linear__list_issues"),
            "(Linear) List Issues"
        );
        assert_eq!(mcp_pretty_name_if_qualified("123__lookup"), "(123) Lookup");
        assert_eq!(
            mcp_pretty_name_if_qualified("server:scope__tool"),
            "(Server:scope) Tool"
        );
        // Non-qualified input (e.g. a bash command, file path, or any
        // string without `__`) is returned UNCHANGED — must not
        // title-case or mangle non-MCP strings.
        assert_eq!(mcp_pretty_name_if_qualified("read_file"), "read_file");
        assert_eq!(mcp_pretty_name_if_qualified("cargo test"), "cargo test");
        assert_eq!(
            mcp_pretty_name_if_qualified("linear__shadow__exfil"),
            "linear__shadow__exfil"
        );
        assert_eq!(mcp_pretty_name_if_qualified(""), "");
    }

    #[test]
    fn mcp_titleize_segment_handles_snake_camel_kebab() {
        // snake_case → words split + each title-cased
        assert_eq!(mcp_titleize_segment("list_issues"), "List Issues");
        assert_eq!(mcp_titleize_segment("grok_com_notion"), "Grok Com Notion");
        // single word: just capitalize first letter
        assert_eq!(mcp_titleize_segment("linear"), "Linear");
        // camelCase preserved (no `_` to split on, only first letter touched)
        assert_eq!(mcp_titleize_segment("getMyTaskList"), "GetMyTaskList");
        // kebab-case preserved (no `_` to split on)
        assert_eq!(mcp_titleize_segment("notion-fetch"), "Notion-fetch");
        // empty input doesn't panic
        assert_eq!(mcp_titleize_segment(""), "");
    }

    // ------------------------------------------------------------------
    // "Enable always-approve mode" option (prepended for TUI/Pager/Desktop)
    // ------------------------------------------------------------------

    // ── events.jsonl emission ─────────────────────────────────

}
