//! Code mode over stdio (`src/codemode.rs`): a fake model writes JavaScript programs, and the
//! real `pi-rust` runs them in its worker process. What counts here is that each call of a
//! program goes through the permission check of the session.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

mod support;
use support::*;

const ON: &str = "[codemode]\nenabled = true\n";

struct Run {
    client: Client,
    requests: Arc<Mutex<Vec<Value>>>,
    session: String,
    _home: tempfile::TempDir,
    _project: tempfile::TempDir,
    work: PathBuf,
}

fn program(code: &str) -> String {
    tool_call("codemode", &json!({"code": code}))
}

fn allow() -> Value {
    json!({"outcome": "selected", "optionId": "allow-once"})
}

fn reject() -> Value {
    json!({"outcome": "selected", "optionId": "reject-once"})
}

impl Run {
    async fn start(permission: &str, extra: &str, bodies: Vec<String>) -> Self {
        let (url, requests) = fake_model(bodies).await;
        let home = tempfile::tempdir().unwrap();
        agent_toml(home.path(), &url, permission);
        let config = home.path().join("agent.toml");
        let text = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{text}{extra}")).unwrap();
        // Not in the home: Auto protects that folder.
        let project = tempfile::tempdir().unwrap();
        let work = project.path().to_path_buf();
        let mut client = Client::spawn(home.path(), reject());
        client
            .call("initialize", json!({"protocolVersion": 1}))
            .await;
        let new = client
            .call("session/new", json!({"cwd": work, "mcpServers": []}))
            .await;
        Self {
            client,
            requests,
            session: new["result"]["sessionId"].as_str().unwrap().into(),
            _home: home,
            _project: project,
            work,
        }
    }

    /// One program in one turn: what the model got back.
    async fn result(permission: &str, extra: &str, code: &str, answer: Value) -> (Self, String) {
        let bodies = vec![program(code), text_reply("done")];
        let mut run = Self::start(permission, extra, bodies).await;
        run.client.permission_answer = answer;
        run.prompt("go").await;
        let text = run.last_text(1);
        (run, text)
    }

    async fn prompt(&mut self, text: &str) -> String {
        let params = json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]});
        let answer = self.client.call("session/prompt", params).await;
        answer["result"]["stopReason"]
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"))
            .to_string()
    }

    fn titles(&self) -> Vec<String> {
        self.questions()
            .iter()
            .map(|q| q["title"].as_str().unwrap().to_string())
            .collect()
    }

    fn questions(&self) -> Vec<Value> {
        self.client
            .seen
            .iter()
            .filter(|m| m["method"] == "session/request_permission")
            .map(|m| m["params"]["toolCall"].clone())
            .collect()
    }

    fn request(&self, index: usize) -> Value {
        self.requests.lock().unwrap()[index].clone()
    }

    fn tools(&self, request: usize) -> Vec<String> {
        let request = self.request(request);
        let tools = request["tools"].as_array().unwrap();
        tools
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The text of the last message in the request with this index.
    fn last_text(&self, request: usize) -> String {
        let request = self.request(request);
        let message = request["messages"].as_array().unwrap().last().unwrap();
        message["content"].as_str().unwrap_or_default().to_string()
    }

    /// The text that the client got.
    fn said(&self) -> String {
        self.client
            .updates("agent_message_chunk")
            .iter()
            .filter_map(|u| u["content"]["text"].as_str())
            .collect()
    }
}

#[tokio::test]
async fn it_is_off_until_the_user_turns_it_on_and_the_session_keeps_the_choice() {
    let bodies = vec![
        text_reply("a"),
        text_reply("b"),
        text_reply("c"),
        text_reply("d"),
    ];
    let mut run = Run::start("ask", "", bodies).await;
    run.prompt("one").await;
    assert!(!run.tools(0).contains(&"codemode".to_string()));
    run.prompt("/codemode").await;
    assert!(run.said().contains("Code mode is off"));
    run.prompt("/codemode on").await;
    assert!(run.said().contains("Code mode is on"));
    run.prompt("two").await;
    assert!(run.tools(1).contains(&"codemode".to_string()));
    let system = run.request(1)["messages"][0]["content"].to_string();
    assert!(system.contains("Use `codemode` when a job needs many tool calls"));

    // The session is opened again in a new process.
    let home = run._home.path().to_path_buf();
    run.client = Client::spawn(&home, reject());
    run.client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let params = json!({"sessionId": run.session, "cwd": run.work, "mcpServers": []});
    run.client.call("session/load", params).await;
    run.prompt("three").await;
    assert!(run.tools(2).contains(&"codemode".to_string()));
    run.prompt("/codemode off").await;
    run.prompt("four").await;
    assert!(!run.tools(3).contains(&"codemode".to_string()));
}

#[tokio::test]
async fn a_program_reads_with_no_question_and_only_its_output_comes_back() {
    let bodies = vec![
        program(
            "const names = (await tools.find({pattern: '*.txt'})).split('\\n');
             const texts = await Promise.all(names.map((path) => tools.read({path})));
             return names.filter((_, i) => texts[i].includes('needle'))",
        ),
        text_reply("done"),
    ];
    let mut run = Run::start("ask", ON, bodies).await;
    for i in 0..20 {
        let text = if i == 7 { "a needle" } else { "hay" };
        std::fs::write(run.work.join(format!("{i:02}.txt")), text.repeat(100)).unwrap();
    }
    run.prompt("go").await;
    assert_eq!(run.last_text(1), r#"["07.txt"]"#);
    assert!(run.questions().is_empty());
    // Invariant 1: the client sees one call, and no call of the program.
    let calls = run.client.updates("tool_call");
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0]["title"], "codemode (3 lines)");
    // Not `execute`: a client would draw a shell command, with no place for the blocks.
    assert_eq!(calls[0]["kind"], "other");
}

#[tokio::test]
async fn in_ask_each_call_that_can_change_something_asks_with_its_real_arguments() {
    let code =
        "const name = 'a' + '.txt'; await tools.write({path: name, content: 'x'}); return 'ok'";
    let (run, text) = Run::result("ask", ON, code, allow()).await;
    assert_eq!(text, "ok");
    assert_eq!(run.titles(), ["write (from a codemode script)"]);
    assert_eq!(run.questions()[0]["rawInput"]["path"], "a.txt");
    assert_eq!(
        std::fs::read_to_string(run.work.join("a.txt")).unwrap(),
        "x"
    );

    let (run, text) = Run::result("ask", ON, code, reject()).await;
    assert!(text.contains("ToolError: User denied permission"), "{text}");
    assert!(
        text.contains("1. write {\"path\":\"a.txt\",\"content\":\"x\"}: failed"),
        "{text}"
    );
    assert!(!run.work.join("a.txt").exists());
}

#[tokio::test]
async fn a_program_can_go_on_after_a_refusal() {
    let code = "try { await tools.bash({command: 'echo hi'}) } catch (e) { return 'refused: ' + e.message }";
    let (_, text) = Run::result("ask", ON, code, reject()).await;
    assert_eq!(text, "refused: User denied permission");
}

/// Invariant 9d: Auto judges each call on the files as the calls before it left them, also when
/// the script starts all of them at once. The third call replaces a file that only the first one
/// made, and that git does not know, so it asks. Judged at the start, it would not.
#[tokio::test]
async fn in_auto_each_call_is_judged_after_the_one_before_it_ran() {
    let code = "const w = (path, content) => tools.write({path, content});
        await Promise.all([w('a.txt', '1'), w('b.txt', '2'), w('a.txt', '3')]);
        return (await tools.read({path: 'a.txt'}))";
    let config = format!("{ON}[auto]\nclassifier = \"rules\"\n");
    let (mut run, text) = Run::result("auto", &config, code, allow()).await;
    assert_eq!(text, "3");
    assert_eq!(
        run.titles(),
        ["write (from a codemode script; Auto: overwrites a file that git cannot restore)"]
    );
    assert_eq!(run.questions()[0]["rawInput"]["content"], "3");
    run.prompt("/auto-log").await;
    let log = run.said();
    assert!(
        log.contains("Auto decisions in this session: 3 (allowed 2, asked 1)"),
        "{log}"
    );
    assert!(!log.contains("parallel_batch"), "{log}");
}

#[tokio::test]
async fn in_auto_a_call_that_the_rules_do_not_allow_asks() {
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("x.txt").display().to_string();
    let code = format!(
        "await tools.write({{path: {}, content: 'x'}}); return 1",
        json!(target)
    );
    let config = format!("{ON}[auto]\nclassifier = \"rules\"\n");
    let (run, text) = Run::result("auto", &config, &code, reject()).await;
    assert!(text.contains("User denied permission"), "{text}");
    let titles = run.titles();
    assert_eq!(titles.len(), 1);
    assert!(
        titles[0].starts_with("write (from a codemode script; Auto: "),
        "{titles:?}"
    );
    assert!(!outside.path().join("x.txt").exists());
}

#[tokio::test]
async fn in_plan_mode_a_program_changes_no_file() {
    let code = "const e = await tools.write({path: 'a.txt', content: 'x'}).catch((e) => e.message); return e";
    let bodies = vec![program(code), text_reply("done")];
    let mut run = Run::start("always-approve", ON, bodies).await;
    run.prompt("/plan on").await;
    run.prompt("go").await;
    assert!(
        run.last_text(1).contains("no file was changed"),
        "{}",
        run.last_text(1)
    );
    assert!(!run.work.join("a.txt").exists());
}

#[tokio::test]
async fn the_user_can_ask_to_see_each_program() {
    let config = format!("{ON}require_approval = true\n");
    let (run, text) = Run::result("ask", &config, "return 1", reject()).await;
    assert_eq!(run.titles(), ["codemode"]);
    assert_eq!(run.questions()[0]["rawInput"]["code"], "return 1");
    assert!(text.contains("User denied permission"), "{text}");
}

#[tokio::test]
async fn the_mode_only_leaves_the_tools_to_programs() {
    let bodies = vec![text_reply("a")];
    let mut run = Run::start("ask", &format!("{ON}mode = \"only\"\n"), bodies).await;
    run.prompt("go").await;
    let tools = run.tools(0);
    for hidden in [
        "read",
        "bash",
        "edit",
        "write",
        "grep",
        "find",
        "ls",
        "fetch_url",
    ] {
        assert!(!tools.contains(&hidden.to_string()), "{tools:?}");
    }
    // What a program cannot call stays.
    assert!(
        tools.contains(&"task".to_string()) && tools.contains(&"codemode".to_string()),
        "{tools:?}"
    );
    let request = run.request(0);
    let codemode = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "codemode")
        .unwrap();
    let text = codemode["function"]["description"].as_str().unwrap();
    assert!(text.contains("- read({ path: string;"), "{text}");
}

/// The tools go out of the model's list, but its scripts still read skills and search files.
#[tokio::test]
async fn the_mode_only_keeps_the_skills_and_the_search_scope_in_the_prompt() {
    let mut prompts = Vec::new();
    for mode in ["hybrid", "only"] {
        let extra = format!("{ON}mode = \"{mode}\"\n");
        let mut run = Run::start("ask", &extra, vec![text_reply("a")]).await;
        run.prompt("go").await;
        prompts.push(run.request(0)["messages"][0]["content"].to_string());
    }
    for text in [
        "<available_skills>",
        "Stay within the current working directory when searching files",
    ] {
        let found: Vec<bool> = prompts.iter().map(|p| p.contains(text)).collect();
        assert_eq!(found, [true, true], "{text:?} in the modes hybrid and only");
    }
}

#[tokio::test]
async fn a_program_cannot_call_itself_or_start_agents() {
    let code = "return ALL_TOOLS.map(t => t.name).sort()";
    let (_, text) = Run::result("ask", ON, code, reject()).await;
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!([
            "bash",
            "edit",
            "fetch_url",
            "find",
            "grep",
            "ls",
            "read",
            "write"
        ])
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bash_gives_its_exit_code_and_the_time_limit_holds() {
    let code = "const r = await tools.bash({command: 'echo out; exit 3'}); return r";
    let (_, text) = Run::result("always-approve", ON, code, reject()).await;
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({"output": "out\n", "exit_code": 3, "truncated": false})
    );
    let config = format!("{ON}timeout_seconds = 1\n");
    let code = "await tools.bash({command: 'echo $$ > pid; sleep 30'}); return 1";
    let (run, text) = Run::result("always-approve", &config, code, reject()).await;
    assert!(
        text.contains("more than 1 s") && text.contains("1. bash"),
        "{text}"
    );
    // The command does not stay.
    let pid = std::fs::read_to_string(run.work.join("pid")).unwrap();
    let alive = std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!alive.success());
}

/// The time in which the user thinks is not the time of the program.
#[tokio::test]
async fn a_slow_answer_of_the_user_does_not_end_a_program() {
    let code = "await tools.write({path: 'a.txt', content: 'x'}); return 'ok'";
    let bodies = vec![program(code), text_reply("done")];
    let mut run = Run::start("ask", &format!("{ON}timeout_seconds = 1\n"), bodies).await;
    run.client.permission_answer = allow();
    run.client.before_answer = Some(Box::new(|_| {
        std::thread::sleep(std::time::Duration::from_millis(1_800));
    }));
    run.prompt("go").await;
    assert_eq!(run.last_text(1), "ok");
}

#[tokio::test]
async fn a_program_with_an_error_says_what_ran() {
    let code = "await tools.write({path: 'a.txt', content: 'x'});\nnull.x";
    let (_, text) = Run::result("always-approve", ON, code, reject()).await;
    assert!(
        text.starts_with("The script failed at line 2: TypeError"),
        "{text}"
    );
    assert!(
        text.contains("What these calls did stays done:\n1. write"),
        "{text}"
    );
}

/// X15: the lists of blocks that the client got for the `codemode` call, in order.
fn blocks(run: &Run) -> Vec<Value> {
    let updates = run.client.updates("tool_call_update");
    let blocks = updates.iter().map(|u| u["_meta"]["pi/blocks"].clone());
    blocks.filter(Value::is_array).collect()
}

#[tokio::test]
async fn the_client_sees_the_calls_while_they_run_and_the_changed_files_at_the_end() {
    // The second call ends only after the client has seen the first one as done.
    let code = r#"
        await tools.write({path: "a.txt", content: "one"});
        await tools.bash({command: "sleep 1"});
        await tools.edit({path: "a.txt", edits: [{oldText: "one", newText: "two"}]});
        await tools.read({path: "missing.txt"}).catch(() => {});
        return "ok";
    "#;
    let (run, text) = Run::result("always-approve", ON, code, reject()).await;
    assert!(text.contains("ok"), "{text}");
    let seen = blocks(&run);
    let running = json!([
        {"text": "write a.txt", "status": "done"},
        {"text": "sleep 1", "status": "doing"},
    ]);
    assert!(seen.iter().any(|b| b[0]["items"] == running), "{seen:?}");
    assert_eq!(
        seen.last().unwrap(),
        &json!([
            {"kind": "checklist", "title": "4 of 4 calls, 1 failed", "items": [
                {"text": "write a.txt", "status": "done"},
                {"text": "sleep 1", "status": "done"},
                {"text": "edit a.txt", "status": "done"},
                {"text": "read missing.txt", "status": "failed"},
            ]},
            {"kind": "files", "title": "1 file changed", "items": [{"path": "a.txt"}]},
        ])
    );
}

#[tokio::test]
async fn a_failed_script_still_shows_what_it_changed() {
    let code = r#"await tools.write({path: "a.txt", content: "one"}); throw new Error("stop");"#;
    let (run, text) = Run::result("always-approve", ON, code, reject()).await;
    assert!(text.contains("stop"), "{text}");
    let seen = blocks(&run);
    assert_eq!(seen.last().unwrap()[1]["title"], "1 file changed");
}

#[tokio::test]
async fn a_script_with_no_calls_has_no_blocks() {
    let (run, text) = Run::result("always-approve", ON, "return 1 + 1", reject()).await;
    assert!(text.contains('2'), "{text}");
    assert_eq!(blocks(&run), Vec::<Value>::new());
}
