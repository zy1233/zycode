//! Grok-managed worktrees: find the record of the worktree that holds a directory.
//!
//! Folder trust asks which repository a worktree under `~/.grok/worktrees/` came
//! from (`source_repo_for_cwd`). The rest of the worktree lifecycle (create, list,
//! remove, apply) served the old workspace server and is gone (Phase 3, batch 2).

use std::path::Path;

use anyhow::Result;
use pi_fast_worktree::{WorktreeDb, WorktreeRecord};

/// The grok home of the worktrees, from the same resolver as `worktrees.db`
/// (`pi_fast_worktree::resolve_grok_home`), so the paths agree with the DB.
fn grok_home() -> std::path::PathBuf {
    pi_fast_worktree::resolve_grok_home().unwrap_or_else(|_| {
        dirs::home_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
            .join(".grok")
    })
}

/// The worktree record whose directory holds `cwd`, if `cwd` is under `~/.grok/worktrees/`.
fn worktree_record_for_cwd(cwd: &str) -> Option<(WorktreeDb, WorktreeRecord)> {
    let worktrees_dir = grok_home().join("worktrees");
    let mut path = Path::new(cwd);
    if !path.starts_with(&worktrees_dir) {
        return None;
    }
    let db = match open_db() {
        Ok(db) => db,
        Err(e) => {
            // Loud: a broken DB silently turns off the worktree trust lookup.
            tracing::warn!(error = %e, "failed to open worktree DB for cwd lookup");
            return None;
        }
    };
    while path.starts_with(&worktrees_dir) && path != worktrees_dir {
        if let Ok(Some(record)) = db.get(&path.to_string_lossy()) {
            return Some((db, record));
        }
        path = path.parent()?;
    }
    None
}

/// The recorded source repo of the grok-managed worktree containing `cwd`, if any.
///
/// Thin wrapper over [`worktree_record_for_cwd`] that drops the DB handle;
/// returns `None` (without DB I/O) for paths outside `~/.grok/worktrees/`.
pub(crate) fn source_repo_for_cwd(cwd: &str) -> Option<std::path::PathBuf> {
    worktree_record_for_cwd(cwd).map(|(_db, rec)| rec.source_repo)
}

fn open_db() -> Result<WorktreeDb> {
    WorktreeDb::open_default()
}
