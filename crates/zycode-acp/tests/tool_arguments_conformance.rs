//! `tests/conformance/tool_arguments/vectors.json` against `pi-rust` (plan section 6 item 1).
//!
//! The vectors hold what pydantic does in `pi-python` with the arguments of a tool call
//! (`Model.model_validate`, lax mode): the arguments that the hooks and the tool then get, or the
//! text of the error. Each case goes through `validate_arguments` of the tool as the agent loop
//! of `pi-rust` has it: the built-in, goal and web tools, wrapped as a turn wraps them for Auto.
//!
//! `scripts/gen_tool_argument_vectors.py` writes the file; the Python consumer is
//! `tests/conformance/tool_arguments/test_tool_arguments_conformance.py`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use zycode_acp::auto::{AutoOrdered, AutoSession};
use zycode_core::AgentTool;

fn vectors() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/tool_arguments/vectors.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// The tools of a turn of `pi-rust` without MCP servers.
fn tools() -> Vec<Arc<dyn AgentTool>> {
    let cwd = tempfile::tempdir().unwrap();
    let mut tools = zycode_tools::coding_tools(cwd.path());
    tools.extend(Arc::new(zycode_acp::goal::Goal::default()).tools());
    tools.extend(zycode_web::web_tools());
    AutoOrdered::wrap(tools, &Arc::new(AutoSession::new(None)))
}

fn tool<'a>(tools: &'a [Arc<dyn AgentTool>], name: &str) -> &'a Arc<dyn AgentTool> {
    tools
        .iter()
        .find(|tool| tool.name() == name)
        .unwrap_or_else(|| panic!("pi-rust has no tool {name}"))
}

#[test]
fn the_error_links_name_the_pydantic_of_the_vectors() {
    assert_eq!(
        vectors()["docs_version"],
        zycode_safety::pydantic::DOCS_VERSION
    );
}

#[test]
fn every_tool_of_pi_rust_has_vectors() {
    let vectors = vectors();
    let named: BTreeSet<&str> = vectors["tools"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let tools = tools();
    let ours: BTreeSet<&str> = tools.iter().map(|tool| tool.name()).collect();
    assert_eq!(named, ours);
}

#[test]
fn the_tools_check_their_arguments_as_pydantic_does() {
    let vectors = vectors();
    let tools = tools();
    let cases = vectors["cases"].as_array().unwrap();
    assert!(cases.len() > 500, "{} cases", cases.len());
    let mut failures = Vec::new();
    for case in cases {
        let tool = tool(&tools, case["tool"].as_str().unwrap());
        let got = tool.validate_arguments(case["arguments"].clone());
        let want = match case.get("result") {
            Some(result) => Ok(result.clone()),
            None => Err(case["error"].as_str().unwrap().to_string()),
        };
        // `Value` compares the numbers as numbers; the text of each is also compared, so
        // that `5` and `5.0` (an `int` and a `float` field) are not the same.
        if got.as_ref().map(Value::to_string) != want.as_ref().map(Value::to_string) {
            failures.push(format!(
                "{} {}\n  want {want:?}\n  got  {got:?}",
                case["tool"], case["arguments"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

#[test]
fn what_json_cannot_hold_is_an_error_in_pydantic_form() {
    let vectors = vectors();
    let tools = tools();
    let cases = vectors["not_representable"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let tool = tool(&tools, case["tool"].as_str().unwrap());
        let got = tool.validate_arguments(case["arguments"].clone());
        assert_eq!(
            got,
            Err(case["rust_error"].as_str().unwrap().to_string()),
            "{} (pi-python gets {})",
            case["arguments"],
            case["python"]
        );
    }
}
