use serde::{Deserialize, Serialize};

// 10 hours


/// User configurable settings for the ask_user_question tool
/// (`[toolset.ask_user_question]`).
///
/// Consumed out-of-band by
/// `crate::util::config::resolve_ask_user_question_params_from_disk`, which
/// reads the raw config layers so the documented precedence (requirements >
/// env > user > managed > remote) holds — this struct exists so the keys are
/// recognized in `config.toml` and round-trip through `AgentConfig`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AskUserQuestionToolConfig {
    /// Whether the questionnaire timeout is armed (default: `true`).
    /// `false` waits forever for answers.
    pub timeout_enabled: Option<bool>,
    /// Wait budget in seconds when the timer is armed (positive integer;
    /// default: 1800 / 30 minutes).
    pub timeout_secs: Option<u64>,
}




// ---------------------------------------------------------------------------
// File toolset selection
// ---------------------------------------------------------------------------




#[cfg(test)]
mod tests {



    // -- resolve_file_toolset precedence tests ---

    // -- resolve_params precedence tests ---

    // -- to_bash_params_json allow_background_operator precedence (local > remote > true) --

    // -- max_timeout_secs: production sets the 10h foreground ceiling explicitly
    //    (also the binary default); overridable via config.toml --

    // -- foreground_block_budget_ms: only emitted when set (server defaults to 15s) --
}
