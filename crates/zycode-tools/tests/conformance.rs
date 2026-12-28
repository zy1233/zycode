//! The Rust consumer of `tests/conformance/coding_tools/vectors.json`. It makes the same
//! checks as the Python consumer, `tests/conformance/coding_tools/test_coding_tools_conformance.py`,
//! also the ones that are written in that file and not in the vectors.
//!
//! A call goes the way the agent loop sends it: `prepare_arguments`, then the schema check
//! (the tool's `validate_arguments`, its pydantic model), then `execute`. An `Err` is what
//! the Python tool raises.
//!
//! Not on Windows: the `bash` checks. `pi-rust` does not find `bash.exe` there yet
//! (plan `docs/specs/2026-12-03-pi-rust-v1-plan.md` §6 item 7, M2.2).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::ToolRef;
use zycode_tools::{BashLimits, BashOptions, coding_tools, coding_tools_with_options};

fn vectors() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/coding_tools/vectors.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn tools(cwd: &Path) -> BTreeMap<String, ToolRef> {
    coding_tools(cwd)
        .into_iter()
        .map(|t| (t.name().to_string(), t))
        .collect()
}

async fn call(tool: &ToolRef, id: &str, args: Value) -> Result<String, String> {
    let args = tool.prepare_arguments(args);
    let args = tool.validate_arguments(args)?;
    let result = tool
        .execute(id, args, CancellationToken::new(), Arc::new(|_| {}))
        .await?;
    Ok(result
        .content
        .iter()
        .filter_map(|b| b.as_text())
        .collect::<Vec<_>>()
        .join(""))
}

#[test]
fn the_vectors_have_no_part_without_a_consumer() {
    let v = vectors();
    let top: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        top,
        BTreeSet::from(["version", "description", "annotations_matrix", "scenarios"]),
        "a new part of coding_tools/vectors.json needs a consumer here"
    );
    let scenarios: BTreeSet<&str> = v["scenarios"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        scenarios,
        BTreeSet::from([
            "read_offset_limit",
            "edit_crlf_preserved",
            "edit_ambiguous_rejected",
            "bash_time_limit"
        ]),
        "a new scenario of coding_tools/vectors.json needs a consumer here"
    );
}

#[test]
fn invariant8_tool_annotations_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let tools = tools(dir.path());
    let v = vectors();
    let matrix = v["annotations_matrix"].as_object().unwrap();
    let names: BTreeSet<&str> = tools.keys().map(String::as_str).collect();
    let expected: BTreeSet<&str> = matrix.keys().map(String::as_str).collect();
    assert_eq!(names, expected);
    for (name, want) in matrix {
        let annotations = tools[name].annotations();
        if want["declared"] == json!(true) {
            let a = annotations.unwrap_or_else(|| panic!("{name} must declare ToolAnnotations"));
            assert_eq!(
                a.read_only_hint,
                want["readOnlyHint"].as_bool(),
                "{name}: readOnlyHint"
            );
        } else {
            assert!(
                annotations.is_none(),
                "{name} must leave annotations unset (Invariant 8)"
            );
        }
    }
}

#[tokio::test]
async fn write_read_edit_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let tools = tools(root);
    let v = vectors();
    let scenarios = &v["scenarios"];

    // write creates nested parent directories with UTF-8 content
    let cfg = &scenarios["read_offset_limit"];
    let lines: Vec<&str> = cfg["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect();
    call(
        &tools["write"],
        "c1",
        json!({"path": "nested/hello.txt", "content": lines.join("\n") + "\n"}),
    )
    .await
    .unwrap();
    assert!(root.join("nested").join("hello.txt").is_file());

    // read with offset & limit
    let text = call(
        &tools["read"],
        "c2",
        json!({"path": "nested/hello.txt", "offset": cfg["offset"], "limit": cfg["limit"]}),
    )
    .await
    .unwrap();
    for needle in cfg["must_contain"].as_array().unwrap() {
        assert!(
            text.contains(needle.as_str().unwrap()),
            "{needle} in {text:?}"
        );
    }
    for needle in cfg["must_not_contain"].as_array().unwrap() {
        assert!(
            !text.contains(needle.as_str().unwrap()),
            "{needle} not in {text:?}"
        );
    }

    // read missing file raises
    assert!(
        call(&tools["read"], "c3", json!({"path": "does-not-exist.txt"}))
            .await
            .is_err()
    );

    // edit preserves CRLF line endings
    let crlf = &scenarios["edit_crlf_preserved"];
    let crlf_file = root.join("crlf.txt");
    std::fs::write(&crlf_file, crlf["initial"].as_str().unwrap()).unwrap();
    call(
        &tools["edit"],
        "c4",
        json!({"path": "crlf.txt", "edits": [{"oldText": crlf["oldText"], "newText": crlf["newText"]}]}),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(&crlf_file).unwrap(),
        crlf["expected"].as_str().unwrap().as_bytes()
    );

    // edit rejects ambiguous match
    let amb = &scenarios["edit_ambiguous_rejected"];
    std::fs::write(root.join("amb.txt"), amb["initial"].as_str().unwrap()).unwrap();
    assert!(
        call(
            &tools["edit"],
            "c5",
            json!({"path": "amb.txt", "edits": [{"oldText": amb["oldText"], "newText": amb["newText"]}]}),
        )
        .await
        .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(root.join("amb.txt")).unwrap(),
        amb["initial"].as_str().unwrap()
    );
}

/// `rg` on `PATH`, as Python's `shutil.which("rg")` finds it.
fn has_rg() -> bool {
    let exe = if cfg!(windows) { "rg.exe" } else { "rg" };
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(exe).is_file()))
}

#[tokio::test]
async fn grep_find_ls_and_ignore_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "ignored_dir/\nnode_modules/\n").unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src").join("main.py"), "needle_token = 42\n").unwrap();
    std::fs::create_dir(root.join("ignored_dir")).unwrap();
    std::fs::write(
        root.join("ignored_dir").join("secret.py"),
        "needle_token = 99\n",
    )
    .unwrap();
    std::fs::create_dir(root.join("node_modules")).unwrap();
    std::fs::write(
        root.join("node_modules").join("vendor.py"),
        "needle_token = 77\n",
    )
    .unwrap();
    let tools = tools(root);

    // grep prunes node_modules (both paths); .gitignore requires rg (grep.py §4.5)
    let grep = call(&tools["grep"], "g1", json!({"pattern": "needle_token"}))
        .await
        .unwrap();
    assert!(grep.contains("main.py"), "{grep}");
    assert!(!grep.contains("vendor.py"), "{grep}");
    if has_rg() {
        assert!(!grep.contains("secret.py"), "{grep}");
    }

    // find prunes the default ignored folders (node_modules, .git, __pycache__, ...)
    let find = call(&tools["find"], "f1", json!({"pattern": "*.py"}))
        .await
        .unwrap();
    assert!(find.contains("main.py"), "{find}");
    assert!(!find.contains("vendor.py"), "{find}");

    let ls = call(&tools["ls"], "l1", json!({"path": "."}))
        .await
        .unwrap();
    assert!(ls.contains("src/"), "{ls}");
}

#[cfg(unix)]
#[tokio::test]
async fn bash_exit_code_and_timeout_reaping() {
    let dir = tempfile::tempdir().unwrap();
    let tools = tools(dir.path());

    let ok = call(
        &tools["bash"],
        "b1",
        json!({"command": "echo conformance_ok"}),
    )
    .await
    .unwrap();
    assert!(ok.contains("conformance_ok"), "{ok}");

    let failed = call(&tools["bash"], "b2", json!({"command": "exit 7"}))
        .await
        .unwrap_err();
    assert!(failed.contains('7'), "{failed}");

    let started = std::time::Instant::now();
    let timed_out = call(
        &tools["bash"],
        "b3",
        json!({"command": "sleep 30", "timeout": 1}),
    )
    .await;
    assert!(timed_out.is_err(), "{timed_out:?}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(15),
        "the timeout must end the command, not wait for it"
    );
}

/// The `bash` tool with the limits of one case of `bash_time_limit`.
fn bash_with(cwd: &Path, case: &Value) -> ToolRef {
    let permission = case["permission"].as_f64();
    let options = BashOptions {
        limits_for_call: Some(Arc::new(move |_: &str| {
            permission.map(|seconds| BashLimits {
                timeout_seconds: Some(seconds),
                max_output_bytes: None,
            })
        })),
        default_timeout_seconds: case["default"].as_f64(),
        ..BashOptions::default()
    };
    coding_tools_with_options(cwd, options)
        .into_iter()
        .find(|t| t.name() == "bash")
        .unwrap()
}

/// Which limit stops a command that nothing else ends, and what the model is told.
#[test]
fn the_model_reads_the_default_time_limit() {
    let expected = &vectors()["scenarios"]["bash_time_limit"];
    let text = |tool: &ToolRef| tool.parameters()["properties"]["timeout"]["description"].clone();
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        text(&tools(dir.path())["bash"]),
        expected["timeout_parameter"]
    );
    let no_default = bash_with(dir.path(), &json!({"default": null}));
    assert_eq!(text(&no_default), expected["timeout_parameter_no_default"]);
}

#[cfg(unix)]
#[tokio::test]
async fn bash_time_limits() {
    let expected = &vectors()["scenarios"]["bash_time_limit"];
    let dir = tempfile::tempdir().unwrap();
    let args = |command: &str, case: &Value| {
        let mut args = json!({"command": command});
        if !case["model"].is_null() {
            args["timeout"] = case["model"].clone();
        }
        args
    };
    for case in expected["stopped_by"].as_array().unwrap() {
        let tool = bash_with(dir.path(), case);
        let stopped = call(&tool, "b1", args("sleep 30", case)).await;
        assert_eq!(
            stopped.unwrap_err(),
            case["error"].as_str().unwrap(),
            "{case}"
        );
    }
    for case in expected["not_stopped"].as_array().unwrap() {
        let tool = bash_with(dir.path(), case);
        let ended = call(&tool, "b2", args("sleep 0.6; echo done", case)).await;
        assert_eq!(ended.unwrap(), "done\n", "{case}");
    }
}
