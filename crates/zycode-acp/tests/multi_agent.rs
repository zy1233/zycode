//! `task` and `advisor` of `pi-rust` over stdio, with a fake OpenAI-format model server: what
//! the sub-agent and the advisor send to the model, the permission questions, and the results.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

mod support;
use support::*;

/// One assistant message with these tool calls (name, arguments).
fn tool_calls(calls: &[(&str, Value)]) -> String {
    let deltas: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (name, args))| {
            json!({"index": index, "id": format!("call_{index}"), "function": {"name": name, "arguments": args.to_string()}})
        })
        .collect();
    sse(&[
        json!({"choices": [{"delta": {"tool_calls": deltas}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])
}

/// One prompt in a new session of `work`; every permission question is answered yes.
async fn run_prompt(
    bodies: Vec<String>,
    extra_toml: &str,
) -> (Client, tempfile::TempDir, Arc<Mutex<Vec<Value>>>) {
    let (url, requests) = fake_model(bodies).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    if !extra_toml.is_empty() {
        let path = home.path().join("agent.toml");
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str(extra_toml);
        std::fs::write(&path, text).unwrap();
    }
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(
        home.path(),
        json!({"outcome": "selected", "optionId": "allow-once"}),
    );
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let result = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}]}),
        )
        .await;
    assert_eq!(result["result"]["stopReason"], "end_turn");
    (client, home, requests)
}

fn questions(client: &Client) -> Vec<Value> {
    client
        .seen
        .iter()
        .filter(|m| m["method"] == "session/request_permission")
        .map(|m| m["params"]["toolCall"].clone())
        .collect()
}

/// Every string in `value`, in order.
fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|v| collect_strings(v, out)),
        Value::Object(map) => map.values().for_each(|v| collect_strings(v, out)),
        _ => {}
    }
}

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_task_runs_a_sub_agent_whose_calls_the_session_asks_about() {
    let (client, home, requests) = run_prompt(
        vec![
            tool_calls(&[(
                "task",
                json!({"description": "Write the note", "prompt": "Write note.txt with hi."}),
            )]),
            write_call("note.txt", "hi\n"),
            text_reply("I wrote note.txt."),
            text_reply("done"),
        ],
        "",
    )
    .await;
    let work = dunce::canonicalize(home.path().join("work")).unwrap();
    assert_eq!(
        std::fs::read_to_string(work.join("note.txt")).unwrap(),
        "hi\n"
    );

    // The session asks about `task`, then about the sub-agent's `write`, with where it runs.
    let asked = questions(&client);
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0]["title"], "task");
    assert_eq!(
        asked[1]["title"],
        format!("write (workflow sub-agent in {})", work.display())
    );
    assert!(
        asked[1]["toolCallId"]
            .as_str()
            .unwrap()
            .starts_with("subagent-"),
        "{}",
        asked[1]["toolCallId"]
    );

    // The client sees one tool call, `task`, with the sub-agent's answer.
    let starts = client.updates("tool_call");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["title"], "task Write the note");
    let last = client.updates("tool_call_update").pop().unwrap();
    assert_eq!(last["status"], "completed");
    assert!(last.to_string().contains("I wrote note.txt."), "{last}");

    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 4);
    // The session offers `task`, and its system prompt lists the definitions.
    assert!(tool_names(&requests[0]).contains(&"task".to_string()));
    let system = requests[0]["messages"][0]["content"].to_string();
    assert!(system.contains("Sub-agent definitions for the `agent` parameter of `task`"));
    // The sub-agent: the default system prompt, the job as its only user message, and the
    // coding tools without `task`.
    let sub = &requests[1];
    assert_eq!(
        sub["messages"][0]["content"].to_string(),
        "\"You are a helpful assistant.\""
    );
    assert!(
        sub["messages"][1]
            .to_string()
            .contains("Write note.txt with hi.")
    );
    assert_eq!(
        tool_names(sub),
        ["read", "bash", "edit", "write", "grep", "find", "ls"]
    );
    // The session's next request has the sub-agent's answer as the tool result.
    let result = requests[3]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(result["role"], "tool");
    assert!(result.to_string().contains("I wrote note.txt."), "{result}");
}

#[tokio::test]
async fn an_explore_task_has_only_the_tools_that_read() {
    let (client, _home, requests) = run_prompt(
        vec![
            tool_calls(&[(
                "task",
                json!({"description": "Look", "prompt": "List the files.", "agent": "explore"}),
            )]),
            text_reply("Nothing here."),
            text_reply("done"),
        ],
        "",
    )
    .await;
    assert_eq!(questions(&client).len(), 1);
    let requests = requests.lock().unwrap().clone();
    assert_eq!(tool_names(&requests[1]), ["read", "grep", "find", "ls"]);
    let last = client.updates("tool_call_update").pop().unwrap();
    assert!(last.to_string().contains("Nothing here."), "{last}");
}

#[tokio::test]
async fn the_advisor_is_off_until_the_config_names_a_model() {
    let (_client, _home, requests) = run_prompt(vec![text_reply("hello")], "").await;
    let requests = requests.lock().unwrap().clone();
    assert!(!tool_names(&requests[0]).contains(&"advisor".to_string()));
}

#[tokio::test]
async fn the_advisor_sees_the_conversation_as_text_and_the_turn_limit_holds() {
    let (client, _home, requests) = run_prompt(
        vec![
            tool_calls(&[
                ("advisor", json!({"question": "Is the plan right?"})),
                ("advisor", json!({"question": "And the second part?"})),
            ]),
            text_reply("The plan is right."),
            text_reply("done"),
        ],
        "[advisor]\nmodel = \"fake-model\"\nmax_calls_per_turn = 1\n",
    )
    .await;
    // No annotations: each call is a question in `ask` mode.
    let asked = questions(&client);
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|q| q["title"] == "advisor"));

    let requests = requests.lock().unwrap().clone();
    // One advisor call went out; the second one was refused by the limit.
    assert_eq!(requests.len(), 3);
    assert!(tool_names(&requests[0]).contains(&"advisor".to_string()));
    let advisor = &requests[1];
    assert!(tool_names(advisor).is_empty());
    let system = advisor["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("You are the advisor of a coding agent."));
    assert!(system.contains("<agent_system_prompt>"));
    let question = advisor["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string();
    assert!(question.contains("<advisor_question>"), "{question}");
    // The advisor call that runs is not in its own context; the other call of the same
    // message has no result yet, so it stays, marked "running" (not "ok").
    let mut strings = Vec::new();
    collect_strings(&advisor["messages"], &mut strings);
    let text = strings.join("\n");
    assert_eq!(text.matches("[Tool call: advisor(").count(), 1, "{text}");
    assert!(text.contains("[Tool result: advisor (running)]"), "{text}");
    assert!(!text.contains("(ok)]"), "{text}");
    // The tool results of the session: the answer, and the refusal.
    let results: Vec<String> = requests[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(Value::to_string)
        .collect();
    assert_eq!(results.len(), 2);
    let joined = results.join("\n");
    assert!(joined.contains("The plan is right."), "{joined}");
    assert!(
        joined.contains("this turn already has 1 advisor calls"),
        "{joined}"
    );
}
