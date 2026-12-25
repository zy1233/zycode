//! `zypi attach` against a real `zycode-daemon` (its mock engine) in this process: the pager's
//! view of a session, its turns and approvals, a hole in the event numbers, a turn of another
//! client, a daemon that stops and starts again, and a quit that leaves the session running.

use std::sync::atomic::AtomicBool;

use pi_acp_lib::AcpClientRx;
use tokio_util::sync::CancellationToken;
use zycode_daemon::{DaemonConfig, DaemonServer};

use super::*;

const WAIT: Duration = Duration::from_secs(30);

/// The daemon's calls, through a real connection, with faults on request:
/// - when `hole` is set, the next live text event does not reach the pump;
/// - when `full` is set, the event stream ends before the next live text event, as the stream of
///   a pump that fell too far behind does, and the connection goes on;
/// - [`Faulty::cut`] closes the connection as a daemon process that stops does: the event
///   streams end and the calls fail until the pump connects again. (A daemon in this process
///   keeps its connections open after `shutdown`.)
struct Faulty {
    inner: IpcDaemon,
    hole: Arc<AtomicBool>,
    full: Arc<AtomicBool>,
    attaches: Mutex<Vec<AttachRequest>>,
    loads: Mutex<Vec<LoadSessionRequest>>,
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
        self.loads.lock().unwrap().push(req.clone());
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

    async fn set_base_permission_mode(
        &self,
        session_id: &str,
        mode: &str,
    ) -> Result<String, ClientError> {
        self.inner.set_base_permission_mode(session_id, mode).await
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
    ) -> Result<(AttachResponse, mpsc::Receiver<EventEnvelope>), ClientError> {
        self.attaches.lock().unwrap().push(req.clone());
        self.alive()?;
        let (response, mut events) = self.inner.attach(req).await?;
        let (forward, forwarded) = mpsc::channel(4096);
        let hole = self.hole.clone();
        let full = self.full.clone();
        let cut = self.cut.lock().unwrap().clone();
        tokio::spawn(async move {
            while let Some(envelope) = tokio::select! {
                envelope = events.recv() => envelope,
                () = cut.cancelled() => None,
            } {
                if matches!(envelope.event, SessionEventKind::TextDelta { .. }) {
                    if full.swap(false, Ordering::SeqCst) {
                        break;
                    }
                    if hole.swap(false, Ordering::SeqCst) {
                        continue;
                    }
                }
                if forward.send(envelope).await.is_err() {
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

/// A question that waits for the user.
enum Question {
    Approval(AcpArgs<acp::RequestPermissionRequest>),
    Form(AcpArgs<acp::ExtRequest>),
}

impl Question {
    /// Whether the backend still waits for the answer.
    fn is_open(&self) -> bool {
        match self {
            Self::Approval(args) => !args.response_tx.is_closed(),
            Self::Form(args) => !args.response_tx.is_closed(),
        }
    }
}

/// The pager's side: it records each message before it answers it.
struct Pager {
    seen: Arc<Mutex<Vec<String>>>,
    got: mpsc::UnboundedReceiver<String>,
    /// Questions that wait for the user, once a test asks for them ([`Pager::hold_questions`]).
    held: Arc<Mutex<Option<Vec<Question>>>>,
}

impl Pager {
    fn start(mut rx: AcpClientRx) -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (tell, got) = mpsc::unbounded_channel();
        let record = seen.clone();
        let held = Arc::new(Mutex::new(None::<Vec<Question>>));
        let hold = held.clone();
        tokio::spawn(async move {
            while let Some(message) = rx.recv().await {
                let text = match (message, hold.lock().unwrap().as_mut()) {
                    (AcpClientMessage::RequestPermission(args), Some(held)) => {
                        let text = format!("held {}", args.request.tool_call.tool_call_id);
                        held.push(Question::Approval(args));
                        text
                    }
                    (AcpClientMessage::ExtMethod(args), Some(held)) => {
                        let text = format!("held form {}", args.request.params);
                        held.push(Question::Form(args));
                        text
                    }
                    (message, _) => describe(message),
                };
                record.lock().unwrap().push(text.clone());
                if tell.send(text).is_err() {
                    break;
                }
            }
        });
        Self { seen, got, held }
    }

    /// From now on the user looks at a question and does not answer it.
    fn hold_questions(&self) {
        *self.held.lock().unwrap() = Some(Vec::new());
    }

    /// Of each question that waits for the user: whether the backend still waits for the answer.
    fn questions_open(&self) -> Vec<bool> {
        let held = self.held.lock().unwrap();
        held.iter().flatten().map(Question::is_open).collect()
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
            full: Arc::new(AtomicBool::new(false)),
            attaches: Mutex::new(Vec::new()),
            loads: Mutex::new(Vec::new()),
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
async fn a_question_that_another_client_answers_is_taken_back() {
    let mut h = Harness::start().await;
    h.pager.hold_questions();
    let id = h.new_session("attach-elsewhere").await;
    let phone = ZycodeClient::connect_home(&h.home, "phone")
        .await
        .expect("connect the other client");
    let request = acp::PromptRequest::new(
        id.clone(),
        vec![acp::ContentBlock::Text(acp::TextContent::new(
            "/approve echo hi",
        ))],
    );
    let backend = h.backend.clone();
    let turn = tokio::spawn(async move { backend.prompt(request).await });
    h.pager.wait_for("held ").await;
    assert_eq!(h.pager.questions_open(), [true]);
    let bus = h.server().state().get_session_bus(&id).await.expect("bus");
    let pending = bus.snapshot().await.pending_approvals;
    assert_eq!(pending.len(), 1, "{pending:#?}");

    let answer = phone
        .respond_approval(ApprovalRespondRequest {
            session_id: id.clone(),
            request_id: pending[0].request_id.clone(),
            decision: "allow_once".to_owned(),
        })
        .await
        .expect("answer of the other client");

    assert!(answer.claimed);
    let told = h.pager.wait_for(QUESTIONS_WITHDRAWN).await;
    assert!(told.contains(&id), "{told}");
    assert_eq!(h.pager.questions_open(), [false]);
    let answer = tokio::time::timeout(WAIT, turn)
        .await
        .expect("the turn did not end")
        .expect("join")
        .expect("prompt");
    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
}

/// The user quits `zypi` and answers on the phone: a quit is no answer.
#[tokio::test]
async fn a_quit_leaves_an_open_question_to_the_other_clients() {
    let mut h = Harness::start().await;
    h.pager.hold_questions();
    let id = h.new_session("attach-quit-question").await;
    let phone = ZycodeClient::connect_home(&h.home, "phone")
        .await
        .expect("connect the other client");
    let request = acp::PromptRequest::new(
        id.clone(),
        vec![acp::ContentBlock::Text(acp::TextContent::new(
            "/approve echo hi",
        ))],
    );
    let backend = h.backend.clone();
    tokio::spawn(async move { backend.prompt(request).await });
    h.pager.wait_for("held ").await;
    let bus = h.server().state().get_session_bus(&id).await.expect("bus");
    let pending = bus.snapshot().await.pending_approvals;
    assert_eq!(pending.len(), 1, "{pending:#?}");

    // The event loop of the pager ends first, with its queue of questions; then the backend.
    drop(h.pager.held.lock().unwrap().take());
    h.backend.detach_all().await;

    let answer = phone
        .respond_approval(ApprovalRespondRequest {
            session_id: id.clone(),
            request_id: pending[0].request_id.clone(),
            decision: "allow_once".to_owned(),
        })
        .await
        .expect("answer of the other client");
    assert!(answer.claimed, "the quit answered the question");
}

/// The daemon that asked is gone, and the new one does not know the question.
#[tokio::test]
async fn a_question_that_a_snapshot_does_not_have_is_taken_back() {
    let mut h = Harness::start().await;
    h.pager.hold_questions();
    let id = h.new_session("attach-gone").await;
    let phone = ZycodeClient::connect_home(&h.home, "phone")
        .await
        .expect("connect the other client");
    // The turn of another client: its end does not empty the pager's queue of questions.
    let foreign = id.clone();
    let turn = tokio::spawn(async move {
        let _ = phone
            .prompt_with_attachments(&foreign, "/approve echo hi", Vec::new())
            .await;
    });
    h.pager.wait_for("held ").await;

    h.api.cut();
    h.server.take().expect("the daemon runs").shutdown().await;
    h.server = Some(
        DaemonServer::start(config(&h.home))
            .await
            .expect("start the daemon again"),
    );

    h.pager.wait_for(RESYNC_END).await;
    let told = h.pager.wait_for(QUESTIONS_WITHDRAWN).await;
    assert!(told.contains(&id), "{told}");
    assert_eq!(h.pager.questions_open(), [false]);
    turn.abort();
}

/// The install guide of the bundle makes a link to `zypi` in `/usr/local/bin`. On macOS the
/// path of the running program is then the path of the link.
#[cfg(unix)]
#[test]
fn the_daemon_of_a_bundle_is_found_through_a_link_to_zypi() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bundle = tmp.path().canonicalize().expect("real path").join("lib");
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bundle).expect("bundle dir");
    std::fs::create_dir_all(&bin).expect("bin dir");
    std::fs::write(bundle.join("zypi"), "").expect("zypi");
    let link = bin.join("zypi");
    std::os::unix::fs::symlink(bundle.join("zypi"), &link).expect("link");

    // No daemon there: the name alone, for `PATH`.
    assert_eq!(daemon_program(Some(&link)), Path::new("zycode-daemon"));

    std::fs::write(bundle.join("zycode-daemon"), "").expect("daemon");
    assert_eq!(daemon_program(Some(&link)), bundle.join("zycode-daemon"));
    assert_eq!(
        daemon_program(Some(&bundle.join("zypi"))),
        bundle.join("zycode-daemon")
    );
}

/// The client that answers in the place of the pager, and says that it shows form questions.
async fn other_client(h: &Harness) -> ZycodeClient {
    let phone = ZycodeClient::connect_home(&h.home, "phone")
        .await
        .expect("connect the other client");
    phone
        .declare_capabilities(ClientCapabilitiesRequest { questions: true })
        .await
        .expect("declare questions");
    phone
}

fn yes(session_id: &str, request_id: &str) -> QuestionRespondRequest {
    QuestionRespondRequest {
        session_id: session_id.to_owned(),
        request_id: request_id.to_owned(),
        result: json!({"action": "accept", "content": {"q1": "Yes"}}),
    }
}

#[tokio::test]
async fn a_form_question_that_another_client_answers_is_taken_back() {
    let mut h = Harness::start().await;
    h.pager.hold_questions();
    let id = h.new_session("form-elsewhere").await;
    let phone = other_client(&h).await;
    let request = acp::PromptRequest::new(
        id.clone(),
        vec![acp::ContentBlock::Text(acp::TextContent::new(
            "/ask Ship it?",
        ))],
    );
    let backend = h.backend.clone();
    let turn = tokio::spawn(async move { backend.prompt(request).await });
    let shown = h.pager.wait_for("held form ").await;
    assert_eq!(h.pager.questions_open(), [true]);
    let open = phone.list_questions(&id).await.expect("open questions");
    assert_eq!(open.len(), 1, "{open:#?}");
    let call = open[0].params["toolCallId"].as_str().expect("tool call");
    assert!(shown.contains(call), "{shown}");

    let answer = phone
        .respond_question(yes(&id, &open[0].request_id))
        .await
        .expect("answer of the other client");

    assert!(answer.claimed);
    // The question view has the name of the tool call.
    let told = h.pager.wait_for(QUESTIONS_WITHDRAWN).await;
    assert!(told.contains(&id) && told.contains(call), "{told}");
    assert_eq!(h.pager.questions_open(), [false]);
    let answer = tokio::time::timeout(WAIT, turn)
        .await
        .expect("the turn did not end")
        .expect("join")
        .expect("prompt");
    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
    h.pager.wait_for("text The user answered \"Yes\".").await;
}

/// The user quits `zypi` and answers in the desktop app: a quit is no answer.
#[tokio::test]
async fn a_quit_leaves_an_open_form_question_to_the_other_clients() {
    let mut h = Harness::start().await;
    h.pager.hold_questions();
    let id = h.new_session("form-quit").await;
    let phone = other_client(&h).await;
    let request = acp::PromptRequest::new(
        id.clone(),
        vec![acp::ContentBlock::Text(acp::TextContent::new(
            "/ask Ship it?",
        ))],
    );
    let backend = h.backend.clone();
    tokio::spawn(async move { backend.prompt(request).await });
    h.pager.wait_for("held form ").await;
    let open = phone.list_questions(&id).await.expect("open questions");
    assert_eq!(open.len(), 1, "{open:#?}");

    // The event loop of the pager ends first, with its questions; then the backend.
    drop(h.pager.held.lock().unwrap().take());
    h.backend.detach_all().await;

    let answer = phone
        .respond_question(yes(&id, &open[0].request_id))
        .await
        .expect("answer of the other client");
    assert!(answer.claimed, "the quit answered the question");
}

/// The daemon that asked is gone, and the new one does not know the question.
#[tokio::test]
async fn a_form_question_that_the_daemon_does_not_have_is_taken_back() {
    let mut h = Harness::start().await;
    h.pager.hold_questions();
    let id = h.new_session("form-gone").await;
    let phone = other_client(&h).await;
    let foreign = id.clone();
    let turn = tokio::spawn(async move {
        let _ = phone
            .prompt_with_attachments(&foreign, "/ask Ship it?", Vec::new())
            .await;
    });
    h.pager.wait_for("held form ").await;

    h.api.cut();
    h.server.take().expect("the daemon runs").shutdown().await;
    h.server = Some(
        DaemonServer::start(config(&h.home))
            .await
            .expect("start the daemon again"),
    );

    h.pager.wait_for(RESYNC_END).await;
    let told = h.pager.wait_for(QUESTIONS_WITHDRAWN).await;
    assert!(told.contains(&id), "{told}");
    assert_eq!(h.pager.questions_open(), [false]);
    turn.abort();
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

/// `zycode-client` ends the event stream of a pump that fell too far behind and keeps the
/// connection. The pump attaches again on it, and the turn goes on.
#[tokio::test]
async fn an_event_stream_that_ends_attaches_again_on_the_same_connection() {
    let mut h = Harness::start().await;
    let id = h.new_session("attach-full").await;
    let first_attaches = h.api.attaches.lock().unwrap().len();
    let connection = h.api.generation();

    h.api.full.store(true, Ordering::SeqCst);
    let answer = h.prompt(&id, "hello").await;

    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);
    h.pager.wait_for("text mock-echo: hello").await;
    assert_eq!(
        h.pager.count("text mock-echo: hello"),
        1,
        "{:#?}",
        h.pager.seen()
    );
    let attaches = h.api.attaches.lock().unwrap().clone();
    assert_eq!(attaches.len(), first_attaches + 1, "{attaches:#?}");
    assert!(
        attaches[first_attaches]
            .after_seq
            .is_some_and(|seq| seq > 0)
    );
    assert_eq!(h.api.generation(), connection, "the connection was good");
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

/// The new daemon must not open the session as a new one would be: with the default permission
/// mode of `agent.toml` (it can be always-approve) and the default engine.
#[tokio::test]
async fn a_session_keeps_its_mode_and_engine_in_the_daemon_that_starts_again() {
    let mut h = Harness::start().await;
    let (id, engine) = ("attach-restart-mode", "rust");
    let create = CreateSessionRequest {
        cwd: h.cwd.to_string_lossy().into_owned(),
        session_id: Some(id.to_owned()),
        engine: Some(engine.to_owned()),
        permission_mode: Some("ask".to_owned()),
        workspace_root: None,
        worktree_path: None,
    };
    h.api.create_session(create).await.expect("create");
    let load = acp::LoadSessionRequest::new(id, &h.cwd);
    h.backend.load_session(load).await.expect("attach");
    let change = PermissionModeChanged {
        yolo_mode: false,
        auto_mode: true,
        permission_mode: "auto".into(),
    };
    h.backend.permission_mode_changed(change).await.unwrap();
    h.pager.wait_for(r#""currentModeId":"auto""#).await;

    h.api.cut();
    h.server.take().expect("the daemon runs").shutdown().await;
    h.server = Some(DaemonServer::start(config(&h.home)).await.expect("start"));
    h.pager.wait_for(RESYNC_END).await;

    let asked = h.api.loads.lock().unwrap().last().cloned().expect("a load");
    assert_eq!(asked.permission_mode.as_deref(), Some("auto"));
    assert_eq!(asked.engine.as_deref(), Some(engine));
    let live = h.api.live_sessions().await.unwrap();
    assert_eq!(live[0].permission_mode, "auto");
    assert_eq!(live[0].engine, engine);
}

/// A zypi whose own mode is always-approve, in a folder that is not trusted: the session starts,
/// asks, and the user hears why. The daemon refuses the mode, not the session.
#[tokio::test]
async fn an_untrusted_folder_gets_a_session_that_asks() {
    let mut h = Harness::start().await;
    let yolo = || {
        let mut meta = acp::Meta::new();
        meta.insert("yoloMode".into(), json!(true));
        meta
    };
    let request = acp::NewSessionRequest::new(&h.cwd).meta(yolo());
    let new = h.backend.new_session(request).await.expect("new session");
    let told = h.pager.wait_for(SESSION_NOTICE).await;
    assert!(told.contains("untrusted workspace"), "{told}");
    let live = h.api.live_sessions().await.unwrap();
    assert_eq!(live[0].session_id, new.session_id.0.to_string());
    assert_eq!(live[0].permission_mode, "ask");

    // A saved chat: the daemon does not have it open.
    let saved = acp::LoadSessionRequest::new("untrusted-saved", &h.cwd).meta(yolo());
    h.backend.load_session(saved).await.expect("load");
    let told = h.pager.wait_for(SESSION_NOTICE).await;
    assert!(told.contains("untrusted workspace"), "{told}");
    let asked = h.api.loads.lock().unwrap().last().cloned().expect("a load");
    assert_eq!(asked.permission_mode.as_deref(), Some("ask"));
}

/// The daemon refuses always-approve in a folder that is not trusted: the user hears that the mode
/// did not change.
#[tokio::test]
async fn a_refused_mode_is_told() {
    let mut h = Harness::start().await;
    h.new_session("refused-mode").await;
    let change = PermissionModeChanged {
        yolo_mode: true,
        auto_mode: false,
        permission_mode: "always-approve".into(),
    };
    h.backend.permission_mode_changed(change).await.unwrap();
    let told = h.pager.wait_for(SESSION_NOTICE).await;
    assert!(
        told.contains("The permission mode did not change"),
        "{told}"
    );
}

/// Shift+Tab to Plan and back: the daemon's session is in Plan mode, a change of the permission
/// mode under it keeps it, and the pager is told each time.
#[tokio::test]
async fn plan_mode_goes_to_the_daemon_and_back() {
    let mut h = Harness::start().await;
    let session = h.new_session("plan-1").await;
    let set = |mode: &'static str| acp::SetSessionModeRequest::new(session.clone(), mode);
    let mode_of = |list: Vec<SessionMeta>| list[0].permission_mode.clone();

    h.backend.set_session_mode(set("plan")).await.expect("plan");
    h.pager.wait_for(r#""currentModeId":"plan""#).await;
    let change = PermissionModeChanged {
        yolo_mode: false,
        auto_mode: true,
        permission_mode: "auto".into(),
    };
    h.backend
        .permission_mode_changed(change)
        .await
        .expect("the mode under Plan mode");
    assert_eq!(mode_of(h.api.live_sessions().await.unwrap()), "plan");

    h.backend
        .set_session_mode(set("default"))
        .await
        .expect("leave Plan mode");
    h.pager.wait_for(r#""currentModeId":"ask""#).await;
    assert_eq!(mode_of(h.api.live_sessions().await.unwrap()), "ask");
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
    let cwd = h.cwd.to_string_lossy();
    let mut pump = Pump::new("s1", &cwd, h.api.clone(), sink.clone(), commands);
    let (done, mut done_rx) = oneshot::channel();
    let own = Command::Own {
        id: 1,
        text: "hello".to_owned(),
        done,
    };
    assert!(pump.on_command(Some(own)).await.is_continue());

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
    let PromptEnd::Turn(end) = end else {
        panic!("no end of a turn");
    };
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

#[path = "daemon_remote_tests.rs"]
mod remote;
