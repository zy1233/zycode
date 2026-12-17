//! Reads and parses `.claude/settings.json` (vendor settings interop).
use std::path::{Path, PathBuf};

// ═════════════════════════════════════════════════════════════════════════════
// Settings Types (Claude JSON subset)
// ═════════════════════════════════════════════════════════════════════════════

// ═════════════════════════════════════════════════════════════════════════════
// Discovery
// ═════════════════════════════════════════════════════════════════════════════

// TODO(follow-up): The discovery logic here (find_claude_settings_paths,
// collect_project_claude_paths, find_repo_root) is local to this module.
// If the Claude settings compatibility surface grows (more consumers beyond
// permissions), consider extracting to a shared helper (e.g., in pi-hooks
// or a new claude-discovery crate).

/// Whether a project-tree `.claude/settings.json` / `settings.local.json` exists
/// anywhere along the SAME `cwd`→repo-root walk the env/permission loaders read
/// ([`collect_project_claude_paths`]). The folder-trust detector calls this so
/// detection can never drift from the loader: a settings file in a SUBDIR — whose
/// `env` is injected into every spawned subprocess — must flip the folder
/// untrusted, not just one at the git root.
pub(crate) fn project_claude_settings_present(cwd: &Path) -> bool {
    collect_project_claude_paths(cwd)
        .iter()
        .any(|p| p.is_file())
}

/// Collect .claude settings file paths from cwd up to repo root.
///
/// Resolves the repo root by `.git` EXISTENCE (not `git2` validity), kept
/// separate from the folder-trust gate's shared `git2` walk on purpose: the
/// env/permission loader ([`find_claude_settings_paths`]) and this detector both
/// go through here, so they share ONE root resolution and can't drift — but a
/// directory with a bare/empty `.git` (no valid repo) must still bound the walk.
fn collect_project_claude_paths(cwd: &Path) -> Vec<PathBuf> {
    // Home-is-a-git-repo (dotfiles in $HOME): drop a resolved repo root that is
    // $HOME, or the walk would treat `~/.claude` as project-tier (injecting its
    // env / applying its rules for any cwd under home). Fall back to cwd so the
    // walk stays within the working dir. This is the shared choke point for both
    // `project_claude_settings_present` and `find_claude_settings_paths`.
    let repo_root = find_repo_root(cwd)
        .filter(|root| !crate::trust::is_home_dir(root))
        .unwrap_or_else(|| cwd.to_path_buf());

    // Walk from cwd up to repo_root, collecting .claude paths (cwd-first priority).
    let mut paths = Vec::new();
    let mut current = cwd.to_path_buf();
    loop {
        let claude_dir = current.join(".claude");
        paths.push(claude_dir.join("settings.local.json"));
        paths.push(claude_dir.join("settings.json"));

        if current == repo_root {
            break;
        }
        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => break,
        }
    }
    paths
}

/// Find the git repo root by walking up from cwd.
fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut current = start.to_path_buf();
    loop {
        if current.join(".git").exists() {
            return Some(current);
        }
        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => return None,
        }
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// Environment Variables
// ═════════════════════════════════════════════════════════════════════════════

// =============================================================================
// Phase 2 cutoff marker
// =============================================================================
//
// The marker is `[claude_compat] imported = true` in `config.toml`. The gate
// consumers live in this crate, so this crate reads it itself. Caching is
// intentionally omitted; if this becomes a hotspot we can lift it into a shared
// crate.

