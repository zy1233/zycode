//! Dual-adapter scenario tests (Phase 3, step S4 of
//! docs/specs/2026-12-15-phase3-in-process-pi-rust.md): each scenario runs once through the ACP
//! program (`pi-rust` over stdio) and once through the typed session service in this process
//! (`PiSessionService::in_process`), with the mock model. The events (as the ACP program writes
//! them), the permission questions and the answers to the requests must be the same after the
//! values that change from run to run (paths, UUIDs, times) are replaced.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use zycode_acp::agent::Agent;
use zycode_acp::service::{PiSessionService, wire_event};
use zycode_core::StreamFn;
use zycode_llm::MockStream;
use zycode_llm::mock::ScriptedCall;
use zycode_session::{
    BackendEvent, BtwCancelRequest, BtwRequest, BtwTurn, DeleteSessionRequest, ServiceError,
    ServiceResult, SessionClient, SessionService, SteerRequest, acp,
};

/// The session of every scenario (a UUID, so that a load of it is not refused).
const SID: &str = "0193a3a5-0000-7000-8000-0000000000a1";

/// One request or notification of a scenario.
#[derive(Clone)]
enum Step {
    /// `session/new` in the project folder, with this `_meta` (the session id is added).
    New(Value),
    Prompt(&'static str),
    /// A prompt that runs while the first question that is not about the project waits: these
    /// steps run, then the question is answered.
    PromptAtQuestion(&'static str, Vec<Step>),
    Steer(&'static str, &'static str),
    Cancel,
    Btw(&'static str, &'static str),
    BtwCancel(&'static str),
    SetMode(&'static str),
    SetConfig(&'static str, &'static str),
    List,
    Close,
    Load,
    Resume,
    Delete,
}

impl Step {
    /// The JSON-RPC method and params of the step.
    fn wire(&self, cwd: &Path) -> (&'static str, Value) {
        match self {
            Step::New(meta) => {
                let mut meta = meta.as_object().cloned().unwrap_or_default();
                meta.insert("sessionId".into(), SID.into());
                (
                    "session/new",
                    json!({"cwd": cwd, "mcpServers": [], "_meta": meta}),
                )
            }
            Step::Prompt(text) | Step::PromptAtQuestion(text, _) => (
                "session/prompt",
                json!({"sessionId": SID, "prompt": [{"type": "text", "text": text}]}),
            ),
            Step::Steer(text, id) => (
                "_pi/session/steer",
                json!({"sessionId": SID, "prompt": [{"type": "text", "text": text}], "steerId": id}),
            ),
            Step::Cancel => ("session/cancel", json!({"sessionId": SID})),
            Step::Btw(id, text) => (
                "_pi/session/btw",
                json!({
                    "sessionId": SID,
                    "btwId": id,
                    "prompt": [{"type": "text", "text": text}],
                    "history": [{"role": "user", "text": "q"}, {"role": "assistant", "text": "a"}],
                }),
            ),
            Step::BtwCancel(id) => (
                "_pi/session/btw_cancel",
                json!({"sessionId": SID, "btwId": id}),
            ),
            Step::SetMode(mode) => (
                "session/set_mode",
                json!({"sessionId": SID, "modeId": mode}),
            ),
            Step::SetConfig(id, value) => (
                "session/set_config_option",
                json!({"sessionId": SID, "configId": id, "value": value}),
            ),
            Step::List => ("session/list", json!({})),
            Step::Close => ("session/close", json!({"sessionId": SID})),
            Step::Load => (
                "session/load",
                json!({"sessionId": SID, "cwd": cwd, "mcpServers": []}),
            ),
            Step::Resume => (
                "session/resume",
                json!({"sessionId": SID, "cwd": cwd, "mcpServers": []}),
            ),
            Step::Delete => ("_pi/session/delete", json!({"sessionId": SID})),
        }
    }
}

/// What one path saw: the events and questions in order, and the answer to each request.
#[derive(Default)]
struct Seen {
    events: Vec<Value>,
    answers: Vec<Value>,
}

struct Scenario {
    name: &'static str,
    /// The call that the mock model makes in each turn that has no tool result yet.
    tool_call: Option<Value>,
    /// The answer to every permission question.
    answer: &'static str,
    /// Make `.pi/SYSTEM.md` in the project, so that the project question is asked.
    project_prompt: bool,
    steps: Vec<Step>,
}

impl Scenario {
    fn folders(&self) -> (tempfile::TempDir, tempfile::TempDir) {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        if self.project_prompt {
            std::fs::create_dir(cwd.path().join(".pi")).unwrap();
            std::fs::write(cwd.path().join(".pi/SYSTEM.md"), "Be brief.\n").unwrap();
        }
        (home, cwd)
    }
}

fn is_project_question(params: &Value) -> bool {
    params["options"]
        .as_array()
        .is_some_and(|o| o.iter().any(|o| o["optionId"] == "trust-project"))
}

// ---- The ACP program over stdio ----

struct Stdio_ {
    child: Child,
    stdin: ChildStdin,
    stdout: tokio::io::Lines<BufReader<ChildStdout>>,
    next_id: i64,
    answer: &'static str,
    seen: Seen,
}

impl Stdio_ {
    fn spawn(home: &Path, scenario: &Scenario) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pi-rust"));
        command
            .env_remove("PI_TRUST_PROJECT_EXTENSIONS")
            .env_remove("ZYCODE_HOME")
            .env_remove("PI_TEST_TOOL_CALL")
            .env("PI_HOME", home)
            .env("PI_USE_MOCK", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(call) = &scenario.tool_call {
            command.env("PI_TEST_TOOL_CALL", call.to_string());
        }
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        Self {
            child,
            stdin,
            stdout,
            next_id: 0,
            answer: scenario.answer,
            seen: Seen::default(),
        }
    }

    async fn send(&mut self, message: Value) {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    /// Send a step. A request returns its id; a notification returns `None`.
    async fn start(&mut self, step: &Step, cwd: &Path) -> Option<i64> {
        let (method, params) = step.wire(cwd);
        if matches!(step, Step::Cancel) {
            self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
                .await;
            return None;
        }
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        Some(id)
    }

    async fn line(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(30), self.stdout.next_line())
            .await
            .expect("the agent answers in time")
            .unwrap()
            .expect("the agent is still there");
        serde_json::from_str(&line).unwrap()
    }

    /// Run a step to its answer. While a prompt with steps at its question waits, those steps run
    /// (their answers are kept in order) before the question is answered.
    async fn run(&mut self, step: &Step, cwd: &Path) {
        let Some(id) = self.start(step, cwd).await else {
            return;
        };
        let mut at_question = match step {
            Step::PromptAtQuestion(_, steps) => Some(steps.clone()),
            _ => None,
        };
        // The requests that run at the question, and the question that waits for them.
        let mut inner: Vec<i64> = Vec::new();
        let mut inner_answers: Vec<(i64, Value)> = Vec::new();
        let mut held: Option<Value> = None;
        let mut answer = None;
        while answer.is_none() || !inner.is_empty() {
            let message = self.line().await;
            if message["method"] == "session/request_permission" {
                self.seen.events.push(json!({
                    "question": message["params"],
                }));
                let project = is_project_question(&message["params"]);
                match at_question.take().filter(|_| !project) {
                    Some(steps) => {
                        for step in &steps {
                            if let Some(id) = self.start(step, cwd).await {
                                inner.push(id);
                            }
                        }
                        held = Some(message["id"].clone());
                        if inner.is_empty() {
                            self.reply_question(held.take().unwrap()).await;
                        }
                    }
                    None => self.reply_question(message["id"].clone()).await,
                }
                continue;
            }
            match message.get("method") {
                Some(method) => {
                    let mut event = message["params"].clone();
                    event["method"] = method.clone();
                    self.seen.events.push(event);
                }
                None => {
                    let got = message["id"].as_i64().unwrap();
                    let value = message
                        .get("result")
                        .map(|r| json!({"result": r}))
                        .unwrap_or_else(|| json!({"error": message["error"]}));
                    if got == id {
                        answer = Some(value);
                    } else if let Some(at) = inner.iter().position(|i| *i == got) {
                        inner.remove(at);
                        inner_answers.push((got, value));
                        if inner.is_empty()
                            && let Some(question) = held.take()
                        {
                            self.reply_question(question).await;
                        }
                    }
                }
            }
        }
        inner_answers.sort_by_key(|(id, _)| *id);
        self.seen
            .answers
            .extend(inner_answers.into_iter().map(|(_, v)| v));
        self.seen.answers.push(answer.unwrap());
    }

    async fn reply_question(&mut self, id: Value) {
        let outcome = json!({"outcome": "selected", "optionId": self.answer});
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}}))
            .await;
    }

    /// The events that come after the last answer (a setup, a side chat's end).
    async fn settle(mut self) -> Seen {
        while let Ok(Ok(Some(line))) =
            tokio::time::timeout(Duration::from_millis(500), self.stdout.next_line()).await
        {
            let message: Value = serde_json::from_str(&line).unwrap();
            if let Some(method) = message.get("method") {
                let mut event = message["params"].clone();
                event["method"] = method.clone();
                self.seen.events.push(event);
            }
        }
        drop(self.stdin);
        let _ = tokio::time::timeout(Duration::from_secs(10), self.child.wait()).await;
        self.seen
    }
}

// ---- The service in this process ----

/// A client that keeps the events as the ACP program writes them. At the first question that is
/// not about the project, it says so (`came`) and waits (`go`) when a gate is set.
struct InProcess {
    answer: &'static str,
    events: Mutex<Vec<Value>>,
    gate: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    gated: Mutex<bool>,
}

#[async_trait]
impl SessionClient for InProcess {
    fn event(&self, event: Arc<BackendEvent>) {
        let (method, params) = wire_event(&event.kind);
        let mut event = params;
        event["method"] = method.into();
        self.events.lock().unwrap().push(event);
    }

    async fn request_permission(
        &self,
        request: acp::RequestPermissionRequest,
    ) -> ServiceResult<acp::RequestPermissionResponse> {
        let params = serde_json::to_value(&request).unwrap();
        let project = is_project_question(&params);
        self.events
            .lock()
            .unwrap()
            .push(json!({"question": params}));
        if !project && let Some((came, go)) = &self.gate {
            let first = !std::mem::replace(&mut *self.gated.lock().unwrap(), true);
            if first {
                came.notify_one();
                go.notified().await;
            }
        }
        Ok(acp::RequestPermissionResponse::new(
            acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(
                self.answer,
            )),
        ))
    }
}

fn answer<T: serde::Serialize>(result: ServiceResult<T>) -> Value {
    error_or(result.map(|r| serde_json::to_value(r).unwrap()))
}

fn error_or(result: ServiceResult<Value>) -> Value {
    match result {
        Ok(value) => json!({"result": value}),
        Err(error) => json!({"error": error_json(&error)}),
    }
}

fn error_json(error: &ServiceError) -> Value {
    error.to_json()
}

fn text_blocks(text: &str) -> Vec<acp::ContentBlock> {
    vec![acp::ContentBlock::Text(acp::TextContent::new(text))]
}

/// Run one step through the service; `None` for a notification.
async fn call(service: &PiSessionService, step: &Step, cwd: &Path) -> Option<Value> {
    let id = || acp::SessionId::from(SID.to_string());
    Some(match step {
        Step::New(meta) => {
            let mut meta: Map<String, Value> = meta.as_object().cloned().unwrap_or_default();
            meta.insert("sessionId".into(), SID.into());
            answer(
                service
                    .new_session(acp::NewSessionRequest::new(cwd).meta(meta))
                    .await,
            )
        }
        Step::Prompt(text) | Step::PromptAtQuestion(text, _) => answer(
            service
                .prompt(acp::PromptRequest::new(id(), text_blocks(text)))
                .await,
        ),
        Step::Steer(text, steer) => error_or(
            service
                .steer(SteerRequest {
                    session_id: id(),
                    prompt: text_blocks(text),
                    steer_id: Some(steer.to_string()),
                })
                .await
                .map(|r| r.to_json()),
        ),
        Step::Cancel => {
            service.cancel(acp::CancelNotification::new(id())).await;
            return None;
        }
        Step::Btw(btw, text) => error_or(
            service
                .btw(BtwRequest {
                    session_id: id(),
                    btw_id: btw.to_string(),
                    prompt: text_blocks(text),
                    history: vec![
                        BtwTurn {
                            assistant: false,
                            text: "q".into(),
                        },
                        BtwTurn {
                            assistant: true,
                            text: "a".into(),
                        },
                    ],
                })
                .await
                .map(|r| r.to_json()),
        ),
        Step::BtwCancel(btw) => error_or(
            service
                .btw_cancel(BtwCancelRequest {
                    session_id: id(),
                    btw_id: btw.to_string(),
                })
                .await
                .map(|r| r.to_json()),
        ),
        Step::SetMode(mode) => answer(
            service
                .set_mode(acp::SetSessionModeRequest::new(id(), mode.to_string()))
                .await,
        ),
        Step::SetConfig(config, value) => answer(
            service
                .set_config_option(acp::SetSessionConfigOptionRequest::new(
                    id(),
                    config.to_string(),
                    acp::SessionConfigValueId::new(value.to_string()),
                ))
                .await,
        ),
        Step::List => answer(service.list_sessions(acp::ListSessionsRequest::new()).await),
        Step::Close => answer(
            service
                .close_session(acp::CloseSessionRequest::new(id()))
                .await,
        ),
        Step::Load => answer(
            service
                .load_session(acp::LoadSessionRequest::new(id(), cwd))
                .await,
        ),
        Step::Resume => answer(
            service
                .resume_session(acp::ResumeSessionRequest::new(id(), cwd))
                .await,
        ),
        Step::Delete => error_or(
            service
                .delete_session(DeleteSessionRequest { session_id: id() })
                .await
                .map(|r| r.to_json()),
        ),
    })
}

async fn run_in_process(scenario: &Scenario, home: &Path, cwd: &Path) -> Seen {
    let gated = scenario
        .steps
        .iter()
        .any(|s| matches!(s, Step::PromptAtQuestion(..)));
    let client = Arc::new(InProcess {
        answer: scenario.answer,
        events: Mutex::new(Vec::new()),
        gate: gated.then(Default::default),
        gated: Mutex::new(false),
    });
    let stream: Arc<dyn StreamFn> = match &scenario.tool_call {
        Some(call) => Arc::new(MockStream::with_tool_call(
            ScriptedCall::parse(&call.to_string()).unwrap(),
        )),
        None => Arc::new(MockStream::new()),
    };
    let dyn_client: Arc<dyn SessionClient> = client.clone();
    let service = PiSessionService::in_process(Arc::new(Agent::with_client(
        dyn_client,
        home.to_path_buf(),
        stream,
        true,
    )));
    let mut answers = Vec::new();
    for step in &scenario.steps {
        match step {
            Step::PromptAtQuestion(_, inner) => {
                let (came, go) = client.gate.clone().unwrap();
                let prompt = call(&service, step, cwd);
                let at_question = async {
                    came.notified().await;
                    let mut got = Vec::new();
                    for step in inner {
                        if let Some(answer) = call(&service, step, cwd).await {
                            got.push(answer);
                        }
                    }
                    go.notify_one();
                    got
                };
                let (answer, got) = tokio::join!(prompt, at_question);
                answers.extend(got);
                answers.push(answer.unwrap());
            }
            step => {
                if let Some(answer) = call(&service, step, cwd).await {
                    answers.push(answer);
                }
            }
        }
    }
    // As the ACP program: what comes after the last answer.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let events = client.events.lock().unwrap().clone();
    Seen { events, answers }
}

// ---- The comparison ----

/// Replace what changes from run to run: the folders, UUIDs (other than the session's), times
/// and the ids of the project question.
fn normalize(value: &Value, home: &Path, cwd: &Path) -> Value {
    let mut text = value.to_string();
    for (path, name) in [(cwd, "<CWD>"), (home, "<HOME>")] {
        for form in paths(path) {
            text = text.replace(&form, name);
        }
    }
    text = text.replace(SID, "<SID>");
    let uuid = regex(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}");
    text = uuid.replace_all(&text, "<UUID>").into_owned();
    let time = regex(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)?");
    text = time.replace_all(&text, "<TIME>").into_owned();
    let stamp = regex(r#""(timestamp|pi/updatedAt|updatedAt)":\d+"#);
    text = stamp.replace_all(&text, r#""$1":0"#).into_owned();
    let trust = regex(r"trust-[0-9a-f]{32}");
    text = trust.replace_all(&text, "trust-<ID>").into_owned();
    let mut value: Value = serde_json::from_str(&text).unwrap();
    sort_keys(&mut value);
    value
}

/// A folder as JSON writes it: its path and its real path, with `\` doubled on Windows, and
/// with `/` in place of `\` (as in the trust notice's TOML hint).
fn paths(path: &Path) -> Vec<String> {
    let mut forms: HashSet<String> = HashSet::new();
    let real = dunce::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
    for p in [path.to_path_buf(), real] {
        let shown = p.display().to_string();
        forms.insert(shown.replace('\\', "\\\\"));
        forms.insert(shown.replace('\\', "/"));
        forms.insert(shown);
    }
    let mut forms: Vec<String> = forms.into_iter().collect();
    // The longest first, so that a path is not replaced in part.
    forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
    forms
}

fn regex(pattern: &str) -> regex::Regex {
    regex::Regex::new(pattern).unwrap()
}

fn sort_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (key, mut v) in entries {
                sort_keys(&mut v);
                map.insert(key, v);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(sort_keys),
        _ => {}
    }
}

async fn both_paths_agree(scenario: Scenario) -> Seen {
    let (home, cwd) = scenario.folders();
    let mut stdio = Stdio_::spawn(home.path(), &scenario);
    for step in &scenario.steps {
        stdio.run(step, cwd.path()).await;
    }
    let acp = stdio.settle().await;
    let acp_events = normalize(&Value::Array(acp.events), home.path(), cwd.path());
    let acp_answers = normalize(&Value::Array(acp.answers), home.path(), cwd.path());

    let (home, cwd) = scenario.folders();
    let own = run_in_process(&scenario, home.path(), cwd.path()).await;
    let own_events = normalize(&Value::Array(own.events), home.path(), cwd.path());
    let own_answers = normalize(&Value::Array(own.answers), home.path(), cwd.path());

    let name = scenario.name;
    assert_eq!(
        acp_answers,
        own_answers,
        "{name}: the answers differ\nACP: {}\nin process: {}",
        pretty(&acp_answers),
        pretty(&own_answers)
    );
    assert_eq!(
        acp_events,
        own_events,
        "{name}: the events differ\nACP: {}\nin process: {}",
        pretty(&acp_events),
        pretty(&own_events)
    );
    let as_list = |v: Value| match v {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    Seen {
        events: as_list(own_events),
        answers: as_list(own_answers),
    }
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap()
}

fn write_call() -> Option<Value> {
    Some(json!({"name": "write", "arguments": {"path": "a.txt", "content": "hi\n"}}))
}

fn count(seen: &Seen, kind: &str) -> usize {
    seen.events
        .iter()
        .filter(|e| e["update"]["sessionUpdate"] == kind)
        .count()
}

fn questions(seen: &Seen) -> usize {
    seen.events
        .iter()
        .filter(|e| e.get("question").is_some())
        .count()
}

// ---- The scenarios ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prompt_list_close_load_resume_and_delete() {
    let seen = both_paths_agree(Scenario {
        name: "lifecycle",
        tool_call: None,
        answer: "allow-once",
        project_prompt: false,
        steps: vec![
            Step::New(json!({})),
            Step::Prompt("hello"),
            Step::List,
            Step::Close,
            Step::Load,
            Step::Resume,
            Step::Delete,
            Step::List,
        ],
    })
    .await;
    assert_eq!(seen.answers.len(), 8);
    assert!(
        count(&seen, "agent_message_chunk") >= 2,
        "the reply and its replay"
    );
    assert_eq!(seen.answers[7]["result"]["sessions"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_call_that_is_allowed() {
    let seen = both_paths_agree(Scenario {
        name: "allowed",
        tool_call: write_call(),
        answer: "allow-once",
        project_prompt: false,
        steps: vec![Step::New(json!({})), Step::Prompt("write it")],
    })
    .await;
    assert_eq!(questions(&seen), 1);
    assert!(count(&seen, "tool_call") >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_call_that_is_refused() {
    let seen = both_paths_agree(Scenario {
        name: "refused",
        tool_call: write_call(),
        answer: "reject-once",
        project_prompt: false,
        steps: vec![Step::New(json!({})), Step::Prompt("write it")],
    })
    .await;
    assert_eq!(questions(&seen), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_mode_and_the_other_config_options() {
    let seen = both_paths_agree(Scenario {
        name: "auto",
        tool_call: write_call(),
        answer: "allow-once",
        project_prompt: false,
        steps: vec![
            Step::New(json!({"autoMode": true})),
            Step::Prompt("write it"),
            Step::SetMode("ask"),
            Step::SetMode("always-approve"),
            Step::SetConfig("thinking_level", "high"),
            Step::SetConfig("model", "bogus"),
            Step::SetConfig("mode", "auto"),
        ],
    })
    .await;
    assert!(seen.answers[3].get("error").is_some(), "always-approve");
    assert!(seen.answers[5].get("error").is_some(), "an unknown model");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_that_is_not_trusted() {
    let seen = both_paths_agree(Scenario {
        name: "not trusted",
        tool_call: None,
        answer: "allow-once",
        project_prompt: true,
        steps: vec![Step::New(json!({})), Step::Prompt("hello")],
    })
    .await;
    assert_eq!(questions(&seen), 1, "the project question");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_that_is_trusted() {
    let seen = both_paths_agree(Scenario {
        name: "trusted",
        tool_call: None,
        answer: "trust-project",
        project_prompt: true,
        steps: vec![Step::New(json!({})), Step::Prompt("hello")],
    })
    .await;
    assert_eq!(questions(&seen), 1, "the project question");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_steer_while_a_question_waits() {
    let seen = both_paths_agree(Scenario {
        name: "steer",
        tool_call: write_call(),
        answer: "allow-once",
        project_prompt: false,
        steps: vec![
            Step::New(json!({})),
            Step::Steer("too early", "s0"),
            Step::PromptAtQuestion("write it", vec![Step::Steer("and then this", "s1")]),
        ],
    })
    .await;
    assert!(
        seen.events
            .iter()
            .any(|e| e["method"] == "_pi/queue_update"),
        "the queue changed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_while_a_question_waits() {
    let seen = both_paths_agree(Scenario {
        name: "cancel",
        tool_call: write_call(),
        answer: "allow-once",
        project_prompt: false,
        steps: vec![
            Step::New(json!({})),
            Step::PromptAtQuestion("write it", vec![Step::Cancel]),
        ],
    })
    .await;
    assert_eq!(seen.answers[1]["result"]["stopReason"], "cancelled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn side_questions_and_compaction() {
    let seen = both_paths_agree(Scenario {
        name: "btw and compact",
        tool_call: None,
        answer: "allow-once",
        project_prompt: false,
        steps: vec![
            Step::New(json!({})),
            Step::Prompt("hello"),
            Step::Btw("b1", "side?"),
            Step::BtwCancel("b9"),
            Step::Prompt("/compact"),
        ],
    })
    .await;
    assert_eq!(seen.answers[2]["result"]["stopReason"], "end_turn");
    assert!(
        seen.events.iter().any(|e| e["method"] == "_pi/btw_update"),
        "the side chat streamed"
    );
}
