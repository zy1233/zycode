//! The whole way, as `packages/pi-mcp/tests/test_mcp_acp.py`: an ACP client passes an MCP server
//! in `session/new`, `pi-rust` connects it, a (fake) model calls its tools, the permission
//! check applies, and `session/close`, a new binding and the end of the client end the server.
//!
//! The server is the test server of `zycode-mcp`. `cargo test --workspace` builds it next to
//! `pi-rust`; a run of this package alone builds it here first.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use support::*;

const SECRET: &str = "sk-secret-token-4711";

/// The test server of `zycode-mcp`, next to `pi-rust`.
fn test_server() -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let pi = Path::new(env!("CARGO_BIN_EXE_pi-rust"));
    let path = pi.with_file_name(format!(
        "zycode-mcp-test-server{}",
        std::env::consts::EXE_SUFFIX
    ));
    BUILT.call_once(|| {
        if path.exists() {
            return;
        }
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let mut build = std::process::Command::new(cargo);
        build
            .args([
                "build",
                "-p",
                "zycode-pi-mcp",
                "--bin",
                "zycode-mcp-test-server",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"));
        if pi.parent().and_then(|d| d.file_name()) == Some("release".as_ref()) {
            build.arg("--release");
        }
        assert!(
            build.status().unwrap().success(),
            "the MCP test server did not build"
        );
    });
    path
}

fn mock_server(env: &[(&str, &str)]) -> Value {
    json!({
        "name": "mock",
        "command": test_server(),
        "args": [],
        "env": env.iter().map(|(k, v)| json!({"name": k, "value": v})).collect::<Vec<_>>(),
    })
}

fn tool_call(name: &str, args: Value) -> String {
    sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_m", "function": {"name": name, "arguments": args.to_string()}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])
}

struct World {
    home: tempfile::TempDir,
    client: Client,
    session: String,
    requests: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
}

/// An agent with a fake model that answers with `bodies`, and a session with `servers`.
async fn open_session(
    bodies: Vec<String>,
    servers: Value,
    permission: &str,
    answer: Value,
) -> World {
    open_session_with(bodies, servers, permission, answer, |_| String::new()).await
}

/// [`open_session`] with more of `agent.toml`, made from the home folder.
async fn open_session_with(
    bodies: Vec<String>,
    servers: Value,
    permission: &str,
    answer: Value,
    more_toml: impl FnOnce(&Path) -> String,
) -> World {
    let (url, requests) = fake_model(bodies).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, permission);
    let more = more_toml(home.path());
    if !more.is_empty() {
        let file = home.path().join("agent.toml");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str(&more);
        std::fs::write(&file, text).unwrap();
    }
    let work = home.path().join("project");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(home.path(), answer);
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": servers}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    World {
        home,
        client,
        session,
        requests,
    }
}

impl World {
    async fn prompt(&mut self, text: &str) -> Value {
        let session = self.session.clone();
        self.client
            .call(
                "session/prompt",
                json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
            )
            .await
    }

    fn entries(&self) -> Vec<Value> {
        let file = std::fs::read_dir(self.home.path().join("sessions"))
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

    fn tool_results(&self) -> Vec<String> {
        self.entries()
            .iter()
            .filter(|e| e["message"]["role"] == "toolResult")
            .map(|e| {
                e["message"]["content"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|b| b["text"].as_str())
                    .collect::<String>()
            })
            .collect()
    }

    fn agent_messages(&self) -> Vec<String> {
        self.client
            .updates("agent_message_chunk")
            .iter()
            .map(|u| u["content"]["text"].as_str().unwrap_or("").to_string())
            .collect()
    }

    fn permission_questions(&self) -> usize {
        self.client
            .seen
            .iter()
            .filter(|m| m["method"] == "session/request_permission")
            .count()
    }

    /// Wait until an agent message says `text` (the client reads what comes meanwhile).
    async fn until_said(&mut self, text: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !self.agent_messages().iter().any(|m| m.contains(text)) {
            assert!(tokio::time::Instant::now() < deadline, "never said: {text}");
            self.client.call("session/list", json!({})).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

async fn read_pid(path: &Path) -> u32 {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse()
        {
            return pid;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no pid in {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(unix)]
async fn wait_gone(pid: u32) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    // SAFETY: signal 0 only checks that the process is there.
    while unsafe { libc_kill(pid as i32, 0) } == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "process {pid} is still there"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(unix)]
unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, signal: i32) -> i32;
}

// -- the tests ---------------------------------------------------------------------------------

#[tokio::test]
async fn a_server_of_the_client_gives_the_model_its_tools() {
    let mut world = open_session(
        vec![
            tool_call("mcp__mock__echo", json!({"text": "via acp"})),
            text_reply("done"),
        ],
        json!([mock_server(&[])]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;

    let answer = world.prompt("go").await;

    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    assert_eq!(world.tool_results(), ["echo: via acp"]);
    let offered: Vec<String> = world.requests.lock().unwrap()[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect();
    assert!(offered.contains(&"mcp__mock__echo".into()), "{offered:?}");
    assert!(offered.contains(&"read".into()), "{offered:?}");
    assert!(!world.agent_messages().iter().any(|m| m.contains("MCP")));
    assert_eq!(world.client.close().await, 0);
}

#[tokio::test]
async fn the_client_sees_the_call_as_a_tool_call() {
    let mut world = open_session(
        vec![
            tool_call("mcp__mock__echo", json!({"text": "x"})),
            text_reply("done"),
        ],
        json!([mock_server(&[])]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;

    world.prompt("go").await;

    let calls = world.client.updates("tool_call");
    assert_eq!(calls.len(), 1, "{calls:?}");
    let title = calls[0]["title"].as_str().unwrap_or("");
    assert!(
        title.contains("mock: echo") || title.contains("mcp__mock__echo"),
        "{title}"
    );
    assert!(!world.client.updates("tool_call_update").is_empty());
}

#[tokio::test]
async fn ask_mode_asks_before_a_tool_that_does_not_say_it_is_harmless() {
    let mut world = open_session(
        vec![
            tool_call("mcp__mock__echo", json!({"text": "ask me"})),
            text_reply("done"),
        ],
        json!([mock_server(&[])]),
        "ask",
        json!({"outcome": "selected", "optionId": "allow-once"}),
    )
    .await;

    world.prompt("go").await;

    assert_eq!(world.permission_questions(), 1);
    assert_eq!(world.tool_results(), ["echo: ask me"]);
}

#[tokio::test]
async fn ask_mode_does_not_ask_for_a_tool_that_says_it_only_reads() {
    let mut world = open_session(
        vec![
            tool_call("mcp__mock__readonly", json!({})),
            text_reply("done"),
        ],
        json!([mock_server(&[])]),
        "ask",
        json!({"outcome": "cancelled"}),
    )
    .await;

    world.prompt("go").await;

    assert_eq!(world.permission_questions(), 0);
    assert_eq!(world.tool_results(), ["read"]);
}

#[tokio::test]
async fn a_refused_call_does_not_reach_the_server() {
    let mut world = open_session(
        vec![
            tool_call("mcp__mock__echo", json!({"text": "no"})),
            text_reply("done"),
        ],
        json!([mock_server(&[])]),
        "ask",
        json!({"outcome": "cancelled"}),
    )
    .await;

    world.prompt("go").await;

    assert_eq!(world.permission_questions(), 1);
    let results = world.tool_results();
    assert_eq!(results.len(), 1);
    assert!(!results[0].contains("echo: no"), "{results:?}");
}

#[tokio::test]
async fn a_server_that_fails_to_start_is_reported_to_the_client() {
    let ghost =
        json!({"name": "ghost", "command": "no-such-command-pi-mcp", "args": [], "env": []});
    let mut world = open_session(
        vec![text_reply("done")],
        json!([ghost]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;

    world.prompt("go").await;
    world.until_said("did not start").await;

    let about: Vec<String> = world
        .agent_messages()
        .into_iter()
        .filter(|m| m.contains("ghost"))
        .collect();
    assert_eq!(about.len(), 1, "{about:?}");
    assert!(
        about[0].starts_with("MCP server \"ghost\" did not start: command not found"),
        "{about:?}"
    );
}

#[tokio::test]
async fn a_remote_server_with_a_token_never_shows_it() {
    // nothing listens on port 9 of this machine
    let remote = json!({
        "type": "http",
        "name": "remote",
        "url": format!("http://127.0.0.1:9/mcp?key={SECRET}"),
        "headers": [{"name": "Authorization", "value": format!("Bearer {SECRET}")}],
    });
    let mut world = open_session(
        vec![text_reply("done")],
        json!([remote]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;

    world.prompt("go").await;
    world.until_said("\"remote\" did not start").await;
    world.prompt("/mcp").await;

    let everything = world.agent_messages().join(" ");
    assert!(
        everything.contains("- remote: http (127.0.0.1), failed: "),
        "{everything}"
    );
    assert!(!everything.contains(SECRET), "{everything}");
}

#[tokio::test]
async fn the_command_works_through_the_prompt_and_calls_no_model() {
    let mut world = open_session(
        vec![text_reply("done")],
        json!([mock_server(&[])]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;

    let answer = world.prompt("/mcp").await; // the barrier: the server is ready first

    assert_eq!(answer["result"]["stopReason"], "end_turn");
    let text = world.agent_messages().join(" ");
    assert!(text.contains("MCP servers (1):"), "{text}");
    assert!(
        text.contains("- mock: stdio (zycode-mcp-test-server"),
        "{text}"
    );
    assert!(text.contains("ready, 18 tools"), "{text}");
    assert!(world.requests.lock().unwrap().is_empty());
    // a turn of its own: the user's message and the answer are in the chat
    let roles: Vec<Value> = world
        .entries()
        .iter()
        .map(|e| e["message"]["role"].clone())
        .collect();
    assert_eq!(roles, [json!("user"), json!("assistant")]);

    let answer = world.prompt("/mcp reconnect nobody").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    let text = world.agent_messages().join(" ");
    assert!(
        text.contains("No MCP server is named \"nobody\". The servers are: mock."),
        "{text}"
    );
}

#[tokio::test]
async fn the_agent_takes_remote_servers_and_lists_the_command() {
    let mut world = open_session(
        vec![],
        json!([]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;
    let initialize = world
        .client
        .seen
        .iter()
        .find(|m| m["id"] == 1)
        .unwrap()
        .clone();

    assert_eq!(
        initialize["result"]["agentCapabilities"]["mcpCapabilities"],
        json!({"http": true, "sse": true})
    );
    world.client.call("session/list", json!({})).await;
    let commands = world.client.updates("available_commands_update");
    let names: Vec<&str> = commands[0]["availableCommands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names[..2], ["auto-log", "mcp"]);
    // without servers the command says so
    world.prompt("/mcp").await;
    assert!(
        world
            .agent_messages()
            .iter()
            .any(|m| m.starts_with("The client passed no MCP servers for this session.")),
        "{:?}",
        world.agent_messages()
    );
}

#[tokio::test]
async fn session_close_ends_the_server_process() {
    let pid_file = tempfile::tempdir().unwrap();
    let pid_path = pid_file.path().join("s.pid");
    let mut world = open_session(
        vec![text_reply("done")],
        json!([mock_server(&[(
            "PI_MCP_TEST_PID_FILE",
            pid_path.to_str().unwrap()
        )])]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;
    world.prompt("go").await;
    let _pid = read_pid(&pid_path).await;

    let session = world.session.clone();
    let closed = world
        .client
        .call("session/close", json!({"sessionId": session}))
        .await;

    assert_eq!(closed["result"], json!({}));
    #[cfg(unix)]
    wait_gone(_pid).await;
}

#[tokio::test]
async fn the_end_of_the_client_ends_the_server_process() {
    let pid_file = tempfile::tempdir().unwrap();
    let pid_path = pid_file.path().join("s.pid");
    let mut world = open_session(
        vec![text_reply("done")],
        json!([mock_server(&[(
            "PI_MCP_TEST_PID_FILE",
            pid_path.to_str().unwrap()
        )])]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;
    world.prompt("go").await;
    let _pid = read_pid(&pid_path).await;

    assert_eq!(world.client.close().await, 0);

    #[cfg(unix)]
    wait_gone(_pid).await;
}

#[tokio::test]
async fn a_new_binding_of_the_session_ends_the_servers_of_the_old_one() {
    let pid_file = tempfile::tempdir().unwrap();
    let pid_path = pid_file.path().join("s.pid");
    let server = mock_server(&[("PI_MCP_TEST_PID_FILE", pid_path.to_str().unwrap())]);
    let mut world = open_session(
        vec![text_reply("done")],
        json!([server]),
        "always-approve",
        json!({"outcome": "cancelled"}),
    )
    .await;
    world.prompt("go").await; // the chat has its file now
    let first = read_pid(&pid_path).await;
    std::fs::remove_file(&pid_path).unwrap();

    let session = world.session.clone();
    let cwd = world.home.path().join("project");
    let loaded = world
        .client
        .call(
            "session/load",
            json!({"sessionId": session, "cwd": cwd, "mcpServers": [server]}),
        )
        .await;

    assert!(loaded.get("result").is_some(), "{loaded}");
    #[cfg(unix)]
    wait_gone(first).await;
    let second = read_pid(&pid_path).await;
    assert_ne!(first, second);
}

/// Two calls of a read-only MCP tool in one message, `PI_MCP_TEST_READONLY_SECONDS` long each:
/// the lines of the server's log, in order.
async fn two_readonly_calls(permission: &str, meta: Value) -> (Vec<String>, Vec<Value>) {
    let calls: Vec<Value> = (0..2)
        .map(|i| json!({"index": i, "id": format!("call_{i}"), "function": {"name": "mcp__mock__readonly", "arguments": "{}"}}))
        .collect();
    let body = sse(&[
        json!({"choices": [{"delta": {"tool_calls": calls}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let log = tempfile::tempdir().unwrap();
    let path = log.path().join("calls.log");
    let server = mock_server(&[
        ("PI_MCP_TEST_READONLY_LOG", path.to_str().unwrap()),
        ("PI_MCP_TEST_READONLY_SECONDS", "0.4"),
    ]);
    let (url, _requests) = fake_model(vec![body, text_reply("done")]).await;
    let tmp = tempfile::tempdir().unwrap();
    let (home, project) = (tmp.path().join("home"), tmp.path().join("project"));
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&project).unwrap();
    agent_toml(&home, &url, permission);
    let mut toml = std::fs::read_to_string(home.join("agent.toml")).unwrap();
    toml.push_str("[auto]\nclassifier = \"rules\"\n");
    std::fs::write(home.join("agent.toml"), toml).unwrap();
    let mut client = Client::spawn(&home, json!({"outcome": "cancelled"}));
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call(
            "session/new",
            json!({"cwd": project, "mcpServers": [server], "_meta": meta}),
        )
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let answer = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "read twice"}]}),
        )
        .await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    let asked: Vec<Value> = client
        .seen
        .iter()
        .filter(|m| m["method"] == "session/request_permission")
        .cloned()
        .collect();
    assert_eq!(client.close().await, 0);
    let lines = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    (lines, asked)
}

/// Invariant 9d ("it judges each call when it runs"): while Auto is on, the tools of the MCP
/// servers run one at a time too (`AutoOrdered` wraps them with the built-in tools), as in
/// Python (`tool_execution == "sequential"`). Without Auto, the same two read-only calls run
/// at the same time, so the test can see an overlap.
#[tokio::test]
async fn auto_runs_the_mcp_calls_of_one_message_one_by_one() {
    let (lines, asked) = two_readonly_calls("ask", json!({})).await;
    assert!(asked.is_empty(), "a read-only tool runs with no question");
    assert_eq!(lines, ["start", "start", "end", "end"], "in parallel");

    let (lines, asked) = two_readonly_calls("ask", json!({"autoMode": true})).await;
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(lines, ["start", "end", "start", "end"], "one at a time");
}

// -- [pdd_kit]: the agent starts `pdd-kit mcp` itself -------------------------------------------

/// A fake `pdd-kit` in `home`: `pdd-kit mcp` is the MCP test server, `pdd-kit tool env` prints
/// one `PATH` line, as PDD Kit's own does.
#[cfg(unix)]
fn fake_pdd_kit(home: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let program = home.join("pdd-kit");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = mcp ]; then exec '{}'; fi
cat <<'END'
export PATH='/opt/pdd-kit/bin':"$PATH"
END
"#,
        test_server().display()
    );
    let partial = home.join("pdd-kit.partial");
    std::fs::write(&partial, script).unwrap();
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&partial, &program).unwrap();
    program
}

#[cfg(unix)]
fn offered_tools(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect()
}

/// With `[pdd_kit] enabled`, a session that the client gave no server has `pdd-kit mcp`: its
/// read-only tool runs in ask mode without a question, it starts in the session's folder, and
/// the prompt names `ast_grep`'s MCP name.
#[cfg(unix)]
#[tokio::test]
async fn pdd_kit_gives_the_session_its_mcp_server() {
    let mut world = open_session_with(
        vec![
            tool_call("mcp__pdd-kit__readonly", json!({})),
            tool_call("mcp__pdd-kit__cwd", json!({})),
            text_reply("done"),
        ],
        json!([]),
        "ask",
        json!({"outcome": "selected", "optionId": "allow-once"}),
        |home| {
            format!(
                "[pdd_kit]\nenabled = true\ncommand = \"{}\"\n",
                fake_pdd_kit(home).display()
            )
        },
    )
    .await;

    let answer = world.prompt("go").await;

    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    // Only the call of `cwd`, which does not say that it only reads, asks.
    assert_eq!(world.permission_questions(), 1);
    let results = world.tool_results();
    assert_eq!(results.len(), 2, "{results:?}");
    let project = dunce::canonicalize(world.home.path().join("project")).unwrap();
    assert_eq!(
        dunce::canonicalize(results[1].trim()).unwrap(),
        project,
        "{results:?}"
    );
    let first = world.requests.lock().unwrap()[0].clone();
    assert!(offered_tools(&first).contains(&"mcp__pdd-kit__readonly".into()));
    assert!(
        !offered_tools(&first)
            .iter()
            .any(|t| t.starts_with("mcp__pldb__"))
    );
    let prompt = first["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        prompt.contains(
            "The tool that PDD Kit's skills call `ast_grep` is `mcp__pdd-kit__ast_grep` here"
        ),
        "{prompt}"
    );
    assert_eq!(world.client.close().await, 0);
}

/// `mcp = false` keeps the bridge and leaves out the server and its prompt line; a server named
/// `pdd-kit` that the client passed is the one the session uses.
#[cfg(unix)]
#[tokio::test]
async fn pdd_kit_mcp_can_be_off_and_the_clients_server_wins() {
    let mut world = open_session_with(
        vec![text_reply("done")],
        json!([]),
        "always-approve",
        json!({"outcome": "cancelled"}),
        |home| {
            format!(
                "[pdd_kit]\nenabled = true\nmcp = false\ncommand = \"{}\"\n",
                fake_pdd_kit(home).display()
            )
        },
    )
    .await;
    world.prompt("go").await;
    let first = world.requests.lock().unwrap()[0].clone();
    assert!(!offered_tools(&first).iter().any(|t| t.starts_with("mcp__")));
    let prompt = first["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(prompt.contains("PDD Kit environment:"), "{prompt}");
    assert!(!prompt.contains("ast_grep"), "{prompt}");
    assert_eq!(world.client.close().await, 0);

    // The client's `pdd-kit` (here with an environment variable that tells it apart) is used.
    let mut theirs = mock_server(&[("WHO", "client")]);
    theirs["name"] = json!("pdd-kit");
    let mut world = open_session_with(
        vec![
            tool_call("mcp__pdd-kit__env_value", json!({"name": "WHO"})),
            text_reply("done"),
        ],
        json!([theirs]),
        "always-approve",
        json!({"outcome": "cancelled"}),
        |home| {
            format!(
                "[pdd_kit]\nenabled = true\ncommand = \"{}\"\n",
                fake_pdd_kit(home).display()
            )
        },
    )
    .await;
    world.prompt("go").await;
    assert_eq!(world.tool_results(), ["client"]);
    assert!(!world.agent_messages().iter().any(|m| m.contains("twice")));
    assert_eq!(world.client.close().await, 0);
}

/// A script of `codemode` calls an MCP tool: it gets the result object of the server, the call
/// asks like a direct one, and the result for the model has only what the script returns.
#[tokio::test]
async fn a_script_of_codemode_calls_mcp_tools() {
    let code = "const names = searchTools('echo').map((t) => t.name);
        const echo = await tools.mcp__mock__echo({text: 'from a script'});
        const data = await tools.mcp__mock__structured({});
        const error = await tools.mcp__mock__fail({message: 'broken'}).catch((e) => e.message);
        const picture = (await tools.mcp__mock__image({})).content.find((c) => c.type === 'image');
        image(picture);
        return {names, text: echo.content[0].text, data: typeof data.structuredContent, error}";
    let mut world = open_session_with(
        vec![
            tool_call("codemode", json!({"code": code})),
            text_reply("done"),
        ],
        json!([mock_server(&[])]),
        "ask",
        json!({"outcome": "selected", "optionId": "allow-once"}),
        |_| "[codemode]\nenabled = true\n".into(),
    )
    .await;

    world.prompt("go").await;

    let result: Value = serde_json::from_str(&world.tool_results()[0]).unwrap();
    assert_eq!(result["names"], json!(["mcp__mock__echo"]));
    assert_eq!(result["text"], "echo: from a script");
    assert_eq!(result["data"], "object");
    assert!(
        result["error"].as_str().unwrap().contains("broken"),
        "{result}"
    );
    assert_eq!(world.permission_questions(), 4);
    let entries = world.entries();
    let message = entries
        .iter()
        .find(|e| e["message"]["role"] == "toolResult")
        .unwrap();
    assert_eq!(message["message"]["content"][1]["type"], "image");
}
