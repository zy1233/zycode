//! The RM-1 gate of Phase 4 (step C4 of `docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md`),
//! with a real daemon on a real port of this computer. A phone loses its network. More happens in
//! the session than the daemon keeps for a client that comes back: the phone then gets the state,
//! and it must be the state of a client that was there all the time.
//!
//! The same runs through a relay (step M4.3), and with a phone that changes from one way to the
//! other. The relay of these tests keeps all that it could read: that must not be anything of the
//! session.

use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use zycode_client::{ClientSessionProjection, RemoteStore, ZycodeClient};
use zycode_daemon::remote::{RelayLimits, RemoteConfig, RemoteLimits};
use zycode_daemon::session_bus::SessionBus;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{
    ApprovalRespondRequest, AttachRequest, CreateSessionRequest, DEFAULT_COMMITTED_WINDOW,
    DEFAULT_RING_MAX_EVENTS, EventEnvelope, SessionStateSnapshot, SteerRequest,
};
use zycode_remote::PairingLink;
use zycode_remote::relay::test_relay::TestRelay;

const SESSION: &str = "overflow";
/// Long enough for a busy computer. A test that passes does not wait for it.
const WAIT: Duration = Duration::from_secs(40);
/// How many events the roadmap says that the phone must miss.
const MISSED: u64 = 2500;

async fn in_time<T>(what: &str, work: impl Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, work)
        .await
        .unwrap_or_else(|_| panic!("not in time: {what}"))
}

/// The network between the phone and the desk.
enum Road {
    /// The phone reaches the port of the desk.
    Direct {
        address: String,
        open: watch::Sender<bool>,
    },
    /// The phone and the desk reach a relay.
    Relay(TestRelay),
}

impl Road {
    async fn to(desk: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("the address").to_string();
        let (open, is_open) = watch::channel(true);
        tokio::spawn(async move {
            while let Ok((mut phone, _)) = listener.accept().await {
                if !*is_open.borrow() {
                    continue;
                }
                let mut desk = TcpStream::connect(&desk).await.expect("the desk");
                let mut is_open = is_open.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut phone, &mut desk) => {}
                        _ = is_open.wait_for(|open| !open) => {}
                    }
                });
            }
        });
        Self::Direct { address, open }
    }

    fn set_open(&self, now: bool) {
        match self {
            Self::Direct { open, .. } => {
                open.send_replace(now);
            }
            Self::Relay(relay) => relay.set_down(!now),
        }
    }

    /// Leave only this road in the link.
    fn only(&self, link: &mut PairingLink) {
        match self {
            Self::Direct { address, .. } => {
                link.addresses = vec![address.clone()];
                link.relay = None;
            }
            Self::Relay(_) => {
                link.addresses.clear();
                assert!(link.relay.is_some(), "the desk has a relay");
            }
        }
    }
}

/// The computer with the daemon and one session.
struct Desk {
    server: DaemonServer,
    local: Arc<ZycodeClient>,
    bus: Arc<SessionBus>,
    address: String,
    _tmp: tempfile::TempDir,
}

impl Desk {
    async fn start(relay: Option<&TestRelay>) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home.clone()),
            idle_timeout: None,
            use_mock_engine: true,
            remote: Some(RemoteConfig {
                computer: "desk".to_owned(),
                relay: relay.map(TestRelay::url),
                limits: RemoteLimits {
                    // Come back fast.
                    relay: RelayLimits {
                        first: Duration::from_millis(5),
                        longest: Duration::from_millis(40),
                    },
                    ..RemoteLimits::default()
                },
                ..RemoteConfig::new("127.0.0.1:0".parse().expect("an address"))
            }),
            ..DaemonConfig::default()
        })
        .await
        .expect("start the daemon");
        let local = ZycodeClient::connect_home(&home, "desk").await;
        let local = local.expect("a client on the desk");
        local
            .create_session(CreateSessionRequest {
                cwd: tmp.path().to_string_lossy().into_owned(),
                session_id: Some(SESSION.to_owned()),
                engine: Some("mock".to_owned()),
                permission_mode: Some("ask".to_owned()),
                ..Default::default()
            })
            .await
            .expect("create a session");
        let bus = server.state().get_session_bus(SESSION).await;
        let devices = local.remote_devices().await.expect("the devices");
        let desk = Self {
            server,
            local: Arc::new(local),
            bus: bus.expect("the session"),
            address: devices.listen.expect("the daemon takes devices"),
            _tmp: tmp,
        };
        if relay.is_some() {
            desk.is_at_the_relay().await;
        }
        desk
    }

    /// Wait until the daemon is connected to the relay.
    async fn is_at_the_relay(&self) {
        in_time("the desk at the relay", async {
            while self.local.remote_devices().await.unwrap().relay.is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
    }

    async fn latest(&self) -> u64 {
        self.bus.ring_bounds().await.1
    }

    async fn emit(&self, event: Value) {
        let event = serde_json::from_value(event).expect("an event");
        self.bus.emit(event).await;
    }

    async fn ask(&self, id: &str) {
        let input = json!({"command": id});
        self.bus
            .request_approval(id.to_owned(), "bash".to_owned(), id.to_owned(), input)
            .await;
    }

    /// One answer of the model with a tool call. The second half of the answer is in flight at
    /// the end, and one more tool runs.
    async fn work(&self, n: u64) {
        let (tool, runs) = (format!("tool-{n}"), format!("runs-{n}"));
        for event in [
            json!({"type": "thinking_delta", "delta": format!("think {n}. ")}),
            json!({"type": "text_delta", "delta": format!("字 {n} ")}),
            json!({"type": "tool_start", "tool_call_id": tool, "name": "swarm", "tool_name": "swarm",
                   "raw_input": {"n": n}}),
            json!({"type": "tool_update", "tool_call_id": tool, "chunk": format!("▸ part {n}\n")}),
            json!({"type": "tool_progress", "tool_call_id": tool, "progress":
                   {"kind": "swarm", "goal": "g", "counts": {"done": n}, "tasks": []}}),
            json!({"type": "subagent_events", "tool_call_id": tool, "events": [
                {"seq": 1, "actor": "w1", "kind": "text_delta", "text": "sub"},
                {"seq": 2, "actor": "w1", "kind": "usage", "input": n, "output": 2, "costTotal": 0.1}]}),
            json!({"type": "tool_blocks", "tool_call_id": tool, "blocks": [
                {"kind": "facts", "items": [{"label": "n", "value": n.to_string()}]}]}),
            json!({"type": "tool_end", "tool_call_id": tool, "status": "completed", "exit_code": 0,
                   "diffs": [{"path": "a.rs", "old_text": "a", "new_text": n.to_string()}]}),
            json!({"type": "message_committed", "message": {"id": format!("a-{n}"),
                   "role": "assistant", "text": format!("answer {n}"), "timestamp_ms": n}}),
            json!({"type": "message_committed", "message": {"id": format!("u-{n}"),
                   "role": "user", "text": format!("go on {n}"), "timestamp_ms": n}}),
            json!({"type": "context_usage_updated", "usage": {"used": n, "size": 9000}}),
            json!({"type": "error", "message": format!("try {n}")}),
            json!({"type": "thinking_delta", "delta": format!("then {n}")}),
            json!({"type": "text_delta", "delta": format!("and {n}")}),
            json!({"type": "tool_start", "tool_call_id": runs, "name": "bash"}),
            json!({"type": "tool_update", "tool_call_id": runs, "chunk": format!("$ {n}\n")}),
        ] {
            self.emit(event).await;
        }
        // The tools of the older answers end, so that few of them run at the end.
        if let Some(old) = n.checked_sub(3) {
            let ends = json!({"type": "tool_end", "tool_call_id": format!("runs-{old}"),
                              "status": "failed", "output": "字 end\n✗ no"});
            self.emit(ends).await;
        }
    }

    async fn shows_the_same(&self, devices: [&Device; 2]) {
        for device in devices {
            same(&device.sees(), &self.bus.snapshot().await, &device.name);
        }
    }
}

/// Compare the two states field by field.
fn same(left: &SessionStateSnapshot, right: &SessionStateSnapshot, who: &str) {
    let [l, r] = [left, right].map(|state| serde_json::to_value(state).expect("JSON"));
    let (l, r) = (l.as_object().unwrap(), r.as_object().unwrap());
    for field in l.keys().chain(r.keys()) {
        assert_eq!(l.get(field), r.get(field), "{who}: {field} is not the same");
    }
}

/// A paired device that shows the session.
struct Device {
    name: String,
    store: RemoteStore,
    client: ZycodeClient,
    events: mpsc::Receiver<EventEnvelope>,
    state: ClientSessionProjection,
    /// Each question that the user got to see, in order.
    asked: Vec<String>,
    _tmp: tempfile::TempDir,
}

impl Device {
    async fn pair(desk: &Desk, name: &str, change: impl FnOnce(&mut PairingLink)) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let store = RemoteStore::new(tmp.path());
        let link = desk.local.remote_pair_start().await.expect("a link").link;
        let mut link = PairingLink::parse(&link).expect("the link");
        change(&mut link);
        let link = link.to_text();
        let paired = in_time("the pairing", store.pair(&link, name)).await;
        paired.expect("pair");
        let mut device = Self {
            name: name.to_owned(),
            client: store.connect("desk", name).await.expect("connect"),
            store,
            events: mpsc::channel(1).1,
            state: ClientSessionProjection::empty(),
            asked: Vec::new(),
            _tmp: tmp,
        };
        assert!(device.attach().await, "the first attach has no cursor");
        device
    }

    /// Attach after the last event that this device has. `true`: it got the state (`gap: true`).
    async fn attach(&mut self) -> bool {
        let known = !self.state.daemon_epoch.is_empty();
        let request = AttachRequest {
            session_id: SESSION.to_owned(),
            last_epoch: known.then(|| self.state.daemon_epoch.clone()),
            after_seq: known.then_some(self.state.last_seq),
        };
        let attached = in_time("attach", self.client.attach(request)).await;
        let (answer, events) = attached.expect("attach");
        self.events = events;
        let before = self.open_questions();
        let gap = self.state.apply_attach(&answer).expect("apply the answer");
        self.show_new_questions(&before);
        gap
    }

    async fn connect_again(&mut self) -> bool {
        let connected = in_time("connect", self.store.connect("desk", &self.name)).await;
        self.client = connected.expect("connect again");
        self.attach().await
    }

    /// Take the events until the state is as `is` says. An event that is missing is an error.
    async fn follow(&mut self, what: &str, is: impl Fn(&ClientSessionProjection) -> bool) {
        while !is(&self.state) {
            let event = in_time(what, self.events.recv()).await;
            let event = event.unwrap_or_else(|| panic!("{} has no connection: {what}", self.name));
            let before = self.open_questions();
            let applied = self.state.apply_event(&event);
            applied.unwrap_or_else(|hole| panic!("{} missed an event: {hole:?}", self.name));
            self.show_new_questions(&before);
        }
    }

    async fn catch_up(&mut self, desk: &Desk) {
        let latest = desk.latest().await;
        self.follow("the last event", |state| state.last_seq >= latest)
            .await;
    }

    async fn loses_its_network(&mut self) {
        in_time("the end of the connection", async {
            while self.events.recv().await.is_some() {}
        })
        .await;
        assert!(self.client.is_closed().await);
    }

    fn open_questions(&self) -> Vec<String> {
        self.state.pending_approvals.keys().cloned().collect()
    }

    fn show_new_questions(&mut self, before: &[String]) {
        let new = self.open_questions().into_iter();
        self.asked.extend(new.filter(|id| !before.contains(id)));
    }

    /// `true`: this answer counts. `false`: the question was answered before.
    async fn answer(&self, id: &str, decision: &str) -> bool {
        let answer = ApprovalRespondRequest {
            session_id: SESSION.to_owned(),
            request_id: id.to_owned(),
            decision: decision.to_owned(),
        };
        let sent = in_time("the answer", self.client.respond_approval(answer)).await;
        sent.expect("answer").claimed
    }

    fn sees(&self) -> SessionStateSnapshot {
        self.state.to_snapshot().expect("a state")
    }
}

#[tokio::test]
async fn a_device_that_missed_too_much_sees_the_same_as_one_that_was_there() {
    let desk = Desk::start(None).await;
    let road = Road::to(desk.address.clone()).await;
    miss_too_much(&desk, &road).await;
    desk.server.shutdown().await;
}

/// The same through a relay, and T10 of the design: what the relay could read has nothing of the
/// session in it.
#[tokio::test]
async fn a_device_behind_a_relay_that_missed_too_much_sees_the_same_too() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(Some(&relay)).await;
    let road = Road::Relay(relay);
    miss_too_much(&desk, &road).await;
    desk.server.shutdown().await;

    let Road::Relay(relay) = road else {
        unreachable!()
    };
    let seen = relay.seen();
    let has = |text: &str| {
        let text = text.as_bytes();
        seen.windows(text.len()).any(|part| part == text)
    };
    // The relay did carry the session, and this test can see what it carried.
    assert!(seen.len() > 100_000, "only {} bytes", seen.len());
    assert!(has("/v1/device") && has("Bearer "), "the requests");
    // Each one has 5 bytes or more: the random bytes of the channel have a shorter one by chance.
    for secret in [
        SESSION,
        "phone",
        "desk\"",
        "make clean",
        "use the other folder",
        "answer 1",
        "字 end",
        "jsonrpc",
        "zycode/",
        "allow_once",
    ] {
        assert!(secret.len() >= 5 && !has(secret), "readable: {secret:?}");
    }
}

/// Step D3: the phone leaves the network of the desk and comes back. It changes to the relay and
/// to the address again, and it misses nothing and sees nothing twice.
#[tokio::test]
async fn a_device_that_changes_its_way_sees_the_same() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(Some(&relay)).await;
    let home = Road::to(desk.address.clone()).await;
    let Road::Direct { address, .. } = &home else {
        unreachable!()
    };
    let mut tablet = Device::pair(&desk, "tablet", |link| link.relay = None).await;
    let mut phone = Device::pair(&desk, "phone", |link| {
        link.addresses = vec![address.clone()];
    })
    .await;
    assert_eq!(relay.devices(), 0, "the address works");
    for round in 0..3 {
        desk.work(2 * round).await;
        desk.ask(&format!("at home {round}")).await;
        // It leaves while a part of this is still on its way.
        home.set_open(false);
        phone.loses_its_network().await;
        assert!(!phone.connect_again().await, "round {round}: the state");
        assert_eq!(relay.devices(), 1, "round {round}: the relay is the way");
        desk.work(2 * round + 1).await;
        phone.catch_up(&desk).await;
        assert!(
            phone
                .answer(&format!("at home {round}"), "allow_once")
                .await
        );
        phone.catch_up(&desk).await;
        tablet.catch_up(&desk).await;
        same(&phone.sees(), &tablet.sees(), "through the relay");

        // It is at home again, and the connection to the relay breaks.
        home.set_open(true);
        relay.restart();
        phone.loses_its_network().await;
        assert!(!phone.connect_again().await, "round {round}: the state");
        assert_eq!(relay.devices(), 0, "round {round}: the address is back");
        desk.is_at_the_relay().await;
        phone.catch_up(&desk).await;
        tablet.catch_up(&desk).await;
        same(&phone.sees(), &tablet.sees(), "at home again");
        desk.shows_the_same([&phone, &tablet]).await;
    }
    assert_eq!(phone.asked, ["at home 0", "at home 1", "at home 2"]);
    desk.server.shutdown().await;
}

async fn miss_too_much(desk: &Desk, road: &Road) {
    let mut tablet = Device::pair(desk, "tablet", |link| link.relay = None).await;
    let mut phone = Device::pair(desk, "phone", |link| road.only(link)).await;
    desk.work(0).await;
    desk.ask("before").await;
    desk.emit(json!({"type": "steer_queued", "steer_id": "old", "preview": "old"}))
        .await;
    phone.catch_up(desk).await;
    tablet.catch_up(desk).await;
    desk.shows_the_same([&phone, &tablet]).await;

    road.set_open(false);
    phone.loses_its_network().await;
    let cursor = phone.state.last_seq;
    assert!(phone.store.connect("desk", "phone").await.is_err());

    // The question that the phone shows gets its answer from the tablet. Another one comes and
    // goes. The steer that the phone shows is used.
    tablet.catch_up(desk).await;
    assert!(tablet.answer("before", "allow_once").await);
    desk.ask("between").await;
    tablet.catch_up(desk).await;
    assert!(tablet.answer("between", "reject").await);
    desk.emit(json!({"type": "steer_announced", "steer_id": "old"}))
        .await;
    desk.emit(json!({"type": "turn_finished", "stop_reason": "end_turn"}))
        .await;
    tablet.catch_up(desk).await;
    // Then a turn that asks, and a steer from the tablet. Both wait until the phone answers.
    let turn = tokio::spawn({
        let local = desk.local.clone();
        async move { local.prompt(SESSION, "/approve make clean").await }
    });
    tablet
        .follow("the question of the turn", |state| {
            state.pending_approvals.len() == 1
        })
        .await;
    let (question, asked) = tablet.state.pending_approvals.iter().next().unwrap();
    let (question, asked_at) = (question.clone(), asked.seq);
    let steer = SteerRequest {
        session_id: SESSION.to_owned(),
        steer_id: "new".to_owned(),
        text: "use the other folder".to_owned(),
        ..Default::default()
    };
    assert!(tablet.client.steer(steer).await.expect("steer").queued);
    let mut n = 1;
    while desk.latest().await <= asked_at + MISSED {
        desk.work(n).await;
        tablet.catch_up(desk).await;
        n += 1;
    }
    let (oldest, latest, kept) = desk.bus.ring_bounds().await;
    assert_eq!(kept, DEFAULT_RING_MAX_EVENTS);
    assert!(oldest > asked_at && latest > cursor + MISSED);

    // The phone comes back while the work goes on.
    road.set_open(true);
    if matches!(road, Road::Relay(_)) {
        desk.is_at_the_relay().await;
    }
    let is_back = Cell::new(false);
    let (gap, ()) = tokio::join!(
        async {
            let gap = phone.connect_again().await;
            is_back.set(true);
            gap
        },
        async {
            while !is_back.get() {
                desk.work(n).await;
                tablet.catch_up(desk).await;
                n += 1;
            }
        }
    );
    assert!(gap, "the daemon does not have all that the phone missed");
    desk.work(n).await;

    phone.catch_up(desk).await;
    tablet.catch_up(desk).await;
    same(&phone.sees(), &tablet.sees(), "the phone and the tablet");
    desk.shows_the_same([&phone, &tablet]).await;
    let state = phone.sees();
    assert_eq!(state.committed_messages.len(), DEFAULT_COMMITTED_WINDOW);
    assert!(state.has_more_history);
    assert!(
        !state
            .in_flight_assistant
            .expect("an answer")
            .text
            .is_empty()
    );
    assert_eq!(state.running_tools.len(), 3);
    let steers: Vec<_> = state.pending_steers.iter().map(|s| &s.steer_id).collect();
    assert_eq!(steers, ["new"]);
    // Each question came one time, and none that was over when the phone came back.
    assert_eq!(phone.open_questions(), [question.as_str()]);
    assert_eq!(phone.asked, ["before", question.as_str()]);
    assert_eq!(tablet.asked, ["before", "between", question.as_str()]);

    // One answer counts, and the call runs one time.
    assert!(phone.answer(&question, "allow-once").await);
    assert!(!tablet.answer(&question, "reject-once").await);
    assert!(!phone.answer(&question, "allow-once").await);
    let turn = in_time("the end of the turn", turn)
        .await
        .expect("the task");
    assert_eq!(turn.expect("the turn"), "end_turn");
    phone.catch_up(desk).await;
    tablet.catch_up(desk).await;
    same(&phone.sees(), &tablet.sees(), "after the turn");
    let state = phone.sees();
    assert!(state.pending_approvals.is_empty() && state.pending_steers.is_empty());
    let answers = state.committed_messages.iter().map(|m| m.text.as_str());
    let done = answers.filter(|text| *text == "Approved (allow_once) and ran `make clean`.");
    assert_eq!(done.count(), 1);
    let calls = state.committed_messages.iter().flat_map(|m| &m.tool_calls);
    let runs = calls.filter(|call| call.title == "Run make clean");
    assert_eq!(runs.count(), 1);

    // A short time away: the phone gets the events that it missed, and no state.
    road.set_open(false);
    phone.loses_its_network().await;
    desk.work(n + 1).await;
    road.set_open(true);
    if matches!(road, Road::Relay(_)) {
        desk.is_at_the_relay().await;
    }
    assert!(!phone.connect_again().await, "the daemon has these events");
    phone.catch_up(desk).await;
    tablet.catch_up(desk).await;
    same(&phone.sees(), &tablet.sees(), "after a short time away");
    assert_eq!(
        phone.asked.len(),
        2,
        "a question came again: {:?}",
        phone.asked
    );
}
