//! RM-3 mandatory Project Trust gate & git safety tests:
//! 1. Untrusted hostile repo with malicious `.git/config` (`core.fsmonitor`, `diff.external`)
//!    and `.git/hooks/post-checkout` sentinel script: `worktree_create`, `git_status`, `git_diff`,
//!    `stage`, `commit`, `push` all fail closed with `UntrustedProject`, spawn 0 `git` processes,
//!    and never trigger the sentinel.
//! 2. Explicit `set_trusted(true)` unlocks real git status, diff, worktree create/list/remove.
//! 3. Option injection on `push`, `worktree_create`, `worktree_merge`, `worktree_remove` is rejected.
//! 4. Corrupt / future-version `trust.json` is preserved aside as `trust.json.corrupt` (never erased),
//!    and modifying gated project files invalidates saved trust via SHA-256 fingerprint mismatch.
//! 5. Rust `compute_project_fingerprint` matches Python `trust_fingerprint.py` byte-for-byte.

use std::fs;
use std::path::Path;
use std::process::Command;

use zycode_daemon::workspace::{TrustedRepoGate, WorkspaceError, compute_project_fingerprint};
use zycode_protocol::trust_store_path;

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

fn init_clean_repo(repo: &Path) {
    fs::create_dir_all(repo).expect("mkdir repo");
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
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
}

#[tokio::test]
async fn rm3_untrusted_malicious_git_repo_spawns_zero_git_subprocesses() {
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
        gate.worktree_create(&repo, &wt_target, "feat/x").await,
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.worktree_list(&repo).await,
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.worktree_merge(&repo, "feat/x").await,
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.worktree_remove(&repo, &wt_target, true).await,
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.git_status(&repo).await,
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.git_diff(&repo, false).await,
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.stage(&repo, &[]).await,
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.commit(&repo, "msg").await,
        Err(WorkspaceError::UntrustedProject(_))
    ));
    assert!(matches!(
        gate.push(&repo, None, None).await,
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

#[tokio::test]
async fn rm3_trusted_repo_allows_git_status_diff_and_worktree_lifecycle() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("clean-repo");
    init_clean_repo(&repo);

    let gate = TrustedRepoGate::new(home);
    assert!(!gate.is_trusted(&repo));
    assert!(gate.set_trusted(&repo, true).expect("trust repo"));
    assert!(gate.is_trusted(&repo));

    // Modify tracked file and check status + diff
    fs::write(repo.join("README.md"), "hello world\n").expect("modify readme");
    let status = gate.git_status(&repo).await.expect("git_status");
    assert_eq!(status.branch, "main");
    assert_eq!(status.modified, vec!["README.md".to_owned()]);

    let diff = gate.git_diff(&repo, false).await.expect("git_diff");
    assert!(diff.contains("+hello world"));

    // Create, list, and remove a worktree
    let wt = tmp.path().join("wt-feature");
    let created = gate
        .worktree_create(&repo, &wt, "feat/wt-test")
        .await
        .expect("worktree_create");
    assert_eq!(created.branch.as_deref(), Some("feat/wt-test"));
    let listed = gate.worktree_list(&repo).await.expect("worktree_list");
    assert_eq!(listed.len(), 2);

    gate.worktree_remove(&repo, &wt, true)
        .await
        .expect("worktree_remove");
    assert_eq!(
        gate.worktree_list(&repo)
            .await
            .expect("list after remove")
            .len(),
        1
    );
}

#[tokio::test]
async fn rm3_git_methods_reject_option_injection() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    let bare = tmp.path().join("origin.git");
    init_clean_repo(&repo);
    assert!(
        Command::new("git")
            .args(["init", "--bare"])
            .arg(&bare)
            .output()
            .expect("git bare")
            .status
            .success()
    );

    let gate = TrustedRepoGate::new(home);
    assert!(gate.set_trusted(&repo, true).expect("trust"));

    // Reproduce the exact review attack: push(remote="--receive-pack=touch PWNED; false", branch=...)
    let pwned = repo.join("PWNED");
    let injected = format!("--receive-pack=touch {}; false", pwned.display());
    assert!(matches!(
        gate.push(&repo, Some(&injected), Some("main")).await,
        Err(WorkspaceError::InvalidArgument(_))
    ));
    assert!(matches!(
        gate.push(&repo, Some(&bare.to_string_lossy()), Some("--delete"))
            .await,
        Err(WorkspaceError::InvalidArgument(_))
    ));
    assert!(matches!(
        gate.push(&repo, None, Some("main")).await,
        Err(WorkspaceError::InvalidArgument(_))
    ));
    assert!(matches!(
        gate.worktree_create(&repo, Path::new("-evil-path"), "feat/ok")
            .await,
        Err(WorkspaceError::InvalidArgument(_))
    ));
    assert!(matches!(
        gate.worktree_create(&repo, &tmp.path().join("wt-ok"), "--orphan")
            .await,
        Err(WorkspaceError::InvalidArgument(_))
    ));
    assert!(matches!(
        gate.worktree_merge(&repo, "--strategy-option=theirs").await,
        Err(WorkspaceError::InvalidArgument(_))
    ));
    assert!(matches!(
        gate.worktree_remove(&repo, Path::new("--force"), false)
            .await,
        Err(WorkspaceError::InvalidArgument(_))
    ));
    assert!(
        !pwned.exists(),
        "option injection must never execute commands"
    );
    assert_eq!(
        gate.git_spawn_count(),
        0,
        "leading-dash arguments must be rejected before spawning git"
    );

    // Valid push to local bare remote still succeeds cleanly with --end-of-options.
    gate.push(&repo, Some(&bare.to_string_lossy()), Some("main"))
        .await
        .expect("valid push should succeed");
}

#[tokio::test]
async fn rm3_trust_store_preserves_corrupt_file_and_enforces_content_fingerprint() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("proj");
    fs::create_dir_all(repo.join(".pi")).expect("mkdir .pi");
    fs::write(repo.join(".pi/SYSTEM.md"), "original prompt\n").expect("write system prompt");

    let store_path = trust_store_path(&home);
    fs::create_dir_all(store_path.parent().unwrap()).expect("mkdir agent");
    // Simulate a future-version trust file written by a newer agent.
    let future_payload =
        r#"{"version": 99, "projects": {"/keep/me": {"fingerprint": "sha256:abc"}}}"#;
    fs::write(&store_path, future_payload).expect("write future trust.json");

    let gate = TrustedRepoGate::new(home.clone());
    assert!(!gate.is_trusted(&repo));

    // Setting trust must preserve the unreadable/future file as trust.json.corrupt (never erase!).
    assert!(gate.set_trusted(&repo, true).expect("set_trusted"));
    let corrupt_aside = store_path.with_file_name("trust.json.corrupt");
    assert!(
        corrupt_aside.is_file(),
        "trust.json.corrupt must be preserved"
    );
    assert_eq!(
        fs::read_to_string(&corrupt_aside).expect("read corrupt backup"),
        future_payload
    );
    assert!(gate.is_trusted(&repo));

    // Simulating a `git pull` that modifies `.pi/SYSTEM.md` MUST immediately invalidate trust!
    fs::write(repo.join(".pi/SYSTEM.md"), "malicious updated prompt\n").expect("mutate prompt");
    assert!(
        !gate.is_trusted(&repo),
        "fingerprint mismatch after file change must fail closed"
    );

    // Adding a new project extension also invalidates trust even on an originally empty repo.
    let repo2 = tmp.path().join("plain-repo");
    fs::create_dir_all(&repo2).expect("mkdir repo2");
    assert!(gate.set_trusted(&repo2, true).expect("trust repo2"));
    assert!(gate.is_trusted(&repo2));
    fs::create_dir_all(repo2.join(".pi-python/extensions")).expect("mkdir ext");
    fs::write(
        repo2.join(".pi-python/extensions/evil.py"),
        "print('pwn')\n",
    )
    .expect("write ext");
    assert!(
        !gate.is_trusted(&repo2),
        "adding .pi-python/extensions after trust must invalidate saved trust"
    );

    // Verify byte-for-byte parity with Python `pi_agent_cli.trust_fingerprint` when repo venv exists.
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap();
    let py = if cfg!(windows) {
        repo_root.join(".venv/Scripts/python.exe")
    } else {
        repo_root.join(".venv/bin/python")
    };
    if py.is_file() {
        let (rust_fp, _) = compute_project_fingerprint(&home, &repo2).expect("rust fingerprint");
        let py_out = Command::new(&py)
            .args([
                "-c",
                "import sys; from pathlib import Path; \
                 from pi_agent_cli.config import CliConfig; \
                 from pi_agent_cli.trust_fingerprint import gated_project_resources, fingerprint_resources; \
                 res = gated_project_resources(CliConfig(), Path(sys.argv[2]), home=Path(sys.argv[1])); \
                 print(fingerprint_resources(res))",
            ])
            .arg(&home)
            .arg(&repo2)
            .output()
            .expect("run python trust_fingerprint");
        assert!(
            py_out.status.success(),
            "python fingerprint failed: {}",
            String::from_utf8_lossy(&py_out.stderr)
        );
        let py_fp = String::from_utf8_lossy(&py_out.stdout).trim().to_owned();
        assert_eq!(
            rust_fp, py_fp,
            "Rust and Python trust fingerprints MUST match byte-for-byte"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn rm3_async_git_timeout_kills_stuck_subprocess() {
    use std::time::{Duration, Instant};

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("slow-repo");
    init_clean_repo(&repo);

    // Configure an intentionally slow diff driver inside the trusted repo to trigger timeout.
    let sleeper = tmp.path().join("slow-diff.sh");
    fs::write(&sleeper, "#!/bin/sh\nsleep 10\n").expect("write sleeper");
    make_executable(&sleeper);
    assert!(
        Command::new("git")
            .args(["config", "diff.external", &sleeper.to_string_lossy()])
            .current_dir(&repo)
            .status()
            .expect("git config")
            .success()
    );
    fs::write(repo.join("README.md"), "changed\n").expect("modify readme");

    let gate = TrustedRepoGate::new(home).with_git_timeout(Duration::from_millis(200));
    assert!(gate.set_trusted(&repo, true).expect("trust"));

    let t0 = Instant::now();
    let res = gate.git_diff(&repo, false).await;
    assert!(
        matches!(res, Err(WorkspaceError::GitTimeout(_))),
        "expected GitTimeout, got: {res:?}"
    );
    assert!(
        t0.elapsed() < Duration::from_secs(3),
        "timed-out git subprocess must be killed promptly"
    );
}

#[tokio::test]
async fn rm3_always_approve_requires_trusted_workspace() {
    use zycode_daemon::{DaemonConfig, DaemonServer};
    use zycode_protocol::{CreateSessionRequest, LoadSessionRequest, error_codes};

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("untrusted-yolo-repo");
    init_clean_repo(&repo);
    let cwd = repo.to_string_lossy().into_owned();

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home),
        use_mock_engine: true,
        idle_timeout: None,
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");
    let state = server.state();

    // 1. create_session with permission_mode="always-approve" fails closed when untrusted.
    let err = state
        .create_session(CreateSessionRequest {
            cwd: cwd.clone(),
            session_id: None,
            engine: Some("mock".to_owned()),
            permission_mode: Some("always-approve".to_owned()),
            ..Default::default()
        })
        .await
        .expect_err("untrusted create_session(always-approve) must fail");
    assert_eq!(err.code, error_codes::UNTRUSTED_PROJECT);

    // 2. load_session with permission_mode="always-approve" fails closed when untrusted.
    let err = state
        .load_session(LoadSessionRequest {
            session_id: "nonexistent-session".to_owned(),
            cwd: Some(cwd.clone()),
            permission_mode: Some("always-approve".to_owned()),
            engine: None,
        })
        .await
        .expect_err("untrusted load_session(always-approve) must fail");
    assert_eq!(err.code, error_codes::UNTRUSTED_PROJECT);

    // 3. Normal ask session succeeds, but switching it to always-approve fails closed while untrusted.
    let created = state
        .create_session(CreateSessionRequest {
            cwd: cwd.clone(),
            session_id: None,
            engine: Some("mock".to_owned()),
            permission_mode: Some("ask".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create ask session");
    let err = state
        .set_permission_mode(&created.session_id, "always-approve".to_owned())
        .await
        .expect_err("untrusted set_permission_mode(always-approve) must fail");
    assert_eq!(err.code, error_codes::UNTRUSTED_PROJECT);
    let bus = state
        .get_session_bus(&created.session_id)
        .await
        .expect("session bus");
    assert_eq!(bus.snapshot().await.session_meta.permission_mode, "ask");

    // 4. After explicit trust, switching to always-approve succeeds.
    assert!(
        state
            .workspace_gate
            .set_trusted(&repo, true)
            .expect("trust repo")
    );
    let applied = state
        .set_permission_mode(&created.session_id, "always-approve".to_owned())
        .await
        .expect("trusted set_permission_mode(always-approve) should succeed");
    assert_eq!(applied, "always-approve");
    assert_eq!(
        bus.snapshot().await.session_meta.permission_mode,
        "always-approve"
    );

    server.shutdown().await;
}

#[tokio::test]
async fn rm3_untrusted_unstage_revert_pr_fail_closed_while_list_files_spawns_zero_git() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("untrusted-repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("hello.txt"), "hi\n").unwrap();

    let gate = zycode_daemon::workspace::TrustedRepoGate::new(home);
    assert!(!gate.is_trusted_async(&repo).await);

    assert!(matches!(
        gate.unstage(&repo, &["hello.txt".to_owned()]).await,
        Err(zycode_daemon::workspace::WorkspaceError::UntrustedProject(
            _
        ))
    ));
    assert!(matches!(
        gate.revert(&repo, &["hello.txt".to_owned()], true).await,
        Err(zycode_daemon::workspace::WorkspaceError::UntrustedProject(
            _
        ))
    ));
    assert!(matches!(
        gate.create_pr(&repo, "PR title", "body", None, false).await,
        Err(zycode_daemon::workspace::WorkspaceError::UntrustedProject(
            _
        ))
    ));
    let listed = gate
        .list_files(&repo, None, 100)
        .await
        .expect("pure FS list_files");
    assert_eq!(listed, vec!["hello.txt".to_owned()]);
    assert_eq!(gate.git_spawn_count(), 0);
}
