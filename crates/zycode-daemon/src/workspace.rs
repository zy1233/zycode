//! RM-3 `TrustedRepoGate` and workspace manager (roadmap §3.2.4, Invariant 9 fail-closed).
//!
//! ALL git and worktree operations in `zycode-daemon` MUST pass through [`TrustedRepoGate`].
//! Calling `git` on an untrusted project is rejected with [`WorkspaceError::UntrustedProject`]
//! and spawns **zero** `git` subprocesses.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zycode_protocol::{
    GitStatusSummary, WorkspaceRecord, WorktreeInfo, trust_store_path, workspaces_path,
};

use crate::lifecycle::{atomic_write_private, now_unix_ms};

const TRUST_STORE_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum WorkspaceError {
    #[error("project is not trusted: {0}")]
    UntrustedProject(String),
    #[error("workspace path does not exist or is not a directory: {0}")]
    InvalidPath(String),
    #[error("git command failed: {0}")]
    GitFailed(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Compatible with `pi-agent-cli`'s `<home>/agent/trust.json` (version 1).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrustStoreFile {
    version: u32,
    projects: BTreeMap<String, TrustEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrustEntry {
    fingerprint: String,
    trusted_at: String,
    #[serde(default)]
    resources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct WorkspacesFile {
    workspaces: BTreeMap<String, u64>,
}

/// Canonical project key matching `pi-agent-cli`'s `project_key` semantics.
pub fn canonical_project_key(path: &Path) -> String {
    let resolved = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

/// Single mandatory trust gate for all git/worktree operations in `zycode-daemon`.
pub struct TrustedRepoGate {
    home: PathBuf,
    git_spawn_count: AtomicU64,
}

impl TrustedRepoGate {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            git_spawn_count: AtomicU64::new(0),
        }
    }

    /// Number of `git` subprocesses actually spawned by this gate (for RM-3 conformance assertions).
    pub fn git_spawn_count(&self) -> u64 {
        self.git_spawn_count.load(Ordering::SeqCst)
    }

    /// Fail-closed check against `<home>/agent/trust.json`.
    ///
    /// Missing, unreadable, corrupt, or future-version trust files ALWAYS return `false`.
    pub fn is_trusted(&self, project: &Path) -> bool {
        let store_path = trust_store_path(&self.home);
        let Ok(raw) = fs::read_to_string(&store_path) else {
            return false;
        };
        let Ok(parsed) = serde_json::from_str::<TrustStoreFile>(&raw) else {
            return false;
        };
        if parsed.version != TRUST_STORE_VERSION {
            return false;
        }
        let target_key = canonical_project_key(project);
        parsed.projects.keys().any(|saved| {
            let saved_key = canonical_project_key(Path::new(saved));
            saved_key == target_key
        })
    }

    /// Persist an explicit user trust decision for `project` in `<home>/agent/trust.json`.
    pub fn set_trusted(&self, project: &Path, trusted: bool) -> Result<bool, WorkspaceError> {
        if !project.is_dir() {
            return Err(WorkspaceError::InvalidPath(
                project.to_string_lossy().into_owned(),
            ));
        }
        let canonical = dunce::canonicalize(project)?;
        let key_str = canonical.to_string_lossy().into_owned();
        let target_key = canonical_project_key(&canonical);
        let store_path = trust_store_path(&self.home);

        let mut store = match fs::read_to_string(&store_path) {
            Ok(raw) => serde_json::from_str::<TrustStoreFile>(&raw).unwrap_or(TrustStoreFile {
                version: TRUST_STORE_VERSION,
                projects: BTreeMap::new(),
            }),
            Err(_) => TrustStoreFile {
                version: TRUST_STORE_VERSION,
                projects: BTreeMap::new(),
            },
        };
        if store.version != TRUST_STORE_VERSION {
            store = TrustStoreFile {
                version: TRUST_STORE_VERSION,
                projects: BTreeMap::new(),
            };
        }

        store
            .projects
            .retain(|k, _| canonical_project_key(Path::new(k)) != target_key);
        if trusted {
            store.projects.insert(
                key_str,
                TrustEntry {
                    fingerprint: "zycode-daemon-explicit".to_owned(),
                    trusted_at: format!("{}", now_unix_ms()),
                    resources: vec!["git".to_owned(), "worktree".to_owned()],
                },
            );
        }

        let payload = serde_json::to_vec_pretty(&store)?;
        atomic_write_private(&store_path, &payload)
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))?;
        Ok(trusted)
    }

    /// Assert `project` is trusted; otherwise fail closed with `UntrustedProject` and 0 git calls.
    pub fn require_trusted(&self, project: &Path) -> Result<PathBuf, WorkspaceError> {
        if !self.is_trusted(project) {
            return Err(WorkspaceError::UntrustedProject(
                project.to_string_lossy().into_owned(),
            ));
        }
        if !project.is_dir() {
            return Err(WorkspaceError::InvalidPath(
                project.to_string_lossy().into_owned(),
            ));
        }
        Ok(dunce::canonicalize(project)?)
    }

    // -----------------------------------------------------------------------
    // Untrusted-allowed bookkeeping (`register`, `list`, `remove`) — 0 git calls
    // -----------------------------------------------------------------------

    pub fn register_workspace(&self, path: &Path) -> Result<WorkspaceRecord, WorkspaceError> {
        if !path.is_dir() {
            return Err(WorkspaceError::InvalidPath(
                path.to_string_lossy().into_owned(),
            ));
        }
        let canonical = dunce::canonicalize(path)?;
        let key = canonical.to_string_lossy().into_owned();
        let mut data = self.load_workspaces();
        let ts = *data
            .workspaces
            .entry(key.clone())
            .or_insert_with(now_unix_ms);
        self.save_workspaces(&data)?;
        Ok(WorkspaceRecord {
            path: key,
            trusted: self.is_trusted(&canonical),
            registered_at_ms: ts,
        })
    }

    pub fn list_workspaces(&self) -> Vec<WorkspaceRecord> {
        let data = self.load_workspaces();
        data.workspaces
            .into_iter()
            .map(|(path, ts)| {
                let trusted = self.is_trusted(Path::new(&path));
                WorkspaceRecord {
                    path,
                    trusted,
                    registered_at_ms: ts,
                }
            })
            .collect()
    }

    pub fn remove_workspace(&self, path: &Path) -> Result<bool, WorkspaceError> {
        let target_key = canonical_project_key(path);
        let mut data = self.load_workspaces();
        let before = data.workspaces.len();
        data.workspaces
            .retain(|saved, _| canonical_project_key(Path::new(saved)) != target_key);
        let removed = data.workspaces.len() != before;
        if removed {
            self.save_workspaces(&data)?;
        }
        Ok(removed)
    }

    // -----------------------------------------------------------------------
    // Trust-gated git/worktree operations (RM-3: 0 git subprocesses if untrusted)
    // -----------------------------------------------------------------------

    pub fn git_status(&self, repo: &Path) -> Result<GitStatusSummary, WorkspaceError> {
        let root = self.require_trusted(repo)?;
        let out = self.run_git(&root, &["status", "--porcelain=v1", "-b"])?;
        let mut branch = String::from("HEAD");
        let mut staged = Vec::new();
        let mut modified = Vec::new();
        let mut untracked = Vec::new();

        for line in out.lines() {
            if let Some(rest) = line.strip_prefix("## ") {
                branch = rest.split("...").next().unwrap_or(rest).to_owned();
                continue;
            }
            if line.len() < 4 {
                continue;
            }
            let bytes = line.as_bytes();
            let file = line[3..].to_owned();
            if bytes[0] == b'?' && bytes[1] == b'?' {
                untracked.push(file);
            } else {
                if bytes[0] != b' ' {
                    staged.push(file.clone());
                }
                if bytes[1] != b' ' {
                    modified.push(file);
                }
            }
        }
        Ok(GitStatusSummary {
            branch,
            staged,
            modified,
            untracked,
        })
    }

    pub fn git_diff(&self, repo: &Path, staged: bool) -> Result<String, WorkspaceError> {
        let root = self.require_trusted(repo)?;
        if staged {
            self.run_git(&root, &["diff", "--cached"])
        } else {
            self.run_git(&root, &["diff"])
        }
    }

    pub fn worktree_create(
        &self,
        repo: &Path,
        worktree_path: &Path,
        branch: &str,
    ) -> Result<WorktreeInfo, WorkspaceError> {
        let root = self.require_trusted(repo)?;
        let wt_str = worktree_path.to_string_lossy().into_owned();
        self.run_git(&root, &["worktree", "add", "-b", branch, &wt_str])?;
        let canonical_wt =
            dunce::canonicalize(worktree_path).unwrap_or_else(|_| worktree_path.to_path_buf());
        Ok(WorktreeInfo {
            path: canonical_wt.to_string_lossy().into_owned(),
            branch: Some(branch.to_owned()),
            head: None,
            is_main: false,
        })
    }

    pub fn worktree_list(&self, repo: &Path) -> Result<Vec<WorktreeInfo>, WorkspaceError> {
        let root = self.require_trusted(repo)?;
        let out = self.run_git(&root, &["worktree", "list", "--porcelain"])?;
        let mut results = Vec::new();
        let mut cur_path: Option<String> = None;
        let mut cur_head: Option<String> = None;
        let mut cur_branch: Option<String> = None;

        for line in out.lines().chain(std::iter::once("")) {
            if line.is_empty() {
                if let Some(p) = cur_path.take() {
                    let is_main = results.is_empty();
                    results.push(WorktreeInfo {
                        path: p,
                        branch: cur_branch.take(),
                        head: cur_head.take(),
                        is_main,
                    });
                }
            } else if let Some(p) = line.strip_prefix("worktree ") {
                cur_path = Some(p.to_owned());
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                cur_head = Some(h.to_owned());
            } else if let Some(b) = line.strip_prefix("branch ") {
                cur_branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_owned());
            }
        }
        Ok(results)
    }

    pub fn worktree_remove(
        &self,
        repo: &Path,
        worktree_path: &Path,
        force: bool,
    ) -> Result<(), WorkspaceError> {
        let root = self.require_trusted(repo)?;
        let wt_str = worktree_path.to_string_lossy().into_owned();
        if force {
            self.run_git(&root, &["worktree", "remove", "--force", &wt_str])?;
        } else {
            self.run_git(&root, &["worktree", "remove", &wt_str])?;
        }
        Ok(())
    }

    pub fn worktree_merge(&self, repo: &Path, branch: &str) -> Result<String, WorkspaceError> {
        let root = self.require_trusted(repo)?;
        self.run_git(&root, &["merge", "--no-ff", branch])
    }

    pub fn stage(&self, repo: &Path, paths: &[String]) -> Result<(), WorkspaceError> {
        let root = self.require_trusted(repo)?;
        let mut args: Vec<&str> = vec!["add", "--"];
        if paths.is_empty() {
            args.push(".");
        } else {
            for p in paths {
                args.push(p.as_str());
            }
        }
        self.run_git(&root, &args)?;
        Ok(())
    }

    pub fn commit(&self, repo: &Path, message: &str) -> Result<String, WorkspaceError> {
        let root = self.require_trusted(repo)?;
        self.run_git(&root, &["commit", "-m", message])
    }

    pub fn push(
        &self,
        repo: &Path,
        remote: Option<&str>,
        branch: Option<&str>,
    ) -> Result<String, WorkspaceError> {
        let root = self.require_trusted(repo)?;
        let mut args = vec!["push"];
        if let Some(r) = remote {
            args.push(r);
        }
        if let Some(b) = branch {
            args.push(b);
        }
        self.run_git(&root, &args)
    }

    /// Sole `git` subprocess invocation site inside `zycode-daemon` (invoked ONLY after `require_trusted`).
    fn run_git(&self, trusted_root: &Path, args: &[&str]) -> Result<String, WorkspaceError> {
        self.git_spawn_count.fetch_add(1, Ordering::SeqCst);
        let output = Command::new("git")
            .args(args)
            .current_dir(trusted_root)
            .output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(WorkspaceError::GitFailed(if stderr.is_empty() {
                format!("git {:?} exited with {}", args, output.status)
            } else {
                stderr
            }));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn load_workspaces(&self) -> WorkspacesFile {
        let path = workspaces_path(&self.home);
        fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_workspaces(&self, data: &WorkspacesFile) -> Result<(), WorkspaceError> {
        let path = workspaces_path(&self.home);
        let payload = serde_json::to_vec_pretty(data)?;
        atomic_write_private(&path, &payload)
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }
}
