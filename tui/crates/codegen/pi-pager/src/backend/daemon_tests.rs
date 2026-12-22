//! `zypi attach` against a real `zycode-daemon` (its mock engine) in this process: the pager's
//! view of a session, its turns and approvals, a hole in the event numbers, a turn of another
//! client, a daemon that stops and starts again, and a quit that leaves the session running.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use pi_acp_lib::AcpClientRx;
use tokio_util::sync::CancellationToken;
use zycode_daemon::{DaemonConfig, DaemonServer};

use super::*;

const WAIT: Duration = Duration::from_secs(30);

/// The daemon's calls, through a real connection, with faults on request:
/// - when `hole` is set, the next live text event does not reach the pump;
/// - [`Faulty::cut`] closes the connection as a daemon process that stops does: the event
///   streams end and the calls fail until the pump connects again. (A daemon in this process
///   keeps its connections open after `shutdown`.)
struct Faulty {
    inner: IpcDaemon,
    hole: Arc<AtomicBool>,
    attaches: Mutex<Vec<AttachRequest>>,
    cut: Mutex<CancellationToken>,
    dead: Mutex<Option<u64>>,
}

impl Faulty {
    fn cut(&self) {
        *self.dead.lock().unwrap() = Some(self.inner.generation());
        let token = std::mem::take(&mut *self.cut.lock().unwrap());
        token.cancel();
    }

    fn alive(&self) -> Result<(), ClientError> {
        if *self.dead.lock().unwrap() == Some(self.inner.generation()) {
            return Err(ClientError::Closed);
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl DaemonApi for Faulty {
    fn generation(&self) -> u64 {
        self.inner.generation()
    }

    async fn reconnect(&self, generation: u64) -> Result<(), ClientError> {
        self.inner.reconnect(generation).await
    }

    async fn create_session(
        &self,
        req: CreateSessionRequest,
    ) -> Result<CreateSessionResponse, ClientError> {
        self.inner.create_session(req).await
    }

    async fn load_session(
        &self,
        req: LoadSessionRequest,
    ) -> Result<LoadSessionResponse, ClientError> {
        self.alive()?;
        self.inner.load_session(req).await
    }

    async fn live_sessions(&self) -> Result<Vec<SessionMeta>, ClientError> {
        self.inner.live_sessions().await
    }

    async fn history(
        &self,
        cwd: Option<String>,
    ) -> Result<Vec<PersistedSessionSummary>, ClientError> {
        self.inner.history(cwd).await
    }

    async fn delete_session(&self, session_id: &str) -> Result<bool, ClientError> {
        self.inner.delete_session(session_id).await
    }

    async fn prompt(
        &self,
        session_id: &str,
        text: &str,
        attachments: Vec<PromptAttachment>,
    ) -> Result<String, ClientError> {
        self.alive()?;
        self.inner.prompt(session_id, text, attachments).await
    }

    async fn cancel(&self, session_id: &str) -> Result<(), ClientError> {
        self.inner.cancel(session_id).await
    }

    async fn steer(&self, req: SteerRequest) -> Result<SteerResponse, ClientError> {
        self.inner.steer(req).await
    }

    async fn btw(&self, req: BtwRequest) -> Result<BtwResponse, ClientError> {
        self.inner.btw(req).await
    }

    async fn cancel_btw(
        &self,
        session_id: &str,
        btw_id: Option<String>,
    ) -> Result<bool, ClientError> {
        self.inner.cancel_btw(session_id, btw_id).await
    }

    async fn set_permission_mode(
        &self,
        session_id: &str,
        mode: &str,
    ) -> Result<String, ClientError> {
        self.inner.set_permission_mode(session_id, mode).await
    }

    async fn set_model(&self, session_id: &str, model: &str) -> Result<String, ClientError> {
        self.inner.set_model(session_id, model).await
    }

    async fn set_thinking_level(
        &self,
        session_id: &str,
        level: &str,
    ) -> Result<String, ClientError> {
        self.inner.set_thinking_level(session_id, level).await
    }

    async fn session_context(
        &self,
        session_id: &str,
        count: Option<String>,
    ) -> Result<Value, ClientError> {
        self.inner.session_context(session_id, count).await
    }

    async fn attach(
        &self,
        req: AttachRequest,
    ) -> Result<(AttachResponse, mpsc::UnboundedReceiver<EventEnvelope>), ClientError> {
        self.attaches.lock().unwrap().push(req.clone());
        self.alive()?;
        let (response, mut events) = self.inner.attach(req).await?;
        let (forward, forwarded) = mpsc::unbounded_channel();
        let hole = self.hole.clone();
        let cut = self.cut.lock().unwrap().clone();
        tokio::spawn(async move {
            while let Some(envelope) = tokio::select! {
                envelope = events.recv() => envelope,
                () = cut.cancelled() => None,
            } {
                if matches!(envelope.event, SessionEventKind::TextDelta { .. })
                    && hole.swap(false, Ordering::SeqCst)
                {
                    continue;
                }
                if forward.send(envelope).is_err() {
                    break;
                }
            }
        });
        Ok((response, forwarded))
    }

    async fn detach(&self, session_id: &str) -> Result<(), ClientError> {
        self.alive()?;
        self.inner.detach(session_id).await
    }

    async fn respond_approval(
        &self,
        req: ApprovalRespondRequest,
    ) -> Result<ApprovalRespondResponse, ClientError> {
        self.alive()?;
        self.inner.respond_approval(req).await
    }

    async fn declare_questions(&self) -> Result<bool, ClientError> {
        self.alive()?;
        self.inner.declare_questions().await
    }

    async fn list_questions(&self, session_id: &str) -> Result<Vec<PendingQuestion>, ClientError> {
        self.alive()?;
        self.inner.list_questions(session_id).await
    }

    async fn respond_question(
        &self,
        req: QuestionRespondRequest,
    ) -> Result<QuestionRespondResponse, ClientError> {
        self.alive()?;
        self.inner.respond_question(req).await
    }
}

/// What the pager got, in a few words; every message is answered, as the event loop does, and
/// every permission question with "allow once".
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
            let text = format!(
                "ask {}",
                args.request
                    .tool_call
                    .fields
                    .title
                    .clone()
                    .unwrap_or_default()
            );
            let _ = args
                .response_tx
                .send(Ok(acp::RequestPermissionResponse::new(
                    acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(
                        "allow-once",
                    )),
                )));
            text
        }
        AcpClientMessage::ExtMethod(args) => {
            let params: Value = serde_json::from_str(args.request.params.get()).unwrap_or_default();
            let text = format!(
                "question {} {} {}",
                args.request.method,
                params["sessionId"].as_str().unwrap_or_default(),
                params["message"].as_str().unwrap_or_default()
            );
            let answer = serde_json::value::to_raw_value(
                &json!({"action": "accept", "content": {"q1": "Yes"}}),
            )
            .expect("raw");
            let _ = args
                .response_tx
                .send(Ok(acp::ExtResponse::new(Arc::from(answer))));
            text
        }
        _ => "other".to_owned(),
    }
}

/// The pager's side: it records each message before it answers it.
struct Pager {
    seen: Arc<Mutex<Vec<String>>>,
    got: mpsc::UnboundedReceiver<String>,
}

impl Pager {
    fn start(mut rx: AcpClientRx) -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (tell, got) = mpsc::unbounded_channel();
        let record = seen.clone();
        tokio::spawn(async move {
            while let Some(message) = rx.recv().await {
                let text = describe(message);
                record.lock().unwrap().push(text.clone());
                if tell.send(text).is_err() {
                    break;
                }
            }
        });
        Self { seen, got }
    }

    /// Wait for a message that contains `part`.
    async fn wait_for(&mut self, part: &str) -> String {
        loop {
            let text = tokio::time::timeout(WAIT, self.got.recv())
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "no message with {part:?}; the pager got {:#?}",
                        self.seen.lock().unwrap()
                    )
                })
                .expect("the pager's channel closed");
            if text.contains(part) {
                return text;
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    fn count(&self, part: &str) -> usize {
        self.seen()
            .iter()
            .filter(|text| text.contains(part))
            .count()
    }
}

struct Harness {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    cwd: PathBuf,
    server: Option<DaemonServer>,
    api: Arc<Faulty>,
    backend: Arc<DaemonClientBackend>,
    pager: Pager,
}

fn config(home: &Path) -> DaemonConfig {
    DaemonConfig {
        home: Some(home.to_owned()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    }
}

fn connect_to(home: &Path) -> ConnectFn {
    let home = home.to_owned();
    Arc::new(move || {
        let home = home.clone();
        Box::pin(async move { ZycodeClient::connect_home(&home, "zypi-test").await })
    })
}

impl Harness {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let cwd = tmp.path().join("work");
        std::fs::create_dir_all(&cwd).expect("work dir");
        let server = DaemonServer::start(config(&home))
            .await
            .expect("start daemon");
        let inner = IpcDaemon::connect(connect_to(&home))
            .await
            .expect("connect");
        let api = Arc::new(Faulty {
            inner,
            hole: Arc::new(AtomicBool::new(false)),
            attaches: Mutex::new(Vec::new()),
            cut: Mutex::new(CancellationToken::new()),
            dead: Mutex::new(None),
        });
        let (out, rx) = mpsc::unbounded_channel();
        let backend = Arc::new(DaemonClientBackend::new(api.clone(), out));
        Self {
            _tmp: tmp,
            home,
            cwd,
            server: Some(server),
            api,
            backend,
            pager: Pager::start(rx),
        }
    }

    async fn new_session(&self, id: &str) -> String {
        let mut meta = acp::Meta::new();
        meta.insert("sessionId".into(), json!(id));
        let answer = self
            .backend
            .new_session(acp::NewSessionRequest::new(&self.cwd).meta(meta))
            .await
            .expect("new session");
        answer.session_id.0.to_string()
    }

    async fn prompt(&self, session_id: &str, text: &str) -> acp::PromptResponse {
        let request = acp::PromptRequest::new(
            session_id.to_owned(),
            vec![acp::ContentBlock::Text(acp::TextContent::new(text))],
        );
        tokio::time::timeout(WAIT, self.backend.prompt(request))
            .await
            .expect("the prompt did not end")
            .expect("prompt")
    }

    fn server(&self) -> &DaemonServer {
        self.server.as_ref().expect("the daemon runs")
    }
}

#[tokio::test]
async fn a_prompt_streams_to_the_pager_and_ends_after_its_last_event() {
    let mut h = Harness::start().await;
    let id = h.new_session("attach-stream").await;
    assert_eq!(id, "attach-stream");

    let answer = h.prompt(&id, "hello").await;

    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
    // The answer comes after the pager has handled the turn's text.
    assert_eq!(
        h.pager.count("text mock-echo: hello"),
        1,
        "{:#?}",
        h.pager.seen()
    );
    // The command list goes with the first prompt, once the pager knows the session.
    h.pager.wait_for("available_commands_update").await;
}

#[tokio::test]
async fn an_approval_goes_to_the_pager_and_its_answer_to_the_daemon() {
    let mut h = Harness::start().await;
    let id = h.new_session("attach-approval").await;

    let answer = h.prompt(&id, "/approve echo hi").await;

    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
    h.pager.wait_for("ask Run echo hi").await;
    h.pager.wait_for("executed (allow_once)").await;
    h.pager
        .wait_for("text Approved (allow_once) and ran `echo hi`.")
        .await;
}

#[tokio::test]
async fn a_form_question_goes_to_the_pager_and_its_answer_to_the_daemon() {
    let mut h = Harness::start().await;
    let id = h.new_session("attach-question").await;

    let answer = h.prompt(&id, "/ask Ship it?").await;

    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
    h.pager
        .wait_for(&format!("question pi/elicitation {id} Ship it?"))
        .await;
    h.pager.wait_for("text The user answered \"Yes\".").await;
}

#[tokio::test]
async fn a_file_edit_shows_its_diff() {
    let mut h = Harness::start().await;
    let id = h.new_session("attach-edit").await;

    h.prompt(&id, "/edit notes.txt").await;

    let diff = h.pager.wait_for(r#""type":"diff""#).await;
    assert!(diff.contains("notes.txt"), "{diff}");
    assert!(
        diff.contains(r#""newText":"one\nb\nthree\nfour\n""#),
        "{diff}"
    );
}

#[tokio::test]
async fn a_hole_in_the_event_numbers_attaches_again_after_the_last_event() {
    let mut h = Harness::start().await;
    let id = h.new_session("attach-hole").await;
    let first_attaches = h.api.attaches.lock().unwrap().len();

    h.api.hole.store(true, Ordering::SeqCst);
    let answer = h.prompt(&id, "hello").await;

    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
    // The text that did not come live comes again, once, and the pager's view is not rebuilt.
    assert_eq!(
        h.pager.count("text mock-echo: hello"),
        1,
        "{:#?}",
        h.pager.seen()
    );
    assert_eq!(h.pager.count(RESYNC_BEGIN), 0, "{:#?}", h.pager.seen());
    let attaches = h.api.attaches.lock().unwrap().clone();
    let again = &attaches[first_attaches..];
    assert_eq!(again.len(), 1, "{again:#?}");
    assert!(again[0].after_seq.is_some_and(|seq| seq > 0), "{again:#?}");
    assert!(again[0].last_epoch.is_some(), "{again:#?}");
    h.pager.wait_for("text mock-echo: hello").await;
}

#[tokio::test]
async fn a_turn_of_another_client_shows_and_rebuilds_the_view_at_its_end() {
    let mut h = Harness::start().await;
    let id = h.new_session("attach-foreign").await;
    let other = ZycodeClient::connect_home(&h.home, "other")
        .await
        .expect("connect other");

    let stop = other
        .prompt_with_attachments(&id, "from the phone", Vec::new())
        .await
        .expect("prompt of the other client");

    assert_eq!(stop, "end_turn");
    h.pager.wait_for("text mock-echo: from the phone").await;
    h.pager.wait_for(RESYNC_BEGIN).await;
    let end = h.pager.wait_for(RESYNC_END).await;
    assert!(end.contains(r#""running":false"#), "{end}");
    // The pager's own prompt still works after the rebuild.
    let answer = h.prompt(&id, "mine").await;
    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
    h.pager.wait_for("text mock-echo: mine").await;
}

#[tokio::test]
async fn a_daemon_that_starts_again_gets_the_session_again() {
    let mut h = Harness::start().await;
    let id = h.new_session("attach-restart").await;
    h.prompt(&id, "before").await;

    h.api.cut();
    h.server.take().expect("the daemon runs").shutdown().await;
    h.server = Some(
        DaemonServer::start(config(&h.home))
            .await
            .expect("start the daemon again"),
    );

    // The pump connects again, loads the session in the new daemon and rebuilds the view.
    h.pager.wait_for(RESYNC_BEGIN).await;
    h.pager.wait_for(RESYNC_END).await;
    assert!(h.server().state().get_session_bus(&id).await.is_some());
    let answer = h.prompt(&id, "after").await;
    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
    h.pager.wait_for("text mock-echo: after").await;
}

#[tokio::test]
async fn a_quit_detaches_and_the_session_goes_on_in_the_daemon() {
    let h = Harness::start().await;
    let id = h.new_session("attach-quit").await;
    h.prompt(&id, "hello").await;

    h.backend.detach_all().await;

    let live = h.server().state().list_sessions().await;
    assert!(live.iter().any(|meta| meta.session_id == id), "{live:#?}");
    let error = h
        .backend
        .prompt(acp::PromptRequest::new(
            id.clone(),
            vec![acp::ContentBlock::Text(acp::TextContent::new("x"))],
        ))
        .await
        .expect_err("not attached");
    assert!(error.to_string().contains("not attached"), "{error}");

    // `zypi attach <id>` takes the session again, with its history.
    let loaded = h
        .backend
        .load_session(acp::LoadSessionRequest::new(id.clone(), &h.cwd))
        .await;
    assert!(loaded.is_ok(), "{loaded:?}");
    assert_eq!(
        h.pager.count("text mock-echo: hello"),
        2,
        "{:#?}",
        h.pager.seen()
    );
}

#[tokio::test]
async fn the_pager_gets_the_end_of_its_turn_after_it_handled_the_turn_events() {
    let h = Harness::start().await;
    let (out, mut rx) = mpsc::unbounded_channel();
    let sink = Sink::new(out);
    let (_commands, commands) = mpsc::unbounded_channel();
    let mut pump = Pump {
        session_id: "s1".to_owned(),
        cwd: h.cwd.to_string_lossy().into_owned(),
        api: h.api.clone(),
        sink: sink.clone(),
        metas: Arc::new(Mutex::new(HashMap::new())),
        translator: Translator::new("s1"),
        epoch: None,
        last_seq: 0,
        asked: HashSet::new(),
        own: VecDeque::new(),
        advertised: true,
        commands,
        events: None,
    };
    let (done, mut done_rx) = oneshot::channel();
    pump.own.push_back((1, done));

    // The turn's last text is with the pager, which has not handled it yet.
    let text = daemon_map::from_json(json!({
        "sessionUpdate": "agent_message_chunk",
        "content": {"type": "text", "text": "last words"},
    }))
    .expect("update");
    sink.update("s1", text).await;
    assert!(pump.turn_finished("end_turn".to_owned()));
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(
        done_rx.try_recv().is_err(),
        "the turn ended before the pager had its text"
    );

    let message = rx.recv().await.expect("the text");
    assert_eq!(describe(message), "text last words");
    let end = tokio::time::timeout(WAIT, done_rx)
        .await
        .expect("the turn did not end")
        .expect("the end");
    assert_eq!(end.stop_reason, "end_turn");
}

#[tokio::test]
async fn a_new_session_runs_on_the_engine_of_zypi() {
    let h = Harness::start().await;
    let (out, _rx) = mpsc::unbounded_channel();
    let backend = DaemonClientBackend::new(h.api.clone(), out).with_engine(Some("rust".into()));

    let answer = backend
        .new_session(acp::NewSessionRequest::new(&h.cwd))
        .await
        .expect("new session");

    let id = answer.session_id.0.to_string();
    let live = h.server().state().list_sessions().await;
    let meta = live
        .iter()
        .find(|meta| meta.session_id == id)
        .expect("the session is in the daemon");
    assert_eq!(meta.engine, "rust");
}
