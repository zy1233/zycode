//! The shared vectors of `tests/conformance/mcp/` (`vectors.json`), against `zycode-mcp`: the
//! servers that a client hands over, and the names the model sees.
//!
//! `exposure_env_vectors` are not checked: `pi-rust` has no `codemode` and no `tool_search`, so
//! an MCP tool always goes to the model directly, whatever `PI_MCP_EXPOSURE` says.

use std::path::PathBuf;

use serde_json::Value;
use zycode_mcp::client_mcp_servers;
use zycode_mcp::names::public_name;

fn vectors() -> Value {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/mcp/vectors.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn the_servers_of_the_client_are_handed_over_as_the_vectors_say() {
    let vectors = vectors();
    for vector in vectors["handover_vectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        let records = client_mcp_servers(Some(&vector["input"]));
        let expected = vector["expected"].as_array().unwrap();
        assert_eq!(records.len(), expected.len(), "{id}");
        for (record, want) in records.iter().zip(expected) {
            assert_eq!(record.name, want["name"].as_str().unwrap(), "{id}");
            assert_eq!(
                record.transport.as_str(),
                want["transport"].as_str().unwrap(),
                "{id}"
            );
            if let Some(command) = want.get("command") {
                assert_eq!(record.command, command.as_str().unwrap(), "{id}");
                let args: Vec<&str> = want["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap())
                    .collect();
                assert_eq!(record.args, args, "{id}");
            }
            if let Some(url) = want.get("url") {
                assert_eq!(record.url, url.as_str().unwrap(), "{id}");
            }
        }
    }
}

#[test]
fn tool_names_are_as_the_vectors_say() {
    let vectors = vectors();
    let mut taken = Vec::new();
    for vector in vectors["tool_naming_vectors"].as_array().unwrap() {
        let got = public_name(
            vector["server"].as_str().unwrap(),
            vector["tool"].as_str().unwrap(),
            &mut taken,
        );
        assert_eq!(got, vector["expected"].as_str().unwrap(), "{vector}");
    }
    // the same checks as the Python consumer: a second name gets a number, and 64 at most
    assert_eq!(
        public_name("github", "list_issues", &mut taken),
        "mcp__github__list_issues_2"
    );
    assert!(public_name(&"a".repeat(40), &"b".repeat(40), &mut taken).len() <= 64);
}
