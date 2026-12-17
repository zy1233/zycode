pub(crate) mod auto_mode;
pub mod bash_command_splitting;
pub(crate) mod claude_settings;
mod exec_risk;
mod gate_preflight;
mod hub_permission;
mod manager;
mod policy;
mod prompter;
pub mod resolution;
pub mod rules;
mod shell_access;
mod state;
pub mod types;

pub use auto_mode::ClassifierPromptType;

pub use manager::always_allow_scope_persists;

pub use manager::default_always_allow_scope;

pub use manager::default_always_deny_scope;
pub use policy::bash_glob_is_catchall;
pub use policy::bash_pattern_is_broad;
pub use policy::bash_pattern_matches_command;
pub use prompter::ALLOW_EDITS_SESSION_OPTION_ID;
pub use prompter::BashCommandPermission;
pub use prompter::BashCommandSelectedTerms;
pub use prompter::ENABLE_ALWAYS_APPROVE_OPTION_ID;
pub use prompter::MCP_TOOL_NAME_DELIMITER;
pub use prompter::McpScopeSelection;
pub use prompter::McpToolPermission;
pub use prompter::is_enable_always_approve_option;
pub use prompter::mcp_pretty_name_if_qualified;
pub use prompter::mcp_titleize_segment;
pub use prompter::mcp_tool_action;
pub use prompter::mcp_tool_display_name;
pub use shell_access::ProtectedEditPermission;
pub use types::ClientType;
