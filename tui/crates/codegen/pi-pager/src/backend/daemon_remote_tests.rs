//! `zypi attach --remote` against a real daemon on a real port of this computer. The device has a
//! home of its own, and a [`Wire`] between the two is the network, which a test can cut.

use pi_acp_lib::extensions::context;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use zycode_daemon::remote::RemoteConfig;
use zycode_remote::PairingLink;

use super::*;

/// The state of the network between the device and the computer.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Net {
    Up,
    /// What the device sends does not arrive.
    LosesRequests,
    /// What the computer sends does not arrive.
    LosesAnswers,
    /// Each connection ends, also a new one.
    Down,
}

struct Wire {
    address: String,
    net: Arc<watch::Sender<Net>>,
    to: Arc<Mutex<String>>,
    /// The bytes that did not arrive.
    lost: watch::Receiver<usize>,
}

impl Wire {
    async fn start(to: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("the address").to_string();
        let net = Arc::new(watch::Sender::new(Net::Up));
        let to = Arc::new(Mutex::new(to));
        let (count, lost) = watch::channel(0);
        let count = Arc::new(count);
        let (state, target) = (net.clone(), to.clone());
        tokio::spawn(async move {
            while let Ok((device, _)) = listener.accept().await {
                let target = target.lock().unwrap().clone();
                if *state.borrow() == Net::Down {
                    continue;
                }
                let Ok(computer) = TcpStream::connect(target).await else {
                    continue;
                };
                let (from_device, to_device) = device.into_split();
                let (from_computer, to_computer) = computer.into_split();
                let (state, count) = (state.clone(), count.clone());
                tokio::spawn(async move {
                    let mut down = state.subscribe();
                    tokio::select! {
                        () = carry(from_device, to_computer, &state, Net::LosesRequests, &count) => {}
                        () = carry(from_computer, to_device, &state, Net::LosesAnswers, &count) => {}
                        _ = down.wait_for(|net| *net == Net::Down) => {}
                    }
                });
            }
        });
        Self {
            address,
            net,
            to,
            lost,
        }
    }

    fn set(&self, net: Net) {
        self.net.send_replace(net);
    }

    /// Wait until bytes are lost.
    async fn loses(&mut self) {
        tokio::time::timeout(WAIT, self.lost.wait_for(|lost| *lost > 0))
            .await
            .expect("nothing was sent")
            .expect("the wire");
    }
}

async fn carry(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    net: &watch::Sender<Net>,
    loses: Net,
    lost: &watch::Sender<usize>,
) {
    let mut bytes = vec![0; 16 * 1024];
    while let Ok(n @ 1..) = from.read(&mut bytes).await {
        if *net.borrow() == loses {
            lost.send_modify(|lost| *lost += n);
        } else if to.write_all(&bytes[..n]).await.is_err() {
            return;
        }
    }
}

fn desk_config(home: &Path) -> DaemonConfig {
    DaemonConfig {
        remote: Some(RemoteConfig {
            computer: "desk".to_owned(),
            ..RemoteConfig::new("127.0.0.1:0".parse().expect("an address"))
        }),
        ..config(home)
    }
}

/// The computer `desk`, and `zypi` on another one that is paired with it.
struct Remote {
    _tmp: tempfile::TempDir,
    desk_home: PathBuf,
    cwd: PathBuf,
    server: Option<DaemonServer>,
    /// A client on the desk.
    desk: ZycodeClient,
    wire: Wire,
    api: Arc<IpcDaemon>,
    backend: Arc<DaemonClientBackend>,
    pager: Pager,
}

impl Remote {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let desk_home = tmp.path().join("desk-home");
        let cwd = tmp.path().join("work");
        std::fs::create_dir_all(&cwd).expect("work dir");
        let server = DaemonServer::start(desk_config(&desk_home))
            .await
            .expect("start the daemon");
        let desk = ZycodeClient::connect_home(&desk_home, "desk")
            .await
            .expect("a client on the desk");
        let link = desk.remote_pair_start().await.expect("a link").link;
        let wire = Wire::start(listens_at(&desk).await).await;
        let mut link = PairingLink::parse(&link).expect("the link");
        link.addresses = vec![wire.address.clone()];

        let store = RemoteStore::new(&tmp.path().join("laptop-home"));
        store.pair(&link.to_text(), "laptop").await.expect("pair");
        let api = IpcDaemon::connect_remote(store, "desk".to_owned())
            .await
            .expect("connect");
        let api = Arc::new(api);
        let (out, rx) = mpsc::unbounded_channel();
        let backend = Arc::new(DaemonClientBackend::new(api.clone(), out));
        Self {
            _tmp: tmp,
            desk_home,
            cwd,
            server: Some(server),
            desk,
            wire,
            api,
            backend,
            pager: Pager::start(rx),
        }
    }

    async fn open(&self, id: &str, mode: Option<&str>) -> String {
        let mut meta = acp::Meta::new();
        meta.insert("sessionId".into(), json!(id));
        if let Some(mode) = mode {
            meta.insert(mode.into(), json!(true));
        }
        let request = acp::NewSessionRequest::new(&self.cwd).meta(meta);
        let answer = self.backend.new_session(request).await;
        answer.expect("new session").session_id.0.to_string()
    }

    fn prompt(&self, session_id: &str, text: &str) -> tokio::task::JoinHandle<AcpResult<String>> {
        let backend = self.backend.clone();
        let request = acp::PromptRequest::new(
            session_id.to_owned(),
            vec![acp::ContentBlock::Text(acp::TextContent::new(text))],
        );
        tokio::spawn(async move {
            let answer = backend.prompt(request).await?;
            Ok(format!("{:?}", answer.stop_reason))
        })
    }

    /// The desk ends the turn that `/await-steer` started.
    async fn go_on(&self, session_id: &str) {
        let steer = SteerRequest {
            session_id: session_id.to_owned(),
            steer_id: "steer-1".to_owned(),
            text: "go on".to_owned(),
            ..Default::default()
        };
        self.desk.steer(steer).await.expect("steer on the desk");
    }

    /// The desk drops its oldest events: the device cannot get all that it missed.
    async fn drop_events(&self, session_id: &str) {
        let server = self.server.as_ref().expect("the daemon runs");
        let bus = server.state().get_session_bus(session_id).await;
        let bus = bus.expect("session");
        let (_, latest, _) = bus.ring_bounds().await;
        in_time("the desk drops events", async {
            while bus.ring_bounds().await.0 <= latest + 1 {
                for level in ["high", "low"] {
                    bus.set_thinking_level(level.to_owned()).await;
                }
            }
        })
        .await;
    }

    /// The user allows the call of the first open question that the pager holds.
    fn allow(&self) {
        let mut held = self.pager.held.lock().unwrap();
        let held = held.as_mut().unwrap();
        let open = held.iter().position(Question::is_open);
        let held = held.remove(open.expect("no question is open"));
        let Question::Approval(question) = held else {
            panic!("not an approval");
        };
        let allow = acp::SelectedPermissionOutcome::new("allow-once");
        let answer =
            acp::RequestPermissionResponse::new(acp::RequestPermissionOutcome::Selected(allow));
        question
            .response_tx
            .send(Ok(answer))
            .expect("the backend waits");
    }

    /// The user answers "Yes" to the form question that the pager holds.
    fn answer_yes(&self) {
        let mut held = self.pager.held.lock().unwrap();
        let Some(Question::Form(question)) = held.as_mut().unwrap().pop() else {
            panic!("not a form question");
        };
        let answer = json!({"action": "accept", "content": {"q1": "Yes"}});
        let answer = serde_json::value::to_raw_value(&answer).expect("raw");
        question
            .response_tx
            .send(Ok(acp::ExtResponse::new(Arc::from(answer))))
            .expect("the backend waits");
    }

    /// The state of the session on the desk, once `is` holds for it.
    async fn on_desk(&self, id: &str, is: impl Fn(&SessionStateSnapshot) -> bool) {
        let server = self.server.as_ref().expect("the daemon runs");
        let bus = server.state().get_session_bus(id).await.expect("session");
        in_time("the state on the desk", async {
            while !is(&bus.snapshot().await) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
    }
}

async fn listens_at(desk: &ZycodeClient) -> String {
    let devices = desk.remote_devices().await.expect("the devices");
    devices.listen.expect("the daemon takes devices")
}

async fn in_time<T>(what: &str, work: impl Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, work)
        .await
        .unwrap_or_else(|_| panic!("not in time: {what}"))
}

async fn end(prompt: tokio::task::JoinHandle<AcpResult<String>>) -> AcpResult<String> {
    in_time("the end of the prompt", prompt)
        .await
        .expect("the task")
}

fn committed(snapshot: &SessionStateSnapshot, text: &str) -> usize {
    let messages = snapshot.committed_messages.iter();
    messages.filter(|m| m.text.contains(text)).count()
}

fn is_idle(snapshot: &SessionStateSnapshot) -> bool {
    !daemon_map::snapshot_running(snapshot)
}

#[tokio::test]
async fn a_turn_and_an_approval_on_another_computer() {
    let mut r = Remote::start().await;
    assert_eq!(r.backend.computer(), Some("desk"));
    let id = r.open("r-turn", None).await;

    assert_eq!(end(r.prompt(&id, "hello")).await.unwrap(), "EndTurn");
    assert_eq!(end(r.prompt(&id, "/approve ls")).await.unwrap(), "EndTurn");

    r.pager.wait_for("text mock-echo: hello").await;
    r.pager.wait_for("ask Run ls").await;
    r.pager.wait_for("text Approved (allow_once)").await;
}

/// The network goes in the middle of a turn. The turn ends on the desk, and the pager gets the
/// rest of it and its end when the network is back.
#[tokio::test]
async fn a_turn_goes_on_while_the_network_is_away() {
    let mut r = Remote::start().await;
    let id = r.open("r-cut", None).await;
    let prompt = r.prompt(&id, "/await-steer count");
    r.pager.wait_for("text step 1: count").await;

    r.wire.set(Net::Down);
    let told = r.pager.wait_for(SESSION_NOTICE).await;
    assert!(told.contains("The connection to desk is lost"), "{told}");
    r.go_on(&id).await;
    r.on_desk(&id, |s| is_idle(s) && committed(s, "step 4: count") > 0)
        .await;
    assert!(!prompt.is_finished(), "the prompt ended with no network");

    r.wire.set(Net::Up);
    assert_eq!(end(prompt).await.unwrap(), "EndTurn");
    r.pager.wait_for("Connected to desk again.").await;
    assert_eq!(r.pager.count("text step 1: count"), 1);
    assert_eq!(r.pager.count("text step 4: count"), 1);
    assert_eq!(r.pager.count("is lost"), 1, "{:#?}", r.pager.seen());
    assert_eq!(end(r.prompt(&id, "next")).await.unwrap(), "EndTurn");
}

/// The desk has the prompt, and its answer is lost: the prompt is not sent a second time.
#[tokio::test]
async fn a_prompt_whose_answer_is_lost_runs_once() {
    let mut r = Remote::start().await;
    let id = r.open("r-answer", None).await;
    r.wire.set(Net::LosesAnswers);
    let prompt = r.prompt(&id, "only once");
    r.on_desk(&id, |s| {
        is_idle(s) && committed(s, "mock-echo: only once") > 0
    })
    .await;

    r.wire.set(Net::Down);
    r.wire.set(Net::Up);

    assert_eq!(end(prompt).await.unwrap(), "EndTurn");
    r.pager.wait_for("text mock-echo: only once").await;
    r.on_desk(&id, |s| committed(s, "mock-echo: only once") == 1)
        .await;
}

/// The network lost the prompt: the user hears it, and nothing ran.
#[tokio::test]
async fn a_prompt_that_never_arrived_says_so() {
    let mut r = Remote::start().await;
    let id = r.open("r-request", None).await;
    r.wire.set(Net::LosesRequests);
    let prompt = r.prompt(&id, "lost words");
    r.wire.loses().await;

    r.wire.set(Net::Down);
    r.wire.set(Net::Up);

    let error = end(prompt).await.expect_err("the desk did not get it");
    assert!(
        error.to_string().contains("Send it again"),
        "the error is {error}"
    );
    r.on_desk(&id, |s| committed(s, "lost words") == 0).await;
    assert_eq!(end(r.prompt(&id, "again")).await.unwrap(), "EndTurn");
}

/// The network loses a prompt while a turn runs. The end of the turn is not the end of the lost
/// prompt, and the loss of the prompt does not end the turn.
#[tokio::test]
async fn a_lost_prompt_and_the_turn_that_runs_end_apart() {
    for turn_ends_first in [true, false] {
        let mut r = Remote::start().await;
        let id = r.open("r-two", None).await;
        let turn = r.prompt(&id, "/await-steer count");
        r.pager.wait_for("text step 1: count").await;
        r.wire.set(Net::LosesRequests);
        let lost = r.prompt(&id, "lost words");
        r.wire.loses().await;
        r.wire.set(Net::Down);
        r.pager.wait_for("is lost").await;
        r.wire.set(Net::Up);
        r.pager.wait_for("Connected to desk again.").await;

        let not_received = |ended: AcpResult<String>| {
            let error = ended.expect_err("the desk did not get it").to_string();
            assert!(error.contains("Send it again"), "the error is {error}");
        };
        if turn_ends_first {
            r.go_on(&id).await;
            assert_eq!(end(turn).await.unwrap(), "EndTurn");
            not_received(end(lost).await);
        } else {
            not_received(end(lost).await);
            assert!(!turn.is_finished(), "the turn still runs on the desk");
            r.go_on(&id).await;
            assert_eq!(end(turn).await.unwrap(), "EndTurn");
        }
    }
}

/// So much happened that the desk does not have all events any more, and sends the state in their
/// place. The state shows that the prompt arrived.
#[tokio::test]
async fn a_prompt_that_only_the_state_shows_goes_on() {
    let mut r = Remote::start().await;
    let id = r.open("r-snapshot", None).await;
    r.wire.set(Net::LosesAnswers);
    let prompt = r.prompt(&id, "/await-steer count");
    r.on_desk(&id, |s| committed(s, "/await-steer count") == 1)
        .await;
    r.drop_events(&id).await;

    r.wire.set(Net::Down);
    r.wire.set(Net::Up);
    r.pager.wait_for(RESYNC_END).await;
    r.go_on(&id).await;

    assert_eq!(end(prompt).await.unwrap(), "EndTurn");
    r.pager.wait_for("text step 4: count").await;
}

/// The desk sends its state, and a lost prompt is not in it. The pager still waits for the prompt
/// then, so the state does not say that nothing runs.
#[tokio::test]
async fn a_lost_prompt_waits_when_the_desk_sends_its_state() {
    let mut r = Remote::start().await;
    let id = r.open("r-snapshot-lost", None).await;
    r.wire.set(Net::LosesRequests);
    let prompt = r.prompt(&id, "lost words");
    r.wire.loses().await;
    r.wire.set(Net::Down);
    r.drop_events(&id).await;
    r.wire.set(Net::Up);
    let state = r.pager.wait_for(RESYNC_END).await;
    assert!(state.contains(r#""running":true"#), "{state}");
    let error = end(prompt).await.expect_err("the desk did not get it");
    assert!(
        error.to_string().contains("Send it again"),
        "the error is {error}"
    );
}

/// The desk sends its state (RM-1), and the questions agree with it: the one that the desk answered
/// goes, the one that came in the meantime comes one time, and an open one does not come again.
#[tokio::test]
async fn a_question_comes_one_time_when_the_desk_sends_its_state() {
    let mut r = Remote::start().await;
    r.pager.hold_questions();
    let id = r.open("r-snapshot-question", None).await;
    let desk = ZycodeClient::connect_home(&r.desk_home, "another client").await;
    let desk = Arc::new(desk.expect("a client on the desk"));
    let turn = |command: &'static str| {
        let (desk, session) = (desk.clone(), id.clone());
        tokio::spawn(async move { desk.prompt(&session, command).await })
    };
    let first = turn("/approve first");
    let shown = r.pager.wait_for("held ").await;

    r.wire.set(Net::Down);
    r.pager.wait_for("is lost").await;
    let bus = r.server.as_ref().expect("the daemon runs").state();
    let bus = bus.get_session_bus(&id).await.expect("session");
    let question = bus.snapshot().await.pending_approvals.remove(0).request_id;
    assert!(bus.respond_approval(&question, "reject".to_owned()).await);
    let ended = in_time("the first turn", first).await.expect("the task");
    assert_eq!(ended.expect("the turn"), "end_turn");
    let second = turn("/approve second");
    r.on_desk(&id, |s| s.pending_approvals.len() == 1).await;
    r.drop_events(&id).await;
    r.wire.set(Net::Up);

    r.pager.wait_for(RESYNC_END).await;
    r.pager.wait_for(QUESTIONS_WITHDRAWN).await;
    assert_ne!(r.pager.wait_for("held ").await, shown);
    assert_eq!(r.pager.questions_open(), [false, true]);

    // The same again, while the second question is open.
    r.wire.set(Net::Down);
    r.pager.wait_for("is lost").await;
    r.drop_events(&id).await;
    r.wire.set(Net::Up);
    r.pager.wait_for(RESYNC_END).await;
    r.pager.wait_for("Connected to desk again.").await;
    assert_eq!(r.pager.questions_open(), [false, true]);

    r.allow();
    let ended = in_time("the second turn", second).await.expect("the task");
    assert_eq!(ended.expect("the turn"), "end_turn");
    r.on_desk(&id, |s| {
        committed(s, "Approved (allow_once) and ran `second`") == 1
            && committed(s, "Rejected (reject) command `first`") == 1
    })
    .await;
    assert_eq!(r.pager.count("held "), 2, "{:#?}", r.pager.seen());
}

/// A turn of another client ends. It is not the end of the prompt that the network lost.
#[tokio::test]
async fn the_turn_of_another_client_does_not_end_a_lost_prompt() {
    let mut r = Remote::start().await;
    let id = r.open("r-foreign", None).await;
    let desk = ZycodeClient::connect_home(&r.desk_home, "another client").await;
    let (desk, session) = (desk.expect("a client on the desk"), id.clone());
    let turn = tokio::spawn(async move { desk.prompt(&session, "/await-steer count").await });
    r.pager.wait_for("text step 1: count").await;
    r.wire.set(Net::LosesRequests);
    let lost = r.prompt(&id, "lost words");
    r.wire.loses().await;
    r.wire.set(Net::Down);
    r.pager.wait_for("is lost").await;
    r.wire.set(Net::Up);
    r.pager.wait_for("Connected to desk again.").await;

    r.go_on(&id).await;
    let ended = in_time("the turn of the other client", turn).await;
    ended.expect("the task").expect("the turn");
    let error = end(lost).await.expect_err("the desk did not get it");
    assert!(
        error.to_string().contains("Send it again"),
        "the error is {error}"
    );
}

/// The daemon of the desk stopped while the network was away, and its turn with it.
#[tokio::test]
async fn a_turn_ends_when_its_daemon_stopped() {
    let mut r = Remote::start().await;
    let id = r.open("r-restart", None).await;
    let prompt = r.prompt(&id, "/await-steer count");
    r.pager.wait_for("text step 1: count").await;

    r.wire.set(Net::Down);
    r.pager.wait_for("is lost").await;
    r.server.take().expect("the daemon runs").shutdown().await;
    let server = DaemonServer::start(desk_config(&r.desk_home)).await;
    r.server = Some(server.expect("start the daemon again"));
    r.desk = ZycodeClient::connect_home(&r.desk_home, "desk")
        .await
        .expect("a client on the desk");
    *r.wire.to.lock().unwrap() = listens_at(&r.desk).await;
    r.wire.set(Net::Up);

    let error = end(prompt).await.expect_err("the turn is gone");
    assert!(
        error.to_string().contains("the daemon stopped"),
        "the error is {error}"
    );
    r.pager.wait_for("Connected to desk again.").await;
    assert_eq!(end(r.prompt(&id, "again")).await.unwrap(), "EndTurn");
}

/// The user answers while the network is away. The answer goes to the desk when it is back.
#[tokio::test]
async fn an_answer_waits_for_the_network() {
    let mut r = Remote::start().await;
    r.pager.hold_questions();
    let id = r.open("r-answer-later", None).await;
    let prompt = r.prompt(&id, "/approve ls");
    r.pager.wait_for("held ").await;

    r.wire.set(Net::Down);
    r.pager.wait_for("is lost").await;
    r.allow();
    r.wire.set(Net::Up);

    assert_eq!(end(prompt).await.unwrap(), "EndTurn");
    r.pager.wait_for("text Approved (allow_once)").await;
    assert_eq!(r.pager.count("held "), 1, "{:#?}", r.pager.seen());
}

/// The network loses the answer, or the word that the desk has it. The answer goes to the desk
/// again, and the call runs one time.
#[tokio::test]
async fn an_answer_that_is_lost_on_its_way_goes_again() {
    for (id, loses) in [
        ("r-lost-answer", Net::LosesRequests),
        ("r-lost-receipt", Net::LosesAnswers),
    ] {
        let mut r = Remote::start().await;
        r.pager.hold_questions();
        let id = r.open(id, None).await;
        let prompt = r.prompt(&id, "/approve ls");
        r.pager.wait_for("held ").await;

        r.wire.set(loses);
        r.allow();
        r.wire.loses().await;
        r.wire.set(Net::Down);
        r.wire.set(Net::Up);

        assert_eq!(end(prompt).await.unwrap(), "EndTurn", "{loses:?}");
        r.pager.wait_for("text Approved (allow_once)").await;
        r.on_desk(&id, |s| committed(s, "Approved (allow_once)") == 1)
            .await;
        assert_eq!(
            r.pager.count("held "),
            1,
            "{loses:?}: {:#?}",
            r.pager.seen()
        );
    }
}

/// Only the desk answers a question of project trust. The pager shows no question that the daemon
/// would refuse to take the answer of, and says where to answer.
#[tokio::test]
async fn a_project_trust_question_names_the_computer_that_answers_it() {
    let mut r = Remote::start().await;
    let id = r.open("r-trust", None).await;
    let prompt = r.prompt(&id, "/trust-approve /srv/app");

    let told = r.pager.wait_for(SESSION_NOTICE).await;
    assert!(
        told.contains("Answer it on desk: run `zypi attach r-trust` there"),
        "{told}"
    );
    let bus = r
        .server
        .as_ref()
        .unwrap()
        .state()
        .get_session_bus(&id)
        .await;
    let pending = bus.expect("session").snapshot().await.pending_approvals;
    let answer = ApprovalRespondRequest {
        session_id: id.clone(),
        request_id: pending[0].request_id.clone(),
        decision: "trust-project".to_owned(),
    };
    r.desk
        .respond_approval(answer)
        .await
        .expect("the desk answers");

    assert_eq!(end(prompt).await.unwrap(), "EndTurn");
    assert_eq!(r.pager.count("ask "), 0, "{:#?}", r.pager.seen());
}

/// The agent asks a form question, and only the pager on the other computer is attached.
#[tokio::test]
async fn a_form_question_is_answered_from_afar() {
    let mut r = Remote::start().await;
    let id = r.open("r-form", None).await;

    let answer = end(r.prompt(&id, "/ask Ship it?")).await;

    assert_eq!(answer.unwrap(), "EndTurn");
    let asked = format!("question pi/elicitation {id} Ship it?");
    r.pager.wait_for(&asked).await;
    r.pager.wait_for("text The user answered \"Yes\".").await;
    assert_eq!(r.pager.count(SESSION_NOTICE), 0, "{:#?}", r.pager.seen());
}

/// The user answers a form question while the network is away, or the network loses the answer, or
/// the word that the desk has it. The agent gets the answer one time.
#[tokio::test]
async fn the_answer_to_a_form_question_gets_to_the_desk() {
    for (id, net) in [
        ("r-form-later", Net::Down),
        ("r-form-lost-answer", Net::LosesRequests),
        ("r-form-lost-receipt", Net::LosesAnswers),
    ] {
        let mut r = Remote::start().await;
        r.pager.hold_questions();
        let id = r.open(id, None).await;
        let prompt = r.prompt(&id, "/ask Ship it?");
        r.pager.wait_for("held form ").await;

        r.wire.set(net);
        if net == Net::Down {
            r.pager.wait_for("is lost").await;
            r.answer_yes();
        } else {
            r.answer_yes();
            r.wire.loses().await;
            r.wire.set(Net::Down);
        }
        r.wire.set(Net::Up);

        assert_eq!(end(prompt).await.unwrap(), "EndTurn", "{net:?}");
        r.pager.wait_for("text The user answered \"Yes\".").await;
        r.on_desk(&id, |s| committed(s, "The user answered") == 1)
            .await;
        assert_eq!(
            r.pager.count("held form "),
            1,
            "{net:?}: {:#?}",
            r.pager.seen()
        );
    }
}

/// The agent asked while the network was away, and the desk sends its state, which has no form
/// questions. The pager asks for the list. When the desk answers, the question goes.
#[tokio::test]
async fn a_form_question_of_the_meantime_comes_and_goes() {
    let mut r = Remote::start().await;
    r.pager.hold_questions();
    let id = r.open("r-form-meantime", None).await;
    r.wire.set(Net::Down);
    r.pager.wait_for("is lost").await;

    let desk = ZycodeClient::connect_home(&r.desk_home, "another client").await;
    let desk = Arc::new(desk.expect("a client on the desk"));
    let shows = ClientCapabilitiesRequest { questions: true };
    let declared = desk.declare_capabilities(shows).await;
    declared.expect("the desk shows questions");
    let request = AttachRequest {
        session_id: id.clone(),
        last_epoch: None,
        after_seq: None,
    };
    let _events = desk.attach(request).await.expect("attach on the desk");
    let (asks, session) = (desk.clone(), id.clone());
    let turn = tokio::spawn(async move { asks.prompt(&session, "/ask Ship it?").await });
    let open = in_time("the question", async {
        loop {
            let open = desk.list_questions(&id).await.expect("open questions");
            if let [question] = open.as_slice() {
                break question.request_id.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    r.drop_events(&id).await;
    r.wire.set(Net::Up);

    r.pager.wait_for(RESYNC_END).await;
    r.pager.wait_for("held form ").await;
    assert_eq!(r.pager.questions_open(), [true]);

    let answer = desk.respond_question(yes(&id, &open)).await;
    assert!(answer.expect("the desk answers").claimed);
    r.pager.wait_for(QUESTIONS_WITHDRAWN).await;
    assert_eq!(r.pager.questions_open(), [false]);
    let ended = in_time("the turn", turn).await.expect("the task");
    assert_eq!(ended.expect("the turn"), "end_turn");
}

/// The daemon refuses an "allow always" from a remote client, so the pager does not offer it.
#[tokio::test]
async fn a_question_has_no_allow_always_from_afar() {
    let mut r = Remote::start().await;
    r.pager.hold_questions();
    let id = r.open("r-always", None).await;
    let prompt = r.prompt(&id, "/plan-approve ship");
    r.pager.wait_for("held ").await;

    let kinds: Vec<_> = {
        let held = r.pager.held.lock().unwrap();
        let Some([Question::Approval(question)]) = held.as_deref() else {
            panic!("one approval");
        };
        let options = question.request.options.iter();
        options.map(|option| option.kind).collect()
    };
    use acp::PermissionOptionKind::{AllowOnce, RejectOnce};
    assert_eq!(kinds, [AllowOnce, RejectOnce]);
    prompt.abort();
}

/// What a remote client may not do has a reason with the name of the computer, and the session
/// stays attached.
#[tokio::test]
async fn what_only_the_computer_itself_can_do_says_why() {
    let r = Remote::start().await;
    let id = r.open("r-forbidden", None).await;

    let delete = DeleteSessionRequest {
        session_id: id.clone(),
        cwd: r.cwd.to_string_lossy().into_owned(),
        source: "test".to_owned(),
    };
    let refused = r.backend.delete_session(delete).await.expect_err("refused");
    assert_eq!(refused.message, "only possible on desk itself");
    let context = context::ContextBreakdownRequest {
        session_id: id.clone(),
        count: None,
    };
    let refused = r.backend.context_breakdown(context).await;
    let refused = refused.expect_err("refused").message;
    assert!(refused.contains("Use /context on desk"), "{refused}");

    assert_eq!(end(r.prompt(&id, "hello")).await.unwrap(), "EndTurn");
}

/// Without `--cwd`, a new session gets the path of the current folder, which the other computer
/// seldom has: the user hears how to choose one. (The mock of the tests above uses no folder.)
#[test]
fn a_folder_that_the_other_computer_does_not_have() {
    let refused = |computer| {
        let rpc = zycode_protocol::RpcError::with_reason(
            error_codes::INVALID_PARAMS,
            "no_such_folder",
            "no /a",
        );
        not_created(ClientError::Rpc(rpc), computer, "/a").message
    };
    assert_eq!(
        refused(Some("desk")),
        "desk has no folder /a. Choose a folder there with --cwd"
    );
    assert_eq!(refused(None), "no /a");
}

/// zypi asks before it offers always-approve: when it is on, zypi answers for the user.
#[tokio::test]
async fn the_computer_decides_if_always_approve_is_offered() {
    let r = Remote::start().await;
    let why = r.backend.always_approve_block().expect("offered");
    assert!(why.contains("remote_always_approve"), "{why}");

    let config = "[daemon]\nremote_always_approve = true\n";
    std::fs::write(r.desk_home.join("agent.toml"), config).expect("agent.toml");
    r.api.reconnect(r.api.generation()).await.expect("connect");
    assert_eq!(r.backend.always_approve_block(), None);
}

/// A zypi whose own mode is always-approve gets a session that asks, and the user hears why.
#[tokio::test]
async fn a_session_from_afar_asks_when_the_daemon_refuses_always_approve() {
    let mut r = Remote::start().await;
    let id = r.open("r-mode", Some("yoloMode")).await;

    r.on_desk(&id, |s| s.session_meta.permission_mode == "ask")
        .await;
    assert_eq!(end(r.prompt(&id, "hello")).await.unwrap(), "EndTurn");
    let told = r.pager.wait_for(SESSION_NOTICE).await;
    assert!(
        told.contains("a remote client may not turn on always-approve"),
        "{told}"
    );
}

/// The desk removed this device: another try cannot help, so zypi stops and says what to do.
#[tokio::test]
async fn a_removed_device_does_not_try_for_ever() {
    let mut r = Remote::start().await;
    let id = r.open("r-removed", None).await;
    let device = r.desk.remote_devices().await.unwrap().devices[0].id.clone();
    r.desk
        .remote_revoke(device)
        .await
        .expect("remove the device");

    let told = r.pager.wait_for(SESSION_NOTICE).await;
    assert!(told.contains("it was removed there. Pair again"), "{told}");
    assert!(
        told.contains("zypi attach --remote desk r-removed"),
        "{told}"
    );
    let error = end(r.prompt(&id, "hello")).await.expect_err("not attached");
    assert!(error.to_string().contains("--remote desk"), "{error}");
}

/// With no session open there is no pump that connects again.
#[tokio::test]
async fn a_list_of_sessions_connects_again_by_itself() {
    let r = Remote::start().await;
    let before = r.api.generation();
    r.wire.set(Net::Down);
    in_time("the end of the connection", async {
        while !r.api.client().is_closed().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let error = r.api.live_sessions().await.expect_err("no network");
    assert!(is_disconnect(&error), "{error}");

    r.wire.set(Net::Up);
    assert_eq!(r.api.live_sessions().await.expect("the list").len(), 0);
    assert_eq!(r.api.generation(), before + 1);
}

/// A quit while the network is away does not wait for it, also not for a connection that gets no
/// answer (that one has 10 seconds).
#[tokio::test]
async fn a_quit_without_a_network_is_quick() {
    let mut r = Remote::start().await;
    r.open("r-quit", None).await;
    r.wire.set(Net::Down);
    r.pager.wait_for("is lost").await;
    r.wire.set(Net::LosesAnswers);
    r.wire.loses().await;

    let left = tokio::time::timeout(Duration::from_secs(2), r.backend.detach_all());
    left.await.expect("the quit waited for the network");
}

#[test]
fn the_command_that_attaches_again_is_safe_to_copy() {
    for (computer, command) in [
        (None, "zypi attach s-1"),
        (Some("desk"), "zypi attach --remote desk s-1"),
        (Some("书房.local"), "zypi attach --remote 书房.local s-1"),
        (
            Some("Ann's Mac"),
            r"zypi attach --remote 'Ann'\''s Mac' s-1",
        ),
        (Some("$(id)"), "zypi attach --remote '$(id)' s-1"),
    ] {
        assert_eq!(attach_command(computer, "s-1"), command);
    }
}
