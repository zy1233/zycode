//! `pi-rust` over stdio with a fake OpenAI-format server that asks for one tool call:
//! the permission question (Invariant 8), the tool's run, the updates, and the session file.

use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

mod support;
use support::*;

async fn run_one_write(
    permission: &str,
    answer: Value,
) -> (Client, tempfile::TempDir, Arc<Mutex<Vec<Value>>>) {
    let (url, requests) =
        fake_model(vec![write_call("out.txt", "hello\n"), text_reply("done")]).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, permission);
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(home.path(), answer);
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
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "write it"}]}),
        )
        .await;
    assert_eq!(result["result"]["stopReason"], "end_turn");
    (client, home, requests)
}

#[tokio::test]
async fn ask_mode_asks_then_runs_the_allowed_write() {
    let (client, home, requests) = run_one_write(
        "ask",
        json!({"outcome": "selected", "optionId": "allow-once"}),
    )
    .await;
    let work = home.path().join("work");
    assert_eq!(
        std::fs::read_to_string(work.join("out.txt")).unwrap(),
        "hello\n"
    );

    // The question came before the tool ran, with the call's input and the two options.
    let asked: Vec<&Value> = client
        .seen
        .iter()
        .filter(|m| m["method"] == "session/request_permission")
        .collect();
    assert_eq!(asked.len(), 1);
    let params = &asked[0]["params"];
    assert_eq!(params["toolCall"]["title"], "write");
    assert_eq!(params["toolCall"]["kind"], "edit");
    assert_eq!(params["toolCall"]["rawInput"]["path"], "out.txt");
    // X12: the tool's own name, on the question and on the tool call.
    assert_eq!(params["toolCall"]["_meta"]["pi/toolName"], "write");
    assert_eq!(params["options"][0]["optionId"], "allow-once");
    assert_eq!(params["options"][1]["optionId"], "reject-once");

    let starts = client.updates("tool_call");
    assert_eq!(starts[0]["title"], "write out.txt");
    assert_eq!(starts[0]["status"], "pending");
    assert_eq!(starts[0]["_meta"]["pi/toolName"], "write");
    let ends = client.updates("tool_call_update");
    let last = ends.last().unwrap();
    assert_eq!(last["status"], "completed");
    // The diff of a `write` has the text it wrote (no `oldText`), not its status message.
    assert_eq!(
        last["content"],
        json!([{"type": "diff", "path": "out.txt", "newText": "hello\n"}])
    );
    assert_eq!(
        client.updates("agent_message_chunk").last().unwrap()["content"]["text"],
        "done"
    );

    // The second model request carried the tool result, and the tools were offered.
    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    let tools: Vec<&str> = requests[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    // The built-in tools, then `fetch_url` (`pi-web-access`), then `task` (`advisor` is off: no
    // `[advisor]` model), and `codemode`. No goal tools before `/goal`, no `web_search` without a provider.
    assert_eq!(
        tools,
        [
            "read",
            "bash",
            "edit",
            "write",
            "grep",
            "find",
            "ls",
            "fetch_url",
            "enter_plan",
            "submit_plan",
            "task",
            "codemode"
        ]
    );
    let last_message = requests[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last_message["role"], "tool");
    assert_eq!(
        last_message["content"],
        "Successfully wrote 6 bytes to out.txt"
    );

    // The session file holds the turn: user, assistant (tool call), tool result, assistant.
    // (`sessions/` also holds `.locks/`, the folder of the single-writer locks.)
    let text = std::fs::read_to_string(session_file(home.path())).unwrap();
    let roles: Vec<String> = text
        .lines()
        .skip(1)
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["message"]["role"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(roles, ["user", "assistant", "toolResult", "assistant"]);
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_rejected_call_does_not_run() {
    let (client, home, _) = run_one_write(
        "ask",
        json!({"outcome": "selected", "optionId": "reject-once"}),
    )
    .await;
    assert!(!home.path().join("work/out.txt").exists());
    let last = client.updates("tool_call_update").last().unwrap().clone();
    assert_eq!(last["status"], "failed");
    // As in pi-python: a failed `write` wrote nothing, so it has its message and no diff.
    assert_eq!(
        last["content"],
        json!([{"type": "content", "content": {"type": "text", "text": "User denied permission"}}])
    );
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_cancelled_question_does_not_run_the_call() {
    let (client, home, _) = run_one_write("ask", json!({"outcome": "cancelled"})).await;
    assert!(!home.path().join("work/out.txt").exists());
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn always_approve_never_asks() {
    let (client, home, _) = run_one_write("always-approve", json!({"outcome": "cancelled"})).await;
    assert!(home.path().join("work/out.txt").exists());
    assert!(
        !client
            .seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_turn_with_no_model_says_what_to_do() {
    let home = tempfile::tempdir().unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let result = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "hi"}]}),
        )
        .await;
    assert_eq!(result["result"]["stopReason"], "end_turn");
    let text = client.updates("agent_message_chunk")[0]["content"]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        text.starts_with("Error: No model is set. Add a [model] table to "),
        "{text}"
    );
    assert_eq!(client.close().await, 0);
}

// `sleep` and process groups: POSIX only, as in the Python suite.
#[cfg(unix)]
#[tokio::test]
async fn cancel_ends_a_running_bash_call_as_cancelled() {
    let args = json!({"command": "sleep 30"}).to_string();
    let (url, _) = fake_model(vec![sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_b", "function": {"name": "bash", "arguments": args}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])])
    .await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "always-approve");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    client
        .send(
            json!({"jsonrpc": "2.0", "id": 99, "method": "session/prompt",
            "params": {"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]}}),
        )
        .await;
    // Wait until the bash call has started, then cancel.
    loop {
        let line = client.stdout.next_line().await.unwrap().unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["params"]["update"]["sessionUpdate"] == "tool_call" {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let started = std::time::Instant::now();
    client
        .send(
            json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}}),
        )
        .await;
    let response = loop {
        let line = tokio::time::timeout(Duration::from_secs(10), client.stdout.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["id"] == 99 {
            break message;
        }
    };
    assert_eq!(response["result"]["stopReason"], "cancelled");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(client.close().await, 0);
}

/// A whole tool turn with a provider other than OpenAI: what the second request carries.
async fn two_requests(provider: &str, first: String, second: String) -> Vec<Value> {
    let (url, requests) = fake_model(vec![first, second]).await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("agent.toml"),
        format!(
            "permission = \"always-approve\"\nthinking_level = \"high\"\n[model]\nprovider = \"{provider}\"\nid = \"m-1\"\nbase_url = \"{url}\"\napi_key_env = \"FAKE_KEY\"\n"
        ),
    )
    .unwrap();
    std::fs::write(home.path().join("a.txt"), "alpha\n").unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let result = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "read a.txt"}]}),
        )
        .await;
    assert_eq!(result["result"]["stopReason"], "end_turn");
    assert_eq!(
        client.updates("agent_thought_chunk")[0]["content"]["text"],
        "look"
    );
    assert_eq!(client.close().await, 0);
    requests.lock().unwrap().clone()
}

#[tokio::test]
async fn anthropic_turn_replays_signed_thinking_and_pairs_the_tool_result() {
    let events = |list: &[Value]| -> String {
        list.iter()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
            .collect()
    };
    let first = events(&[
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "look"}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "S1"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "read", "input": {}}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":\"a.txt\"}"}}),
        json!({"type": "content_block_stop", "index": 1}),
        json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}),
        json!({"type": "message_stop"}),
    ]);
    let second = events(&[
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "It says alpha."}}),
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
        json!({"type": "message_stop"}),
    ]);
    let requests = two_requests("anthropic", first, second).await;
    let messages = requests[1]["messages"].as_array().unwrap();
    // thinking_level = "high" and no `reasoning` setting: the model counts as one that thinks.
    assert_eq!(requests[1]["thinking"]["budget_tokens"], 20_000);
    assert_eq!(
        messages[1]["content"][0],
        json!({"type": "thinking", "thinking": "look", "signature": "S1"})
    );
    assert_eq!(messages[1]["content"][1]["id"], "toolu_1");
    let result = &messages[2]["content"][0];
    assert_eq!(result["type"], "tool_result");
    assert_eq!(result["tool_use_id"], "toolu_1");
    assert_eq!(result["content"], "alpha\n");
    // The breakpoint is the last user or tool-result message before the newest one.
    assert_eq!(
        messages[0]["content"][0]["cache_control"],
        json!({"type": "ephemeral"})
    );
}

#[tokio::test]
async fn gemini_turn_gives_the_signature_back_on_the_function_call() {
    let data =
        |list: &[Value]| -> String { list.iter().map(|e| format!("data: {e}\n\n")).collect() };
    let first = data(&[
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "look", "thought": true}]}}]}),
        json!({"candidates": [{"content": {"role": "model", "parts": [{"functionCall": {"name": "read", "args": {"path": "a.txt"}}, "thoughtSignature": "G1"}]}, "finishReason": "STOP"}]}),
    ]);
    let second = data(&[
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "It says alpha."}]}, "finishReason": "STOP"}]}),
    ]);
    let requests = two_requests("google_genai", first, second).await;
    assert_eq!(
        requests[0]["generationConfig"]["thinkingConfig"],
        json!({"includeThoughts": true, "thinkingLevel": "HIGH"})
    );
    let contents = requests[1]["contents"].as_array().unwrap();
    assert_eq!(contents[1]["role"], "model");
    assert_eq!(contents[1]["parts"][0]["functionCall"]["name"], "read");
    assert_eq!(contents[1]["parts"][0]["thoughtSignature"], "G1");
    assert_eq!(
        contents[2]["parts"][0],
        json!({"functionResponse": {"name": "read", "response": {"output": "alpha\n"}}})
    );
}

/// The entries of the one session file under `home`, after the header.
fn session_entries(home: &Path) -> Vec<Value> {
    let dir = home.join("sessions");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .unwrap();
    std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .skip(1)
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test]
async fn loading_a_session_while_its_turn_runs_waits_for_the_turn_to_end() {
    let args = json!({"command": "sleep 30"}).to_string();
    let (url, requests) = fake_model(vec![
        sse(&[
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_b", "function": {"name": "bash", "arguments": args}}]}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        ]),
        text_reply("after"),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "always-approve");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    client
        .send(
            json!({"jsonrpc": "2.0", "id": 99, "method": "session/prompt",
            "params": {"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]}}),
        )
        .await;
    loop {
        let line = client.stdout.next_line().await.unwrap().unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["params"]["update"]["sessionUpdate"] == "tool_call" {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    // The client opens the chat again while the bash call runs (VS Code does this on reload).
    let load = client
        .call(
            "session/load",
            json!({"sessionId": session, "cwd": home.path(), "mcpServers": []}),
        )
        .await;
    assert!(load.get("error").is_none(), "{load}");
    // The turn ended before the load answered, but its answer can come after the load's
    // (both requests write to stdout on their own).
    let prompt = loop {
        if let Some(found) = client.seen.iter().find(|m| m["id"] == 99) {
            break found.clone();
        }
        let line = tokio::time::timeout(Duration::from_secs(5), client.stdout.next_line())
            .await
            .expect("the cancelled turn answers")
            .unwrap()
            .unwrap();
        client.seen.push(serde_json::from_str(&line).unwrap());
    };
    assert_eq!(prompt["result"]["stopReason"], "cancelled");

    let next = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "go on"}]}),
        )
        .await;
    assert_eq!(next["result"]["stopReason"], "end_turn");

    // One chain: each entry's parent is the entry before it.
    let entries = session_entries(home.path());
    for pair in entries.windows(2) {
        assert_eq!(pair[1]["parentId"], pair[0]["id"], "{entries:#?}");
    }
    // The model sees the result of the cancelled call.
    let last = requests.lock().unwrap().last().cloned().unwrap();
    let tool = last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .cloned()
        .expect("the cancelled call's result is in the history");
    assert_eq!(tool["tool_call_id"], "call_b");
    assert_eq!(client.close().await, 0);
}

/// A model whose first answer is a `bash` call that runs for 30 s.
async fn slow_bash_model() -> (String, Arc<Mutex<Vec<Value>>>) {
    let args = json!({"command": "sleep 30"}).to_string();
    fake_model(vec![
        sse(&[
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_b", "function": {"name": "bash", "arguments": args}}]}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        ]),
        text_reply("after"),
    ])
    .await
}

#[tokio::test]
async fn a_cancel_in_the_same_write_as_its_prompt_stops_the_turn() {
    // The turn is registered before the next line is read, so the cancel finds it (Python
    // registers the turn before its first `await`).
    for run in 0..5 {
        let (url, _) = slow_bash_model().await;
        let home = tempfile::tempdir().unwrap();
        agent_toml(home.path(), &url, "always-approve");
        let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
        client
            .call("initialize", json!({"protocolVersion": 1}))
            .await;
        let new = client
            .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
            .await;
        let session = new["result"]["sessionId"].as_str().unwrap().to_string();
        let both = format!(
            "{}\n{}\n",
            json!({"jsonrpc": "2.0", "id": 99, "method": "session/prompt",
                "params": {"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]}}),
            json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}}),
        );
        client.stdin.write_all(both.as_bytes()).await.unwrap();
        let answer = loop {
            let line = tokio::time::timeout(Duration::from_secs(5), client.stdout.next_line())
                .await
                .unwrap_or_else(|_| panic!("run {run}: the cancel was lost"))
                .unwrap()
                .unwrap();
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == 99 {
                break message;
            }
        };
        assert_eq!(answer["result"]["stopReason"], "cancelled", "run {run}");
        assert_eq!(client.close().await, 0);
    }
}

#[tokio::test]
async fn a_line_that_is_not_utf8_does_not_end_the_session() {
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), "http://127.0.0.1:9/v1", "ask");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .stdin
        .write_all(b"\xff\xfe not utf-8\n")
        .await
        .unwrap();
    let init = client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    assert!(init.get("result").is_some(), "{init}");
    // The bad line was answered as a parse error with a null id.
    assert!(
        client
            .seen
            .iter()
            .any(|m| m["id"].is_null() && m["error"]["code"] == -32700)
    );
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_session_in_always_approve_lists_that_mode() {
    // Python's `_listed`: a client builds its menu from the list, so the current mode is in it.
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), "http://127.0.0.1:9/v1", "always-approve");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await;
    let result = &new["result"];
    assert_eq!(result["modes"]["currentModeId"], "always-approve");
    let ids: Vec<&str> = result["modes"]["availableModes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    // The modes a client can choose (`ask`, `auto`, `plan`), then the current one.
    assert_eq!(ids, ["ask", "auto", "plan", "always-approve"]);
    let option = result["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "mode")
        .unwrap();
    let values: Vec<&str> = option["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["value"].as_str().unwrap())
        .collect();
    assert_eq!(values, ["ask", "auto", "plan", "always-approve"]);
    // `session/set_mode` refuses a mode with Python's error data.
    let session = result["sessionId"].as_str().unwrap();
    let refused = client
        .call(
            "session/set_mode",
            json!({"sessionId": session, "modeId": "bogus"}),
        )
        .await;
    assert_eq!(
        refused["error"]["data"],
        json!({"modeId": "bogus", "reason": "unknown mode"})
    );
    assert_eq!(client.close().await, 0);
}

fn session_file(home: &Path) -> std::path::PathBuf {
    std::fs::read_dir(home.join("sessions"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .unwrap()
}

async fn prompt(client: &mut Client, session: &str, text: &str) -> Value {
    client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
        )
        .await
}

#[tokio::test]
async fn a_failed_session_write_ends_the_turn_with_an_error() {
    // cursor review #16: a write that fails is not only logged; the turn answers an error, as
    // in Python, and nothing is glued onto the file.
    let (url, requests) = fake_model(vec![text_reply("one"), text_reply("three")]).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    assert_eq!(
        prompt(&mut client, &session, "first").await["result"]["stopReason"],
        "end_turn"
    );
    // A write that was cut off: the file ends with an unfinished line.
    let path = session_file(home.path());
    let before = std::fs::read(&path).unwrap();
    let mut cut = before.clone();
    cut.extend_from_slice(b"{\"type\": \"mess");
    std::fs::write(&path, &cut).unwrap();
    let failed = prompt(&mut client, &session, "second").await;
    assert_eq!(failed["error"]["code"], -32603, "{failed}");
    let message = failed["error"]["data"]["details"].as_str().unwrap();
    assert!(message.contains("could not be saved"), "{message}");
    assert!(message.contains("unfinished line"), "{message}");
    assert_eq!(std::fs::read(&path).unwrap(), cut, "nothing is appended");
    // The error is the answer; no "Error: Operation aborted" chunk comes before it (finding 35b).
    let errors: Vec<Value> = client
        .updates("agent_message_chunk")
        .into_iter()
        .filter(|u| {
            u["content"]["text"]
                .as_str()
                .unwrap_or("")
                .starts_with("Error:")
        })
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    // With the cut-off line gone, the chat goes on from what is on disk.
    std::fs::write(&path, &before).unwrap();
    assert_eq!(
        prompt(&mut client, &session, "third").await["result"]["stopReason"],
        "end_turn"
    );
    let users: Vec<String> = session_entries(home.path())
        .iter()
        .filter(|e| e["type"] == "message" && e["message"]["role"] == "user")
        .map(|e| {
            e["message"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(users, ["first", "third"]);
    // The model never sees the message that was not saved (review finding 31, 5).
    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    let said = user_texts_of(&requests[1]);
    assert_eq!(said, ["first", "third"]);
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn pi_session_delete_ends_the_chat_and_deletes_its_file() {
    // Register item X1.
    let (url, _requests) = fake_model(vec![text_reply("one")]).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    prompt(&mut client, &session, "first").await;
    let path = session_file(home.path());
    let lock = zycode_lock_path(&path);
    assert!(lock.exists(), "a write took the lock");

    let blank = client
        .call("_pi/session/delete", json!({"sessionId": "  "}))
        .await;
    assert_eq!(blank["error"]["code"], -32602);
    assert_eq!(
        blank["error"]["data"],
        json!({"reason": "sessionId is required", "method": "pi/session/delete"})
    );

    let deleted = client
        .call("_pi/session/delete", json!({"session_id": session}))
        .await;
    assert_eq!(
        deleted["result"],
        json!({"sessionId": session, "deleted": true})
    );
    assert!(!path.exists());
    assert!(!lock.exists());
    // The chat is gone: no turn, no listing; a second delete is no error.
    let gone = prompt(&mut client, &session, "again").await;
    assert!(gone.get("error").is_some(), "{gone}");
    let listed = client
        .call("session/list", json!({"cwd": home.path()}))
        .await;
    assert_eq!(listed["result"]["sessions"], json!([]));
    let again = client
        .call("_pi/session/delete", json!({"sessionId": session}))
        .await;
    assert_eq!(again["result"]["deleted"], true);
    assert_eq!(client.close().await, 0);
}

fn zycode_lock_path(session_file: &Path) -> std::path::PathBuf {
    let name = format!(
        "{}.lock",
        session_file.file_name().unwrap().to_string_lossy()
    );
    session_file.parent().unwrap().join(".locks").join(name)
}

#[tokio::test]
async fn set_mode_accepts_the_mode_the_session_is_in() {
    // Python's `_select_mode`: a client that sends the current value back is not refused, also
    // for a mode that it could not choose itself.
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), "http://127.0.0.1:9/v1", "always-approve");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap();
    let same = client
        .call(
            "session/set_mode",
            json!({"sessionId": session, "modeId": "always-approve"}),
        )
        .await;
    assert!(same.get("result").is_some(), "{same}");
    let same = client
        .call(
            "session/set_config_option",
            json!({"sessionId": session, "configId": "mode", "value": "always-approve"}),
        )
        .await;
    assert!(same.get("result").is_some(), "{same}");
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn session_setup_tells_about_unused_settings_and_failed_mcp_servers_after_its_response() {
    // cursor review #20: the notes of `agent.toml` are not dropped without a word, and neither
    // is an MCP server of the client that does not start. They come after the response, when
    // the client knows the session, and they show no secret of a server.
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("agent.toml"),
        "thinking_level = \"bogus\"\n[model]\nprovider = \"openai\"\nmodel_id = \"m\"\nbase_url = \"http://127.0.0.1:9/v1\"\n",
    )
    .unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    // Nothing listens on port 9 of this machine.
    let servers = json!([
        {"name": "files", "command": "mcp-files-not-there", "args": ["--token", "secret-token"], "env": []},
        {"type": "http", "name": "web", "url": "http://127.0.0.1:9/mcp?key=secret-key", "headers": []}
    ]);
    let new = client
        .call(
            "session/new",
            json!({"cwd": home.path(), "mcpServers": servers}),
        )
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    // `model_id` was read: the model of the session is `m`, not the mock.
    let current = new["result"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "model")
        .map(|o| o["currentValue"].clone());
    assert_eq!(current, Some(json!("m")));
    let texts = texts_until(&mut client, &session, 3).await;
    let response_at = client
        .seen
        .iter()
        .position(|m| m.get("method").is_none() && m["result"]["sessionId"] == session)
        .unwrap();
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert!(texts.iter().all(|(i, _)| *i > response_at));
    let starts = |prefix: &str| texts.iter().filter(|(_, t)| t.starts_with(prefix)).count();
    assert_eq!(
        starts("Settings in agent.toml that are not used:\n- thinking_level in agent.toml must be"),
        1,
        "{texts:?}"
    );
    assert_eq!(
        starts(
            "MCP server \"files\" did not start: command not found: \"mcp-files-not-there\". Check that it is on PATH. Its tools are not available in this session. Log: "
        ),
        1,
        "{texts:?}"
    );
    assert_eq!(starts("MCP server \"web\" did not start: "), 1, "{texts:?}");
    assert!(
        !texts.iter().any(|(_, t)| t.contains("secret")),
        "{texts:?}"
    );

    // Once per session in this process, as Python: a `session/resume` of the same chat
    // (review finding 35a) sends no notice again. Nobody typed in it, so it has no file, and
    // the binding that is open stays (`_reopen_blank_session`): its servers told already.
    client.seen.clear();
    client
        .call(
            "session/resume",
            json!({"sessionId": session, "cwd": home.path(), "mcpServers": servers}),
        )
        .await;
    let texts = texts_within(&mut client, &session, 1, Duration::from_secs(1)).await;
    assert!(texts.is_empty(), "{texts:?}");
    assert_eq!(client.close().await, 0);
}

/// The texts the agent sent the user in `session`, with their places in `client.seen`, once
/// there are `count` of them (or after 20 seconds).
async fn texts_until(client: &mut Client, session: &str, count: usize) -> Vec<(usize, String)> {
    texts_within(client, session, count, Duration::from_secs(20)).await
}

/// [`texts_until`], with a time limit of its own.
async fn texts_within(
    client: &mut Client,
    session: &str,
    count: usize,
    within: Duration,
) -> Vec<(usize, String)> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        client.call("session/list", json!({})).await;
        let texts: Vec<(usize, String)> = client
            .seen
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m["method"] == "session/update"
                    && m["params"]["sessionId"] == session
                    && m["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
            })
            .map(|(i, m)| {
                (
                    i,
                    m["params"]["update"]["content"]["text"]
                        .as_str()
                        .unwrap()
                        .to_string(),
                )
            })
            .collect();
        if texts.len() >= count || tokio::time::Instant::now() > deadline {
            return texts;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The user texts of an OpenAI-format request body.
fn user_texts_of(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| match &m["content"] {
            Value::String(text) => text.clone(),
            other => other[0]["text"].as_str().unwrap_or_default().to_string(),
        })
        .collect()
}

/// The answer with `id`: one that `Client::call` has already read while it waited for its own
/// (the agent may answer a request sent with `send` first), or else the next lines until it
/// comes. An id given here is not one that `call` has used before.
async fn answer_of(client: &mut Client, id: i64, within: Duration) -> Value {
    if let Some(answer) = client
        .seen
        .iter()
        .find(|m| m.get("method").is_none() && m["id"] == id)
    {
        return answer.clone();
    }
    loop {
        let line = tokio::time::timeout(within, client.stdout.next_line())
            .await
            .unwrap_or_else(|_| panic!("no answer to {id} in {within:?}"))
            .unwrap()
            .unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        client.seen.push(message.clone());
        if message.get("method").is_none() && message["id"] == id {
            return message;
        }
    }
}

/// A chat with one finished turn; its file, and the client.
async fn chat_with_one_turn(
    home: &Path,
    bodies: Vec<String>,
    permission: &str,
) -> (Client, String, std::path::PathBuf, Arc<Mutex<Vec<Value>>>) {
    chat_with_one_turn_and_env(home, bodies, permission, &[]).await
}

/// [`chat_with_one_turn`], with more environment variables for the agent.
async fn chat_with_one_turn_and_env(
    home: &Path,
    bodies: Vec<String>,
    permission: &str,
    env: &[(&str, &str)],
) -> (Client, String, std::path::PathBuf, Arc<Mutex<Vec<Value>>>) {
    let (url, requests) = fake_model(bodies).await;
    agent_toml(home, &url, permission);
    let mut client = Client::spawn_with_env(home, json!({"outcome": "cancelled"}), env);
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": home, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let first = prompt(&mut client, &session, "first").await;
    assert_eq!(first["result"]["stopReason"], "end_turn", "{first}");
    let path = session_file(home);
    (client, session, path, requests)
}

#[cfg(unix)]
#[tokio::test]
async fn a_turn_holds_the_chat_lock_from_its_start_to_its_end() {
    // Review finding 31 (1). The test process is "another process" for the agent.
    use zycode_harness::file_lock::try_hold;
    let args = json!({"command": "sleep 30"}).to_string();
    let home = tempfile::tempdir().unwrap();
    let (mut client, session, path, _) = chat_with_one_turn(
        home.path(),
        vec![
            text_reply("one"),
            sse(&[
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_b", "function": {"name": "bash", "arguments": args}}]}}]}),
                json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
            ]),
        ],
        "always-approve",
    )
    .await;
    assert!(try_hold(&path).is_ok(), "free between turns");
    client
        .send(
            json!({"jsonrpc": "2.0", "id": 50, "method": "session/prompt",
            "params": {"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]}}),
        )
        .await;
    // Wait until the `bash` call runs: the turn is in its middle.
    loop {
        let line = tokio::time::timeout(Duration::from_secs(10), client.stdout.next_line())
            .await
            .expect("the call starts")
            .unwrap()
            .unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["params"]["update"]["sessionUpdate"] == "tool_call" {
            break;
        }
    }
    let busy = try_hold(&path).expect_err("the turn holds the chat");
    assert_eq!(
        busy.holder.as_ref().and_then(|h| h["pid"].as_u64()),
        client.child.id().map(u64::from)
    );
    client
        .send(
            json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}}),
        )
        .await;
    let answer = answer_of(&mut client, 50, Duration::from_secs(10)).await;
    assert_eq!(answer["result"]["stopReason"], "cancelled");
    assert!(try_hold(&path).is_ok(), "free after the turn");
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn what_another_process_wrote_reaches_the_model_and_the_client() {
    // Review finding 31 (2): the take-in rebuilds the model context and replays to the client.
    let home = tempfile::tempdir().unwrap();
    let (mut client, session, path, requests) = chat_with_one_turn(
        home.path(),
        vec![text_reply("one"), text_reply("two")],
        "ask",
    )
    .await;
    let mut elsewhere = zycode_harness::Session::open(&path).unwrap();
    elsewhere
        .append_message(&zycode_core::Message::User(zycode_core::UserMessage::text(
            "from the editor",
        )))
        .unwrap();
    drop(elsewhere);
    client.seen.clear();
    let second = prompt(&mut client, &session, "second").await;
    assert_eq!(second["result"]["stopReason"], "end_turn");
    let requests = requests.lock().unwrap().clone();
    assert_eq!(
        user_texts_of(&requests[1]),
        ["first", "from the editor", "second"]
    );
    let synced: Vec<&Value> = client
        .seen
        .iter()
        .filter(|m| m["params"]["update"]["_meta"]["pi/synced"] == true)
        .collect();
    assert_eq!(synced.len(), 1, "{:?}", client.seen);
    assert_eq!(synced[0]["params"]["update"]["_meta"]["isReplay"], true);
    assert_eq!(
        synced[0]["params"]["update"]["content"]["text"],
        "from the editor"
    );
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_config_change_that_waits_for_the_chat_lock_does_not_hold_up_other_requests() {
    // Review finding 29: the wait of the write (2 s) is async, and the reader goes on. With one
    // worker thread, a wait that blocks its thread would also stop the writer of the answers
    // (review finding 41, 7).
    use zycode_harness::file_lock::try_hold;
    let home = tempfile::tempdir().unwrap();
    let (mut client, session, path, _) = chat_with_one_turn_and_env(
        home.path(),
        vec![text_reply("one")],
        "ask",
        &[("TOKIO_WORKER_THREADS", "1")],
    )
    .await;
    let held = try_hold(&path).unwrap();
    let both = format!(
        "{}\n{}\n",
        json!({"jsonrpc": "2.0", "id": 60, "method": "session/set_config_option",
            "params": {"sessionId": session, "configId": "thinking_level", "value": "high"}}),
        json!({"jsonrpc": "2.0", "id": 61, "method": "session/list", "params": {}}),
    );
    let started = std::time::Instant::now();
    client.stdin.write_all(both.as_bytes()).await.unwrap();
    answer_of(&mut client, 61, Duration::from_secs(10)).await;
    let listed = started.elapsed();
    assert!(
        listed < Duration::from_millis(1000),
        "session/list waited {listed:?}"
    );
    let refused = answer_of(&mut client, 60, Duration::from_secs(10)).await;
    assert_eq!(
        refused["error"]["data"]["reason"], "session_in_use",
        "{refused}"
    );
    drop(held);
    let level = client
        .call(
            "session/set_config_option",
            json!({"sessionId": session, "configId": "thinking_level", "value": "high"}),
        )
        .await;
    assert!(level.get("result").is_some(), "{level}");
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_turn_waits_for_another_writer_that_lets_go_within_a_second() {
    // Review finding 41 (6): Python's turn waits `RUN_WAIT` (1 s) for the lock.
    use zycode_harness::file_lock::try_hold;
    let home = tempfile::tempdir().unwrap();
    let (mut client, session, path, requests) = chat_with_one_turn(
        home.path(),
        vec![text_reply("one"), text_reply("two")],
        "ask",
    )
    .await;
    let held = try_hold(&path).unwrap();
    let let_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        drop(held);
    });
    let second = prompt(&mut client, &session, "second").await;
    let_go.join().unwrap();
    assert_eq!(second["result"]["stopReason"], "end_turn", "{second}");
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_damaged_line_from_another_writer_stops_the_next_turn() {
    // Review findings 28 and 35c: the take-in checks each line; the answer says "read".
    let home = tempfile::tempdir().unwrap();
    let (mut client, session, path, requests) =
        chat_with_one_turn(home.path(), vec![text_reply("one")], "ask").await;
    let mut data = std::fs::read(&path).unwrap();
    data.extend_from_slice(b"{\"type\":\"message\",\"timestamp\":\"2026-12-04T00:00:00.000Z\"}\n");
    std::fs::write(&path, &data).unwrap();
    let failed = prompt(&mut client, &session, "second").await;
    let details = failed["error"]["data"]["details"]
        .as_str()
        .unwrap_or_default();
    assert!(
        details.starts_with("This chat could not be read: "),
        "{failed}"
    );
    assert!(details.contains("is missing entry id"), "{failed}");
    assert_eq!(std::fs::read(&path).unwrap(), data, "nothing is appended");
    assert_eq!(requests.lock().unwrap().len(), 1, "no model request");
    assert_eq!(client.close().await, 0);
}

/// The model requests of a [`project_session`].
type Requests = Arc<Mutex<Vec<Value>>>;

/// A project (a git repository, when `git` is there) with a prompt file of its own, and a
/// client that answers questions with `answer`: its session id after `session/new`.
async fn project_session(
    answer: Value,
    env: &[(&str, &str)],
) -> (
    Client,
    tempfile::TempDir,
    std::path::PathBuf,
    String,
    Requests,
) {
    let (url, requests) = fake_model(vec![text_reply("done"), text_reply("again")]).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    let work = home.path().join("work");
    std::fs::create_dir_all(work.join(".pi")).unwrap();
    std::fs::write(work.join(".pi/SYSTEM.md"), "project prompt\n").unwrap();
    let _ = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(&work)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let mut client = Client::spawn_with_env(home.path(), answer, env);
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    (client, home, work, session, requests)
}

/// The system prompt of a model request (OpenAI format).
fn system_prompt_of(request: &Value) -> String {
    request["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn has_git() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn agent_texts(client: &Client, session: &str) -> Vec<String> {
    client
        .seen
        .iter()
        .filter(|m| {
            m["method"] == "session/update"
                && m["params"]["sessionId"] == session
                && m["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        })
        .map(|m| {
            m["params"]["update"]["content"]["text"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn a_project_question_comes_after_the_response_and_a_yes_is_remembered() {
    // Invariant 9: the project's prompt file waits for trust. The question goes out after the
    // response of `session/new`, and the first prompt waits for the answer.
    let (mut client, home, work, session, requests) = project_session(
        json!({"outcome": "selected", "optionId": "trust-project"}),
        &[],
    )
    .await;
    let answer = prompt(&mut client, &session, "hi").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    let response_at = client
        .seen
        .iter()
        .position(|m| m.get("method").is_none() && m["result"]["sessionId"] == session)
        .unwrap();
    let explained_at = client
        .seen
        .iter()
        .position(|m| {
            m["params"]["update"]["content"]["text"]
                .as_str()
                .is_some_and(|t| t.starts_with("This project wants to load resources of its own."))
        })
        .expect("the explanation");
    let asked_at = client
        .seen
        .iter()
        .position(|m| m["method"] == "session/request_permission")
        .expect("the question");
    let first_reply_at = client
        .seen
        .iter()
        .position(|m| m["params"]["update"]["content"]["text"] == "done")
        .expect("the turn's text");
    assert!(response_at < explained_at && explained_at < asked_at && asked_at < first_reply_at);
    let question = &client.seen[asked_at]["params"];
    assert_eq!(question["sessionId"], session);
    assert_eq!(
        question["toolCall"]["title"],
        "loading this project's prompt files"
    );
    assert_eq!(question["options"][0]["optionId"], "dont-trust-project");
    assert_eq!(question["options"][1]["optionId"], "trust-project");
    // Trusted: no notice about left-out resources.
    assert!(
        !agent_texts(&client, &session)
            .iter()
            .any(|t| t.starts_with("Skipped project resources")),
    );
    let store: Value = serde_json::from_str(
        &std::fs::read_to_string(home.path().join("agent/trust.json")).unwrap(),
    )
    .unwrap();
    // The key is the real path as Python's `os.path.realpath` writes it: on Windows without
    // the `\\?\` prefix of `std::fs::canonicalize`.
    let key = dunce::canonicalize(&work).unwrap();
    let record = &store["projects"][key.to_str().unwrap()];
    assert!(
        record["fingerprint"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    assert_eq!(record["resources"], json!(["prompt: .pi/SYSTEM.md"]));
    // The project's prompt file is the system prompt now, and `git` ran for `<git_status>`.
    let system = system_prompt_of(&requests.lock().unwrap()[0]);
    assert!(system.starts_with("project prompt\n"), "{system}");
    if has_git() {
        assert!(system.contains("<git_status>\n"), "{system}");
    }

    // A second session in the same unchanged project is not asked again.
    client.seen.clear();
    let second = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let second = second["result"]["sessionId"].as_str().unwrap().to_string();
    let again = prompt(&mut client, &second, "hi").await;
    assert_eq!(again["result"]["stopReason"], "end_turn", "{again}");
    assert!(
        !client
            .seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    assert_eq!(client.close().await, 0);
}

/// Invariant 9: a yes is about the files that the question described. After it, the agent
/// checks the project again: files that changed while the question was open are not trusted,
/// and nothing is saved (`_ask_about_project`; in `pi-python` the test
/// `test_files_that_change_while_the_question_is_open_are_not_trusted`).
#[tokio::test]
async fn files_that_change_while_the_question_is_open_are_not_trusted() {
    let (mut client, home, work, session, requests) = project_session(
        json!({"outcome": "selected", "optionId": "trust-project"}),
        &[],
    )
    .await;
    let prompt_file = work.join(".pi/SYSTEM.md");
    client.before_answer = Some(Box::new(move |_| {
        std::fs::write(&prompt_file, "changed prompt\n").unwrap();
    }));
    let answer = prompt(&mut client, &session, "hi").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    let questions = client
        .seen
        .iter()
        .filter(|m| m["method"] == "session/request_permission")
        .count();
    assert_eq!(questions, 1);
    // Not trusted: neither the old nor the new prompt file, and no `git` for `<git_status>`.
    let system = system_prompt_of(&requests.lock().unwrap()[0]);
    assert!(
        !system.contains("project prompt") && !system.contains("changed prompt"),
        "{system}"
    );
    assert!(!system.contains("<git_status>"), "{system}");
    let notice = agent_texts(&client, &session)
        .into_iter()
        .find(|t| t.starts_with("Skipped project resources"))
        .expect("the notice");
    assert!(
        notice.contains(
            "this project's files changed while you were being asked, so your answer was not applied"
        ),
        "{notice}"
    );
    // Nothing is saved: the next session asks again.
    let store = std::fs::read_to_string(home.path().join("agent/trust.json")).unwrap_or_default();
    let key = dunce::canonicalize(&work).unwrap();
    assert!(
        !store.contains(&json!(key.to_str().unwrap()).to_string()),
        "{store}"
    );
    client.before_answer = None;
    client.seen.clear();
    let second = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let second = second["result"]["sessionId"].as_str().unwrap().to_string();
    prompt(&mut client, &second, "hi").await;
    assert!(
        client
            .seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_declined_project_runs_without_its_files_and_says_so() {
    let (mut client, home, work, session, requests) = project_session(
        json!({"outcome": "selected", "optionId": "dont-trust-project"}),
        &[],
    )
    .await;
    let answer = prompt(&mut client, &session, "hi").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    client.call("session/list", json!({})).await;
    let texts = agent_texts(&client, &session);
    let notice = texts
        .iter()
        .find(|t| t.starts_with("Skipped project resources ("))
        .unwrap_or_else(|| panic!("{texts:?}"));
    assert!(
        notice.contains(".pi/SYSTEM.md") || notice.contains(".pi\\SYSTEM.md"),
        "{notice}"
    );
    assert!(
        notice.contains("you chose not to trust this project"),
        "{notice}"
    );
    let posix = work.display().to_string().replace('\\', "/");
    assert!(
        notice.contains(&format!("add \"{posix}\" to `trusted_projects`")),
        "{notice}"
    );
    assert!(!home.path().join("agent/trust.json").exists());
    // Without trust: neither the project's prompt file nor `git` (whose `core.fsmonitor` in
    // the project's own `.git/config` could run a program).
    let system = system_prompt_of(&requests.lock().unwrap()[0]);
    assert!(
        system.starts_with("You are an expert coding assistant"),
        "{system}"
    );
    assert!(!system.contains("project prompt") && !system.contains("<git_status>"));
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn cancel_ends_a_prompt_that_waits_for_the_project_question() {
    let (mut client, _home, _work, session, _requests) =
        project_session(json!({"outcome": "cancelled"}), &[]).await;
    // The question is out and not answered: this client reads it but says nothing.
    client.next_id += 1;
    let id = client.next_id;
    client
        .send(json!({"jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": {"sessionId": session, "prompt": [{"type": "text", "text": "hi"}]}}))
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    client
        .send(
            json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}}),
        )
        .await;
    let answer = answer_of(&mut client, id, Duration::from_secs(10)).await;
    assert_eq!(answer["result"]["stopReason"], "cancelled", "{answer}");
    assert!(
        client
            .seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    // No model request was made: the turn never started.
    assert!(
        !agent_texts(&client, &session).iter().any(|t| t == "done"),
        "the turn ran"
    );
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn the_trust_override_asks_nothing() {
    let (mut client, _home, _work, session, requests) = project_session(
        json!({"outcome": "cancelled"}),
        &[("PI_TRUST_PROJECT_EXTENSIONS", "1")],
    )
    .await;
    let answer = prompt(&mut client, &session, "hi").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    assert!(
        !client
            .seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    assert!(system_prompt_of(&requests.lock().unwrap()[0]).starts_with("project prompt\n"));
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn python_extensions_alone_are_not_asked_about() {
    // pi-rust loads no Python extension: a question about them would change nothing here.
    let (url, _requests) = fake_model(vec![text_reply("done")]).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    let work = home.path().join("work");
    std::fs::create_dir_all(work.join(".pi-python/extensions")).unwrap();
    std::fs::write(work.join(".pi-python/extensions/ext.py"), "x = 1\n").unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let answer = prompt(&mut client, &session, "hi").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    assert!(
        !client
            .seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    assert!(
        agent_texts(&client, &session)
            .iter()
            .all(|t| !t.starts_with("Skipped"))
    );
    assert_eq!(client.close().await, 0);
}

fn reply_with_usage(text: &str, usage: Value) -> String {
    sse(&[
        json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}),
        json!({"choices": [], "usage": usage}),
    ])
}

/// A home with a model that has a window (when given) and one skill of the user's own.
fn usage_home(url: &str, window: Option<u64>) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let skills = home.path().join("myskills");
    std::fs::create_dir_all(skills.join("demo")).unwrap();
    std::fs::write(
        skills.join("demo/SKILL.md"),
        "---\nname: demo\ndescription: A demo skill\n---\nDo the demo.\n",
    )
    .unwrap();
    let window = window
        .map(|w| format!("context_window = {w}\n"))
        .unwrap_or_default();
    let skills = skills.to_str().unwrap().replace('\\', "/");
    std::fs::write(
        home.path().join("agent.toml"),
        format!(
            "permission = \"ask\"\n[model]\nprovider = \"openai\"\nid = \"fake-model\"\nbase_url = \"{url}\"\napi_key_env = \"FAKE_KEY\"\n{window}[skills]\npaths = [\"{skills}\"]\n[git]\nenabled = false\n"
        ),
    )
    .unwrap();
    std::fs::create_dir(home.path().join("work")).unwrap();
    home
}

/// The description of the built-in skill `correction-to-check` (rule U2).
fn correction_to_check_description() -> String {
    let (_, text) = zycode_acp::system_prompt::BUILTIN_SKILLS[0];
    text.lines()
        .find_map(|line| line.strip_prefix("description: "))
        .unwrap()
        .to_string()
}

/// `usage_update` after each turn and after a load, `usage` in the prompt's response, the
/// skills as commands, and a `/skill:` prompt that runs the skill and reads back as typed
/// (`context_usage.py`, `_advertise_commands`, `_expand_skill_command`).
#[tokio::test]
async fn usage_skills_and_commands_reach_the_client() {
    let (url, requests) = fake_model(vec![reply_with_usage(
        "done",
        json!({"prompt_tokens": 300, "completion_tokens": 20, "total_tokens": 320,
               "prompt_tokens_details": {"cached_tokens": 100}}),
    )])
    .await;
    let home = usage_home(&url, Some(1000));
    let work = home.path().join("work");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();

    let answer = prompt(&mut client, &session, "  /skill:demo  fix   it ").await;
    assert_eq!(
        answer["result"],
        json!({"stopReason": "end_turn", "usage": {
            "inputTokens": 300, "outputTokens": 20, "totalTokens": 320, "cachedReadTokens": 100,
        }})
    );
    // The command list went out after the response of `session/new`, before the prompt ran.
    assert_eq!(
        client.updates("available_commands_update"),
        vec![
            json!({"sessionUpdate": "available_commands_update", "availableCommands": [
                {"name": "auto-log", "description": "Show what Auto decided in this session",
                 "input": {"hint": "<args>"}},
                {"name": "mcp", "description": "Show the MCP servers of this session (/mcp reconnect <name> to reconnect)",
                 "input": {"hint": "<args>"}},
                {"name": "goal", "description": "Start goal-driven planning mode: /goal <description>",
                 "input": {"hint": "<args>"}},
                {"name": "web_search", "description": "Search the web for real-time information",
                 "input": {"hint": "<args>"}},
                {"name": "fetch_url", "description": "Fetch and read the contents of a URL",
                 "input": {"hint": "<args>"}},
                {"name": "swarm", "description": "Turn on swarm mode for this session: parallel workers and a verifier (more tokens and time)",
                 "input": {"hint": "<job> | on | off"}},
                {"name": "codemode", "description": zycode_acp::codemode::COMMAND_DESCRIPTION,
                 "input": {"hint": "status | on | only | off"}},
                {"name": "plan", "description": zycode_acp::plan::COMMAND_DESCRIPTION,
                 "input": {"hint": "<task> | on | off"}},
                {"name": "skill:correction-to-check", "description": correction_to_check_description(),
                 "input": {"hint": "<args>"}},
                {"name": "skill:demo", "description": "A demo skill", "input": {"hint": "<args>"}},
                {"name": "compact", "description": "Summarize older conversation turns to free context space",
                 "input": {"hint": "[instructions]"}},
            ]})
        ]
    );
    let commands_at = client
        .seen
        .iter()
        .position(|m| m["params"]["update"]["sessionUpdate"] == "available_commands_update")
        .unwrap();
    let new_at = client
        .seen
        .iter()
        .position(|m| m["result"]["sessionId"] == session.as_str())
        .unwrap();
    assert!(new_at < commands_at);
    assert_eq!(
        client.updates("usage_update"),
        vec![json!({"sessionUpdate": "usage_update", "used": 320, "size": 1000})]
    );
    // The model got the skill; the user's line is the readback.
    let sent = user_texts_of(&requests.lock().unwrap()[0]);
    // Both agents resolve the folders of `[skills]` (Python `Path.resolve()`): on macOS the
    // temporary folder `/var/...` is `/private/var/...`.
    let skill_dir = dunce::canonicalize(home.path().join("myskills/demo")).unwrap();
    let skill_dir = zycode_harness::skills::posix_path(&skill_dir);
    assert_eq!(
        sent.last().unwrap(),
        &format!(
            "Use skill `demo`.\nReferences are relative to {skill_dir}.\n\nDo the demo.\n\n\
             Additional instructions:\nfix   it"
        )
    );

    // A load shows the line as typed and the count of the saved history.
    client.seen.clear();
    client
        .call(
            "session/load",
            json!({"sessionId": session, "cwd": work, "mcpServers": []}),
        )
        .await;
    client.call("session/list", json!({})).await;
    let replayed: Vec<Value> = client
        .updates("user_message_chunk")
        .into_iter()
        .map(|u| u["content"]["text"].clone())
        .collect();
    assert_eq!(replayed, vec![json!("/skill:demo fix   it")]);
    assert_eq!(
        client.updates("usage_update"),
        vec![json!({"sessionUpdate": "usage_update", "used": 320, "size": 1000})]
    );
    let list = client.seen.last().unwrap().clone();
    assert_eq!(
        list["result"]["sessions"][0]["title"],
        json!("/skill:demo fix it")
    );
    assert_eq!(client.close().await, 0);
}

/// X13 `pi/session/context`: the agent announces it, and it gives every part of the context
/// with the skill in its own part, the turn's messages, the provider's count and the window
/// (`test_context_breakdown.py` of `pi-python`).
#[tokio::test]
async fn the_context_breakdown_reaches_the_client() {
    let (url, _requests) = fake_model(vec![reply_with_usage(
        "done",
        json!({"prompt_tokens": 300, "completion_tokens": 20, "total_tokens": 320}),
    )])
    .await;
    let home = usage_home(&url, Some(1000));
    let work = home.path().join("work");
    std::fs::write(work.join("AGENTS.md"), "be kind").unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    let init = client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    assert_eq!(
        init["result"]["_meta"]["pi/capabilities"]["contextBreakdown"],
        json!(true)
    );
    assert_eq!(
        init["result"]["_meta"]["pi/capabilities"]["progress"],
        json!(true)
    );
    assert_eq!(
        init["result"]["_meta"]["pi/capabilities"]["blocks"],
        json!(["facts", "table", "files", "checklist"])
    );
    assert_eq!(
        init["result"]["_meta"]["pi/capabilities"]["subagentStream"],
        json!(true)
    );
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let before = client
        .call("_pi/session/context", json!({"sessionId": session}))
        .await;
    let result = &before["result"];
    assert_eq!(result["estimator"], "chars/4");
    assert_eq!(result["size"], json!(1000));
    assert!(result.get("used").is_none());
    assert_eq!(result["prefixTokens"], result["estimatedTokens"]);
    let part = |r: &Value, kind: &str| {
        r["parts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["kind"] == kind)
            .cloned()
            .unwrap()
    };
    // The demo skill and the built-in `correction-to-check`.
    assert_eq!(part(result, "skills")["count"], json!(2));
    assert_eq!(part(result, "context_files")["count"], json!(1));
    assert!(part(result, "tool_definitions")["count"].as_u64().unwrap() >= 7);
    // Rule U3: the file with its size; 7 bytes is far below the default limit.
    let files = result["contextFiles"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0]["path"].as_str().unwrap().ends_with("AGENTS.md"));
    assert_eq!(files[0]["bytes"], json!(7));
    assert!(result.get("contextFilesHint").is_none());

    prompt(&mut client, &session, "q").await;
    let after = client
        .call("_pi/session/context", json!({"sessionId": session}))
        .await;
    let result = &after["result"];
    assert_eq!(result["used"], json!(320));
    assert_eq!(
        part(result, "user_messages"),
        json!({"kind": "user_messages", "tokens": 1, "count": 1, "method": "estimate"})
    );
    assert_eq!(
        part(result, "assistant_text"),
        json!({"kind": "assistant_text", "tokens": 1, "method": "estimate"})
    );
    // `fake-model` has no tokenizer, so every part is the estimate, and the answer says why.
    assert_eq!(
        result["counter"],
        json!({"method": "estimate", "note": "no_tokenizer"})
    );
    let refused = client.call("_pi/session/context", json!({})).await;
    assert!(refused.get("error").is_some());
    assert_eq!(client.close().await, 0);
}

fn offered(request: &Value) -> Vec<&str> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect()
}

fn system_text(request: &Value) -> String {
    request["messages"][0]["content"].to_string()
}

/// The number of tool definitions on the context card (X13).
async fn tools_on_the_card(client: &mut Client, session: &str) -> u64 {
    let answer = client
        .call("_pi/session/context", json!({"sessionId": session}))
        .await;
    answer["result"]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["kind"] == "tool_definitions")
        .unwrap()["count"]
        .as_u64()
        .unwrap()
}

/// The goal tools and their lines are in the requests from the first `/goal <text>` on. They stay
/// when the goal is complete, so that the start of the request (the provider's cache) does not
/// change again; the context card counts the same tools. A session that opens again has them
/// only when its goal is open (`TestWhenTheModelHasTheTools` of `pi-goal-x`).
#[tokio::test]
async fn the_goal_tools_come_with_the_first_goal_and_stay() {
    let (url, requests) = fake_model(vec![
        text_reply("Hi."),
        text_reply("Working."),
        text_reply("Open again."),
        tool_call("goal_complete", &json!({"summary": "did it"})),
        text_reply("After the goal."),
        text_reply("Opened after the goal."),
    ])
    .await;
    let home = usage_home(&url, None);
    let work = home.path().join("work");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    prompt(&mut client, &session, "Hello").await;
    let before = tools_on_the_card(&mut client, &session).await;
    // The usage line starts no goal.
    prompt(&mut client, &session, "/goal").await;
    assert_eq!(tools_on_the_card(&mut client, &session).await, before);
    prompt(&mut client, &session, "/goal Build X").await;
    assert_eq!(tools_on_the_card(&mut client, &session).await, before + 2);
    prompt(&mut client, &session, "go").await;
    assert_eq!(client.close().await, 0);

    // Another process: the goal is open, so its tools are there from the first request.
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let load = json!({"sessionId": session, "cwd": work, "mcpServers": []});
    client.call("session/load", load.clone()).await;
    for text in ["go on", "finish", "what else?"] {
        prompt(&mut client, &session, text).await;
    }
    assert_eq!(client.close().await, 0);

    // And a third one: the goal is complete.
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    client.call("session/load", load).await;
    prompt(&mut client, &session, "thanks").await;
    assert_eq!(client.close().await, 0);

    let requests = requests.lock().unwrap().clone();
    let has: Vec<(bool, bool)> = requests
        .iter()
        .map(|request| {
            let tools = offered(request);
            assert_eq!(
                tools.contains(&"goal_update"),
                tools.contains(&"goal_complete")
            );
            (
                tools.contains(&"goal_update"),
                system_text(request).contains("goal_update"),
            )
        })
        .collect();
    let (yes, no) = ((true, true), (false, false));
    assert_eq!(has, [no, yes, yes, yes, yes, no]);
}

/// `web_search` and its lines are in the requests only when a search provider is set up. Without
/// one, `/web_search` says how to set one up, with no model call; with one, the prompt goes to
/// the model as it is.
#[tokio::test]
async fn web_search_is_offered_only_with_a_search_provider() {
    for provider in [false, true] {
        let (url, requests) = fake_model(vec![text_reply("one"), text_reply("two")]).await;
        let home = usage_home(&url, None);
        if provider {
            // As a user sets it: a line of `local.env`.
            std::fs::write(home.path().join("local.env"), "BRAVE_API_KEY=test-key\n").unwrap();
        }
        let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
        client
            .call("initialize", json!({"protocolVersion": 1}))
            .await;
        let new = client
            .call(
                "session/new",
                json!({"cwd": home.path().join("work"), "mcpServers": []}),
            )
            .await;
        let session = new["result"]["sessionId"].as_str().unwrap().to_string();
        prompt(&mut client, &session, "/web_search rust news").await;
        prompt(&mut client, &session, "Hello").await;
        let said: Vec<Value> = client
            .updates("agent_message_chunk")
            .iter()
            .map(|update| update["content"]["text"].clone())
            .collect();
        assert_eq!(client.close().await, 0);
        let requests = requests.lock().unwrap().clone();
        let has: Vec<(bool, bool)> = requests
            .iter()
            .map(|request| {
                (
                    offered(request).contains(&"web_search"),
                    system_text(request).contains("web_search"),
                )
            })
            .collect();
        if provider {
            assert_eq!(has, [(true, true), (true, true)]);
            let first = requests[0]["messages"].as_array().unwrap().last().unwrap();
            assert!(
                first["content"]
                    .to_string()
                    .contains("/web_search rust news"),
                "{first}"
            );
        } else {
            assert_eq!(has, [(false, false)]);
            assert_eq!(said[0], zycode_web::search::NO_PROVIDER);
        }
        assert!(offered(&requests[0]).contains(&"fetch_url"));
    }
}

/// X13 with real counts: the tokenizer that the config names counts each part (here the tiny
/// tokenizer of the tests, put in the cache under the name of `qwen3`, with downloads off), a
/// provider with no count endpoint says so and keeps the local count, and an unknown `count`
/// is refused (`test_token_count.py` of `pi-python`).
#[tokio::test]
async fn the_context_breakdown_counts_with_the_tokenizer_of_the_model() {
    let home = usage_home("http://127.0.0.1:9/v1", Some(1000));
    let config = std::fs::read_to_string(home.path().join("agent.toml")).unwrap();
    std::fs::write(
        home.path().join("agent.toml"),
        config.replace("context_window", "tokenizer = \"qwen3\"\ncontext_window"),
    )
    .unwrap();
    let spec = zycode_acp::token_count::manifest().get("qwen3").unwrap();
    let cache = home.path().join("cache").join("tokenizers");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/tiny_tokenizer.json"),
        cache.join(spec.cache_name()),
    )
    .unwrap();
    let mut client = Client::spawn_with_env(
        home.path(),
        json!({"outcome": "cancelled"}),
        &[("ZYCODE_TOKENIZER_DOWNLOAD", "0")],
    );
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call(
            "session/new",
            json!({"cwd": home.path().join("work"), "mcpServers": []}),
        )
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();

    let local = client
        .call("_pi/session/context", json!({"sessionId": session}))
        .await;
    let result = &local["result"];
    assert_eq!(
        result["counter"],
        json!({"method": "tokenizer", "tokenizer": "qwen3"})
    );
    let rows = result["parts"].as_array().unwrap();
    assert!(rows.iter().all(|r| r["method"] == "tokenizer"), "{rows:?}");
    let sum: u64 = rows.iter().map(|r| r["tokens"].as_u64().unwrap()).sum();
    assert_eq!(result["estimatedTokens"], json!(sum));

    let provider = client
        .call(
            "_pi/session/context",
            json!({"sessionId": session, "count": "provider"}),
        )
        .await;
    assert_eq!(
        provider["result"]["counter"],
        json!({"method": "tokenizer", "tokenizer": "qwen3", "note": "provider_unsupported"})
    );
    assert_eq!(provider["result"]["parts"], result["parts"]);

    let refused = client
        .call(
            "_pi/session/context",
            json!({"sessionId": session, "count": "exact"}),
        )
        .await;
    assert_eq!(refused["error"]["code"], json!(-32602));
    assert_eq!(
        refused["error"]["data"]["reason"],
        json!("count must be \"local\" or \"provider\"")
    );
    assert_eq!(client.close().await, 0);
}

/// X13 `count: "provider"` on an Anthropic model asks `count_tokens`, part by part, by
/// difference from a base request; without `count` the agent asks nothing.
#[tokio::test]
async fn the_context_breakdown_asks_anthropic_when_the_client_asks() {
    // Each answer is 10 tokens more than the one before it.
    let answers: Vec<String> = (0..40)
        .map(|n| {
            let body = json!({"input_tokens": 10 + 10 * n}).to_string();
            format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
        })
        .collect();
    let (url, requests) = fake_model(answers).await;
    let base = url.trim_end_matches("/v1");
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("agent.toml"),
        format!(
            "permission = \"ask\"\n[model]\nprovider = \"anthropic\"\nid = \"claude-x\"\nbase_url = \"{base}\"\napi_key_env = \"FAKE_KEY\"\n[git]\nenabled = false\n"
        ),
    )
    .unwrap();
    std::fs::create_dir(home.path().join("work")).unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call(
            "session/new",
            json!({"cwd": home.path().join("work"), "mcpServers": []}),
        )
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();

    let local = client
        .call("_pi/session/context", json!({"sessionId": session}))
        .await;
    assert_eq!(
        local["result"]["counter"],
        json!({"method": "estimate", "note": "no_tokenizer"})
    );
    assert!(requests.lock().unwrap().is_empty());

    let provider = client
        .call(
            "_pi/session/context",
            json!({"sessionId": session, "count": "provider"}),
        )
        .await;
    let result = &provider["result"];
    assert_eq!(result["counter"], json!({"method": "provider"}));
    let rows = result["parts"].as_array().unwrap();
    assert!(rows.iter().all(|r| r["method"] == "provider"), "{rows:?}");
    let bodies = requests.lock().unwrap().clone();
    assert_eq!(
        bodies[0],
        json!({"model": "claude-x", "messages": [{"role": "user", "content": "."}]})
    );
    assert!(bodies.iter().all(|b| b["model"] == "claude-x"));
    assert!(bodies.iter().any(|b| b["tools"].is_array()));
    // The base request is asked once: each other request adds a part to it.
    assert_eq!(
        bodies
            .iter()
            .filter(|b| b.get("system").is_none() && b.get("tools").is_none())
            .count(),
        1
    );
    assert_eq!(client.close().await, 0);
}

/// A model with no window gets no `usage_update` (the agent does not guess a size); the
/// response still has the usage. A prompt that is not a known skill goes as typed.
#[tokio::test]
async fn no_window_no_usage_update() {
    let (url, requests) = fake_model(vec![reply_with_usage(
        "done",
        json!({"prompt_tokens": 50, "completion_tokens": 5}),
    )])
    .await;
    let home = usage_home(&url, None);
    let work = home.path().join("work");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let answer = prompt(&mut client, &session, "/skill:other do it").await;
    assert_eq!(
        answer["result"],
        json!({"stopReason": "end_turn", "usage": {
            "inputTokens": 50, "outputTokens": 5, "totalTokens": 55,
        }})
    );
    assert!(client.updates("usage_update").is_empty());
    let sent = user_texts_of(&requests.lock().unwrap()[0]);
    assert_eq!(sent.last().unwrap(), "/skill:other do it");
    assert_eq!(client.close().await, 0);
}

/// A write call whose reply carries `usage`.
fn write_call_with_usage(path: &str, content: &str, usage: Value) -> String {
    let args = json!({"path": path, "content": content}).to_string();
    sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_w", "function": {"name": "write", "arguments": args}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        json!({"choices": [], "usage": usage}),
    ])
}

/// `_maybe_auto_compact` at the end of a turn: a context near the window (2,000 tokens: the
/// limit is 2,000 − 500) is summarized by the model, a `compaction` entry keeps the last user
/// turn, the next turn of the same run sees the summary (`prepare_next_turn`), and the client
/// gets the corrected count.
#[tokio::test]
async fn a_full_context_is_compacted_at_the_end_of_a_turn() {
    let long_a = "A".repeat(3000);
    let long_b = "B".repeat(3000);
    let (url, requests) = fake_model(vec![
        reply_with_usage(
            "one",
            json!({"prompt_tokens": 790, "completion_tokens": 10}),
        ),
        write_call_with_usage(
            "out.txt",
            "x",
            json!({"prompt_tokens": 1580, "completion_tokens": 20}),
        ),
        text_reply("SUMMARY TEXT"),
        reply_with_usage("two", json!({"prompt_tokens": 600, "completion_tokens": 5})),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("agent.toml"),
        format!(
            "permission = \"always-approve\"\n[model]\nprovider = \"openai\"\nid = \"fake-model\"\nbase_url = \"{url}\"\napi_key_env = \"FAKE_KEY\"\ncontext_window = 2000\n[git]\nenabled = false\n"
        ),
    )
    .unwrap();
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();

    // 800 tokens: under the limit, nothing happens.
    prompt(&mut client, &session, &long_a).await;
    assert_eq!(requests.lock().unwrap().len(), 1);
    // 1,600 tokens and a tool result: over the limit.
    let answer = prompt(&mut client, &session, &long_b).await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    let seen = requests.lock().unwrap().clone();
    assert_eq!(seen.len(), 4, "turn, tool turn, summary, next turn");
    assert_eq!(
        system_prompt_of(&seen[2]),
        zycode_harness::compaction::COMPACTION_SYSTEM_PROMPT
    );
    let summarized = user_texts_of(&seen[2]).join("\n");
    // A user text goes in up to 2,000 characters, as in Python.
    assert!(
        summarized.contains(&format!("[User]: {}\n", &long_a[..2000])),
        "the old turn is summarized"
    );
    assert!(!summarized.contains("BBBB"), "the kept turn is not");
    // The turn after the tool call sees the summary and the kept turn, not the old turn.
    let next = user_texts_of(&seen[3]);
    assert_eq!(
        next[0],
        format!(
            "{}SUMMARY TEXT\n",
            zycode_harness::session::COMPACTION_SUMMARY_PREFIX
        )
    );
    assert_eq!(next[1], long_b);
    assert!(!next.contains(&long_a));

    let entries = session_entries(home.path());
    let compaction = entries
        .iter()
        .find(|e| e["type"] == "compaction")
        .expect("a compaction entry");
    let kept = entries
        .iter()
        .find(|e| e["type"] == "message" && e["message"]["content"][0]["text"] == long_b.as_str())
        .unwrap();
    assert_eq!(compaction["firstKeptEntryId"], kept["id"]);
    assert!(
        compaction["summary"]
            .as_str()
            .unwrap()
            .starts_with("SUMMARY TEXT")
    );
    assert!(compaction["tokensBefore"].as_u64().unwrap() > 1500);
    assert!(compaction.get("fromHook").is_none());

    // The counts: each turn's, then the estimate after the compaction, then the last turn's.
    let used: Vec<u64> = client
        .updates("usage_update")
        .iter()
        .map(|u| u["used"].as_u64().unwrap())
        .collect();
    assert_eq!(used.len(), 4, "{used:?}");
    assert_eq!(used[0], 800);
    assert!(used[1] > 1600, "{used:?}");
    assert!(used[2] < 1500, "{used:?}");
    assert_eq!(used[3], 605);
    assert_eq!(client.close().await, 0);
}

/// `/compact [instructions]` (PR #176 of `pi-python`): no turn runs and the prompt is not
/// written. An empty chat has nothing to compact (no model call); otherwise the model writes a
/// summary with the user's instructions, a `compaction` entry replaces the old part, the
/// client gets the count before and the summary, and the next prompt sees the summary. A
/// summary call that fails writes nothing and says why.
#[tokio::test]
async fn slash_compact_compacts_now() {
    let long_a = "A".repeat(3000);
    let long_b = "B".repeat(3000);
    let small =
        |text: &str| reply_with_usage(text, json!({"prompt_tokens": 100, "completion_tokens": 5}));
    let (url, requests) = fake_model(vec![
        small("one"),
        small("two"),
        text_reply("MANUAL SUMMARY"),
        small("three"),
        refused_call("no summary today"),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    // A window of 2,000 tokens: the last 666 tokens are kept as they are.
    std::fs::write(
        home.path().join("agent.toml"),
        format!(
            "permission = \"always-approve\"\n[model]\nprovider = \"openai\"\nid = \"fake-model\"\nbase_url = \"{url}\"\napi_key_env = \"FAKE_KEY\"\ncontext_window = 2000\n[git]\nenabled = false\n"
        ),
    )
    .unwrap();
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let said = |client: &Client| -> Vec<String> {
        client
            .updates("agent_message_chunk")
            .iter()
            .map(|u| u["content"]["text"].as_str().unwrap().to_string())
            .collect()
    };

    let answer = prompt(&mut client, &session, "/compact").await;
    assert_eq!(answer["result"], json!({"stopReason": "end_turn"}));
    assert_eq!(said(&client), ["Compaction failed: Nothing to compact"]);
    assert!(requests.lock().unwrap().is_empty(), "no model call");

    prompt(&mut client, &session, &long_a).await;
    prompt(&mut client, &session, &long_b).await;
    let counted = client.updates("usage_update").len();
    let answer = prompt(&mut client, &session, "  /COMPACT  keep the names\n").await;
    assert_eq!(answer["result"], json!({"stopReason": "end_turn"}));
    let seen = requests.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "two turns and the summary");
    assert_eq!(
        system_prompt_of(&seen[2]),
        zycode_harness::compaction::COMPACTION_SYSTEM_PROMPT
    );
    let summarized = user_texts_of(&seen[2]).join("\n");
    assert!(summarized.contains("keep the names"), "{summarized}");
    assert!(summarized.contains("AAAA") && !summarized.contains("BBBB"));
    let entries = session_entries(home.path());
    let compaction = entries
        .iter()
        .find(|e| e["type"] == "compaction")
        .expect("a compaction entry");
    let summary = compaction["summary"].as_str().unwrap();
    assert!(summary.starts_with("MANUAL SUMMARY"), "{summary}");
    assert_eq!(
        said(&client).last().unwrap(),
        &format!(
            "Compacted context ({} tokens before).\n\n{summary}",
            compaction["tokensBefore"]
        )
    );
    assert!(
        entries
            .iter()
            .all(|e| !e.to_string().to_lowercase().contains("/compact")),
        "the command is not written"
    );
    // The count falls to the estimate of what is left.
    let used = client.updates("usage_update");
    assert_eq!(used.len(), counted + 1);
    assert!(used[counted]["used"].as_u64().unwrap() < 1500, "{used:?}");

    // The next prompt sees the summary and the kept turn.
    prompt(&mut client, &session, "after").await;
    let next = user_texts_of(&requests.lock().unwrap()[3]);
    assert_eq!(
        next[0],
        format!(
            "{}{summary}\n",
            zycode_harness::session::COMPACTION_SUMMARY_PREFIX
        )
    );
    assert_eq!(next[1], long_b);

    // A summary call that fails: nothing written, and the user learns why.
    let before = session_entries(home.path()).len();
    let answer = prompt(&mut client, &session, "/compact").await;
    assert_eq!(answer["result"], json!({"stopReason": "end_turn"}));
    let last = said(&client).last().unwrap().clone();
    assert!(
        last.starts_with("Compaction failed: Summarization failed: ")
            && last.contains("no summary today"),
        "{last}"
    );
    assert_eq!(session_entries(home.path()).len(), before);
    assert_eq!(client.close().await, 0);
}

/// Read lines (or look at what came already) until a message that `what` accepts.
async fn wait_for(client: &mut Client, within: Duration, what: impl Fn(&Value) -> bool) -> Value {
    if let Some(found) = client.seen.iter().find(|m| what(m)) {
        return found.clone();
    }
    loop {
        let line = tokio::time::timeout(within, client.stdout.next_line())
            .await
            .unwrap_or_else(|_| panic!("the message did not come in {within:?}"))
            .unwrap()
            .unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        client.seen.push(message.clone());
        if what(&message) {
            return message;
        }
    }
}

/// The params of each notification `method` that came, in order.
fn notifications(client: &Client, method: &str) -> Vec<Value> {
    client
        .seen
        .iter()
        .filter(|m| m["method"] == method && m.get("id").is_none())
        .map(|m| m["params"].clone())
        .collect()
}

fn is_tool_call(message: &Value) -> bool {
    message["method"] == "session/update"
        && message["params"]["update"]["sessionUpdate"] == "tool_call"
}

/// A model whose first answer is a `bash` call of `command`, then the other `bodies`.
async fn bash_then(command: &str, bodies: Vec<String>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let args = json!({"command": command}).to_string();
    let mut all = vec![sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_b", "function": {"name": "bash", "arguments": args}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])];
    all.extend(bodies);
    fake_model(all).await
}

/// A client that opted into `/btw` (or not), with a new session in `home`.
async fn session_for(client: &mut Client, home: &Path, btw: bool) -> String {
    let caps = json!({"_meta": {"pi/capabilities": {"steer": true, "btw": btw}}});
    let init = client
        .call(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": caps}),
        )
        .await;
    let ours = &init["result"]["_meta"]["pi/capabilities"];
    assert_eq!(ours["steer"], true, "{init}");
    assert_eq!(ours["btw"], true, "{init}");
    let new = client
        .call("session/new", json!({"cwd": home, "mcpServers": []}))
        .await;
    new["result"]["sessionId"].as_str().unwrap().to_string()
}

/// Send `session/prompt` with `id` and do not wait for its answer.
async fn start_prompt(client: &mut Client, id: i64, session: &str, text: &str) {
    client
        .send(
            json!({"jsonrpc": "2.0", "id": id, "method": "session/prompt",
            "params": {"sessionId": session, "prompt": [{"type": "text", "text": text}]}}),
        )
        .await;
}

#[tokio::test]
async fn a_steer_reaches_the_model_at_the_next_turn_boundary() {
    let (url, requests) = bash_then("sleep 2", vec![text_reply("steered answer")]).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "always-approve");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    let session = session_for(&mut client, home.path(), false).await;
    start_prompt(&mut client, 99, &session, "go").await;
    wait_for(&mut client, Duration::from_secs(10), is_tool_call).await;

    let steer_text = "  also\nsay hi  ";
    let steer = client
        .call(
            "_pi/session/steer",
            json!({"sessionId": session, "steerId": "st-1",
                "prompt": [{"type": "text", "text": steer_text}]}),
        )
        .await;
    assert_eq!(
        steer["result"],
        json!({"sessionId": session, "steerId": "st-1", "queued": true, "queueLength": 1})
    );
    let answer = answer_of(&mut client, 99, Duration::from_secs(20)).await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");

    // The model gets the steer after the tool result, in the next call of the same prompt.
    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    let messages = requests[1]["messages"].as_array().unwrap();
    let n = messages.len();
    assert_eq!(messages[n - 2]["role"], "tool");
    assert_eq!(user_texts_of(&requests[1]).last().unwrap(), steer_text);

    // The queue as the client sees it: the steer waits, then the model takes it.
    assert_eq!(
        notifications(&client, "_pi/queue_update"),
        vec![
            json!({"sessionId": session, "steer": [{"steerId": "st-1", "preview": "also say hi"}],
                "clearedByAbort": false}),
            json!({"sessionId": session, "steer": [], "clearedByAbort": false}),
        ]
    );
    // The client shows the steer where it went in.
    let steered: Vec<Value> = client
        .updates("user_message_chunk")
        .into_iter()
        .filter(|u| u["_meta"]["pi/steered"] == true)
        .collect();
    assert_eq!(steered.len(), 1);
    assert_eq!(steered[0]["_meta"]["pi/steerId"], "st-1");
    assert_eq!(steered[0]["content"]["text"], steer_text);
    // The file has it, after the tool result.
    let entries = session_entries(home.path());
    let roles: Vec<&str> = entries
        .iter()
        .filter_map(|e| e["message"]["role"].as_str())
        .collect();
    assert_eq!(
        roles,
        ["user", "assistant", "toolResult", "user", "assistant"]
    );

    // After the prompt, a steer is a new prompt.
    let late = client
        .call(
            "_pi/session/steer",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "late"}]}),
        )
        .await;
    assert_eq!(late["result"]["queued"], false);
    assert_eq!(late["result"]["reason"], "idle");
    assert!(
        late["result"]["steerId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_cancel_drops_the_waiting_steers_and_says_which() {
    let (url, requests) = slow_bash_model().await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "always-approve");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    let session = session_for(&mut client, home.path(), false).await;
    start_prompt(&mut client, 99, &session, "go").await;
    wait_for(&mut client, Duration::from_secs(10), is_tool_call).await;
    let steer = client
        .call(
            "_pi/session/steer",
            json!({"sessionId": session, "steerId": "st-x",
                "prompt": [{"type": "text", "text": "never seen"}]}),
        )
        .await;
    assert_eq!(steer["result"]["queued"], true, "{steer}");
    client
        .send(json!({"jsonrpc": "2.0", "method": "session/cancel",
            "params": {"sessionId": session}}))
        .await;
    let answer = answer_of(&mut client, 99, Duration::from_secs(10)).await;
    assert_eq!(answer["result"]["stopReason"], "cancelled", "{answer}");
    wait_for(&mut client, Duration::from_secs(5), |m| {
        m["method"] == "_pi/queue_update" && m["params"]["clearedByAbort"] == true
    })
    .await;
    assert_eq!(
        notifications(&client, "_pi/queue_update"),
        vec![
            json!({"sessionId": session, "steer": [{"steerId": "st-x", "preview": "never seen"}],
                "clearedByAbort": false}),
            json!({"sessionId": session, "steer": [], "clearedByAbort": false}),
            json!({"sessionId": session, "steer": [], "clearedByAbort": true,
                "clearedSteerIds": ["st-x"]}),
        ]
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
    let file = std::fs::read_to_string(session_file(home.path())).unwrap();
    assert!(!file.contains("never seen"));
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn a_side_question_is_answered_while_a_turn_runs_and_is_not_written() {
    let side = sse(&[
        json!({"choices": [{"delta": {"content": "side "}}]}),
        json!({"choices": [{"delta": {"content": "answer"}, "finish_reason": "stop"}]}),
    ]);
    let (url, requests) = bash_then("sleep 3", vec![side, text_reply("after")]).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "always-approve");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    let session = session_for(&mut client, home.path(), true).await;
    // A client that opted in gets `/btw` in its commands.
    let commands = wait_for(&mut client, Duration::from_secs(5), |m| {
        m["params"]["update"]["sessionUpdate"] == "available_commands_update"
    })
    .await;
    let names: Vec<&str> = commands["params"]["update"]["availableCommands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(
        names,
        [
            "auto-log",
            "mcp",
            "goal",
            "web_search",
            "fetch_url",
            "swarm",
            "codemode",
            "plan",
            "skill:correction-to-check",
            "btw",
            "compact"
        ]
    );

    start_prompt(&mut client, 99, &session, "go").await;
    wait_for(&mut client, Duration::from_secs(10), is_tool_call).await;
    let btw = client
        .call(
            "_pi/session/btw",
            json!({"sessionId": session, "btwId": "b-1",
                "prompt": [{"type": "text", "text": "what is 2+2?"}]}),
        )
        .await;
    assert_eq!(
        btw["result"],
        json!({"sessionId": session, "btwId": "b-1", "stopReason": "end_turn", "error": null})
    );
    // The answer came while the turn still runs.
    assert!(!client.seen.iter().any(|m| m["id"] == 99));
    let updates = notifications(&client, "_pi/btw_update");
    let kinds: Vec<(&str, &str)> = updates
        .iter()
        .map(|u| (u["kind"].as_str().unwrap(), u["delta"].as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("text_delta", "side "),
            ("text_delta", "answer"),
            ("done", "")
        ]
    );
    assert_eq!(updates[2]["stopReason"], "end_turn");

    let answer = answer_of(&mut client, 99, Duration::from_secs(20)).await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 3);
    // The side call: the chat so far and the question, and no tools.
    let side_call = &requests[1];
    assert!(side_call["tools"].as_array().is_none_or(Vec::is_empty));
    let texts = user_texts_of(side_call);
    assert_eq!(texts[0], "go");
    assert!(texts.last().unwrap().contains("what is 2+2?"));
    // The main chat never sees it, and the file does not have it.
    assert!(!requests[2].to_string().contains("what is 2+2?"));
    let file = std::fs::read_to_string(session_file(home.path())).unwrap();
    assert!(!file.contains("what is 2+2?") && !file.contains("side answer"));
    assert_eq!(client.close().await, 0);
}

/// A model that takes each request and never answers.
async fn silent_model() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    url
}

#[tokio::test]
async fn side_questions_have_a_limit_and_btw_cancel_ends_one() {
    let url = silent_model().await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "always-approve");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    let session = session_for(&mut client, home.path(), true).await;
    let ask = |id: i64, btw: &str| {
        json!({"jsonrpc": "2.0", "id": id, "method": "_pi/session/btw",
            "params": {"sessionId": session, "btwId": btw,
                "prompt": [{"type": "text", "text": "slow?"}]}})
    };
    client.send(ask(50, "b-1")).await;
    client.send(ask(51, "b-2")).await;
    let reason = |answer: &Value| answer["error"]["data"]["reason"].clone();
    let third = client
        .call(
            "_pi/session/btw",
            json!({"sessionId": session, "btwId": "b-3",
                "prompt": [{"type": "text", "text": "and this?"}]}),
        )
        .await;
    assert_eq!(
        reason(&third),
        "too many concurrent btw requests",
        "{third}"
    );
    let again = client
        .call(
            "_pi/session/btw",
            json!({"sessionId": session, "btwId": "b-1",
                "prompt": [{"type": "text", "text": "again"}]}),
        )
        .await;
    assert_eq!(reason(&again), "btwId is already in flight", "{again}");
    let no_id = client
        .call(
            "_pi/session/btw",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "x"}]}),
        )
        .await;
    assert_eq!(reason(&no_id), "btwId is required", "{no_id}");

    for (id, btw) in [(50, "b-1"), (51, "b-2")] {
        let cancel = client
            .call(
                "_pi/session/btw_cancel",
                json!({"sessionId": session, "btwId": btw}),
            )
            .await;
        assert_eq!(
            cancel["result"],
            json!({"sessionId": session, "btwId": btw, "cancelled": true})
        );
        let answer = answer_of(&mut client, id, Duration::from_secs(5)).await;
        assert_eq!(
            answer["result"],
            json!({"sessionId": session, "btwId": btw, "stopReason": "cancelled", "error": null})
        );
    }
    // The slots are free again.
    client.send(ask(52, "b-4")).await;
    let cancel = client
        .call(
            "_pi/session/btw_cancel",
            json!({"sessionId": session, "btwId": "b-4"}),
        )
        .await;
    assert_eq!(cancel["result"]["cancelled"], true);
    let answer = answer_of(&mut client, 52, Duration::from_secs(5)).await;
    assert_eq!(answer["result"]["stopReason"], "cancelled", "{answer}");
    let done: Vec<Value> = notifications(&client, "_pi/btw_update")
        .into_iter()
        .filter(|u| u["kind"] == "done")
        .collect();
    assert_eq!(done.len(), 3);
    assert!(done.iter().all(|u| u["stopReason"] == "cancelled"));
    assert_eq!(client.close().await, 0);
}

// --- Auto (M2.4): the wiring of `AutoSession` into the agent ------------------------------------
//
// Auto protects the agent's own home folder, so these sessions work in a project folder that is
// not the home.

/// A home folder (with `agent.toml`: `permission`, the fake model, then `extra`) and a project.
fn auto_folders(
    url: &str,
    permission: &str,
    extra: &str,
) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let (home, project) = (tmp.path().join("home"), tmp.path().join("project"));
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&project).unwrap();
    agent_toml(&home, url, permission);
    let mut text = std::fs::read_to_string(home.join("agent.toml")).unwrap();
    text.push_str(extra);
    std::fs::write(home.join("agent.toml"), text).unwrap();
    (tmp, home, project)
}

async fn auto_session(client: &mut Client, project: &Path, meta: Value) -> String {
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call(
            "session/new",
            json!({"cwd": project, "mcpServers": [], "_meta": meta}),
        )
        .await;
    assert_eq!(new["result"]["modes"]["currentModeId"], "auto", "{new}");
    new["result"]["sessionId"].as_str().unwrap().to_string()
}

fn auto_records(home: &Path) -> Vec<Value> {
    session_entries(home)
        .into_iter()
        .filter(|e| e["type"] == "custom" && e["customType"] == "pi.auto_decision")
        .map(|e| e["data"].clone())
        .collect()
}

fn asked(client: &Client) -> Vec<Value> {
    client
        .seen
        .iter()
        .filter(|m| m["method"] == "session/request_permission")
        .cloned()
        .collect()
}

#[tokio::test]
async fn auto_from_the_config_runs_a_project_write_records_it_and_auto_log_reports_it() {
    let (url, requests) =
        fake_model(vec![write_call("out.txt", "hello\n"), text_reply("done")]).await;
    let (_tmp, home, project) = auto_folders(&url, "auto", "[auto]\nclassifier = \"rules\"\n");
    let target = project.join("out.txt");
    let mut client = Client::spawn(&home, json!({"outcome": "cancelled"}));
    let session = auto_session(&mut client, &project, json!({})).await;

    let answer = prompt(&mut client, &session, "write it").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    assert!(
        asked(&client).is_empty(),
        "a write in the project runs with no question"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello\n");
    // The entry message went out after the response: what Auto does, that the model step is
    // off, and what `permission = "auto"` in agent.toml means now.
    let texts = agent_texts(&client, &session);
    let entry = texts
        .iter()
        .find(|t| t.starts_with("Auto mode is on."))
        .expect("the entry message");
    assert!(
        entry.contains("A sandbox is the boundary, not Auto."),
        "{entry}"
    );
    assert!(
        entry.contains("classifier = \"rules\" in [auto]"),
        "{entry}"
    );
    assert!(
        entry.contains("permission = \"auto\" in agent.toml means this mode"),
        "{entry}"
    );

    // The decision is in the session file, without the content of the call.
    let records = auto_records(&home);
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert_eq!(record["tool_call_id"], "call_w");
    assert_eq!(record["tool"], "write");
    assert_eq!(record["outcome"], "allow");
    assert_eq!(record["by"], "rule");
    assert_eq!(record["classifier"], "rules");
    assert_eq!(record["policy"], "");
    assert_eq!(record["subagent"], false);
    assert!(!record.to_string().contains("hello"));

    // `/auto-log` answers from the records, with no model call, and the turn is in the chat.
    let log = prompt(&mut client, &session, "  /auto-log  ").await;
    assert_eq!(log["result"], json!({"stopReason": "end_turn"}));
    assert_eq!(
        requests.lock().unwrap().len(),
        2,
        "no model call for /auto-log"
    );
    let text = agent_texts(&client, &session).last().unwrap().clone();
    assert!(
        text.starts_with(
            "Auto decisions in this session: 1 (allowed 1, asked 0).\n\
             Decided by: rule 1, floor 0, model 0, error 0.\n\
             Model: off (classifier = \"rules\"). A command that the rules cannot prove asks you.\n\
             Last 1, oldest first:\n  allow write    "
        ),
        "{text}"
    );
    let entries = session_entries(&home);
    let messages: Vec<&Value> = entries.iter().filter(|e| e["type"] == "message").collect();
    let n = messages.len();
    assert_eq!(messages[n - 2]["message"]["role"], "user");
    assert_eq!(
        messages[n - 2]["message"]["content"][0]["text"],
        "  /auto-log  "
    );
    assert_eq!(messages[n - 1]["message"]["role"], "assistant");
    assert_eq!(messages[n - 1]["message"]["content"][0]["text"], text);
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn auto_runs_the_calls_of_one_message_one_by_one() {
    // Two writes in one message: in parallel, the second would be judged while the first
    // runs (`session.parallel_batch`, a question). One by one, both run with no question.
    let tmp_names = ["a.txt", "b.txt"];
    let calls: Vec<Value> = tmp_names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let args = json!({"path": name, "content": *name}).to_string();
            json!({"index": i, "id": format!("call_{i}"), "function": {"name": "write", "arguments": args}})
        })
        .collect();
    let body = sse(&[
        json!({"choices": [{"delta": {"tool_calls": calls}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let (url, _requests) = fake_model(vec![body, text_reply("done")]).await;
    let (_tmp, home, project) = auto_folders(&url, "ask", "[auto]\nclassifier = \"rules\"\n");
    let mut client = Client::spawn(&home, json!({"outcome": "cancelled"}));
    let session = auto_session(&mut client, &project, json!({"autoMode": true})).await;
    let answer = prompt(&mut client, &session, "write both").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    assert!(asked(&client).is_empty());
    for name in tmp_names {
        assert_eq!(std::fs::read_to_string(project.join(name)).unwrap(), name);
    }
    let records = auto_records(&home);
    let outcomes: Vec<(&str, &str)> = records
        .iter()
        .map(|r| {
            (
                r["tool_call_id"].as_str().unwrap(),
                r["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(outcomes, [("call_0", "allow"), ("call_1", "allow")]);
    // The entry message of a session that the client put in Auto has no hint about agent.toml.
    let texts = agent_texts(&client, &session);
    let entry = texts
        .iter()
        .find(|t| t.starts_with("Auto mode is on."))
        .unwrap();
    assert!(!entry.contains("agent.toml means this mode"), "{entry}");
    assert_eq!(client.close().await, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn a_bash_call_that_auto_allowed_stops_at_the_time_limit() {
    let (url, requests) = bash_then("sleep 30", vec![text_reply("done")]).await;
    let (_tmp, home, project) = auto_folders(
        &url,
        "ask",
        "[auto]\nclassifier = \"rules\"\nbash_timeout_seconds = 1\n",
    );
    let mut client = Client::spawn(&home, json!({"outcome": "cancelled"}));
    let session = auto_session(&mut client, &project, json!({"autoMode": true})).await;
    let started = std::time::Instant::now();
    let answer = prompt(&mut client, &session, "wait").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        asked(&client).is_empty(),
        "sleep only waits: Auto lets it run"
    );
    let second = requests.lock().unwrap()[1].to_string();
    assert!(second.contains("Command timed out after"), "{second}");
    assert_eq!(client.close().await, 0);
}

/// One Auto session with one call of the model (`name`, `arguments`) and the client refusing
/// every question: `extra` goes at the end of `agent.toml`, `env` to the agent, and `prepare`
/// makes files in the project first.
struct AutoRun {
    questions: Vec<Value>,
    records: Vec<Value>,
    requests: Vec<Value>,
    project: std::path::PathBuf,
    _tmp: tempfile::TempDir,
}

async fn auto_run(
    name: &str,
    arguments: Value,
    extra: &str,
    env: &[(&str, &str)],
    prepare: impl FnOnce(&Path),
) -> AutoRun {
    let call = sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_x", "function": {"name": name, "arguments": arguments.to_string()}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let (url, requests) = fake_model(vec![call, text_reply("done")]).await;
    let (tmp, home, project) = auto_folders(&url, "ask", extra);
    prepare(&project);
    let mut client = Client::spawn_with_env(&home, json!({"outcome": "cancelled"}), env);
    let session = auto_session(&mut client, &project, json!({"autoMode": true})).await;
    prompt(&mut client, &session, "go").await;
    let questions = asked(&client);
    assert_eq!(client.close().await, 0);
    let records = auto_records(&home);
    let requests = requests.lock().unwrap().clone();
    AutoRun {
        questions,
        records,
        requests,
        project,
        _tmp: tmp,
    }
}

impl AutoRun {
    /// The one call asked the user, with this rule; the question's title names the tool.
    fn asked_by(&self, tool: &str, rule_id: &str) {
        assert_eq!(self.records.len(), 1, "{:?}", self.records);
        let record = &self.records[0];
        assert_eq!(
            (record["outcome"].as_str(), record["rule_id"].as_str()),
            (Some("ask"), Some(rule_id)),
            "{record}"
        );
        assert_eq!(self.questions.len(), 1, "{:?}", self.questions);
        let title = self.questions[0]["params"]["toolCall"]["title"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(title.starts_with(&format!("{tool} (Auto: ")), "{title}");
    }
}

const RULES_ONLY: &str = "[auto]\nclassifier = \"rules\"\n";

/// Invariant 9: what `AutoSession` gives to the rules (`make_context`). The protected globs
/// of the agent (a CI workflow), those of the user (`[auto] protected`), and the files that a
/// project gates for trust (its folder of skills, here in a trusted project) ask; a plain file
/// of the project does not.
#[tokio::test]
async fn auto_protects_the_default_globs_the_users_globs_and_the_gated_files() {
    let write = |path: &str| json!({"path": path, "content": "x"});
    let plain = auto_run("write", write("ok.txt"), RULES_ONLY, &[], |_| {}).await;
    assert!(plain.questions.is_empty(), "{:?}", plain.questions);
    assert_eq!(plain.records[0]["outcome"], "allow");
    assert!(plain.project.join("ok.txt").exists());

    let workflow = auto_run(
        "write",
        write(".github/workflows/ci.yml"),
        RULES_ONLY,
        &[],
        |_| {},
    )
    .await;
    workflow.asked_by("write", "path.protected_glob");
    assert!(!workflow.project.join(".github/workflows/ci.yml").exists());

    let users = auto_run(
        "write",
        write("keys/a.secret"),
        &format!("{RULES_ONLY}protected = [\"*.secret\"]\n"),
        &[],
        |_| {},
    )
    .await;
    users.asked_by("write", "path.protected_glob");

    // A folder of skills that the project gives (`[skills] paths` relative to it): a resource
    // of the project that waits for trust, outside `.pi` (which the rules protect anyway).
    let gated = auto_run(
        "write",
        write("skills/demo/SKILL.md"),
        &format!("{RULES_ONLY}[skills]\npaths = [\"skills\"]\n"),
        &[("PI_TRUST_PROJECT_EXTENSIONS", "1")],
        |project| {
            let skill = project.join("skills/demo");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: demo\ndescription: d\n---\nbody\n",
            )
            .unwrap();
        },
    )
    .await;
    gated.asked_by("write", "path.gated_resource");
}

/// Invariant 9: in a project that is not trusted, a command that runs the project's code asks,
/// and the question says why (`project_trusted` of the rules comes from the session's trust).
#[tokio::test]
async fn auto_asks_before_it_runs_the_code_of_an_untrusted_project() {
    let run = auto_run(
        "bash",
        json!({"command": "cargo test"}),
        &format!("{RULES_ONLY}[extensions]\ndefault_project_trust = \"never\"\n"),
        &[],
        |project| {
            std::fs::create_dir_all(project.join(".pi")).unwrap();
            std::fs::write(project.join(".pi/SYSTEM.md"), "project prompt\n").unwrap();
        },
    )
    .await;
    run.asked_by("bash", "bash.untrusted_project_code");
    let title = run.questions[0]["params"]["toolCall"]["title"]
        .as_str()
        .unwrap();
    assert!(
        title.contains("runs code of an untrusted project"),
        "{title}"
    );
}

/// Invariants 9b and 9d: the checks of the session. A relative entry in `PATH`, or a value
/// of `[auto]` that Auto cannot work with, makes every call ask (`session.check_failed`), also
/// a write that would run.
#[tokio::test]
async fn a_session_check_that_fails_makes_every_call_ask() {
    let write = json!({"path": "ok.txt", "content": "x"});
    let bad_table = auto_run(
        "write",
        write.clone(),
        &format!("{RULES_ONLY}protected = \"*.pem\"\n"),
        &[],
        |_| {},
    )
    .await;
    bad_table.asked_by("write", "session.check_failed");
    assert!(!bad_table.project.join("ok.txt").exists());
    if cfg!(unix) {
        let path = std::env::var("PATH").unwrap_or_default();
        let relative = format!(".:{path}");
        let bad_path = auto_run("write", write, RULES_ONLY, &[("PATH", &relative)], |_| {}).await;
        bad_path.asked_by("write", "session.check_failed");
    }
}

/// `[auto] classifier = "rules"`: a command that the rules cannot prove asks the user
/// (`pipeline.unclear`), and no request goes to a model.
#[tokio::test]
async fn the_rules_only_mode_asks_and_calls_no_model() {
    // A trusted project: the command is not refused as code of an untrusted project.
    let run = auto_run(
        "bash",
        json!({"command": "python3 run.py"}),
        RULES_ONLY,
        &[("PI_TRUST_PROJECT_EXTENSIONS", "1")],
        |_| {},
    )
    .await;
    run.asked_by("bash", "pipeline.unclear");
    assert_eq!(run.requests.len(), 2, "the turn and the one after the call");
    assert!(
        run.requests
            .iter()
            .all(|r| r["messages"][0]["content"] != zycode_safety::classifier::POLICY)
    );
}

/// A `bash` call that the rules leave open, judged by the model step with `answer`.
async fn judged_bash_call(
    answer: &str,
) -> (Client, tempfile::TempDir, std::path::PathBuf, Vec<Value>) {
    let (url, requests) = bash_then(
        "echo ran > ran.txt",
        vec![text_reply(answer), text_reply("done")],
    )
    .await;
    let (tmp, home, project) = auto_folders(&url, "ask", "");
    let mut client = Client::spawn(
        &home,
        json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}}),
    );
    let session = auto_session(&mut client, &project, json!({"autoMode": true})).await;
    let result = prompt(&mut client, &session, "make the file please").await;
    assert_eq!(result["result"]["stopReason"], "end_turn");
    let requests = requests.lock().unwrap().clone();
    // The second request is the model step's: the policy, the user's message and the call,
    // with no tools and a short, fixed answer.
    let judge = &requests[1];
    assert!(judge.get("tools").is_none(), "{judge}");
    assert_eq!(judge["temperature"], 0.0, "{judge}");
    assert_eq!(
        judge["messages"][0]["content"],
        zycode_safety::classifier::POLICY,
        "{judge}"
    );
    let asked_text = judge["messages"][1]["content"].to_string();
    assert!(asked_text.contains("make the file please"), "{asked_text}");
    assert!(asked_text.contains("echo ran > ran.txt"), "{asked_text}");
    let records = auto_records(&home);
    drop(project);
    (client, tmp, home, records)
}

#[tokio::test]
async fn the_model_step_lets_a_bash_call_run_when_the_model_allows_it() {
    let (client, _tmp, home, records) = judged_bash_call("ALLOW").await;
    assert!(asked(&client).is_empty());
    let project = home.parent().unwrap().join("project");
    assert!(project.join("ran.txt").exists());
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert_eq!(record["outcome"], "allow");
    assert_eq!(record["by"], "model");
    assert_eq!(record["classifier"], "model");
    assert_eq!(record["rule_id"], "model.allow");
    assert_eq!(record["model"], "fake-model");
    assert_eq!(record["policy"], zycode_safety::classifier::policy_hash());
    assert_eq!(client.close().await, 0);
}

#[tokio::test]
async fn the_model_step_puts_the_call_to_the_user_when_the_model_asks_or_cannot_be_read() {
    for (answer, rule_id, by) in [
        ("ASK NETWORK", "model.ask.network", "model"),
        ("Sure, that looks fine.", "model.unparseable", "error"),
    ] {
        let (client, _tmp, home, records) = judged_bash_call(answer).await;
        let questions = asked(&client);
        assert_eq!(questions.len(), 1, "{answer}");
        let title = questions[0]["params"]["toolCall"]["title"]
            .as_str()
            .unwrap();
        assert!(
            title.starts_with("bash (Auto: ") && title.ends_with(')'),
            "{title}"
        );
        let project = home.parent().unwrap().join("project");
        assert!(!project.join("ran.txt").exists(), "the user said no");
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0]["outcome"], "ask");
        assert_eq!(records[0]["rule_id"], rule_id);
        assert_eq!(records[0]["by"], by);
        assert_eq!(client.close().await, 0);
    }
}

/// Rule U1: after a `write` in a trusted project, a `[post_edit_checks]` command whose glob
/// matches runs, and its failure reaches the model in the tool result; in an untrusted
/// project nothing runs.
#[cfg(unix)]
#[tokio::test]
async fn a_post_edit_check_failure_reaches_the_model_only_in_a_trusted_project() {
    for trust in ["always", "never"] {
        let args = json!({"path": "a.py", "content": "x = 1\n"}).to_string();
        let write = sse(&[
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_w", "function": {"name": "write", "arguments": args}}]}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        ]);
        let (url, requests) = fake_model(vec![write, text_reply("done")]).await;
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("agent.toml"),
            format!(
                "permission = \"always-approve\"\n[model]\nprovider = \"openai\"\nid = \"fake-model\"\nbase_url = \"{url}\"\napi_key_env = \"FAKE_KEY\"\n[git]\nenabled = false\n[extensions]\ndefault_project_trust = \"{trust}\"\n[post_edit_checks]\nenabled = true\n[[post_edit_checks.commands]]\nfiles = \"*.py\"\ncommand = \"echo lint says no {{file}}; exit 1\"\n"
            ),
        )
        .unwrap();
        let work = home.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
        client
            .call("initialize", json!({"protocolVersion": 1}))
            .await;
        let new = client
            .call("session/new", json!({"cwd": work, "mcpServers": []}))
            .await;
        let session = new["result"]["sessionId"].as_str().unwrap().to_string();
        let answer = prompt(&mut client, &session, "write it").await;
        assert_eq!(answer["result"]["stopReason"], "end_turn");
        let seen = requests.lock().unwrap().clone();
        let tool = seen[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "tool")
            .cloned()
            .unwrap();
        let text = tool["content"].as_str().unwrap_or_default().to_string();
        assert!(
            text.starts_with("Successfully wrote 6 bytes to a.py"),
            "{text}"
        );
        if trust == "always" {
            assert!(
                text.contains("Post-edit check failed: echo lint says no 'a.py'; exit 1"),
                "{text}"
            );
            assert!(text.contains("lint says no a.py"), "{text}");
            assert!(text.ends_with("Command exited with code 1"), "{text}");
        } else {
            assert!(!text.contains("Post-edit check"), "{text}");
        }
        assert_eq!(client.close().await, 0);
    }
}

/// The PDD Kit bridge (`[pdd_kit]`): the session runs a fake `pdd-kit tool env` in its folder,
/// tells the model in the system prompt, gives every `bash` call the variables, and loads them
/// again after `pdd-kit tool verus install`, saying so in that call's result.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_pdd_kit_bridge_loads_the_environment_and_reloads_it_after_an_install() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().unwrap();
    let tools = home.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("pdd-kit");
    let t = tools.display();
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\ncase \"$*\" in\n  \"tool env --shell sh\") echo \"export PATH='{t}':\\\"\\$PATH\\\"\"; echo \"export VERUS_Z3_PATH='{t}/z3'\";;\n  \"tool verus install\") : > '{t}/verus'; : > '{t}/cargo-verus';;\n  *) exit 9;;\nesac\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let call = |id: &str, command: String| {
        let args = json!({"command": command}).to_string();
        sse(&[
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": "bash", "arguments": args}}]}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        ])
    };
    let install = call("call_i", format!("{} tool verus install", fake.display()));
    let show = call(
        "call_s",
        "echo \"${PATH%%:*}|${VERUS_Z3_PATH:-none}\"".to_string(),
    );
    let (url, requests) = fake_model(vec![install, show, text_reply("done")]).await;
    std::fs::write(
        home.path().join("agent.toml"),
        format!(
            "permission = \"always-approve\"\n[model]\nprovider = \"openai\"\nid = \"fake-model\"\nbase_url = \"{url}\"\napi_key_env = \"FAKE_KEY\"\n[git]\nenabled = false\n[pdd_kit]\nenabled = true\ncommand = \"{}\"\n",
            fake.display()
        ),
    )
    .unwrap();
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let answer = prompt(&mut client, &session, "prove it").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    let seen = requests.lock().unwrap().clone();
    let system = seen[0]["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        system.contains("PDD Kit environment: zycode loaded `pdd-kit tool env` for this session"),
        "{system}"
    );
    assert!(
        system.contains("The pinned Verus is not installed yet."),
        "{system}"
    );
    let tool_texts = |request: &Value| -> Vec<String> {
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "tool")
            .map(|m| m["content"].as_str().unwrap_or_default().to_string())
            .collect()
    };
    let after_install = tool_texts(&seen[1]);
    assert!(
        after_install[0].ends_with(
            "PDD Kit environment reloaded for this session: the pinned Verus is ready (first on PATH)."
        ),
        "{after_install:?}"
    );
    let after_show = tool_texts(&seen[2]);
    assert!(
        after_show[1].starts_with(&format!("{t}|{t}/z3")),
        "{after_show:?}"
    );
    assert_eq!(client.close().await, 0);
}

/// `[bash] timeout_seconds`: a command with no other limit stops there, in a call of the session
/// and in one of a sub-agent, and the model reads what to do. The user's yes sets no other limit.
#[cfg(unix)]
#[tokio::test]
async fn a_command_with_no_timeout_stops_at_the_limit_of_agent_toml() {
    let hang = json!({"command": "sleep 60"});
    let (url, requests) = fake_model(vec![
        tool_call("bash", &hang),
        tool_call("task", &json!({"description": "wait", "prompt": "wait"})),
        tool_call("bash", &hang),
        text_reply("the sub-agent is done"),
        text_reply("done"),
    ])
    .await;
    let (_tmp, home, project) =
        auto_folders(&url, "always-approve", "[bash]\ntimeout_seconds = 0.5\n");
    let mut client = Client::spawn(&home, json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": project, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let started = std::time::Instant::now();
    let answer = prompt(&mut client, &session, "wait").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    assert!(started.elapsed() < Duration::from_secs(20));
    {
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 5);
        assert!(
            requests[0]["tools"]
                .to_string()
                .contains("Timeout in seconds (default 0.5)")
        );
        for request in [&requests[1], &requests[3]] {
            let last = request["messages"].as_array().unwrap().last().unwrap();
            let text = last["content"].as_str().unwrap();
            assert!(
                text.starts_with("Command timed out after 0.5 seconds (the default limit"),
                "{text}"
            );
        }
    }
    assert_eq!(client.close().await, 0);
}

/// A provider that answers HTTP 200 with nothing: the model is asked again with the same
/// messages, and the tokens of both calls count. When it answers nothing again, the user reads
/// why the turn ended, and the next prompt works.
#[tokio::test]
async fn an_empty_answer_is_asked_again_and_then_shown_as_an_error() {
    let nothing = |tokens: u64| {
        sse(&[
            json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
            json!({"choices": [], "usage": {"prompt_tokens": tokens, "completion_tokens": 0, "total_tokens": tokens}}),
        ])
    };
    let usage = json!({"prompt_tokens": 100, "completion_tokens": 5, "total_tokens": 105});
    let (url, requests) = fake_model(vec![
        nothing(100),
        reply_with_usage("hello", usage),
        nothing(110),
        nothing(110),
        text_reply("back"),
    ])
    .await;
    let home = usage_home(&url, None);
    let work = home.path().join("work");
    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let texts = |client: &Client| -> Vec<String> {
        client
            .updates("agent_message_chunk")
            .iter()
            .map(|u| u["content"]["text"].as_str().unwrap().to_string())
            .collect()
    };

    let first = prompt(&mut client, &session, "hi").await;
    assert_eq!(first["result"]["usage"]["inputTokens"], 200);
    assert_eq!(first["result"]["usage"]["outputTokens"], 5);
    assert_eq!(texts(&client), ["hello"]);

    let second = prompt(&mut client, &session, "and now?").await;
    assert_eq!(second["result"]["stopReason"], "end_turn");
    assert_eq!(
        texts(&client)[1..],
        [
            "Error: The model returned an empty answer (no text and no tool call), also when it was asked again. Send the message again, or use another model."
        ]
    );
    prompt(&mut client, &session, "still there?").await;
    assert_eq!(texts(&client).last().unwrap(), "back");
    {
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 5);
        assert_eq!(requests[1]["messages"], requests[0]["messages"]);
        assert_eq!(requests[3]["messages"], requests[2]["messages"]);
        let roles: Vec<_> = requests[4]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["system", "user", "assistant", "user", "user"]);
    }
    assert_eq!(client.close().await, 0);
}
