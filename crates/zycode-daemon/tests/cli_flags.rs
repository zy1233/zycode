use std::process::Command;

#[test]
fn cli_help_and_version_exit_cleanly_without_touching_home() {
    let bin = env!("CARGO_BIN_EXE_zycode-daemon");
    for flag in ["--help", "-h"] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let output = Command::new(bin)
            .args(["--home", home.to_str().unwrap(), flag])
            .output()
            .expect("run zycode-daemon");
        assert!(
            output.status.success(),
            "{flag} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("USAGE:"),
            "expected USAGE in stdout: {stdout}"
        );
        assert!(
            stdout.contains("--home"),
            "expected --home in stdout: {stdout}"
        );
        assert!(
            stdout.contains("--help"),
            "expected --help in stdout: {stdout}"
        );
        assert!(
            !home.join("daemon").join("daemon.lock").exists(),
            "{flag} must not create daemon.lock"
        );
        assert!(
            !home.join("daemon").join("daemon.json").exists(),
            "{flag} must not create daemon.json"
        );
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let bad = Command::new(bin)
        .args(["--home", home.to_str().unwrap(), "--unknown-flag"])
        .output()
        .expect("run zycode-daemon");
    assert!(!bad.status.success(), "unknown flag must fail");
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        stderr.contains("unknown argument"),
        "expected error message on stderr: {stderr}"
    );
    assert!(!home.join("daemon").join("daemon.lock").exists());
}
