//! Invariants 9b to 9d: Auto fails closed. A fault in the rules (here a file system that fails
//! on every question) is an ASK `pipeline.internal_error`, never an ALLOW, for `decide` and for
//! the rules-only mode (`auto_rules.py`, `test_auto_rules.py`).

use std::sync::Arc;

use serde_json::json;
use zycode_safety::{AutoContext, FsProbe, Outcome, ToolCall, decide, decide_rules_only};

struct BrokenFs;

impl FsProbe for BrokenFs {
    fn realpath(&self, _: &str) -> String {
        panic!("disk gone (test)")
    }
    fn lexists(&self, _: &str) -> bool {
        panic!("disk gone (test)")
    }
    fn in_git_worktree(&self, _: &str) -> bool {
        panic!("disk gone (test)")
    }
}

fn call(name: &str, input: serde_json::Value) -> ToolCall {
    ToolCall {
        name: name.into(),
        input,
        annotations: None,
        builtin: true,
    }
}

#[test]
fn a_fault_in_the_rules_is_an_ask() {
    let root = std::env::temp_dir().join("zycode-auto-fail-closed");
    let path = |part: &str| root.join(part).to_string_lossy().into_owned();
    let mut ctx = AutoContext::new(&path("project"), &path("user"), &path("pi-home"), true);
    ctx.fs = Arc::new(BrokenFs);
    let calls = [
        call("bash", json!({"command": "echo hi > out.txt"})),
        call("bash", json!({"command": "ls"})),
        call("write", json!({"path": "out.txt", "content": "x"})),
        call(
            "edit",
            json!({"path": "out.txt", "oldText": "a", "newText": "b"}),
        ),
    ];
    for call in &calls {
        for decision in [decide(call, &ctx), decide_rules_only(call, &ctx)] {
            assert_eq!(
                (decision.outcome, decision.rule_id.as_str()),
                (Outcome::Ask, "pipeline.internal_error"),
                "{call:?}"
            );
        }
    }
}
