//! The phone (Phase 4, step M4.4; the table S1 to S6 of
//! `docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md`), with a real daemon and its mock
//! agent. The network between them is a program of the test, so that it can go silent.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use zycode_client::phone::{
    AnswerError, Asking, Link, NotConfirmed, Owner, Phone, Row, RowKind, Status, Watch,
};
use zycode_client::{RemoteStore, ZycodeClient};
use zycode_daemon::remote::RemoteConfig;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{CreateSessionRequest, paired_computers_path};
use zycode_remote::PairingLink;
use zycode_remote::relay::RelayUrl;
use zycode_remote::relay::test_relay::TestRelay;

/// Long enough for a busy computer. A test that passes does not wait for it.
const WAIT: Duration = Duration::from_secs(40);

async fn in_time<T>(work: impl Future<Output = T>) -> T {
    let result = tokio::time::timeout(WAIT, work).await;
    result.expect("no result in time")
}

/// The network of the phone. After [`Net::hang`], the connections that are open stay open and
/// bring nothing, as after a change of the network. New ones work.
struct Net {
    address: String,
    hung: watch::Sender<usize>,
    opened: Arc<AtomicUsize>,
    /// What went through, both ways.
    carried: Arc<AtomicUsize>,
}

impl Net {
    async fn to(target: String) -> Self {
        let port = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = port.local_addr().unwrap().to_string();
        let hung = watch::Sender::new(0);
        let (opened, carried) = (Arc::<AtomicUsize>::default(), Arc::default());
        let (hangs, count) = (hung.clone(), Arc::clone(&opened));
        let bytes = Arc::clone(&carried);
        tokio::spawn(async move {
            while let Ok((near, _)) = port.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let Ok(far) = TcpStream::connect(&target).await else {
                    continue;
                };
                let (near_in, near_out) = near.into_split();
                let (far_in, far_out) = far.into_split();
                let bytes = || Arc::clone(&bytes);
                tokio::spawn(carry(near_in, far_out, hangs.subscribe(), bytes()));
                tokio::spawn(carry(far_in, near_out, hangs.subscribe(), bytes()));
            }
        });
        Self {
            address,
            hung,
            opened,
            carried,
        }
    }

    fn hang(&self) {
        self.hung.send_modify(|times| *times += 1);
    }

    fn bytes(&self) -> usize {
        self.carried.load(Ordering::SeqCst)
    }

    fn connections(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }
}

async fn carry(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    mut hung: watch::Receiver<usize>,
    carried: Arc<AtomicUsize>,
) {
    let mut bytes = [0; 4096];
    loop {
        tokio::select! {
            _ = hung.changed() => std::future::pending::<()>().await,
            read = from.read(&mut bytes) => match read {
                Ok(count) if count > 0 && to.write_all(&bytes[..count]).await.is_ok() => {
                    carried.fetch_add(count, Ordering::SeqCst);
                }
                _ => return,
            },
        }
    }
}

/// Who holds the phone.
#[derive(Debug, Default)]
struct Hand {
    refuses: Mutex<Option<NotConfirmed>>,
    asked: Mutex<Vec<(String, String)>>,
}

impl Owner for Hand {
    fn confirm(&self, title: &str, text: &str) -> Asking {
        let asked = (title.to_owned(), text.to_owned());
        self.asked.lock().unwrap().push(asked);
        let refusal = self.refuses.lock().unwrap().clone();
        Box::pin(async move { refusal.map_or(Ok(()), Err) })
    }
}

struct Desk {
    server: DaemonServer,
    local: ZycodeClient,
    tmp: tempfile::TempDir,
}

impl Desk {
    async fn start(remote: RemoteConfig) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home.clone()),
            idle_timeout: None,
            use_mock_engine: true,
            remote: Some(RemoteConfig {
                computer: "desk".to_owned(),
                ..remote
            }),
            ..DaemonConfig::default()
        });
        let server = server.await.expect("start the daemon");
        let local = ZycodeClient::connect_home(&home, "desk").await;
        Self {
            server,
            local: local.expect("a local client"),
            tmp,
        }
    }

    async fn with_port() -> Self {
        Self::start(RemoteConfig::new("127.0.0.1:0".parse().unwrap())).await
    }

    async fn link(&self) -> PairingLink {
        let made = self.local.remote_pair_start().await.expect("a link");
        PairingLink::parse(&made.link).expect("the link")
    }

    async fn session(&self) -> String {
        let request = CreateSessionRequest {
            cwd: self.tmp.path().display().to_string(),
            ..CreateSessionRequest::default()
        };
        let made = self.local.create_session(request).await;
        made.expect("a session").session_id
    }
}

/// The phone, and what its screen shows.
struct Hold {
    phone: Phone,
    hand: Arc<Hand>,
    net: Net,
    _home: tempfile::TempDir,
}

impl Hold {
    /// A phone that is paired through a network of its own.
    async fn paired(desk: &Desk) -> Self {
        let mut link = desk.link().await;
        let net = Net::to(link.addresses[0].clone()).await;
        link.addresses = vec![net.address.clone()];
        let (home, hand) = (tempfile::tempdir().unwrap(), Arc::new(Hand::default()));
        let phone = Phone::new(RemoteStore::new(home.path()), hand.clone(), "phone");
        in_time(phone.pair(&link.to_text())).await.expect("pair");
        Self {
            phone,
            hand,
            net,
            _home: home,
        }
    }

    fn open(&self, session: &str) -> Screen {
        let desk = self.phone.computer("desk");
        Screen {
            watch: desk.watch(session),
            rows: Vec::new(),
            status: Status::default(),
        }
    }
}

struct Screen {
    watch: Watch,
    rows: Vec<Row>,
    status: Status,
}

impl Screen {
    /// Take the changes until the screen is as `wanted` says.
    async fn until(&mut self, what: &str, wanted: impl Fn(&Self) -> bool) {
        let mut watch = std::pin::pin!(tokio::time::sleep(WAIT));
        while !wanted(self) {
            tokio::select! {
                () = &mut watch => panic!("no {what}: {:?} {:?}", self.status, self.rows),
                change = self.watch.next() => {
                    let change = change.expect("the screen is open");
                    let end = self.rows.len() - change.tail;
                    self.rows.splice(change.head..end, change.rows);
                    if let Some(status) = change.status {
                        self.status = status;
                    }
                }
            }
        }
    }

    async fn online(&mut self) {
        self.until("connection", |screen| screen.status.link == Link::Online)
            .await;
    }

    fn shows(&self, kind: RowKind, part: &str) -> bool {
        let mut rows = self.rows.iter();
        rows.any(|row| row.kind == kind && row.text.contains(part))
    }
}

/// S1: the user writes, and the answer comes.
#[tokio::test]
async fn a_conversation_from_the_phone() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let known = hold.phone.computers().unwrap();
    assert_eq!(known.len(), 1, "{known:?}");
    let cwd = desk.tmp.path().display().to_string();
    let computer = hold.phone.computer("desk");
    let session = in_time(computer.start(&cwd)).await.expect("a session");
    let listed = in_time(computer.sessions()).await.expect("sessions");
    // The daemon gives the real path of the folder. The one of the test can be another name of it: a
    // short name on Windows (`RUNNER~1`), a link on macOS.
    let real = |path: &str| dunce::canonicalize(path).unwrap();
    let listed: Vec<_> = listed
        .iter()
        .map(|s| (&*s.id, real(&s.cwd), s.busy))
        .collect();
    assert_eq!(listed, [(&*session, real(&cwd), false)]);

    let mut screen = hold.open(&session);
    screen.online().await;
    assert_eq!(screen.rows, []);
    in_time(screen.watch.send("Hello from the phone"))
        .await
        .unwrap();
    screen
        .until("answer", |screen| {
            screen.shows(RowKind::User, "Hello from the phone")
                && screen.shows(RowKind::Assistant, "Hello from the phone")
                && !screen.status.busy
        })
        .await;
    desk.server.shutdown().await;
}

/// The user goes back to the list: nothing of the session comes any more, and the next session
/// takes the same connection.
#[tokio::test]
async fn a_closed_screen_costs_nothing() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let (first, second) = (desk.session().await, desk.session().await);
    let mut screen = hold.open(&first);
    screen.online().await;
    let connections = hold.net.connections();
    screen.watch.close();
    assert_eq!(in_time(screen.watch.next()).await, None);

    let mut other = hold.open(&second);
    other.online().await;
    assert_eq!(hold.net.connections(), connections);
    let bytes = hold.net.bytes();
    let long = "word ".repeat(20_000);
    desk.local.prompt(&first, &long).await.unwrap();
    in_time(other.watch.send("Hi")).await.unwrap();
    other
        .until("answer", |s| s.shows(RowKind::Assistant, "Hi"))
        .await;
    let came = hold.net.bytes() - bytes;
    assert!(came < 50_000, "{came} bytes");
    desk.server.shutdown().await;
}

/// The turn goes on when the user writes again, and "Stop" ends it.
#[tokio::test]
async fn the_user_steers_and_stops_a_turn() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let mut screen = hold.open(&desk.session().await);
    screen.online().await;
    in_time(screen.watch.send("/hold it")).await.unwrap();
    screen.until("turn", |screen| screen.status.busy).await;
    in_time(screen.watch.send("and this")).await.unwrap();
    screen
        .until("steer", |s| s.shows(RowKind::Waiting, "and this"))
        .await;
    in_time(screen.watch.stop()).await.unwrap();
    screen.until("end", |screen| !screen.status.busy).await;
    desk.server.shutdown().await;
}

/// S3: without the owner of the phone, no answer goes out. The question stays.
#[tokio::test]
async fn an_approval_needs_the_owner_of_the_phone() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let mut screen = hold.open(&desk.session().await);
    screen.online().await;
    in_time(screen.watch.send("/approve rm -r build"))
        .await
        .unwrap();
    let asked = |screen: &Screen| screen.status.approvals.len() == 1;
    screen.until("approval", asked).await;
    let approval = screen.status.approvals[0].clone();
    assert!(approval.detail.contains("rm -r build"), "{approval:?}");
    let ids: Vec<_> = approval.options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["allow-once", "reject-once"]);

    let request = approval.request_id.as_str();
    for refusal in [NotConfirmed::Cancelled, NotConfirmed::NoScreenLock] {
        *hold.hand.refuses.lock().unwrap() = Some(refusal.clone());
        for option in ids.clone() {
            let answer = in_time(screen.watch.answer(request, option, "Allow?")).await;
            let Err(AnswerError::NotConfirmed(why)) = answer else {
                panic!("{answer:?}");
            };
            assert_eq!(why, refusal);
        }
    }
    let state = desk.local.status().await.unwrap();
    assert_eq!(state.pending_approvals, 1, "an answer went out");

    // The system shows what the daemon asks, and not what the page of the app says.
    let (title, text) = hold.hand.asked.lock().unwrap()[0].clone();
    assert_eq!(title, "Allow?");
    assert!(text.contains("rm -r build"), "{text}");
    assert!(text.contains("Allow once"), "{text}");

    let asked_before = hold.hand.asked.lock().unwrap().len();
    for (request, option) in [(request, "allow-always"), ("another", "allow-once")] {
        let answer = in_time(screen.watch.answer(request, option, "Allow?")).await;
        assert!(matches!(answer, Err(AnswerError::Gone)), "{answer:?}");
    }
    assert_eq!(hold.hand.asked.lock().unwrap().len(), asked_before);

    *hold.hand.refuses.lock().unwrap() = None;
    let answer = in_time(screen.watch.answer(request, "allow-once", "Allow?")).await;
    assert!(answer.expect("the answer"), "nobody answered before");
    screen
        .until("run", |screen| {
            screen.shows(RowKind::Tool, "Run rm -r build") && !screen.status.busy
        })
        .await;
    assert_eq!(screen.status.approvals, []);
    desk.server.shutdown().await;
}

/// The system asks for the finger in front of the app, so the connection can end meanwhile.
#[tokio::test]
async fn an_answer_goes_out_after_the_connection_ended() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let mut screen = hold.open(&desk.session().await);
    screen.online().await;
    in_time(screen.watch.send("/approve ls")).await.unwrap();
    let asked = |screen: &Screen| screen.status.approvals.len() == 1;
    screen.until("approval", asked).await;
    let request = screen.status.approvals[0].request_id.clone();
    hold.net.hang();
    let began = Instant::now();
    let answer = in_time(screen.watch.answer(&request, "allow-once", "Allow?")).await;
    assert!(answer.expect("the answer"));
    screen
        .until("run", |s| s.shows(RowKind::Tool, "Run ls"))
        .await;
    let took = began.elapsed();
    assert!(
        took < Duration::from_secs(3),
        "{took:?}: it waits for the old connection"
    );
    desk.server.shutdown().await;
}

/// S5: the phone was away, and its connection is dead without a word. The user looks at it again:
/// after 3 seconds at most, the screen shows what happened meanwhile.
#[tokio::test]
async fn the_app_in_front_again_shows_the_state_of_now() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let session = desk.session().await;
    let mut screen = hold.open(&session);
    in_time(screen.watch.send("before")).await.unwrap();
    let before = |s: &Screen| s.shows(RowKind::Assistant, "before") && !s.status.busy;
    screen.until("answer", before).await;
    let first = screen.rows.clone();

    hold.net.hang();
    desk.local.prompt(&session, "meanwhile").await.unwrap();
    let began = Instant::now();
    screen.watch.wake();
    screen
        .until("news", |s| s.shows(RowKind::Assistant, "meanwhile"))
        .await;
    let took = began.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert_eq!(screen.rows[..first.len()], first, "the list jumped");
    assert_eq!(screen.status.link, Link::Online);

    // With a connection that works, it only looks, and makes no new one.
    let connections = hold.net.connections();
    screen.watch.wake();
    desk.local.prompt(&session, "again").await.unwrap();
    screen
        .until("news", |s| s.shows(RowKind::Assistant, "again"))
        .await;
    assert_eq!(hold.net.connections(), connections);
    desk.server.shutdown().await;
}

/// S5 through the relay: 5 seconds.
#[tokio::test]
async fn the_app_in_front_again_through_the_relay() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(RemoteConfig::through(relay.url())).await;
    in_time(async {
        while desk.local.remote_devices().await.unwrap().relay.is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let mut link = desk.link().await;
    let route = link.relay.as_mut().expect("the relay");
    let to_relay = route.relay.to_string().replace("ws://", "");
    let net = Net::to(to_relay).await;
    route.relay = RelayUrl::parse(&format!("ws://{}", net.address)).unwrap();
    let home = tempfile::tempdir().unwrap();
    let store = RemoteStore::new(home.path());
    let phone = Phone::new(store, Arc::new(Hand::default()), "phone");
    in_time(phone.pair(&link.to_text())).await.expect("pair");
    // At home the phone found the desk at an address. Now the address brings nothing.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("\"addresses\": [\"{}\"]", silent.local_addr().unwrap());
    let file = paired_computers_path(home.path());
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("\"addresses\": []", &address)).unwrap();
    assert_eq!(phone.computers().unwrap()[0].addresses.len(), 1);

    let session = desk.session().await;
    let mut screen = Screen {
        watch: phone.computer("desk").watch(&session),
        rows: Vec::new(),
        status: Status::default(),
    };
    screen.online().await;
    net.hang();
    desk.local.prompt(&session, "meanwhile").await.unwrap();
    let began = Instant::now();
    screen.watch.wake();
    screen
        .until("news", |s| s.shows(RowKind::Assistant, "meanwhile"))
        .await;
    let took = began.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
    desk.server.shutdown().await;
}

/// A lost phone that the user removed on the desk (T5): it says so, and does not try again.
#[tokio::test]
async fn a_removed_phone_says_what_to_do() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let mut screen = hold.open(&desk.session().await);
    screen.online().await;
    let device = desk.local.remote_devices().await.unwrap().devices[0].clone();
    desk.local.remote_revoke(device.id).await.unwrap();
    let removed = |screen: &Screen| match &screen.status.link {
        Link::Offline { why, retry } => !retry && why.contains("Pair again"),
        _ => false,
    };
    screen.until("reason", removed).await;
    // The second pause between two tries is 2 seconds.
    let connections = hold.net.connections();
    let more = tokio::time::timeout(Duration::from_millis(2_500), screen.watch.next()).await;
    assert!(more.is_err(), "{more:?}");
    assert_eq!(hold.net.connections(), connections, "it tried again");
    desk.server.shutdown().await;
}

/// The daemon started again: the session is a file, and nobody opened it.
#[tokio::test]
async fn a_saved_session_opens() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let sessions = desk.tmp.path().join("home").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let cwd = desk.tmp.path().display().to_string();
    let lines = [
        json!({"type": "session", "version": 3, "id": "old", "timestamp": "2026-12-11T00:00:00Z", "cwd": cwd}),
        json!({"type": "message", "id": "m", "parentId": null, "timestamp": "2026-12-11T00:00:01Z",
            "message": {"role": "user", "content": [{"type": "text", "text": "Saved words"}], "timestamp": 1}}),
    ];
    let lines = lines.map(|line| line.to_string()).join("\n");
    std::fs::write(sessions.join("20261211T000000000Z-old.jsonl"), lines).unwrap();
    let saved = in_time(hold.phone.computer("desk").sessions())
        .await
        .unwrap();
    assert_eq!(saved[0].id, "old", "{saved:?}");
    assert_eq!(saved[0].title, "Saved words", "{saved:?}");
    let mut screen = hold.open("old");
    screen
        .until("message", |s| s.shows(RowKind::User, "Saved words"))
        .await;
    desk.server.shutdown().await;
}

#[tokio::test]
async fn a_session_that_does_not_exist_is_named() {
    let desk = Desk::with_port().await;
    let hold = Hold::paired(&desk).await;
    let mut screen = hold.open("no-such-session");
    let gone = |screen: &Screen| match &screen.status.link {
        Link::Offline { why, retry } => !retry && why.contains("no-such-session"),
        _ => false,
    };
    screen.until("reason", gone).await;
    let open = desk.local.list_sessions().await.unwrap();
    assert_eq!(open, [], "the phone made a session");
    desk.server.shutdown().await;
}
