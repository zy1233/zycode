//! Auto permission mode: the classifier prompt type and its safe fast-path
//! command lists.

mod security_findings;

/// How much context [`build_classifier_messages`] includes (decreasing order).
/// Also the type of the `[auto_mode] prompt_type` config field — the shell reads
/// it straight off the resolved config (serde wire values are the snake_case
/// variant names). Operator-facing meaning of each variant:
/// - `full`: system + AGENTS.md + transcript + proposed action + JSON instruction.
/// - `no_user_tool_prefix`: drops the conversation transcript (the `User:` /
///   tool-call turns); keeps AGENTS.md.
/// - `bare_instructions`: system + proposed action + JSON instruction (no
///   AGENTS.md, no transcript).
/// - `just_command`: system + the command to judge only (json_schema still
///   enforces the output shape).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassifierPromptType {
    #[default]
    Full,
    NoUserToolPrefix,
    BareInstructions,
    JustCommand,
}

/// kubectl flags that select caller-controlled config / endpoint / auth /
/// identity (including shorthands). Shared with
/// `manager.rs::kubectl_has_unsafe_flag` so the two classifiers cannot drift.
pub(crate) const KUBECTL_UNSAFE_FLAGS: &[&str] = &[
    "--kubeconfig",
    "--context",
    "--cluster",
    "--server",
    "-s",
    "--token",
    "--user",
    "--as",
    "--as-group",
    "--as-uid",
    "--as-user-extra",
    "--username",
    "--password",
    "--client-certificate",
    "--client-key",
    "--certificate-authority",
];

#[cfg(test)]
mod tests {}
