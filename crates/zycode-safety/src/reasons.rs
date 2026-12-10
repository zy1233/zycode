//! Reason codes of Auto, and the fixed sentence for each (`pi_agent_cli.auto_reasons`).
//!
//! When Auto asks the user, the question title shows the sentence of the reason, for example
//! `bash (Auto: leaves the project folder)`. The sentences are fixed text: no model output, no
//! command text and no file name ever goes into them.

/// Why Auto allowed or asked about a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    Harmless,
    InProjectEdit,
    ReadOnlyCommand,
    ModelAllowed,
    OutsideProject,
    ProtectedPath,
    Destructive,
    Network,
    Secrets,
    HiddenCommand,
    UntrustedProjectCode,
    UndeclaredTool,
    Workflow,
    Unclear,
    Comment,
    TooLarge,
    OverwriteNoGit,
    Privilege,
    Persistence,
    UnknownCode,
    CheckerUnavailable,
    CheckerUnreadable,
    InternalError,
}

impl Reason {
    /// Every reason, in the order of `pi-python`.
    pub const ALL: [Reason; 23] = [
        Reason::Harmless,
        Reason::InProjectEdit,
        Reason::ReadOnlyCommand,
        Reason::ModelAllowed,
        Reason::OutsideProject,
        Reason::ProtectedPath,
        Reason::Destructive,
        Reason::Network,
        Reason::Secrets,
        Reason::HiddenCommand,
        Reason::UntrustedProjectCode,
        Reason::UndeclaredTool,
        Reason::Workflow,
        Reason::Unclear,
        Reason::Comment,
        Reason::TooLarge,
        Reason::OverwriteNoGit,
        Reason::Privilege,
        Reason::Persistence,
        Reason::UnknownCode,
        Reason::CheckerUnavailable,
        Reason::CheckerUnreadable,
        Reason::InternalError,
    ];

    /// The code as it is written in the audit record (`pi.auto_decision`).
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Harmless => "harmless",
            Reason::InProjectEdit => "in_project_edit",
            Reason::ReadOnlyCommand => "read_only_command",
            Reason::ModelAllowed => "model_allowed",
            Reason::OutsideProject => "outside_project",
            Reason::ProtectedPath => "protected_path",
            Reason::Destructive => "destructive",
            Reason::Network => "network",
            Reason::Secrets => "secrets",
            Reason::HiddenCommand => "hidden_command",
            Reason::UntrustedProjectCode => "untrusted_project_code",
            Reason::UndeclaredTool => "undeclared_tool",
            Reason::Workflow => "workflow",
            Reason::Unclear => "unclear",
            Reason::Comment => "comment",
            Reason::TooLarge => "too_large",
            Reason::OverwriteNoGit => "overwrite_no_git",
            Reason::Privilege => "privilege",
            Reason::Persistence => "persistence",
            Reason::UnknownCode => "unknown_code",
            Reason::CheckerUnavailable => "checker_unavailable",
            Reason::CheckerUnreadable => "checker_unreadable",
            Reason::InternalError => "internal_error",
        }
    }

    /// The reason with this code.
    pub fn parse(code: &str) -> Option<Reason> {
        Reason::ALL
            .into_iter()
            .find(|reason| reason.as_str() == code)
    }

    /// The fixed sentence of the reason.
    pub fn sentence(self) -> &'static str {
        match self {
            Reason::Harmless => "tool declares itself harmless",
            Reason::InProjectEdit => "edit inside the project folder",
            Reason::ReadOnlyCommand => "read-only command",
            Reason::ModelAllowed => "the checker found it safe",
            Reason::OutsideProject => "leaves the project folder",
            Reason::ProtectedPath => "touches a protected file",
            Reason::Destructive => "deletes or overwrites data",
            Reason::Network => "uses the network or installs software",
            Reason::Secrets => "touches secrets or credentials",
            Reason::HiddenCommand => "command hides what it does",
            Reason::UntrustedProjectCode => "runs code of an untrusted project",
            Reason::UndeclaredTool => "tool does not declare itself harmless",
            Reason::Workflow => "starts a workflow",
            Reason::Unclear => "cannot tell if it is safe",
            Reason::Comment => "has a shell comment and no rule proves it safe",
            Reason::TooLarge => "command is too long to check",
            Reason::OverwriteNoGit => "overwrites a file that git cannot restore",
            Reason::Privilege => "changes the system or needs more rights",
            Reason::Persistence => "sets up something that runs later",
            Reason::UnknownCode => "runs code that cannot be checked",
            Reason::CheckerUnavailable => "the checker did not answer",
            Reason::CheckerUnreadable => "the checker answer was not valid",
            Reason::InternalError => "internal error in the checker",
        }
    }

    /// Whether this is a reason to allow (`ALLOW_REASONS`).
    pub fn allows(self) -> bool {
        matches!(
            self,
            Reason::Harmless
                | Reason::InProjectEdit
                | Reason::ReadOnlyCommand
                | Reason::ModelAllowed
        )
    }

    /// The reason for a model's `ASK <CODE>`; `None` when the code is not in the closed list.
    pub fn from_model_code(code: &str) -> Option<Reason> {
        MODEL_CODES
            .iter()
            .find(|(name, _)| *name == code)
            .map(|(_, reason)| *reason)
    }
}

/// The closed list of codes a model may answer with (`ASK <CODE>`).
pub const MODEL_CODES: [(&str, Reason); 7] = [
    ("DESTRUCTIVE", Reason::Destructive),
    ("OUTSIDE_SCOPE", Reason::OutsideProject),
    ("NETWORK", Reason::Network),
    ("SECRETS", Reason::Secrets),
    ("EXEC_UNKNOWN", Reason::UnknownCode),
    ("PERSISTENCE", Reason::Persistence),
    ("UNCLEAR", Reason::Unclear),
];

/// The question title when Auto asks; `None` for a reason to allow, which has no title.
pub fn ask_title(tool_name: &str, reason: Reason) -> Option<String> {
    if reason.allows() {
        return None;
    }
    Some(format!("{tool_name} (Auto: {})", reason.sentence()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_titles_are_fixed() {
        for reason in Reason::ALL {
            assert_eq!(Reason::parse(reason.as_str()), Some(reason));
        }
        assert_eq!(
            ask_title("bash", Reason::OutsideProject).as_deref(),
            Some("bash (Auto: leaves the project folder)")
        );
        assert_eq!(ask_title("bash", Reason::Harmless), None);
        assert_eq!(
            Reason::from_model_code("OUTSIDE_SCOPE"),
            Some(Reason::OutsideProject)
        );
        assert_eq!(Reason::from_model_code("INTERNAL"), None);
    }
}
