//! Plan mode over stdio (`crates/zycode-acp/src/plan.rs`): what a client sees, what the model
//! gets, and which files are written. `packages/pi-agent-cli/tests/test_plan_mode_wire.py` has
//! the same scenarios for `pi-python`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

mod support;
use support::*;

struct Run {
    client: Client,
    requests: Arc<Mutex<Vec<Value>>>,
    session: String,
    home: tempfile::TempDir,
    work: PathBuf,
}

fn picked(option: &str) -> Value {
    json!({"outcome": "selected", "optionId": option})
}

fn plan_call() -> String {
    tool_call(
        "submit_plan",
        &json!({"plan": "# The plan\n\nWrite a.txt."}),
    )
}

/// The model's `write` of `path`, relative to the session's folder.
fn write(path: &str) -> String {
    tool_call("write", &json!({"path": path, "content": "code\n"}))
}

impl Run {
    async fn start(permission: &str, extra: &str, bodies: Vec<String>) -> Self {
        let (url, requests) = fake_model(bodies).await;
        let home = tempfile::tempdir().unwrap();
        agent_toml(home.path(), &url, permission);
        let config = home.path().join("agent.toml");
        let text = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{text}{extra}")).unwrap();
        let work = home.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
        let session = open(&mut client, &work, "zypi").await;
        Self {
            client,
            requests,
            session,
            home,
            work,
        }
    }

    async fn mode(&mut self, mode: &str) -> Value {
        let params = json!({"sessionId": self.session, "modeId": mode});
        self.client.call("session/set_mode", params).await
    }

    async fn prompt(&mut self, text: &str) -> String {
        let params = json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]});
        let answer = self.client.call("session/prompt", params).await;
        answer["result"]["stopReason"]
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"))
            .to_string()
    }

    /// Read messages up to the one that `found` takes.
    async fn until(&mut self, found: impl Fn(&Value) -> bool) -> Value {
        loop {
            let line = self.client.stdout.next_line().await.unwrap().unwrap();
            let message: Value = serde_json::from_str(&line).unwrap();
            self.client.seen.push(message.clone());
            if found(&message) {
                return message;
            }
        }
    }

    fn questions(&self) -> Vec<Value> {
        self.client
            .seen
            .iter()
            .filter(|m| m["method"] == "session/request_permission")
            .map(|m| m["params"].clone())
            .collect()
    }

    /// The modes that the client was told, in order.
    fn modes(&self) -> Vec<String> {
        self.client
            .updates("current_mode_update")
            .iter()
            .map(|u| u["currentModeId"].as_str().unwrap().to_string())
            .collect()
    }

    /// The `mode` option that the client was told last.
    fn mode_option(&self) -> Value {
        let updates = self.client.updates("config_option_update");
        let options = updates.last().unwrap()["configOptions"]
            .as_array()
            .unwrap()
            .clone();
        options.into_iter().find(|o| o["id"] == "mode").unwrap()
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    /// The text of the last message in the request with this index.
    fn last_text(&self, request: usize) -> String {
        let requests = self.requests();
        let message = requests[request]["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        message["content"].to_string()
    }

    fn system(&self, request: usize) -> String {
        self.requests()[request]["messages"][0]["content"].to_string()
    }
}

async fn open(client: &mut Client, work: &Path, name: &str) -> String {
    let info = json!({"name": name, "version": "1"});
    client
        .call(
            "initialize",
            json!({"protocolVersion": 1, "clientInfo": info}),
        )
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    new["result"]["sessionId"].as_str().unwrap().to_string()
}

fn tools(request: &Value) -> Vec<String> {
    let tools = request["tools"].as_array().unwrap();
    tools
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect()
}

/// `always-approve` under Plan mode: the edit is refused with no question, the plan is asked
/// about, and the code is written with no question after the yes.
#[tokio::test]
async fn always_approve_writes_no_code_before_the_plan_is_approved() {
    let bodies = vec![
        write("a.txt"),
        plan_call(),
        write("a.txt"),
        text_reply("done"),
    ];
    let mut run = Run::start("always-approve", "", bodies).await;
    let answer = run.mode("plan").await;
    assert!(answer.get("error").is_none(), "{answer}");
    assert_eq!(run.mode_option()["currentValue"], "plan");
    let early = run.work.join("a.txt");
    run.client.permission_answer = picked("approve-plan");
    run.client.before_answer = Some(Box::new(move |_| assert!(!early.exists())));
    assert_eq!(run.prompt("make a.txt").await, "end_turn");

    assert!(run.last_text(1).contains("no file was changed"));
    let questions = run.questions();
    assert_eq!(questions.len(), 1, "only the plan is asked about");
    let call = &questions[0]["toolCall"];
    assert_eq!(call["kind"], "switch_mode");
    assert_eq!(call["_meta"]["pi/toolName"], "submit_plan");
    let shown = call["content"][0]["content"]["text"].as_str().unwrap();
    assert!(shown.starts_with("# The plan"));
    assert_eq!(call["rawInput"]["plan"], shown);
    let kinds: Vec<&str> = questions[0]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["allow_once", "reject_once"]);
    // The copy of the plan is in the home, not in the project.
    let saved = Path::new(call["rawInput"]["path"].as_str().unwrap());
    assert!(saved.starts_with(run.home.path().join("plans")));
    assert_eq!(
        std::fs::read_to_string(saved).unwrap(),
        "# The plan\n\nWrite a.txt."
    );

    assert_eq!(run.modes(), ["plan", "always-approve"]);
    assert!(run.last_text(2).contains("The user approved the plan"));
    assert_eq!(
        std::fs::read_to_string(run.work.join("a.txt")).unwrap(),
        "code\n"
    );
}

/// Under `ask` the plan can also turn Auto on; the plain yes does not.
#[tokio::test]
async fn the_plan_can_be_approved_with_auto_only_under_ask() {
    for (option, after) in [("approve-plan-auto", "auto"), ("approve-plan", "ask")] {
        let mut run = Run::start("ask", "", vec![plan_call(), text_reply("done")]).await;
        run.mode("plan").await;
        run.client.permission_answer = picked(option);
        run.prompt("go").await;
        assert_eq!(
            run.questions()[0]["options"][1]["optionId"],
            "approve-plan-auto"
        );
        assert_eq!(run.modes(), ["plan", after]);
        // The notice of Auto does not run into the text of the model.
        let gap = run
            .client
            .updates("agent_message_chunk")
            .iter()
            .any(|u| u["content"]["text"] == "\n\n");
        assert_eq!(gap, after == "auto");
    }
}

/// "Keep planning" ends the turn and stays in Plan mode. An option that the client added
/// itself, or no answer, is no approval either.
#[tokio::test]
async fn only_the_options_of_the_question_approve_a_plan() {
    for answer in [
        picked("reject-plan"),
        picked("enable-always-approve"),
        picked("allow-once"),
        json!({"outcome": "cancelled"}),
    ] {
        let bodies = vec![plan_call(), text_reply("not reached")];
        let mut run = Run::start("always-approve", "", bodies).await;
        run.mode("plan").await;
        run.client.permission_answer = answer.clone();
        assert_eq!(run.prompt("go").await, "end_turn");
        assert_eq!(run.requests().len(), 1, "the turn stops: {answer}");
        assert_eq!(run.modes(), ["plan"], "{answer}");
    }
}

/// `/plan <task>`: Plan mode is on, the model gets the task and the Plan line of the prompt.
#[tokio::test]
async fn the_command_plans_a_task_and_turns_plan_mode_off() {
    let mut run = Run::start("ask", "", vec![text_reply("a"), text_reply("b")]).await;
    run.prompt("/plan add a cache").await;
    assert_eq!(run.modes(), ["plan"]);
    assert!(run.last_text(0).contains("add a cache"));
    assert!(!run.last_text(0).contains("/plan"));
    assert!(run.system(0).contains("Plan mode is on."));
    assert!(!run.system(0).contains("PDD Kit is on"));
    run.prompt("/plan off").await;
    assert_eq!(run.requests().len(), 1, "no model call");
    assert_eq!(run.modes(), ["plan", "ask"]);
    run.prompt("hi").await;
    assert!(!run.system(1).contains("Plan mode is on."));
    let commands = run.client.updates("available_commands_update");
    let names = commands[0]["availableCommands"].to_string();
    assert!(names.contains("\"plan\""), "{names}");
}

/// The model turns Plan mode on by itself, with no question; its next edit is refused.
#[tokio::test]
async fn the_model_can_enter_plan_mode() {
    let bodies = vec![
        tool_call(
            "enter_plan",
            &json!({"reason": "Three files change together"}),
        ),
        write("a.txt"),
        text_reply("done"),
    ];
    let mut run = Run::start("always-approve", "", bodies).await;
    run.prompt("refactor").await;
    assert!(run.questions().is_empty());
    assert_eq!(run.modes(), ["plan"]);
    assert!(!run.work.join("a.txt").exists());
    let calls = run.client.updates("tool_call");
    assert_eq!(calls[0]["title"], "Plan mode: Three files change together");
}

/// The user leaves Plan mode while the plan waits for an answer: a yes that comes after that
/// approves nothing, and the model cannot go back into Plan mode in this turn.
#[tokio::test]
async fn leaving_plan_mode_with_an_open_question_is_no_approval() {
    let bodies = vec![
        plan_call(),
        tool_call("enter_plan", &json!({"reason": "again"})),
        text_reply("done"),
        tool_call("enter_plan", &json!({"reason": "a new message"})),
        text_reply("done"),
    ];
    let mut run = Run::start("ask", "", bodies).await;
    run.mode("plan").await;
    let prompt = json!({"sessionId": run.session, "prompt": [{"type": "text", "text": "go"}]});
    run.client
        .send(json!({"jsonrpc": "2.0", "id": 100, "method": "session/prompt", "params": prompt}))
        .await;
    let question = run
        .until(|m| m["method"] == "session/request_permission")
        .await;
    run.mode("ask").await;
    run.client
        .send(json!({"jsonrpc": "2.0", "id": question["id"],
            "result": {"outcome": picked("approve-plan")}}))
        .await;
    run.until(|m| m["id"] == 100).await;
    assert!(run.last_text(1).contains("The user turned Plan mode off"));
    assert!(run.last_text(2).contains("The user turned Plan mode off"));
    assert_eq!(run.modes(), ["plan", "ask"]);
    run.prompt("next").await;
    assert_eq!(run.modes(), ["plan", "ask", "plan"]);
}

/// The user leaves Plan mode with the question open and then says no: the turn ends.
#[tokio::test]
async fn a_no_after_the_user_left_plan_mode_ends_the_turn() {
    let mut run = Run::start("ask", "", vec![plan_call(), text_reply("not reached")]).await;
    run.mode("plan").await;
    let prompt = json!({"sessionId": run.session, "prompt": [{"type": "text", "text": "go"}]});
    run.client
        .send(json!({"jsonrpc": "2.0", "id": 100, "method": "session/prompt", "params": prompt}))
        .await;
    let question = run
        .until(|m| m["method"] == "session/request_permission")
        .await;
    run.mode("default").await;
    run.client
        .send(json!({"jsonrpc": "2.0", "id": question["id"],
            "result": {"outcome": picked("reject-plan")}}))
        .await;
    run.until(|m| m["id"] == 100).await;
    assert_eq!(run.requests().len(), 1, "the turn stops");
    assert_eq!(run.modes(), ["plan", "ask"]);
}

/// A session that was planning is in Plan mode when another process opens it.
#[tokio::test]
async fn plan_mode_is_on_after_the_session_is_opened_again() {
    let mut run = Run::start("always-approve", "", vec![text_reply("hello")]).await;
    run.mode("plan").await;
    run.prompt("hi").await;
    let Run {
        client,
        session,
        home,
        work,
        ..
    } = run;
    assert_eq!(client.close().await, 0);
    let mut again = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    again
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let load = json!({"sessionId": session, "cwd": work, "mcpServers": []});
    let answer = again.call("session/load", load).await;
    assert_eq!(answer["result"]["modes"]["currentModeId"], "plan");
    // `default` leaves Plan mode and keeps the mode under it; before that the client is told
    // that the session is in Plan mode.
    again
        .call(
            "session/set_mode",
            json!({"sessionId": session, "modeId": "default"}),
        )
        .await;
    let told = again.updates("current_mode_update");
    let told: Vec<&str> = told
        .iter()
        .map(|u| u["currentModeId"].as_str().unwrap())
        .collect();
    assert_eq!(told, ["plan", "always-approve"]);
}

/// The pager's notification changes the mode under Plan mode and does not end Plan mode.
#[tokio::test]
async fn the_mode_notification_does_not_end_plan_mode() {
    let bodies = vec![write("a.txt"), text_reply("done")];
    let mut run = Run::start("ask", "", bodies).await;
    run.mode("plan").await;
    run.client
        .send(json!({"jsonrpc": "2.0", "method": "_pi/yolo_mode_changed",
            "params": {"permission_mode": "always-approve"}}))
        .await;
    run.prompt("go").await;
    assert!(!run.work.join("a.txt").exists());
    assert_eq!(run.mode_option()["currentValue"], "plan");
    run.mode("default").await;
    assert_eq!(run.mode_option()["currentValue"], "always-approve");
}

/// The chat gateway has no Plan mode: no mode, no command, no tools.
#[tokio::test]
async fn the_chat_gateway_has_no_plan_mode() {
    let mut run = Run::start("ask", "", vec![text_reply("a")]).await;
    let session = open(&mut run.client, &run.work.clone(), "zycode-chat").await;
    run.session = session;
    let answer = run.mode("plan").await;
    assert_eq!(answer["error"]["data"]["reason"], "unknown mode");
    run.prompt("/plan a thing").await;
    let requests = run.requests();
    let names = tools(&requests[0]);
    assert!(!names.iter().any(|n| n.ends_with("_plan")), "{names:?}");
    assert!(names.contains(&"write".to_string()));
}

/// `_meta.planMode: false` (register item X7): this session has no Plan mode, whatever the client.
#[tokio::test]
async fn a_session_that_is_opened_without_plan_mode_has_none() {
    let mut run = Run::start("ask", "", vec![text_reply("a")]).await;
    let meta = json!({"planMode": false});
    let params = json!({"cwd": run.work, "mcpServers": [], "_meta": meta});
    let new = run.client.call("session/new", params).await;
    let modes = new["result"]["modes"]["availableModes"].to_string();
    assert!(!modes.contains("plan"), "{modes}");
    run.session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let answer = run.mode("plan").await;
    assert_eq!(answer["error"]["data"]["reason"], "unknown mode");
    run.prompt("/plan a thing").await;
    let names = tools(&run.requests()[0]);
    assert!(!names.iter().any(|n| n.ends_with("_plan")), "{names:?}");
}

/// Shell commands in Plan mode under `always-approve`: a command that only reads runs, any
/// other is asked about.
#[tokio::test]
async fn a_shell_command_that_can_write_is_asked_about() {
    let bash = |command: &str| tool_call("bash", &json!({"command": command}));
    let bodies = vec![bash("ls"), bash("touch a.txt"), text_reply("done")];
    let mut run = Run::start("always-approve", "", bodies).await;
    run.mode("plan").await;
    run.client.permission_answer = picked("reject-once");
    run.prompt("go").await;
    let questions = run.questions();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0]["toolCall"]["title"], "bash (Plan mode)");
    assert_eq!(
        questions[0]["toolCall"]["rawInput"]["command"],
        "touch a.txt"
    );
    assert!(!run.work.join("a.txt").exists());
}

/// PDD Plan mode: `plans/` is written with no question, a source file is asked about once, and
/// the approval lists the change and asks to prove.
#[cfg(unix)]
#[tokio::test]
async fn a_pdd_plan_writes_contracts_after_one_question_for_each_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let fake = tempfile::tempdir().unwrap();
    let program = fake.path().join("pdd-kit");
    std::fs::write(
        &program,
        format!(
            r#"#!/bin/sh
echo "export PATH='{}':\"\$PATH\""
"#,
            fake.path().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let contract = |text: &str| tool_call("write", &json!({"path": "src/a.rs", "content": text}));
    let plan = "Status: ready to prove\n\n# A\n\n## Decisions\n\n- Round up? Assumes no.\n";
    let bodies = vec![
        tool_call("write", &json!({"path": "plans/a.md", "content": plan})),
        contract("one\n"),
        contract("one\ntwo\n"),
        tool_call("submit_plan", &json!({"path": "plans/a.md"})),
        text_reply("done"),
    ];
    let extra = format!(
        "[git]\nenabled = false\n[pdd_kit]\nenabled = true\ncommand = \"{}\"\n",
        program.display()
    );
    let mut run = Run::start("always-approve", &extra, bodies).await;
    run.mode("plan").await;
    run.client.first_answers = [picked("allow-file-in-plan"), picked("approve-plan")].into();
    run.prompt("go").await;
    let questions = run.questions();
    assert_eq!(questions.len(), 2, "{questions:?}");
    assert_eq!(
        questions[0]["toolCall"]["title"],
        "write (Plan mode: first change of this file)"
    );
    assert_eq!(questions[0]["options"][1]["kind"], "allow_always");
    let shown = questions[1]["toolCall"]["rawInput"]["plan"]
        .as_str()
        .unwrap();
    assert!(shown.contains("- `src/a.rs` +2 -0"), "{shown}");
    assert!(shown.contains("assumes an answer):**\n\n- Round up? Assumes no."));
    assert_eq!(
        questions[1]["options"][0]["name"],
        "Prove it with these assumptions"
    );
    assert!(run.system(0).contains("PDD Kit is on."));
    assert!(run.last_text(4).contains("asked to prove `plans/a.md`"));
}
