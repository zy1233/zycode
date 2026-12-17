//! Local record of which consent notices this machine has answered.
//!
//! The server is authoritative once the upstream record exists; until then this is what stops the
//! notice re-asking on every launch.

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ConsentConfig {
    /// One entry per notice id, so two notices at once cannot overwrite each other's answers.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub answers: std::collections::BTreeMap<String, ConsentAnswer>,
}

/// One notice's answer, under `[consent.answers.<notice id>]`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ConsentAnswer {
    /// Highest version answered for this notice on this machine.
    #[serde(default)]
    pub version: i32,
    /// Account the answer belongs to, so a second user on this machine is still asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,

    /// `true` once the server accepted the record; the local answer is what gates the prompt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub acked: bool,
}


#[cfg(test)]
#[path = "consent_tests.rs"]
mod tests;
