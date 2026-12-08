//! RM-3 `zycode/workspace/*` types and canonical fail-closed Project Trust gate matrix (roadmap §3.2.4).

use serde::{Deserialize, Serialize};

use crate::rpc::methods;

/// Registered workspace metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceRecord {
    pub path: String,
    pub trusted: bool,
    pub registered_at_ms: u64,
}

/// Git worktree descriptor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    pub is_main: bool,
}

/// Structured summary of `git status` for a trusted repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitStatusSummary {
    pub branch: String,
    pub staged: Vec<String>,
    pub modified: Vec<String>,
    pub untracked: Vec<String>,
}

/// Canonical RM-3 trust gate policy for `zycode/workspace/*` methods.
///
/// - Returns `Some(true)` ONLY for pure bookkeeping methods that never touch git (`register`, `list`, `remove`, `trust_status`, `trust_set`).
/// - Returns `Some(false)` for every git/worktree method (must fail closed with `untrusted_project` and 0 `git` subprocesses when `project_trusted != true`).
/// - Returns `None` for non-workspace methods.
pub fn workspace_method_allowed_when_untrusted(method: &str) -> Option<bool> {
    match method {
        methods::WORKSPACE_REGISTER
        | methods::WORKSPACE_LIST
        | methods::WORKSPACE_REMOVE
        | methods::WORKSPACE_TRUST_STATUS
        | methods::WORKSPACE_TRUST_SET
        | methods::WORKSPACE_LIST_FILES => Some(true),

        methods::WORKSPACE_WORKTREE_CREATE
        | methods::WORKSPACE_WORKTREE_LIST
        | methods::WORKSPACE_WORKTREE_MERGE
        | methods::WORKSPACE_WORKTREE_REMOVE
        | methods::WORKSPACE_GIT_STATUS
        | methods::WORKSPACE_GIT_DIFF
        | methods::WORKSPACE_STAGE
        | methods::WORKSPACE_UNSTAGE
        | methods::WORKSPACE_REVERT
        | methods::WORKSPACE_COMMIT
        | methods::WORKSPACE_PUSH
        | methods::WORKSPACE_CREATE_PR => Some(false),

        _ => None,
    }
}
