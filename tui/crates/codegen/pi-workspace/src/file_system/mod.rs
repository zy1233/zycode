//! File search types that `zypi` uses: the fuzzy file matcher behind `@` mentions and
//! the id of the client a terminal session belongs to.
//!
//! The file system service of the old workspace server (listing, reads, writes,
//! content search, the file index) is gone (Phase 3, batch 2).

pub use pi_fuzzy_file_search::FuzzyFileMatcher;

pub use pi_fuzzy_file_search::FuzzyFileMatcherDaemon;

pub use pi_fuzzy_file_search::FuzzyMatchResult;

pub use pi_fuzzy_file_search::FuzzyMatcherDaemonResults;

// Canonical in pi-workspace-types; re-exported for existing paths.
pub use pi_workspace_types::rpc::search::TargetClientId;
