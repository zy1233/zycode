//! What a client that reads slowly, or not at all, may cost (Phase 4 step A3, design
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §7): the queues have a limit, and a
//! client that fell behind gets the current state from a new `attach`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};
use zycode_client::{ClientError, ClientSessionProjection, ZycodeClient};
use zycode_daemon::session_bus::SessionBus;
use zycode_daemon::transport::serve_ipc_stream;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{
    ApprovalRespondRequest, AttachRequest, AttachResponse, CreateSessionRequest, EventEnvelope,
    PROTOCOL_VERSION, SessionEventKind, error_codes, methods,
};

/// The limits of the design record: frames that wait for one connection, requests of one
/// connection that run at a time, turns of one connection at a time, and events that wait for
/// one consumer in `zycode-client`.
const FRAMES: usize = 256;
const REQUESTS: usize = 64;
const TURNS: usize = 256;
const CLIENT_EVENTS: usize = 4096;

const WAIT: Duration = Duration::from_secs(20);

struct Daemon {
    server: DaemonServer,
    home: std::path::PathBuf,
    _tmp: tempfile::TempDir,
}

impl Daemon {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home.clone()),
            ws_port: 0,
            idle_timeout: None,
            use_mock_engine: true,
            ..DaemonConfig::default()
        })
        .await
        .expect("start daemon");
        Self {
            server,
            home,
            _tmp: tmp,
        }
    }

    async fn client(&self) -> ZycodeClient {
        ZycodeClient::connect_home(&self.home, "test")
            .await
            .expect("connect")
    }

    async fn session(&self, client: &ZycodeClient, id: &str) -> Arc<SessionBus> {
        client
            .create_session(CreateSessionRequest {
                cwd: self.home.to_string_lossy().into_owned(),
                session_id: Some(id.to_owned()),
                engine: Some("mock".to_owned()),
                permission_mode: Some("ask".to_owned()),
                ..Default::default()
            })
            .await
            .expect("create session");
        self.server.state().get_session_bus(id).await.expect("bus")
    }

    /// A connection whose socket holds less than one frame, so a frame that the client does not
    /// read waits in the daemon.
    async fn raw(&self) -> Raw {
        let (ours, theirs) = tokio::io::duplex(64);
        tokio::spawn(serve_ipc_stream(theirs, self.server.state()));
        let (read, write) = tokio::io::split(ours);
        let mut raw = Raw {
            lines: BufReader::new(read).lines(),
            write,
            events: Vec::new(),
        };
        let token = std::fs::read_to_string(self.home.join("daemon/daemon.token")).expect("token");
        raw.call(
            methods::DAEMON_HANDSHAKE,
            json!({
                "token": token.trim(),
                "client_name": "slow",
                "client_version": "0",
                "protocol_version": PROTOCOL_VERSION,
            }),
        )
        .await;
        raw
    }
}

/// A client that reads only when the test tells it to.
struct Raw {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    write: WriteHalf<DuplexStream>,
    /// Events that came while `call` waited for its reply.
    events: Vec<EventEnvelope>,
}

fn request(id: usize, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string() + "\n"
}

impl Raw {
    async fn frame(&mut self) -> Value {
        let line = tokio::time::timeout(WAIT, self.lines.next_line())
            .await
            .expect("a frame in time")
            .expect("read")
            .expect("the connection is open");
        serde_json::from_str(&line).expect("JSON")
    }

    async fn event(&mut self) -> EventEnvelope {
        loop {
            let mut frame = self.frame().await;
            if frame["method"] == methods::DAEMON_EVENT {
                return serde_json::from_value(frame["params"].take()).expect("an event");
            }
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        // The daemon may need its frames read before it can read this one.
        let line = request(7, method, params);
        let write = &mut self.write;
        let lines = &mut self.lines;
        let mut seen = Vec::new();
        let reply = tokio::time::timeout(WAIT, async {
            let send = write.write_all(line.as_bytes());
            tokio::pin!(send);
            let mut sent = false;
            loop {
                tokio::select! {
                    done = &mut send, if !sent => { done.expect("write"); sent = true; }
                    line = lines.next_line() => {
                        let line = line.expect("read").expect("the connection is open");
                        let mut frame: Value = serde_json::from_str(&line).expect("JSON");
                        if frame["id"] == 7 {
                            assert!(frame.get("error").is_none(), "{method}: {frame}");
                            return frame["result"].take();
                        }
                        if frame["method"] == methods::DAEMON_EVENT {
                            seen.push(serde_json::from_value(frame["params"].take()).unwrap());
                        }
                    }
                }
            }
        })
        .await
        .expect("a reply in time");
        self.events.extend(seen);
        reply
    }

    async fn attach(
        &mut self,
        id: &str,
        cursor: Option<&ClientSessionProjection>,
    ) -> AttachResponse {
        let reply = self
            .call(
                methods::DAEMON_ATTACH,
                json!({
                    "session_id": id,
                    "last_epoch": cursor.map(|p| p.daemon_epoch.clone()),
                    "after_seq": cursor.map(|p| p.last_seq),
                }),
            )
            .await;
        serde_json::from_value(reply).expect("the attach reply")
    }
}

fn attach(id: &str) -> AttachRequest {
    AttachRequest {
        session_id: id.to_owned(),
        last_epoch: None,
        after_seq: None,
    }
}

async fn text(bus: &SessionBus, delta: &str) -> u64 {
    let delta = delta.to_owned();
    bus.emit(SessionEventKind::TextDelta { delta }).await.seq
}

/// Threat T7: the daemon holds at most `FRAMES` frames for a client that does not read. When the
/// client reads again, it sees a hole, attaches with its cursor, and has the state of a client
/// that was there all the time.
#[tokio::test]
async fn a_client_that_does_not_read_is_held_to_the_limit_and_then_catches_up() {
    let daemon = Daemon::start().await;
    let client = daemon.client().await;
    let bus = daemon.session(&client, "s").await;
    let (first, mut live) = client.attach(attach("s")).await.expect("attach");
    let mut online = ClientSessionProjection::empty();
    online.apply_attach(&first).expect("the first snapshot");
    let mut slow = daemon.raw().await;
    let mut behind = ClientSessionProjection::empty();
    behind
        .apply_attach(&slow.attach("s", None).await)
        .expect("the first snapshot");

    // The slow client reads nothing from here on.
    let (_, waiter) = bus
        .request_approval("r1".into(), "bash".into(), "make".into(), json!({}))
        .await;
    bus.emit(SessionEventKind::SteerQueued {
        steer_id: "st1".into(),
        preview: "tests first".into(),
    })
    .await;
    let mut last = 0;
    for _ in 0..60 {
        for n in 0..100 {
            last = text(&bus, &(n % 10).to_string()).await;
        }
        while online.last_seq < last {
            let event = tokio::time::timeout(WAIT, live.recv())
                .await
                .expect("in time");
            online.apply_event(&event.expect("open")).expect("no hole");
        }
    }

    let start = behind.last_seq;
    let hole = loop {
        let event = slow.event().await;
        if behind.apply_event(&event).is_err() {
            break true;
        }
        if behind.last_seq == last {
            break false;
        }
    };
    let kept = (behind.last_seq - start) as usize;
    // One more frame is in the writer's hand, and one in the hand of the task that forwards.
    assert!(
        hole && kept <= FRAMES + 2,
        "the daemon kept {kept} events for a client that did not read (limit {FRAMES}); hole: {hole}"
    );

    let again = slow.attach("s", Some(&behind)).await;
    assert!(again.gap, "too much was missed for a replay");
    behind.apply_attach(&again).expect("the snapshot");
    assert_eq!(behind.to_snapshot(), online.to_snapshot());

    // It is a full client again: it gets the next events and can answer the approval.
    let reply = slow
        .call(
            methods::APPROVAL_RESPOND,
            json!({"session_id": "s", "request_id": "r1", "decision": "allow_once"}),
        )
        .await;
    assert_eq!(reply["claimed"], true, "{reply}");
    assert_eq!(waiter.await.expect("the answer"), "allow_once");
    let last = text(&bus, "end").await;
    for event in std::mem::take(&mut slow.events) {
        behind.apply_event(&event).expect("no hole");
    }
    while behind.last_seq < last {
        let event = slow.event().await;
        behind.apply_event(&event).expect("no hole");
    }
    while online.last_seq < last {
        let event = tokio::time::timeout(WAIT, live.recv())
            .await
            .expect("in time");
        online.apply_event(&event.expect("open")).expect("no hole");
    }
    assert_eq!(behind.to_snapshot(), online.to_snapshot());
    assert!(online.to_snapshot().unwrap().pending_approvals.is_empty());
}

/// A client that sends requests and does not read the replies: the daemon stops reading, so the
/// rest waits in the client. All of them get a reply when the client reads.
#[tokio::test]
async fn requests_of_a_client_that_does_not_read_wait_outside_the_daemon() {
    const SENT: usize = 2000;
    let daemon = Daemon::start().await;
    let raw = daemon.raw().await;
    let (mut lines, mut write) = (raw.lines, raw.write);
    let taken = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&taken);
    let sender = tokio::spawn(async move {
        for id in 0..SENT {
            let line = request(id, methods::DAEMON_STATUS, Value::Null);
            write.write_all(line.as_bytes()).await.expect("write");
            count.fetch_add(1, Ordering::SeqCst);
        }
        write
    });

    // With the clock stopped, a sleep ends only when no task can go on.
    tokio::time::pause();
    tokio::time::sleep(Duration::from_secs(1)).await;
    tokio::time::resume();
    let taken = taken.load(Ordering::SeqCst);
    // One frame in the writer's hand, one request in the reader's, one in the socket.
    assert!(
        taken <= FRAMES + REQUESTS + 3,
        "the daemon took {taken} of {SENT} requests of a client that reads no reply"
    );

    let mut replies = 0;
    while replies < SENT {
        let line = tokio::time::timeout(WAIT, lines.next_line())
            .await
            .expect("a reply in time")
            .expect("read")
            .expect("the connection is open");
        replies += usize::from(line.contains("\"result\""));
    }
    sender.await.expect("all are sent");
}

/// `session/prompt` answers at the end of its turn, and a turn can wait for an approval. So turns
/// must not use up the places of other requests: the answer could never come in.
#[tokio::test]
async fn an_approval_gets_through_while_many_turns_wait_for_theirs() {
    let daemon = Daemon::start().await;
    let client = Arc::new(daemon.client().await);
    let bus = daemon.session(&client, "s").await;
    let turns: Vec<_> = (0..REQUESTS + 6)
        .map(|_| {
            let client = Arc::clone(&client);
            tokio::spawn(async move { client.prompt("s", "/approve make").await })
        })
        .collect();
    let waiting = async {
        while bus.pending_approval_count().await < turns.len() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(WAIT, waiting)
        .await
        .expect("each turn asks its question");

    for approval in bus.snapshot().await.pending_approvals {
        let answer = client.respond_approval(ApprovalRespondRequest {
            session_id: "s".into(),
            request_id: approval.request_id,
            decision: "allow_once".into(),
        });
        let answer = tokio::time::timeout(WAIT, answer).await;
        assert!(
            answer
                .expect("the answer gets in")
                .expect("a reply")
                .claimed
        );
    }
    for turn in turns {
        let end = tokio::time::timeout(WAIT, turn)
            .await
            .expect("the turn ends");
        end.expect("join").expect("the stop reason");
    }
}

/// The turns of one connection have a limit too. The one over it gets an error at once, so the
/// connection does not wait.
#[tokio::test]
async fn a_turn_over_the_limit_is_refused() {
    let daemon = Daemon::start().await;
    let client = Arc::new(daemon.client().await);
    let bus = daemon.session(&client, "s").await;
    for _ in 0..TURNS {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.prompt("s", "/approve make").await });
    }
    let waiting = async {
        while bus.pending_approval_count().await < TURNS {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(WAIT, waiting)
        .await
        .expect("each turn asks its question");

    let over = tokio::time::timeout(WAIT, client.prompt("s", "one more"))
        .await
        .expect("an answer at once");
    match over {
        Err(ClientError::Rpc(error)) => {
            assert_eq!(error.code, error_codes::TOO_MANY_REQUESTS, "{error:?}");
            assert!(error.message.contains("256"), "{error:?}");
        }
        other => panic!("the turn over the limit was not refused: {other:?}"),
    }
    client.status().await.expect("the connection goes on");
}

/// A program that does not take its events: `zycode-client` closes the event channel at the
/// limit and keeps the connection. A new `attach` gives the current state.
#[tokio::test]
async fn a_consumer_that_does_not_read_loses_its_channel_and_not_the_connection() {
    let daemon = Daemon::start().await;
    let client = daemon.client().await;
    let bus = daemon.session(&client, "s").await;
    let (first, mut events) = client.attach(attach("s")).await.expect("attach");
    let mut state = ClientSessionProjection::empty();
    state.apply_attach(&first).expect("the first snapshot");

    let mut sent = 0;
    while !events.is_closed() && sent < 5 * CLIENT_EVENTS {
        for _ in 0..100 {
            text(&bus, "x").await;
        }
        sent += 100;
        // The reply comes through the same reader as the events.
        tokio::time::timeout(WAIT, client.status())
            .await
            .expect("the reader does not wait for the consumer")
            .expect("a reply");
    }
    assert!(
        events.is_closed(),
        "{sent} events wait for a consumer that does not read"
    );

    let mut kept = 0;
    while let Some(event) = events.recv().await {
        kept += 1;
        state.apply_event(&event).expect("no hole before the end");
    }
    assert_eq!(kept, CLIENT_EVENTS);

    let (again, _events) = client
        .attach(AttachRequest {
            session_id: "s".into(),
            last_epoch: Some(state.daemon_epoch.clone()),
            after_seq: Some(state.last_seq),
        })
        .await
        .expect("attach on the same connection");
    state.apply_attach(&again).expect("the state");
    assert_eq!(state.to_snapshot(), Some(bus.snapshot().await));
}
