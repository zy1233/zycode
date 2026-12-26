//! What the tests of `pi-rust` over stdio share: a fake OpenAI-format model server and an ACP
//! client that answers the permission questions of the agent.

#![allow(dead_code, reason = "each test binary uses only part of this module")]

use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// Answers each request with the next SSE body; records the request bodies. A body that starts
/// with `HTTP/` is a whole answer and goes out as it is (a failed call, say).
pub async fn fake_model(bodies: Vec<String>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    tokio::spawn(async move {
        for body in bodies {
            let mut tmp = [0u8; 8192];
            // A client that closes without a request (a cancelled one) gets no answer.
            let (mut socket, mut buf, start) = 'conn: loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                loop {
                    let n = socket.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        continue 'conn;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break 'conn (socket, buf, p + 4);
                    }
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
            let reply = if body.starts_with("HTTP/") {
                body
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            socket.write_all(reply.as_bytes()).await.unwrap();
            let _ = socket.shutdown().await;
        }
    });
    (url, seen)
}

pub fn sse(chunks: &[Value]) -> String {
    let mut out: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    out.push_str("data: [DONE]\n\n");
    out
}

pub fn write_call(path: &str, content: &str) -> String {
    let args = json!({"path": path, "content": content}).to_string();
    sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_w", "function": {"name": "write", "arguments": args}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])
}

/// One call of a tool by name.
pub fn tool_call(name: &str, args: &Value) -> String {
    sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_t", "function": {"name": name, "arguments": args.to_string()}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])
}

/// A call that the server refuses with status 400 (not retried).
pub fn refused_call(message: &str) -> String {
    let body = json!({"error": {"message": message}}).to_string();
    format!(
        "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub fn text_reply(text: &str) -> String {
    sse(&[json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]})])
}

/// Runs before the client answers a permission request; it gets the request.
pub type BeforeAnswer = Box<dyn FnMut(&Value) + Send>;

pub struct Client {
    pub child: Child,
    pub stdin: ChildStdin,
    pub stdout: tokio::io::Lines<BufReader<ChildStdout>>,
    pub next_id: i64,
    /// Everything the agent sent, in order.
    pub seen: Vec<Value>,
    /// The answer to `session/request_permission`.
    pub permission_answer: Value,
    /// Answers for the first questions, in order; then `permission_answer`.
    pub first_answers: std::collections::VecDeque<Value>,
    /// Runs with each `session/request_permission`, before the answer goes out.
    pub before_answer: Option<BeforeAnswer>,
    /// The result for `session/elicitation` (a form question); `None`: "method not found".
    pub elicitation_answer: Option<Value>,
}

impl Client {
    pub fn spawn(home: &Path, permission_answer: Value) -> Self {
        Self::spawn_with_env(home, permission_answer, &[])
    }

    pub fn spawn_with_env(home: &Path, permission_answer: Value, env: &[(&str, &str)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pi-rust"))
            .env_remove("PI_TRUST_PROJECT_EXTENSIONS")
            // The search keys of the developer: `web_search` is in a session only with one.
            .env_remove("BRAVE_API_KEY")
            .env_remove("TAVILY_API_KEY")
            .env_remove("SEARXNG_URL")
            .env_remove("ATEVE_API_KEY")
            .envs(env.iter().copied())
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
            first_answers: Default::default(),
            before_answer: None,
            elicitation_answer: None,
        }
    }

    pub async fn send(&mut self, message: Value) {
        let line = format!("{message}\n");
        self.stdin.write_all(line.as_bytes()).await.unwrap();
    }

    /// Send a request; answer the agent's own requests until our response comes.
    pub async fn call(&mut self, method: &str, params: Value) -> Value {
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
                if let Some(before) = self.before_answer.as_mut() {
                    before(&message);
                }
                let outcome = self.first_answers.pop_front();
                let outcome = outcome.unwrap_or_else(|| self.permission_answer.clone());
                let answer =
                    json!({"jsonrpc": "2.0", "id": message["id"], "result": {"outcome": outcome}});
                self.send(answer).await;
                continue;
            }
            if message["method"] == "session/elicitation" {
                let answer = match &self.elicitation_answer {
                    Some(result) => {
                        json!({"jsonrpc": "2.0", "id": message["id"], "result": result})
                    }
                    None => json!({"jsonrpc": "2.0", "id": message["id"],
                        "error": {"code": -32601, "message": "Method not found"}}),
                };
                self.send(answer).await;
                continue;
            }
            if message.get("method").is_none() && message["id"] == id {
                return message;
            }
        }
    }

    pub fn updates(&self, kind: &str) -> Vec<Value> {
        self.seen
            .iter()
            .filter(|m| {
                m["method"] == "session/update" && m["params"]["update"]["sessionUpdate"] == kind
            })
            .map(|m| m["params"]["update"].clone())
            .collect()
    }

    pub async fn close(mut self) -> i32 {
        drop(self.stdin);
        tokio::time::timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap()
            .code()
            .unwrap_or(-1)
    }
}

pub fn agent_toml(home: &Path, url: &str, permission: &str) {
    std::fs::write(
        home.join("agent.toml"),
        format!(
            "permission = \"{permission}\"\n[model]\nprovider = \"openai\"\nid = \"fake-model\"\nbase_url = \"{url}\"\napi_key_env = \"FAKE_KEY\"\n"
        ),
    )
    .unwrap();
}
