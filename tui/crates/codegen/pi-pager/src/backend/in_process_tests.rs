//! The in-process backend: the event pump (RM-6: a pager that falls behind gets a snapshot, then
//! only the newer events), the order of a permission question and its events, and a panic of
//! the agent that ends one tool call, not `zypi`.

use std::sync::Once;
use std::time::Duration;

use pi_acp_lib::AcpClientRx;
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolResult};
use zycode_llm::MockStream;
use zycode_llm::mock::ScriptedCall;

use super::*;

const WAIT: Duration = Duration::from_secs(20);

fn chunk(text: &str) -> acp::SessionUpdate {
    acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(acp::ContentBlock::Text(
        acp::TextContent::new(text),
    )))
}

fn text_event(seq: u64) -> Arc<BackendEvent> {
    Arc::new(BackendEvent {
        seq,
        kind: EventKind::Session(Box::new(acp::SessionNotification::new(
            "s1",
            chunk(&format!("event {seq}")),
        ))),
    })
}

/// What the pager got, in a few words; every message is answered, as the event loop does.
fn describe(message: AcpClientMessage) -> String {
    match message {
        AcpClientMessage::SessionNotification(args) => {
            let text = match &args.request.update {
                acp::SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
                    acp::ContentBlock::Text(text) => format!("text {}", text.text),
                    other => format!("chunk {other:?}"),
                },
                other => serde_json::to_string(other).unwrap_or_default(),
            };
            let _ = args.response_tx.send(Ok(()));
            text
        }
        AcpClientMessage::ExtNotification(args) => {
            let text = format!("ext {} {}", args.request.method, args.request.params.get());
            let _ = args.response_tx.send(Ok(()));
            text
        }
        AcpClientMessage::RequestPermission(args) => {
            let text = format!("ask {}", args.request.tool_call.tool_call_id.0);
            let _ = args
                .response_tx
                .send(Ok(acp::RequestPermissionResponse::new(
                    acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(
                        "allow-once",
                    )),
                )));
            text
        }
        _ => "other".to_owned(),
    }
}

async fn take(rx: &mut AcpClientRx, count: usize) -> Vec<String> {
    let mut got = Vec::new();
    while got.len() < count {
        let message = tokio::time::timeout(WAIT, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("only {got:#?}"))
            .expect("the pump stopped");
        got.push(describe(message));
    }
    got
}

#[tokio::test]
async fn a_pager_that_falls_behind_gets_a_snapshot_then_only_the_newer_events() {
    let (events, events_rx) = broadcast::channel(4);
    let (_questions, questions_rx) = mpsc::unbounded_channel();
    let (out, mut rx) = mpsc::unbounded_channel();
    let open = Arc::new(Mutex::new(BTreeSet::from(["s1".to_owned()])));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let asked_by_pump = asked.clone();
    let snapshot: SnapshotFn = Arc::new(move |request: SnapshotRequest| {
        asked_by_pump
            .lock()
            .unwrap()
            .push(request.session_id.0.to_string());
        Box::pin(async move {
            Ok(SessionSnapshot {
                session_id: request.session_id,
                seq: 18,
                history: vec![chunk("from the snapshot")],
                running: true,
                modes: None,
                config_options: Vec::new(),
                commands: Vec::new(),
                steer_queue: Vec::new(),
            })
        })
    });
    // The agent sends 20 events before the pump takes one: the channel keeps the last 4.
    for seq in 1..=20 {
        events.send(text_event(seq)).unwrap();
    }
    tokio::spawn(Pump::new(events_rx, questions_rx, out, snapshot, open).run());

    let got = take(&mut rx, 6).await;
    assert_eq!(
        got,
        [
            r#"ext zypi/session/resync_begin {"sessionId":"s1"}"#,
            "text from the snapshot",
            r#"ext pi/queue_update {"sessionId":"s1","steer":[],"clearedByAbort":false}"#,
            r#"ext zypi/session/resync_end {"sessionId":"s1","running":true}"#,
            // 17 and 18 are in the snapshot.
            "text event 19",
            "text event 20",
        ]
    );
    assert_eq!(*asked.lock().unwrap(), ["s1"]);
    drop(events);
}

fn snapshot_of_s1(seq: u64) -> SessionSnapshot {
    SessionSnapshot {
        session_id: acp::SessionId::new("s1"),
        seq,
        history: vec![chunk("from the snapshot")],
        running: true,
        modes: None,
        config_options: Vec::new(),
        commands: Vec::new(),
        steer_queue: Vec::new(),
    }
}

const REBUILT: [&str; 4] = [
    r#"ext zypi/session/resync_begin {"sessionId":"s1"}"#,
    "text from the snapshot",
    r#"ext pi/queue_update {"sessionId":"s1","steer":[],"clearedByAbort":false}"#,
    r#"ext zypi/session/resync_end {"sessionId":"s1","running":true}"#,
];

/// The agent goes on while the pager takes in a snapshot: the pump reads those events into its
/// backlog, so the small channel does not fill again, and the pager gets them after the rebuild,
/// with one snapshot only (audit 2026-12-17, medium 2).
#[tokio::test]
async fn events_during_a_rebuild_wait_in_the_backlog_and_need_no_second_snapshot() {
    let (events, events_rx) = broadcast::channel(4);
    let (_questions, questions_rx) = mpsc::unbounded_channel();
    let (out, mut rx) = mpsc::unbounded_channel();
    let open = Arc::new(Mutex::new(BTreeSet::from(["s1".to_owned()])));
    let asked = Arc::new(Mutex::new(0usize));
    let asked_by_pump = asked.clone();
    let agent = events.clone();
    let snapshot: SnapshotFn = Arc::new(move |_request: SnapshotRequest| {
        *asked_by_pump.lock().unwrap() += 1;
        let agent = agent.clone();
        Box::pin(async move {
            // 20 more events, 5 times what the channel holds, while the snapshot is taken.
            for seq in 21..=40 {
                agent.send(text_event(seq)).unwrap();
                tokio::task::yield_now().await;
            }
            Ok(snapshot_of_s1(18))
        })
    });
    for seq in 1..=20 {
        events.send(text_event(seq)).unwrap();
    }
    tokio::spawn(Pump::new(events_rx, questions_rx, out, snapshot, open).run());

    let got = take(&mut rx, 4 + 22).await;
    let mut expected: Vec<String> = REBUILT.iter().map(|s| s.to_string()).collect();
    expected.extend((19..=40).map(|seq| format!("text event {seq}")));
    assert_eq!(got, expected);
    assert_eq!(*asked.lock().unwrap(), 1, "the pump rebuilt more than once");
    drop(events);
}

/// A snapshot has no extension events (a side question's text): the pump does not drop one
/// because its number is in the snapshot.
#[tokio::test]
async fn an_extension_event_is_not_dropped_by_a_rebuild() {
    let (events, events_rx) = broadcast::channel(4);
    let (_questions, questions_rx) = mpsc::unbounded_channel();
    let (out, mut rx) = mpsc::unbounded_channel();
    let open = Arc::new(Mutex::new(BTreeSet::from(["s1".to_owned()])));
    let snapshot: SnapshotFn =
        Arc::new(|_request: SnapshotRequest| Box::pin(async { Ok(snapshot_of_s1(18)) }));
    for seq in 1..=20 {
        let event = if seq == 17 {
            Arc::new(BackendEvent {
                seq,
                kind: EventKind::Extension {
                    method: "_pi/btw/delta".into(),
                    params: json!({"sessionId": "s1", "text": "aside"}),
                },
            })
        } else {
            text_event(seq)
        };
        events.send(event).unwrap();
    }
    tokio::spawn(Pump::new(events_rx, questions_rx, out, snapshot, open).run());

    let got = take(&mut rx, 7).await;
    let mut expected: Vec<String> = REBUILT.iter().map(|s| s.to_string()).collect();
    expected.extend([
        r#"ext pi/btw/delta {"sessionId":"s1","text":"aside"}"#.to_string(),
        "text event 19".to_string(),
        "text event 20".to_string(),
    ]);
    assert_eq!(got, expected);
    drop(events);
}

#[tokio::test]
async fn a_permission_question_comes_after_the_events_before_it() {
    // The pump takes the event and the question in either order; run it a few times.
    for _ in 0..20 {
        let (events, events_rx) = broadcast::channel(16);
        let (questions, questions_rx) = mpsc::unbounded_channel();
        let (out, mut rx) = mpsc::unbounded_channel();
        let client = Arc::new(PagerClient {
            events,
            last_seq: AtomicU64::new(0),
            questions,
        });
        client.event(text_event(1));
        let asking = client.clone();
        let answer = tokio::spawn(async move {
            let call = acp::ToolCallUpdate::new("call-1", acp::ToolCallUpdateFields::new());
            asking
                .request_permission(acp::RequestPermissionRequest::new("s1", call, Vec::new()))
                .await
        });
        tokio::task::yield_now().await;
        let snapshot: SnapshotFn =
            Arc::new(|_| Box::pin(async { Err(ServiceError::internal("no snapshot (test)")) }));
        let open = Arc::new(Mutex::new(BTreeSet::new()));
        tokio::spawn(Pump::new(events_rx, questions_rx, out, snapshot, open).run());

        assert_eq!(take(&mut rx, 2).await, ["text event 1", "ask call-1"]);
        let answer = tokio::time::timeout(WAIT, answer).await.unwrap().unwrap();
        assert!(answer.is_ok(), "{answer:?}");
    }
}

/// A form question (`ask_user_question`) reaches the pager as the extension request
/// `pi/elicitation`, after the events before it, and the pager's result goes back to the agent.
#[tokio::test]
async fn a_form_question_goes_to_the_pager_and_its_answer_back() {
    let (events, events_rx) = broadcast::channel(16);
    let (questions, questions_rx) = mpsc::unbounded_channel();
    let (out, mut rx) = mpsc::unbounded_channel();
    let client = Arc::new(PagerClient {
        events,
        last_seq: AtomicU64::new(0),
        questions,
    });
    client.event(text_event(1));
    let asking = client.clone();
    let answer = tokio::spawn(async move {
        asking
            .elicit(json!({"sessionId": "s1", "mode": "form", "message": "Which?"}))
            .await
    });
    let snapshot: SnapshotFn =
        Arc::new(|_| Box::pin(async { Err(ServiceError::internal("no snapshot (test)")) }));
    let open = Arc::new(Mutex::new(BTreeSet::new()));
    tokio::spawn(Pump::new(events_rx, questions_rx, out, snapshot, open).run());

    assert_eq!(take(&mut rx, 1).await, ["text event 1"]);
    let message = tokio::time::timeout(WAIT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    let AcpClientMessage::ExtMethod(args) = message else {
        panic!("not the extension request");
    };
    assert_eq!(args.request.method.as_ref(), ELICITATION_EXT);
    let params: Value = serde_json::from_str(args.request.params.get()).unwrap();
    assert_eq!(params["message"], "Which?");
    let result = json!({"action": "accept", "content": {"q1": "A"}});
    let raw = serde_json::value::to_raw_value(&result).unwrap();
    let _ = args.response_tx.send(Ok(acp::ExtResponse::new(raw.into())));
    let answer = tokio::time::timeout(WAIT, answer).await.unwrap().unwrap();
    assert_eq!(answer.unwrap(), result);
}

/// The answer of a prompt comes after the pager has handled the turn's events, as on the ACP
/// stdio stream (W4: without it the turn's "Worked for" line showed above its reply).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_answers_after_the_pager_has_handled_its_events() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let (out, mut rx) = mpsc::unbounded_channel();
    let home_path = home.path().to_path_buf();
    let backend = InProcessPiRustBackend::start(out, EVENT_CAPACITY, move |client| {
        Agent::with_client(client, home_path, Arc::new(MockStream::new()), true)
    });
    let handled = Arc::new(Mutex::new(Vec::<String>::new()));
    let pager = handled.clone();
    // A slow event loop: it takes a while for each message, and notes it before it answers.
    tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
            match message {
                AcpClientMessage::SessionNotification(args) => {
                    if let acp::SessionUpdate::AgentMessageChunk(chunk) = &args.request.update
                        && let acp::ContentBlock::Text(text) = &chunk.content
                    {
                        pager.lock().unwrap().push(text.text.clone());
                    }
                    let _ = args.response_tx.send(Ok(()));
                }
                other => {
                    describe(other);
                }
            }
        }
    });

    let session = backend
        .new_session(acp::NewSessionRequest::new(cwd.path()))
        .await
        .unwrap()
        .session_id;
    for turn in 1..=3 {
        let before = handled.lock().unwrap().len();
        let prompt = acp::PromptRequest::new(
            session.clone(),
            vec![acp::ContentBlock::Text(acp::TextContent::new("go"))],
        );
        let answer = tokio::time::timeout(WAIT, backend.prompt(prompt))
            .await
            .expect("the turn did not end")
            .unwrap();
        assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
        let text: String = handled.lock().unwrap()[before..].concat();
        assert!(
            text.contains(zycode_llm::mock::MOCK_REPLY),
            "turn {turn}: the answer came before the reply was handled: {text:?}"
        );
    }
    InProcessPiRustBackend::shut_down(backend.agent()).await;
}

/// A tool that panics.
struct Boom;

#[async_trait::async_trait]
impl AgentTool for Boom {
    fn name(&self) -> &str {
        "boom"
    }
    fn description(&self) -> &str {
        "Panics (test)"
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        _args: Value,
        _signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        panic!("boom in zypi (test)")
    }
}

/// The panics that happened outside an agent scope: in `zypi` they would end the process.
static OUTSIDE: Mutex<Vec<String>> = Mutex::new(Vec::new());
static HOOK: Once = Once::new();

fn install_hook() {
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !in_agent_scope() {
                OUTSIDE
                    .lock()
                    .unwrap()
                    .push(panic_scope::panic_text(info.payload()));
            }
            previous(info);
        }));
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_that_panics_in_zypi_is_a_failed_tool_call_and_the_turn_ends() {
    install_hook();
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let (out, mut rx) = mpsc::unbounded_channel();
    let call = json!({"name": "boom", "arguments": {}});
    let stream = MockStream::with_tool_call(ScriptedCall::parse(&call.to_string()).unwrap());
    let home_path = home.path().to_path_buf();
    let backend = InProcessPiRustBackend::start(out, EVENT_CAPACITY, move |client| {
        Agent::with_client(client, home_path, Arc::new(stream), true)
            .with_tools(vec![Arc::new(Boom)])
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    let pager = seen.clone();
    tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            pager.lock().unwrap().push(describe(message));
        }
    });

    let session = backend
        .new_session(acp::NewSessionRequest::new(cwd.path()))
        .await
        .unwrap()
        .session_id;
    let prompt = acp::PromptRequest::new(
        session,
        vec![acp::ContentBlock::Text(acp::TextContent::new("go"))],
    );
    let answer = tokio::time::timeout(WAIT, backend.prompt(prompt))
        .await
        .expect("the turn did not end")
        .unwrap();
    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);

    // The events of the turn reach the pager; the failed tool call names the panic.
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let found = seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("\"failed\"") && s.contains("boom in zypi (test)"));
        if found {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no failed tool call: {:#?}",
            seen.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let outside: Vec<String> = OUTSIDE
        .lock()
        .unwrap()
        .iter()
        .filter(|t| t.contains("boom in zypi"))
        .cloned()
        .collect();
    assert_eq!(outside, Vec::<String>::new());
    InProcessPiRustBackend::shut_down(backend.agent()).await;
}

#[test]
fn the_service_error_keeps_its_code_and_data() {
    let error = acp_error(ServiceError::invalid_params(json!({"reason": "x"})));
    assert_eq!(i32::from(error.code), -32602);
    assert_eq!(error.data, Some(json!({"reason": "x"})));
    let back = service_error(error);
    assert_eq!(back.code, -32602);
}
