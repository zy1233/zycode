//! `pi-rust` over stdio with a fake OpenAI-format server that asks for one tool call:
//! the permission question (Invariant 8), the tool's run, the updates, and the session file.

use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// Answers each request with the next SSE body; records the request bodies.
async fn fake_model(bodies: Vec<String>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    tokio::spawn(async move {
        for body in bodies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            let start = loop {
                let n = socket.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break p + 4;
                }
            };
            let head = String::from_utf8_lossy(&buf[..start]).to_lowercase();
            let len: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map(|v| v.trim().parse().unwrap())
                .unwrap_or(0);
            while buf.len() < start + len {
                let n = socket.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            record
                .lock()
                .unwrap()
                .push(serde_json::from_slice(&buf[start..start + len]).unwrap());
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
            let _ = socket.shutdown().await;
        }
    });
    (url, seen)
}

fn sse(chunks: &[Value]) -> String {
    let mut out: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    out.push_str("data: [DONE]\n\n");
    out
}

fn write_call(path: &str, content: &str) -> String {
    let args = json!({"path": path, "content": content}).to_string();
    sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_w", "function": {"name": "write", "arguments": args}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])
}

fn text_reply(text: &str) -> String {
    sse(&[json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]})])
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: tokio::io::Lines<BufReader<ChildStdout>>,
    next_id: i64,
    /// Everything the agent sent, in order.
    seen: Vec<Value>,
    /// The answer to `session/request_permission`.
    permission_answer: Value,
}

impl Client {
    fn spawn(home: &Path, permission_answer: Value) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pi-rust"))
            .env("PI_HOME", home)
            .env_remove("ZYCODE_HOME")
            .env_remove("PI_USE_MOCK")
            .env("FAKE_KEY", "sk-test")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        Self {
            child,
            stdin,
            stdout,
            next_id: 0,
            seen: Vec::new(),
            permission_answer,
        }
    }

    async fn send(&mut self, message: Value) {
        let line = format!("{message}\n");
        self.stdin.write_all(line.as_bytes()).await.unwrap();
    }

    /// Send a request; answer the agent's own requests until our response comes.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let line = tokio::time::timeout(Duration::from_secs(20), self.stdout.next_line())
                .await
                .expect("the agent answers in time")
                .unwrap()
                .expect("the agent is still there");
            let message: Value = serde_json::from_str(&line).unwrap();
            self.seen.push(message.clone());
            if message["method"] == "session/request_permission" {
                let answer = json!({"jsonrpc": "2.0", "id": message["id"], "result": {"outcome": self.permission_answer}});
                self.send(answer).await;
                continue;
            }
            if message.get("method").is_none() && message["id"] == id {
                return message;
            }
        }
    }

    fn updates(&self, kind: &str) -> Vec<Value> {
        self.seen
            .iter()
            .filter(|m| {
                m["method"] == "session/update" && m["params"]["update"]["sessionUpdate"] == kind
            })
            .map(|m| m["params"]["update"].clone())
            .collect()
    }

    async fn close(mut self) -> i32 {
        drop(self.stdin);
        tokio::time::timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap()
            .code()
            .unwrap_or(-1)
    }
}

fn agent_toml(home: &Path, url: &str, permission: &str) {
    std::fs::write(
        home.join("agent.toml"),
        format!(
            "permission = \"{permission}\"\n[model]\nprovider = \"openai\"\nid = \"fake-model\"\nbase_url = \"{url}\"\napi_key_env = \"FAKE_KEY\"\n"
        ),
    )
    .unwrap();
}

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
    assert_eq!(params["options"][0]["optionId"], "allow-once");
    assert_eq!(params["options"][1]["optionId"], "reject-once");

    let starts = client.updates("tool_call");
    assert_eq!(starts[0]["title"], "write out.txt");
    assert_eq!(starts[0]["status"], "pending");
    let ends = client.updates("tool_call_update");
    let last = ends.last().unwrap();
    assert_eq!(last["status"], "completed");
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
    assert_eq!(
        tools,
        ["read", "bash", "edit", "write", "grep", "find", "ls"]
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
    let sessions: Vec<_> = std::fs::read_dir(home.path().join("sessions"))
        .unwrap()
        .collect();
    let text = std::fs::read_to_string(sessions[0].as_ref().unwrap().path()).unwrap();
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
    // As in pi-python, an edit or write result shows as a diff of its path, even an error.
    assert_eq!(last["content"][0]["type"], "diff");
    assert_eq!(last["content"][0]["newText"], "User denied permission");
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
        text.starts_with("Error: No model is set. Run the agent with --setup"),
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
