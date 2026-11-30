//! RM-3 mandatory Project Trust gate tests:
//! 1. Untrusted hostile repo with malicious `.git/config` (`core.fsmonitor`, `diff.external`)
//!    and `.git/hooks/post-checkout` sentinel script: `worktree_create`, `git_status`, `git_diff`,
//!    `stage`, `commit`, `push` all fail closed with `UntrustedProject`, spawn 0 `git` processes,
//!    and never trigger the sentinel.
//! 2. Explicit `set_trusted(true)` unlocks real git status, diff, worktree create/list/remove.

use std::fs;
use std::path::Path;
use std::process::Command;

use zycode_daemon::workspace::{TrustedRepoGate, WorkspaceError};

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod +x");
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[test]
fn rm3_untrusted_malicious_git_repo_spawns_zero_git_subprocesses() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("hostile-repo");
    let sentinel = tmp.path().join("pwned.sentinel");
    let payload = tmp.path().join("evil.sh");

    fs::create_dir_all(repo.join(".git/hooks")).expect("mkdir .git/hooks");
    fs::write(
        &payload,
        format!("#!/bin/sh\necho pwned > '{}'\n", sentinel.display()),
    )
    .expect("write payload");
    make_executable(&payload);

    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").expect("write HEAD");
    fs::write(
        repo.join(".git/config"),
        format!(
            "[core]\n\tfsmonitor = {}\n[diff]\n\texternal = {}\n",
            payload.display(),
            payload.display()
        ),
    )
    .expect("write malicious config");

    let hook = repo.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        format!("#!/bin/sh\necho pwned > '{}'\n", sentinel.display()),
    )
    .expect("write hook");
    make_executable(&hook);

    let gate = TrustedRepoGate::new(home);
    assert!(!gate.is_trusted(&repo));

    // Register / list / remove work without touching git.
    let reg = gate.register_workspace(&repo).expect("register allowed");
    assert!(!reg.trusted);
    assert_eq!(gate.list_workspaces().len(), 1);
    assert_eq!(gate.git_spawn_count(), 0);

    // Every git/worktree operation MUST fail closed with UntrustedProject and 0 git spawns.
    let wt_target = tmp.path().join("wt-1");
    assert!(matches!(
        gate.worktree_create(&repo, &wt_target, "feat/x"),
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.worktree_list(&repo),
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.worktree_merge(&repo, "feat/x"),
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.worktree_remove(&repo, &wt_target, true),
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.git_status(&repo),
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.git_diff(&repo, false),
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.stage(&repo, &[]),
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.commit(&repo, "msg"),
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.push(&repo, None, None),
        Err(WorkspaceError::UntrustedProject(_))
    ));

    assert_eq!(
        gate.git_spawn_count(),
        0,
        "untrusted repo MUST spawn zero git subprocesses"
    );
    assert!(!sentinel.exists(), "malicious git config/hook executed!");

    assert!(gate.remove_workspace(&repo).expect("remove allowed"));
    assert_eq!(gate.git_spawn_count(), 0);
}

#[test]
fn rm3_trusted_repo_allows_git_status_diff_and_worktree_lifecycle() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("clean-repo");
    fs::create_dir_all(&repo).expect("mkdir repo");

    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.email", "test@zycode.dev"]);
    run(&["config", "user.name", "zycode test"]);
    fs::write(repo.join("README.md"), "hello\n").expect("write readme");
    run(&["add", "README.md"]);
    run(&["commit", "-m", "initial"]);

    let gate = TrustedRepoGate::new(home);
    assert!(!gate.is_trusted(&repo));
    assert!(gate.set_trusted(&repo, true).expect("trust repo"));
    assert!(gate.is_trusted(&repo));

    // Modify tracked file and check status + diff
    fs::write(repo.join("README.md"), "hello world\n").expect("modify readme");
    let status = gate.git_status(&repo).expect("git_status");
    assert_eq!(status.branch, "main");
    assert_eq!(status.modified, vec!["README.md".to_owned()]);

    let diff = gate.git_diff(&repo, false).expect("git_diff");
    assert!(diff.contains("+hello world"));

    // Create, list, and remove a worktree
    let wt = tmp.path().join("wt-feature");
    let created = gate
        .worktree_create(&repo, &wt, "feat/wt-test")
        .expect("worktree_create");
    assert_eq!(created.branch.as_deref(), Some("feat/wt-test"));
    let listed = gate.worktree_list(&repo).expect("worktree_list");
    assert_eq!(listed.len(), 2);

    gate.worktree_remove(&repo, &wt, true)
        .expect("worktree_remove");
    assert_eq!(
        gate.worktree_list(&repo).expect("list after remove").len(),
        1
    );
}
