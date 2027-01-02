//! `script_tools`: the coding tools as a program of the model gets them (code mode).

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::ToolResult;
use zycode_tools::{BashOptions, fs_tools::SCRIPT_MAX_BYTES, script_tools};

async fn call(cwd: &Path, name: &str, args: Value) -> Result<ToolResult, String> {
    let tools = script_tools(cwd, BashOptions::default());
    let tool = tools.iter().find(|tool| tool.name() == name).unwrap();
    tool.execute("1", args, CancellationToken::new(), Arc::new(|_| {}))
        .await
}

async fn text(cwd: &Path, name: &str, args: Value) -> String {
    let result = call(cwd, name, args).await.unwrap();
    result.content[0].as_text().unwrap().to_string()
}

#[tokio::test]
async fn read_gives_the_whole_text_and_no_notes() {
    let dir = tempfile::tempdir().unwrap();
    // More than the 2000 lines and the 50 KB that the model gets.
    let long = "0123456789012345678901234567890\n".repeat(5_000);
    std::fs::write(dir.path().join("long"), &long).unwrap();
    assert_eq!(
        text(dir.path(), "read", json!({"path": "long"})).await,
        long
    );

    std::fs::write(dir.path().join("f"), "a\nb\nc\nd\n").unwrap();
    let part = json!({"path": "f", "offset": 2, "limit": 2});
    assert_eq!(text(dir.path(), "read", part).await, "b\nc");
    let rest = json!({"path": "f", "offset": 3});
    assert_eq!(text(dir.path(), "read", rest).await, "c\nd\n");
    let beyond = json!({"path": "f", "offset": 9});
    let error = call(dir.path(), "read", beyond).await.unwrap_err();
    assert!(
        error.contains("beyond end of file (5 lines total)"),
        "{error}"
    );
}

#[tokio::test]
async fn a_text_that_is_too_long_is_an_error_and_not_a_part() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("big"),
        "x\n".repeat(SCRIPT_MAX_BYTES / 2 + 1),
    )
    .unwrap();
    let error = call(dir.path(), "read", json!({"path": "big"}))
        .await
        .unwrap_err();
    assert!(
        error.contains("1.0MB is the most") && error.contains("offset"),
        "{error}"
    );
    let part = json!({"path": "big", "limit": 3});
    assert_eq!(text(dir.path(), "read", part).await, "x\nx\nx");
}

#[tokio::test]
async fn listings_have_no_notes_and_say_when_they_are_cut() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..1_200 {
        std::fs::write(dir.path().join(format!("{i:05}.txt")), "needle\n").unwrap();
    }
    // More than the default limits for the model: 500, 1000 and 100.
    for (name, args) in [
        ("ls", json!({})),
        ("find", json!({"pattern": "*.txt"})),
        ("grep", json!({"pattern": "needle"})),
    ] {
        let got = text(dir.path(), name, args).await;
        assert_eq!(got.lines().count(), 1_200, "{name}");
        assert!(!got.contains('['), "{name}");
    }
    // A limit that the program gives is what it wants.
    let few = json!({"pattern": "needle", "limit": 2});
    assert_eq!(text(dir.path(), "grep", few).await.lines().count(), 2);
    // Nothing found is an empty text.
    for name in ["find", "grep"] {
        assert_eq!(
            text(dir.path(), name, json!({"pattern": "nothing-has-this"})).await,
            ""
        );
    }
    for i in 1_200..10_000 {
        std::fs::write(dir.path().join(format!("{i:05}.txt")), "needle\n").unwrap();
    }
    // The limit itself is not too many: nothing is left out.
    let all = [
        ("ls", json!({})),
        ("find", json!({"pattern": "*.txt"})),
        ("grep", json!({"pattern": "needle"})),
        ("grep", json!({"pattern": "needle", "path": "one"})),
    ];
    let one = tempfile::tempdir().unwrap();
    std::fs::write(one.path().join("one"), "needle\n".repeat(10_000)).unwrap();
    for (name, args) in &all {
        let cwd = if args["path"] == "one" { &one } else { &dir };
        let got = call(cwd.path(), name, args.clone()).await;
        let got = got.unwrap_or_else(|error| panic!("{name} {args}: {error}"));
        let lines = got.content[0].as_text().unwrap().lines().count();
        assert_eq!(lines, 10_000, "{name} {args}");
    }
    std::fs::write(dir.path().join("10000.txt"), "needle\n").unwrap();
    std::fs::write(one.path().join("one"), "needle\n".repeat(10_001)).unwrap();
    for (name, args) in all {
        let cwd = if args["path"] == "one" { &one } else { &dir };
        let error = call(cwd.path(), name, args).await.unwrap_err();
        assert!(error.contains("more than 10000"), "{name}: {error}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn bash_gives_its_output_and_its_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let run = async |command: &str| {
        call(dir.path(), "bash", json!({"command": command}))
            .await
            .unwrap()
            .details
    };
    assert_eq!(
        run("echo out; echo err >&2; exit 3").await,
        json!({"output": "out\nerr\n", "exit_code": 3, "truncated": false})
    );
    assert_eq!(
        run("true").await,
        json!({"output": "", "exit_code": 0, "truncated": false})
    );
    // More than the model gets, and all of it.
    let long = run("seq 1 20000").await;
    assert_eq!(long["output"].as_str().unwrap().lines().count(), 20_000);
    // Too long: the end, and a file with everything.
    let cut = run("yes 0123456789 | head -c 3000000").await;
    assert_eq!(cut["truncated"], true);
    assert!(cut["output"].as_str().unwrap().len() <= SCRIPT_MAX_BYTES);
    let path = cut["full_output_path"].as_str().unwrap();
    assert_eq!(std::fs::metadata(path).unwrap().len(), 3_000_000);
    std::fs::remove_file(path).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_that_is_stopped_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let args = json!({"command": "echo first; sleep 30", "timeout": 0.5});
    let error = call(dir.path(), "bash", args).await.unwrap_err();
    assert!(
        error.contains("first") && error.contains("timed out"),
        "{error}"
    );
}
