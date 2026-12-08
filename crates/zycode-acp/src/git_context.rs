//! A read-only `git` snapshot for the system prompt (`pi_agent_cli/git_context.py`).
//!
//! Failures, timeouts and folders that are not in a repository leave the section out. Nothing
//! is written to the session. The caller runs it only in a trusted project: `git status` runs
//! the program that `core.fsmonitor` of the repository's own `.git/config` names (Invariant 9).

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitSnapshot {
    /// The branch, `<name> (no commits yet)` or `HEAD (detached at <short sha>)`.
    pub branch: String,
    /// `git status -b` cut to the line limit, with its `##` line.
    pub status_porcelain: String,
    pub truncated: bool,
}

pub const SNAPSHOT_NOTICE: &str = "Snapshot taken at the start of this session; it is not refreshed as files change. Run `git status` for the current state.";

/// `snapshot_git_context`. `timeout` is the budget of the whole snapshot (up to four `git`
/// commands), not of each command.
pub async fn snapshot_git_context(
    cwd: &Path,
    timeout: Duration,
    max_lines: i64,
) -> Option<GitSnapshot> {
    let deadline = Instant::now() + timeout;
    let git = |args: &'static [&'static str]| git(cwd, args, deadline);
    if git(&["rev-parse", "--is-inside-work-tree"])
        .await
        .as_deref()
        != Some("true")
    {
        return None;
    }
    let branch = match git(&["rev-parse", "--abbrev-ref", "HEAD"]).await {
        // No commits yet: `rev-parse` fails, `symbolic-ref` still knows the name.
        None => {
            let unborn = git(&["symbolic-ref", "--short", "-q", "HEAD"]).await?;
            if unborn.is_empty() {
                return None;
            }
            format!("{unborn} (no commits yet)")
        }
        Some(head) if head == "HEAD" => {
            let short = git(&["rev-parse", "--short", "HEAD"]).await?;
            if short.is_empty() {
                return None;
            }
            format!("HEAD (detached at {short})")
        }
        Some(name) => name,
    };
    let status = git(&[
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "-b",
        "--untracked-files=normal",
    ])
    .await?;
    // `str.splitlines()` of the text, which has `\n` only.
    let mut lines: Vec<&str> = if status.is_empty() {
        Vec::new()
    } else {
        status.split('\n').collect()
    };
    let limit = max_lines.max(0) as usize;
    let truncated = lines.len() > limit;
    if truncated {
        lines.truncate(limit);
        lines.push("# … truncated");
    }
    Some(GitSnapshot {
        branch,
        status_porcelain: lines.join("\n"),
        truncated,
    })
}

/// `format_git_status`: the `<git_status>` block.
pub fn format_git_status(snapshot: &GitSnapshot) -> String {
    let mut parts = vec![
        "<git_status>".to_string(),
        SNAPSHOT_NOTICE.to_string(),
        format!("Branch: {}", snapshot.branch),
    ];
    if !snapshot.status_porcelain.is_empty() {
        parts.push(snapshot.status_porcelain.clone());
    }
    parts.push("</git_status>".into());
    parts.join("\n")
}

/// One read-only `git` command that must end before `deadline`; `None` on any failure.
async fn git(cwd: &Path, args: &[&str], deadline: Instant) -> Option<String> {
    let remaining = deadline.checked_duration_since(Instant::now())?;
    if remaining.is_zero() {
        return None;
    }
    let mut command = tokio::process::Command::new("git");
    // quotePath=false: non-ASCII paths as UTF-8, not "\344\270\255" escapes.
    command
        .arg("-C")
        .arg(cwd)
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(zycode_tools::process::CREATE_NO_WINDOW);
    let child = command.spawn().ok()?;
    let output = tokio::time::timeout(remaining, child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    // git writes UTF-8; a byte that is not becomes U+FFFD (`errors="replace"`).
    let text = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    Some(text.trim().to_string())
}

/// The budget of a snapshot from `[git] timeout_seconds`: a value that is not a duration
/// (negative, NaN) is no time, as in Python, where the first command is then not started.
pub fn budget(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    #[tokio::test]
    async fn a_repository_gives_branch_and_status() {
        if which_git().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q", "-b", "main"]);
        let unborn = snapshot_git_context(dir.path(), Duration::from_secs(10), 40)
            .await
            .unwrap();
        assert_eq!(unborn.branch, "main (no commits yet)");
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        std::fs::write(dir.path().join("\u{4e2d}.txt"), "b").unwrap();
        let snap = snapshot_git_context(dir.path(), Duration::from_secs(10), 2)
            .await
            .unwrap();
        assert_eq!(
            snap.status_porcelain,
            "## No commits yet on main\n?? a.txt\n# … truncated"
        );
        assert!(snap.truncated);
        let full = snapshot_git_context(dir.path(), Duration::from_secs(10), 40)
            .await
            .unwrap();
        assert!(
            full.status_porcelain.contains("?? \u{4e2d}.txt"),
            "{full:?}"
        );
        assert_eq!(
            format_git_status(&full),
            format!(
                "<git_status>\n{SNAPSHOT_NOTICE}\nBranch: main (no commits yet)\n{}\n</git_status>",
                full.status_porcelain
            )
        );
        run(dir.path(), &["add", "a.txt"]);
        run(
            dir.path(),
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "one"],
        );
        run(dir.path(), &["checkout", "-q", "--detach"]);
        let detached = snapshot_git_context(dir.path(), Duration::from_secs(10), 0)
            .await
            .unwrap();
        assert!(
            detached.branch.starts_with("HEAD (detached at "),
            "{detached:?}"
        );
        assert_eq!(detached.status_porcelain, "# … truncated");
    }

    #[tokio::test]
    async fn no_repository_or_no_time_gives_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            snapshot_git_context(dir.path(), Duration::from_secs(10), 40).await,
            None
        );
        assert_eq!(budget(-1.0), Duration::ZERO);
        assert_eq!(budget(f64::NAN), Duration::ZERO);
        assert_eq!(budget(2.5), Duration::from_millis(2500));
        assert_eq!(
            snapshot_git_context(dir.path(), Duration::ZERO, 40).await,
            None
        );
    }

    fn which_git() -> Option<std::path::PathBuf> {
        zycode_tools::process::which("git")
    }
}
