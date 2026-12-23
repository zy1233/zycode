//! `ask_user_question` over stdio: a client that announces `elicitation.form` gets the tool
//! and a form question; a client that does not never sees the tool (design
//! `docs/specs/2026-12-22-structured-questions.md`).

use serde_json::{Value, json};

mod support;
use support::*;

fn question_args() -> Value {
    json!({"questions": [{"question": "Which database?", "header": "Database", "options": [
        {"label": "SQLite", "description": "One file"},
        {"label": "Postgres", "description": "A server"},
    ]}]})
}

async fn run(capabilities: Value, answer: Option<Value>) -> (Client, Vec<Value>) {
    let (url, requests) = fake_model(vec![
        tool_call("ask_user_question", &question_args()),
        text_reply("done"),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client.elicitation_answer = answer;
    client
        .call(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": capabilities}),
        )
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let result = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "set it up"}]}),
        )
        .await;
    assert_eq!(result["result"]["stopReason"], "end_turn");
    let requests = requests.lock().unwrap().clone();
    (client, requests)
}

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_client_with_form_questions_gets_the_tool_and_the_answer_reaches_the_model() {
    let (client, requests) = run(
        json!({"elicitation": {"form": {}}}),
        Some(json!({"action": "accept", "content": {"q1": "Postgres"}})),
    )
    .await;
    assert!(tool_names(&requests[0]).contains(&"ask_user_question".to_string()));
    // The question went out as a form, with no permission question first (`ask` mode).
    let asked: Vec<&Value> = client
        .seen
        .iter()
        .filter(|m| m["method"] == "session/elicitation")
        .collect();
    assert_eq!(asked.len(), 1);
    let params = &asked[0]["params"];
    assert_eq!(params["mode"], "form");
    assert_eq!(params["message"], "Which database?");
    assert_eq!(
        params["requestedSchema"]["properties"]["q1"]["oneOf"][0]["const"],
        "SQLite"
    );
    assert!(
        !client
            .seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    // The model's next call has the answer as the tool result.
    let second = requests[1]["messages"].to_string();
    assert!(
        second.contains(r#"\"Which database?\" = \"Postgres\""#),
        "{second}"
    );
    // The result carries the answers as a facts block (X15).
    let last = client.updates("tool_call_update").last().cloned().unwrap();
    assert_eq!(
        last["_meta"]["pi/blocks"][0]["items"][0]["value"],
        "Postgres"
    );
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_client_without_form_questions_never_sees_the_tool() {
    let (client, requests) = run(json!({}), None).await;
    assert!(!tool_names(&requests[0]).contains(&"ask_user_question".to_string()));
    let system = requests[0]["messages"][0]["content"].to_string();
    assert!(!system.contains("ask_user_question"));
    assert_eq!(client.close().await, 0);
}
