//! File search types that `zypi` uses: the fuzzy file matcher behind `@` mentions and
//! the id of the client a terminal session belongs to.
//!
//! The file system service of the old workspace server (listing, reads, writes,
//! content search, the file index) is gone (Phase 3, batch 2).

pub use pi_fuzzy_file_search::FuzzyFileMatcher;

pub use pi_fuzzy_file_search::FuzzyFileMatcherDaemon;

pub use pi_fuzzy_file_search::FuzzyMatchResult;

pub use pi_fuzzy_file_search::FuzzyMatcherDaemonResults;

/// Client ID structure for routing notifications across relay instances.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientId {
    pub instance_id: String,
    pub conn_id: String,
}

/// Target client ID for routing notifications.
/// Used to specify which client should receive a notification.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum TargetClientId {
    #[default]
    None,
    ClientId(ClientId),
}

impl TargetClientId {
    pub fn is_none(&self) -> bool {
        matches!(self, TargetClientId::None)
    }
}
