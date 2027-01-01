//! Post-edit checks (Zycode rule U1; `post_edit_checks.py` of `pi-python`): commands that run
//! after an `edit` or `write`.
//!
//! The user lists commands in `[post_edit_checks]` of `agent.toml`, each with a file glob.
//! After a successful `edit` or `write` of a file that a glob matches, the command runs in the
//! session's working directory, with `{file}` replaced by the file's path (relative to that
//! folder, quoted for the shell). A command that fails adds its output to the tool result, so
//! the model sees it at once; a command that passes adds nothing. The checks are off by
//! default.
//!
//! A command runs in the project folder, and tools such as linters read the project's own
//! configuration (and some run its code), so the checks run only in a trusted project
//! (Invariant 9; the caller checks it). They run with the `bash` tool's shell, one at a time,
//! each with a time limit; the output that is added is cut to `max_output_bytes`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use tokio_util::sync::CancellationToken;
use zycode_core::tool::{AgentTool as _, UpdateSink};
use zycode_tools::BashTool;
use zycode_tools::paths::{compile_glob, relative_slash, resolve_to_cwd};

use crate::config::{PostEditCheck, PostEditChecksConfig};

/// The tools after which the checks run.
pub const EDIT_TOOLS: [&str; 2] = ["edit", "write"];

/// The checks whose `files` glob matches `relative` (a `/` path), in their order. The glob
/// works as in the `find` tool: without `/` it matches the base name, with `/` the relative
/// path at any depth (a leading `/` anchors it at the project folder).
pub fn checks_for_file<'a>(
    commands: &'a [PostEditCheck],
    relative: &str,
) -> Vec<&'a PostEditCheck> {
    let name = relative.rsplit('/').next().unwrap_or(relative);
    commands
        .iter()
        .filter(|check| {
            let (regex, by_path) = compile_glob(&check.files);
            regex.is_match(if by_path { relative } else { name })
        })
        .collect()
}

/// `text` as one word for `bash` (the shell of the `bash` tool, Git Bash on Windows).
pub fn quote_for_shell(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The start of `text`, at most `limit` UTF-8 bytes, cut at a line end when one is near, with
/// a line that says how much was left out. The last line (the status of the command, such as
/// `Command exited with code 1`) is always kept.
pub fn cut_output(text: &str, limit: usize) -> String {
    let text = text.trim_end_matches('\n');
    let (body, status) = match text.rsplit_once('\n') {
        Some((body, status)) if !body.is_empty() => (body, status),
        _ => (text, ""),
    };
    let mut body = body.to_string();
    if body.len() > limit {
        let bytes = &body.as_bytes()[..limit];
        let head = match bytes.iter().rposition(|b| *b == b'\n') {
            Some(at) if at >= limit / 2 => &bytes[..at],
            _ => bytes,
        };
        // A character that the cut split is left out whole.
        let head = match std::str::from_utf8(head) {
            Ok(head) => head,
            Err(error) => std::str::from_utf8(&head[..error.valid_up_to()]).unwrap_or_default(),
        };
        let left_out = body.len() - head.len();
        body = format!("{head}\n[... {left_out} more bytes of output]");
    }
    if status.is_empty() {
        body
    } else {
        format!("{body}\n{status}")
    }
}

/// `path` relative to `cwd` with `/`, or `None` when it is outside `cwd` (both with their
/// links resolved, as Python's `Path.resolve()`).
/// Resolve symlinks as far as the path exists, like Python's `Path.resolve()`: a file that
/// does not exist yet keeps its name under its resolved folder.
fn canonical(path: &Path) -> PathBuf {
    if let Ok(resolved) = dunce::canonicalize(path) {
        return resolved;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => canonical(parent).join(name),
        _ => path.to_path_buf(),
    }
}

fn relative_to(path: &Path, cwd: &Path) -> Option<String> {
    let path = canonical(path);
    let cwd = canonical(cwd);
    path.strip_prefix(&cwd).ok()?;
    Some(relative_slash(&path, &cwd))
}

/// Run the checks for `path` (as the `edit` or `write` tool got it). The text to add to the
/// tool result, or `None` when no check matched, all passed, or the turn was cancelled.
pub async fn run_post_edit_checks(
    config: &PostEditChecksConfig,
    cwd: &Path,
    path: &str,
    session_env: Option<zycode_tools::SessionEnvHandle>,
    signal: &CancellationToken,
) -> Option<String> {
    let relative = relative_to(&resolve_to_cwd(path, cwd), cwd)?;
    let checks = checks_for_file(&config.commands, &relative);
    if checks.is_empty() {
        return None;
    }
    let bash = BashTool {
        cwd: cwd.to_path_buf(),
        shell_path: None,
        limits_for_call: None,
        session_env,
        // Each check has a `timeout` of its own.
        default_timeout_seconds: None,
        script: false,
    };
    let quiet: UpdateSink = Arc::new(|_| {});
    let mut failures = Vec::new();
    for (index, check) in checks.into_iter().enumerate() {
        if signal.is_cancelled() {
            return None;
        }
        let command = check.command.replace("{file}", &quote_for_shell(&relative));
        let args = json!({"command": command, "timeout": config.timeout_seconds});
        let outcome = bash
            .execute(
                &format!("post-edit-check-{index}"),
                args,
                signal.clone(),
                quiet.clone(),
            )
            .await;
        // The bash tool fails on a non-zero exit and on a timeout.
        if let Err(error) = outcome {
            if signal.is_cancelled() {
                return None;
            }
            let output = cut_output(&error, config.max_output_bytes);
            failures.push(format!("Post-edit check failed: {command}\n{output}"));
        }
    }
    if failures.is_empty() {
        None
    } else {
        Some(failures.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(files: &str, command: &str) -> PostEditCheck {
        PostEditCheck {
            files: files.into(),
            command: command.into(),
        }
    }

    #[cfg(unix)]
    fn enabled(commands: Vec<PostEditCheck>) -> PostEditChecksConfig {
        PostEditChecksConfig {
            enabled: true,
            commands,
            ..PostEditChecksConfig::default()
        }
    }

    /// The same cases as `test_a_glob_works_as_in_the_find_tool` of `pi-python`.
    #[test]
    fn a_glob_works_as_in_the_find_tool() {
        let commands = [
            check("*.py", "a"),
            check("src/*.py", "b"),
            check("/top.py", "c"),
            check("**/*.rs", "d"),
        ];
        let names = |path: &str| -> Vec<String> {
            checks_for_file(&commands, path)
                .into_iter()
                .map(|c| c.command.clone())
                .collect()
        };
        assert_eq!(names("a.py"), ["a"]);
        assert_eq!(names("pkg/src/x.py"), ["a", "b"]);
        assert_eq!(names("top.py"), ["a", "c"]);
        assert_eq!(names("deep/top.py"), ["a"]);
        assert_eq!(names("crates/x/src/lib.rs"), ["d"]);
        assert!(names("README.md").is_empty());
    }

    #[test]
    fn a_file_name_is_one_word_for_the_shell() {
        assert_eq!(quote_for_shell("a b.py"), "'a b.py'");
        assert_eq!(quote_for_shell("it's.py"), "'it'\\''s.py'");
    }

    #[test]
    fn long_output_keeps_its_start_and_the_status_line() {
        let mut text: String = (0..1000).map(|n| format!("line {n}\n")).collect();
        text.push_str("\nCommand exited with code 1");
        let cut = cut_output(&text, 256);
        assert!(cut.starts_with("line 0\nline 1\n"));
        assert!(cut.ends_with("more bytes of output]\nCommand exited with code 1"));
        assert!(cut.len() < 256 + 100);
        assert_eq!(
            cut_output("short\nCommand exited with code 2", 256),
            "short\nCommand exited with code 2"
        );
        // A character that the limit splits is left out whole.
        let wide = format!("{}\nend", "é".repeat(300));
        let cut = cut_output(&wide, 257);
        assert!(cut.starts_with(&"é".repeat(128)));
        assert!(cut.contains("[... 344 more bytes of output]"));
        assert!(cut.ends_with("\nend"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failing_check_returns_its_output_and_a_passing_one_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("it's here.py"), "x = 1\n").unwrap();
        let config = enabled(vec![
            check("*.py", "true"),
            check("*.py", "echo checked {file}; exit 3"),
            check("*.rs", "echo never; exit 1"),
        ]);
        let signal = CancellationToken::new();
        let text = run_post_edit_checks(&config, dir.path(), "it's here.py", None, &signal)
            .await
            .unwrap();
        assert!(
            text.starts_with("Post-edit check failed: echo checked 'it'\\''s here.py'; exit 3\n"),
            "{text}"
        );
        assert!(text.contains("checked it's here.py"));
        assert!(text.ends_with("Command exited with code 3"), "{text}");
        assert!(!text.contains("never"));

        let passing = enabled(vec![check("*.py", "true")]);
        assert!(
            run_post_edit_checks(&passing, dir.path(), "it's here.py", None, &signal)
                .await
                .is_none()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_check_that_runs_too_long_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let config = PostEditChecksConfig {
            timeout_seconds: 1.0,
            ..enabled(vec![check("*.py", "sleep 30")])
        };
        let started = std::time::Instant::now();
        let text = run_post_edit_checks(
            &config,
            dir.path(),
            &dir.path().join("a.py").to_string_lossy(),
            None,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(text.to_lowercase().contains("timed out"), "{text}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    /// macOS keeps temporary folders behind a symlink (`/var` is `/private/var`). A file that
    /// does not exist yet must still count as inside a project reached through a symlink.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_file_in_a_project_reached_through_a_symlink_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let config = enabled(vec![check("*.py", "echo checked {file}; exit 1")]);
        let text = run_post_edit_checks(
            &config,
            &link,
            &link.join("new.py").to_string_lossy(),
            None,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(text.contains("checked new.py"), "{text}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_outside_the_project_is_not_checked() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let config = enabled(vec![check("*.py", "exit 1")]);
        let outside = dir.path().join("a.py");
        assert!(
            run_post_edit_checks(
                &config,
                &project,
                &outside.to_string_lossy(),
                None,
                &CancellationToken::new()
            )
            .await
            .is_none()
        );
    }
}
