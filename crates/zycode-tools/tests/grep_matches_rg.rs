//! The in-process `grep` against ripgrep: for each case, the `grep` tool and
//! `rg --json --line-number --hidden ...` (the command `pi-python` runs) must find the same lines.
//! The order is not compared: ripgrep's order changes from run to run.
//!
//! Skipped when `rg` is not on `PATH`. This binary changes its working folder and `HOME`, so it
//! holds one test only.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::AgentTool;
use zycode_tools::GrepTool;

fn write(root: &Path, files: &[(&str, &[u8])]) {
    for (name, data) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
}

/// `relative path:line` for each match of `rg`.
fn rg_lines(root: &Path, args: &Value) -> BTreeSet<String> {
    let mut cmd = Command::new("rg");
    cmd.args(["--json", "--line-number", "--color=never", "--hidden"]);
    if args["ignoreCase"] == true {
        cmd.arg("--ignore-case");
    }
    if args["literal"] == true {
        cmd.arg("--fixed-strings");
    }
    if let Some(glob) = args["glob"].as_str() {
        cmd.args(["--glob", glob]);
    }
    let path = root.join(args["path"].as_str().unwrap_or("."));
    cmd.arg("--")
        .arg(args["pattern"].as_str().unwrap())
        .arg(&path);
    let out = cmd.output().unwrap();
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "rg failed for {args}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let base = if path.is_dir() {
        path.clone()
    } else {
        path.parent().unwrap().to_path_buf()
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["type"] == "match")
        .map(|e| {
            let file = e["data"]["path"]["text"].as_str().unwrap().to_string();
            let rel = Path::new(&file)
                .strip_prefix(&base)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            format!("{}:{}", rel.replace('\\', "/"), e["data"]["line_number"])
        })
        .collect()
}

/// `relative path:line` for each match of the `grep` tool.
async fn tool_lines(root: &Path, args: &Value) -> BTreeSet<String> {
    let tool = GrepTool {
        script: false,
        cwd: root.to_path_buf(),
    };
    let mut args = args.clone();
    args["limit"] = json!(100_000);
    let result = tool
        .execute("t", args, CancellationToken::new(), Arc::new(|_| {}))
        .await
        .unwrap();
    let text = result.content[0].as_text().unwrap().to_string();
    if text == "No matches found" {
        return BTreeSet::new();
    }
    text.lines()
        .take_while(|l| !l.is_empty())
        .map(|l| {
            let mut parts = l.splitn(3, ':');
            format!("{}:{}", parts.next().unwrap(), parts.next().unwrap())
        })
        .collect()
}

async fn same(root: &Path, args: Value) {
    let expected = rg_lines(root, &args);
    let got = tool_lines(root, &args).await;
    assert_eq!(got, expected, "case {args}");
}

#[tokio::test]
#[expect(
    clippy::disallowed_methods,
    reason = "rg and the tool get the same root, so they see the same form of it"
)]
async fn grep_finds_what_rg_finds() {
    if zycode_tools::process::which("rg").is_none() {
        eprintln!("skipped: rg is not on PATH");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // The global excludes file, for both: `$XDG_CONFIG_HOME/git/ignore`.
    write(
        home.path(),
        &[("config/git/ignore", b"global_ignored.txt\n")],
    );
    // SAFETY: this test binary holds one test, so no other thread reads the environment.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::set_var("XDG_CONFIG_HOME", home.path().join("config"));
    }
    std::env::set_current_dir(&root).unwrap();

    write(
        &root,
        &[
            // A folder with no repository: `.gitignore` and the global file do not apply.
            ("plain/.gitignore", b"not_by_git.txt\n"),
            ("plain/.ignore", b"by_ignore.txt\n/anchored.txt\n"),
            (
                "plain/.rgignore",
                b"by_rgignore.txt\n!by_ignore_but_back.txt\n",
            ),
            ("plain/not_by_git.txt", b"needle\n"),
            ("plain/by_ignore.txt", b"needle\n"),
            ("plain/by_rgignore.txt", b"needle\n"),
            ("plain/anchored.txt", b"needle\n"),
            ("plain/sub/anchored.txt", b"needle\n"),
            ("plain/global_ignored.txt", b"needle\n"),
            ("plain/.hidden", b"x\nneedle\n"),
            ("plain/.hdir/f.txt", b"needle\n"),
            ("plain/crlf.txt", b"a\r\nneedle\r\nNEEDLE\r\n"),
            ("plain/bin.dat", b"needle\0\n"),
            ("plain/latin1.txt", b"caf\xe9 needle\n"),
            ("plain/utf16.txt", b"\xff\xfen\0e\0e\0d\0l\0e\0\n\0"),
            ("plain/utf16be.txt", b"\xfe\xff\0n\0e\0e\0d\0l\0e\0\n"),
            ("plain/bom8.txt", b"\xef\xbb\xbfneedle\n"),
            ("plain/empty.txt", b""),
            ("plain/regex.txt", b"a.b(c\naxb(c\n"),
            ("plain/src/lib.rs", b"needle\n"),
            ("plain/src/deep/mod.rs", b"needle\n"),
            ("plain/docs/a.md", b"needle\n"),
            // A repository: `.gitignore`, nested `.gitignore`, `info/exclude`, the global file.
            ("repo/.git/info/exclude", b"by_exclude.txt\n"),
            ("repo/.git/HEAD", b"ref: refs/heads/main\n"),
            (
                "repo/.gitignore",
                b"*.log\n!keep.log\nbuild/\n/root_only.txt\n",
            ),
            ("repo/a.log", b"needle\n"),
            ("repo/keep.log", b"needle\n"),
            ("repo/build/out.txt", b"needle\n"),
            ("repo/root_only.txt", b"needle\n"),
            ("repo/sub/root_only.txt", b"needle\n"),
            ("repo/by_exclude.txt", b"needle\n"),
            ("repo/global_ignored.txt", b"needle\n"),
            ("repo/sub/.gitignore", b"!a.log\nlocal.txt\n"),
            ("repo/sub/a.log", b"needle\n"),
            ("repo/sub/local.txt", b"needle\n"),
            ("repo/sub/deeper/local.txt", b"needle\n"),
            ("repo/sub/deeper/ok.txt", b"needle\n"),
            // A repository inside the repository: the outer `.gitignore` stops at it.
            ("repo/inner/.git/HEAD", b"ref: refs/heads/main\n"),
            ("repo/inner/a.log", b"needle\n"),
            ("repo/inner/.gitignore", b"inner_only.txt\n"),
            ("repo/inner/inner_only.txt", b"needle\n"),
        ],
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("plain/src"), root.join("plain/link_dir")).unwrap();
        std::os::unix::fs::symlink(root.join("plain/crlf.txt"), root.join("plain/link.txt"))
            .unwrap();
    }

    // Not compared: a `.jj` folder (a repository for the `ignore` crate 0.4.35 and newer
    // ripgrep; rg 14.1 does not know it).
    for path in [
        "plain",
        "repo",
        "repo/sub",
        "repo/sub/deeper",
        "repo/inner",
        // Ignored by the `.gitignore` above it, but a path given is searched.
        "repo/build",
        ".",
    ] {
        same(&root, json!({"pattern": "needle", "path": path})).await;
        same(
            &root,
            json!({"pattern": "needle", "path": path, "ignoreCase": true}),
        )
        .await;
    }
    for glob in [
        "*.rs",
        "!*.txt",
        "plain/src/**/*.rs",
        "**/*.md",
        "*.{rs,md}",
        "src/*.rs",
    ] {
        same(
            &root,
            json!({"pattern": "needle", "path": "plain", "glob": glob}),
        )
        .await;
    }
    same(
        &root,
        json!({"pattern": "needle", "path": "repo", "glob": "*.log"}),
    )
    .await;
    same(
        &root,
        json!({"pattern": "a.b(", "path": "plain", "literal": true}),
    )
    .await;
    same(&root, json!({"pattern": "^needle$", "path": "plain"})).await;
    same(&root, json!({"pattern": "^needle", "path": "plain"})).await;
    same(&root, json!({"pattern": "café", "path": "plain"})).await;
    same(&root, json!({"pattern": "\\bneedle\\b", "path": "plain"})).await;
    same(&root, json!({"pattern": "", "path": "plain/sub"})).await;
    // A path that is a file: searched whatever the rules and the glob say.
    for file in [
        "plain/by_ignore.txt",
        "repo/a.log",
        "plain/bin.dat",
        "plain/crlf.txt",
    ] {
        same(
            &root,
            json!({"pattern": "needle", "path": file, "glob": "*.none"}),
        )
        .await;
    }
}
