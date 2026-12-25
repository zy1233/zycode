//! `/remember`, `remember`, `search_sessions` and `read_session` over stdio: which sessions have
//! them, and what the user sees (design `docs/specs/2026-12-25-memory-and-session-search.md`).
//! `packages/pi-agent-cli/tests/test_memory_wire.py` has the same scenarios for `pi-python`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

mod support;
use support::*;

const TOOLS: [&str; 3] = ["remember", "search_sessions", "read_session"];
const SEARCH_ON: &str = "[memory]\nsearch_sessions = true\n";

struct Run {
    home: tempfile::TempDir,
    work: PathBuf,
    client: Client,
    requests: Arc<Mutex<Vec<Value>>>,
    session: String,
}

struct Setup {
    replies: Vec<String>,
    permission: &'static str,
    config: &'static str,
    client: &'static str,
    forms: bool,
    meta: Value,
    answer: Option<&'static str>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            replies: vec![text_reply("ok")],
            permission: "always-approve",
            config: "",
            client: "zypi",
            forms: true,
            meta: json!({}),
            answer: Some("This project"),
        }
    }
}

impl Run {
    async fn open(setup: Setup) -> Self {
        let home = tempfile::tempdir().unwrap();
        Self::open_in(home, setup).await
    }

    async fn open_in(home: tempfile::TempDir, setup: Setup) -> Self {
        let (url, requests) = fake_model(setup.replies).await;
        agent_toml(home.path(), &url, setup.permission);
        let toml = home.path().join("agent.toml");
        let text = std::fs::read_to_string(&toml).unwrap();
        std::fs::write(&toml, text + setup.config).unwrap();
        let work = dunce_free(home.path()).join("work");
        std::fs::create_dir_all(work.join(".git")).unwrap();
        let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
        client.elicitation_answer = setup
            .answer
            .map(|a| json!({"action": "accept", "content": {"q1": a}}));
        let capabilities = if setup.forms {
            json!({"elicitation": {"form": {}}})
        } else {
            json!({})
        };
        client
            .call(
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": capabilities,
                    "clientInfo": {"name": setup.client, "version": "1"}}),
            )
            .await;
        let mut run = Self {
            home,
            work,
            client,
            requests,
            session: String::new(),
        };
        run.new_session(setup.meta).await;
        run
    }

    async fn new_session(&mut self, meta: Value) {
        let params = json!({"cwd": self.work, "mcpServers": [], "_meta": meta});
        let new = self.client.call("session/new", params).await;
        self.session = new["result"]["sessionId"].as_str().unwrap().to_string();
    }

    async fn prompt(&mut self, text: &str) -> String {
        let params = json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]});
        let result = self.client.call("session/prompt", params).await;
        result["result"]["stopReason"].as_str().unwrap().to_string()
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    /// Which of the tools the last model call had.
    fn tools(&self) -> Vec<String> {
        self.requests().last().unwrap()["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .filter(|name| TOOLS.contains(name))
            .map(str::to_string)
            .collect()
    }

    fn notes(&self) -> Option<String> {
        std::fs::read_to_string(self.work.join("AGENTS.md")).ok()
    }

    fn asked(&self, method: &str) -> Vec<&Value> {
        self.client
            .seen
            .iter()
            .filter(|m| m["method"] == method)
            .collect()
    }

    fn text(&self) -> String {
        self.client
            .updates("agent_message_chunk")
            .iter()
            .filter_map(|u| u["content"]["text"].as_str())
            .collect()
    }

    fn commands(&self) -> Vec<String> {
        self.client
            .updates("available_commands_update")
            .last()
            .unwrap()["availableCommands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_string())
            .collect()
    }
}

/// The real path (macOS puts the temporary folder behind a link).
fn dunce_free(path: &std::path::Path) -> PathBuf {
    zycode_acp::trust::realpath(path)
}

/// The text of the messages of a model call, with the tool results.
fn body(request: &Value) -> String {
    request["messages"].to_string()
}

#[tokio::test]
async fn the_tool_asks_once_with_the_form_in_every_mode() {
    for permission in ["ask", "auto", "always-approve"] {
        let mut run = Run::open(Setup {
            replies: vec![
                tool_call(
                    "remember",
                    &json!({"text": "Run the tests before a commit"}),
                ),
                text_reply("done"),
            ],
            permission,
            ..Setup::default()
        })
        .await;
        run.prompt("from now on, run the tests before a commit")
            .await;
        let forms = run.asked("session/elicitation");
        assert_eq!(forms.len(), 1, "{permission}");
        let message = forms[0]["params"]["message"].as_str().unwrap();
        assert!(message.contains("\"Run the tests before a commit\""));
        assert!(run.asked("session/request_permission").is_empty());
        let notes = run.notes().unwrap();
        assert!(notes.contains("- Run the tests before a commit ("));
        assert!(body(&run.requests()[1]).contains("Saved:"));
    }
}

#[tokio::test]
async fn a_no_changes_nothing_in_always_approve() {
    let mut run = Run::open(Setup {
        replies: vec![
            tool_call("remember", &json!({"text": "a rule"})),
            text_reply("done"),
        ],
        answer: Some("Do not save"),
        ..Setup::default()
    })
    .await;
    run.prompt("go").await;
    assert_eq!(run.notes(), None);
    assert!(body(&run.requests()[1]).contains(zycode_acp::memory::NOT_AGREED));
}

#[tokio::test]
async fn the_command_calls_no_model_and_the_next_session_reads_the_note() {
    let mut run = Run::open(Setup {
        replies: vec![text_reply("1"), text_reply("2"), text_reply("3")],
        ..Setup::default()
    })
    .await;
    run.prompt("hi").await;
    assert!(run.commands().contains(&"remember".to_string()));
    assert_eq!(run.prompt("/remember 提交前先跑测试").await, "end_turn");
    assert_eq!(run.requests().len(), 1);
    assert!(run.text().contains("Saved: \"提交前先跑测试\""));
    // The system prompt of this session stays as it is: the cache of the provider stays warm.
    run.prompt("hi").await;
    run.new_session(json!({})).await;
    run.prompt("hi").await;
    let requests = run.requests();
    let system = |i: usize| requests[i]["messages"][0]["content"].to_string();
    assert_eq!(system(0), system(1));
    assert!(!system(1).contains("提交前先跑测试"));
    assert!(system(2).contains("- 提交前先跑测试 ("));
}

#[tokio::test]
async fn who_has_the_tools() {
    let on = || Setup {
        config: SEARCH_ON,
        ..Setup::default()
    };
    let search = &TOOLS[1..];
    let cases: Vec<(Setup, &[&str])> = vec![
        (Setup::default(), &TOOLS[..1]),
        (on(), &TOOLS),
        // No form: no notes. The search needs none.
        (
            Setup {
                forms: false,
                ..on()
            },
            search,
        ),
        // A chat: other people than the owner write there.
        (
            Setup {
                client: "zycode-chat",
                ..on()
            },
            &[],
        ),
        (
            Setup {
                meta: json!({"planMode": false}),
                ..on()
            },
            &[],
        ),
        (
            Setup {
                config: "[memory]\nremember = false\n",
                ..on()
            },
            &[],
        ),
        // With no context files, no session would read a note.
        (
            Setup {
                config: "[prompt]\nno_context_files = true\n",
                ..on()
            },
            &[],
        ),
    ];
    for (index, (setup, expected)) in cases.into_iter().enumerate() {
        let mut run = Run::open(setup).await;
        run.prompt("hi").await;
        assert_eq!(run.tools(), expected, "case {index}");
    }
}

#[tokio::test]
async fn the_command_says_that_it_does_not_work_here() {
    for (client, forms) in [("zypi", false), ("zycode-chat", true)] {
        let mut run = Run::open(Setup {
            client,
            forms,
            ..Setup::default()
        })
        .await;
        assert_eq!(run.prompt("/remember a rule").await, "end_turn");
        assert_eq!(run.text(), zycode_acp::memory::COMMAND_NOT_HERE);
        assert!(!run.commands().contains(&"remember".to_string()));
        assert!(run.requests().is_empty());
        assert_eq!(run.notes(), None);
    }
}

#[tokio::test]
async fn the_model_finds_what_an_earlier_session_said() {
    let mut first = Run::open(Setup::default()).await;
    first.prompt("消息队列用 NATS").await;
    let earlier = first.session.clone();
    let home = first.home;
    first.client.close().await;
    let mut run = Run::open_in(
        home,
        Setup {
            replies: vec![
                tool_call("search_sessions", &json!({"query": "队列"})),
                text_reply("done"),
            ],
            permission: "ask",
            config: SEARCH_ON,
            ..Setup::default()
        },
    )
    .await;
    run.prompt("上次的队列定了什么").await;
    let messages = run.requests()[1]["messages"].clone();
    let result = messages.as_array().unwrap().last().unwrap()["content"].to_string();
    assert!(result.contains("消息队列用 NATS") && result.contains(&earlier));
    assert!(!result.contains("上次的"));
    assert!(run.asked("session/request_permission").is_empty());
}

/// `session/cancel` closes the question of the command, and nothing is saved.
#[tokio::test]
async fn cancel_ends_the_command() {
    let mut run = Run::open(Setup::default()).await;
    let params = json!({"sessionId": run.session,
        "prompt": [{"type": "text", "text": "/remember a rule"}]});
    run.client
        .send(json!({"jsonrpc": "2.0", "id": 900, "method": "session/prompt", "params": params}))
        .await;
    let session = run.session.clone();
    loop {
        let line = run.client.stdout.next_line().await.unwrap().unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["method"] == "session/elicitation" {
            let cancel = json!({"jsonrpc": "2.0", "method": "session/cancel",
                "params": {"sessionId": session}});
            run.client.send(cancel).await;
        }
        if message["id"] == 900 && message.get("method").is_none() {
            assert_eq!(message["result"]["stopReason"], "cancelled");
            break;
        }
    }
    assert_eq!(run.notes(), None);
}
