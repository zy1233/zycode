//! The daemon and its clients keep the state of a session with two pieces of code that must agree:
//! `SessionBus` in `zycode-daemon` and [`ClientSessionProjection`] here. A client that attaches
//! again with `gap: true` gets the daemon's state; a client that was there all the time made its
//! own from the events. The two users must see the same (RM-1).
//!
//! A plain run is deterministic. `PROPTEST_RNG_SEED` and `PROPTEST_CASES` search more.

use proptest::prelude::*;
use proptest::sample::select;
use proptest::strategy::ValueTree;
use proptest::test_runner::RngSeed;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zycode_client::{ClientSessionProjection, ProjectionGap};
use zycode_daemon::session_bus::{RingConfig, SessionBus};
use zycode_protocol::{
    CommittedMessage, DEFAULT_COMMITTED_WINDOW, FileDiff, MAX_RETAINED_MESSAGES, PendingQuestion,
    SessionEventKind, SessionMeta, SessionStateSnapshot, SessionStatus, TokenUsage,
};

/// What happens in a session.
#[derive(Debug, Clone)]
enum Step {
    Emit(Box<SessionEventKind>),
    Ask(String),
    Answer(String),
    Mode(String),
}

/// What a client reads after `value` went over a connection.
fn sent<T: Serialize + DeserializeOwned>(value: &T) -> T {
    serde_json::from_str(&serde_json::to_string(value).expect("to JSON")).expect("from JSON")
}

fn ids(name: &'static str) -> impl Strategy<Value = String> {
    (0..3u8).prop_map(move |n| format!("{name}-{n}"))
}

fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        12 => "[a-c字é ]{0,6}",
        4 => select(vec!["▸ read\n", "✓ read\n✓ read\n", "a\n  ✗ write \nb"]).prop_map(str::to_owned),
        // Some of these go over the limits of a running and of a finished tool.
        1 => (20_000..50_000usize).prop_map(|n| "字".repeat(n)),
    ]
}

fn message() -> impl Strategy<Value = CommittedMessage> {
    let id = prop::option::of(ids("steer"));
    (select(vec!["user", "assistant"]), text(), id).prop_map(|(role, text, steer_id)| {
        CommittedMessage {
            id: "m".to_owned(),
            role: role.to_owned(),
            thinking: (role == "assistant").then(|| text.clone()),
            text,
            timestamp_ms: 7,
            steered: steer_id.is_some(),
            steer_id,
            ..Default::default()
        }
    })
}

fn raw_input() -> impl Strategy<Value = Option<Value>> {
    select(vec![
        None,
        Some(Value::Null),
        Some(json!({"command": "ls", "limit": 0.1})),
    ])
}

fn progress() -> impl Strategy<Value = Value> {
    select(vec![
        json!({"kind": "task", "description": "look", "toolCalls": 2, "last": "read"}),
        json!({"kind": "swarm", "goal": "g", "counts": {"done": 1}, "more": 3,
               "tasks": [{"id": "t1", "title": "one", "status": "done", "worker": "w1"}]}),
    ])
}

/// Two workers. The events can come twice, and in the wrong order.
fn subagent_event() -> impl Strategy<Value = Value> {
    (1..12u64, select(vec!["w1", "w2"]), 0..6u8).prop_map(|(seq, actor, kind)| {
        let mut event = match kind {
            0 => json!({"kind": "thought_delta", "text": "hm "}),
            1 => json!({"kind": "text_delta", "text": "so "}),
            2 => {
                json!({"kind": "tool_start", "toolCallId": "s", "toolName": "read", "summary": "a"})
            }
            3 => {
                json!({"kind": "tool_end", "toolCallId": "s", "toolName": "read", "isError": true})
            }
            4 => json!({"kind": "usage", "input": seq, "output": 1, "totalTokens": seq + 1,
                        "costTotal": 0.1 * seq as f64}),
            _ => json!({"kind": "status", "state": "running"}),
        };
        event["seq"] = json!(seq);
        event["actor"] = json!(actor);
        event
    })
}

fn event(value: Value) -> SessionEventKind {
    serde_json::from_value(value).expect("an event")
}

fn an_event() -> impl Strategy<Value = SessionEventKind> {
    use SessionEventKind as E;
    let tool = || ids("tool");
    prop_oneof![
        1 => select(vec![SessionStatus::Idle, SessionStatus::Busy, SessionStatus::Aborting])
            .prop_map(|status| E::SessionStatusChanged { status }),
        1 => text().prop_map(|delta| E::TextDelta { delta }),
        1 => text().prop_map(|delta| E::ThinkingDelta { delta }),
        3 => (tool(), text(), prop::option::of(Just("bash".to_owned())), raw_input()).prop_map(
            |(tool_call_id, name, tool_name, raw_input)| E::ToolStart {
                tool_call_id,
                name,
                tool_name,
                raw_input,
            }
        ),
        4 => (tool(), text()).prop_map(|(tool_call_id, chunk)| E::ToolUpdate { tool_call_id, chunk }),
        1 => (tool(), progress()).prop_map(|(id, card)| event(
            json!({"type": "tool_progress", "tool_call_id": id, "progress": card})
        )),
        1 => tool().prop_map(|id| event(json!({"type": "tool_blocks", "tool_call_id": id, "blocks": [
            {"kind": "facts", "title": "f", "items": [{"label": "a", "value": "1"}]},
            {"kind": "files", "items": [{"path": "a.rs", "line": 3, "count": 2}], "more": 4},
        ]}))),
        1 => tool().prop_map(|id| event(json!({"type": "tool_mcp_app", "tool_call_id": id,
            "app": {"server": "charts", "tool": "chart", "resourceUri": "ui://charts/chart"}}))),
        2 => (tool(), prop::collection::vec(subagent_event(), 0..4)).prop_map(|(id, events)| event(
            json!({"type": "subagent_events", "tool_call_id": id, "events": events})
        )),
        3 => (tool(), any::<bool>(), prop::option::of(-1..2i64), prop::option::of(text())).prop_map(
            |(tool_call_id, edits, exit_code, output)| E::ToolEnd {
                tool_call_id,
                status: if edits { "completed" } else { "failed" }.to_owned(),
                diffs: edits
                    .then(|| FileDiff {
                        path: "a.rs".to_owned(),
                        old_text: None,
                        new_text: "b".to_owned(),
                    })
                    .into_iter()
                    .collect(),
                exit_code,
                output,
            }
        ),
        3 => message().prop_map(|message| E::MessageCommitted { message }),
        1 => ids("question").prop_map(|request_id| E::QuestionRequested {
            question: PendingQuestion {
                request_id,
                session_id: "s".to_owned(),
                params: json!({}),
                requested_at_ms: 1,
            },
        }),
        1 => ids("question").prop_map(|request_id| E::QuestionResolved {
            request_id,
            action: "accept".to_owned(),
        }),
        2 => (ids("steer"), text())
            .prop_map(|(steer_id, preview)| E::SteerQueued { steer_id, preview }),
        1 => ids("steer").prop_map(|steer_id| E::SteerAnnounced { steer_id }),
        1 => ids("steer").prop_map(|steer_id| E::SteerCleared {
            steer_id,
            reason: "aborted".to_owned(),
        }),
        1 => text().prop_map(|delta| E::BtwDelta {
            btw_id: "b".to_owned(),
            delta,
        }),
        1 => Just(E::BtwDone {
            btw_id: "b".to_owned(),
            stop_reason: "end_turn".to_owned(),
            error: None,
        }),
        1 => (0..9u64).prop_map(|used| event(
            json!({"type": "context_usage_updated", "usage": {"used": used, "size": 9}})
        )),
        1 => (0..9u64).prop_map(|n| E::TurnUsage {
            usage: TokenUsage {
                input_tokens: n,
                thought_tokens: Some(n),
                ..Default::default()
            },
        }),
        2 => select(vec!["end_turn", "cancelled"]).prop_map(|reason| E::TurnFinished {
            stop_reason: reason.to_owned(),
        }),
        1 => text().prop_map(|message| E::Error { message }),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        16 => an_event().prop_map(|event| Step::Emit(Box::new(event))),
        2 => ids("ask").prop_map(Step::Ask),
        2 => ids("ask").prop_map(Step::Answer),
        1 => select(vec!["ask", "auto"]).prop_map(|mode| Step::Mode(mode.to_owned())),
    ]
}

/// A number for each kind of event that [`an_event`] makes. A new kind does not compile here: add
/// it, count it in `KINDS`, and make it in [`an_event`].
fn kind(event: &SessionEventKind) -> usize {
    use SessionEventKind as E;
    match event {
        E::SessionStatusChanged { .. } => 0,
        E::TextDelta { .. } => 1,
        E::ThinkingDelta { .. } => 2,
        E::ToolStart { .. } => 3,
        E::ToolUpdate { .. } => 4,
        E::ToolProgress { .. } => 5,
        E::ToolBlocks { .. } => 6,
        E::SubagentEvents { .. } => 7,
        E::ToolEnd { .. } => 8,
        E::MessageCommitted { .. } => 9,
        E::QuestionRequested { .. } => 10,
        E::QuestionResolved { .. } => 11,
        E::SteerQueued { .. } => 12,
        E::SteerAnnounced { .. } => 13,
        E::SteerCleared { .. } => 14,
        E::BtwDelta { .. } => 15,
        E::BtwDone { .. } => 16,
        E::ContextUsageUpdated { .. } => 17,
        E::TurnUsage { .. } => 18,
        E::TurnFinished { .. } => 19,
        E::Error { .. } => 20,
        E::ToolMcpApp { .. } => 21,
        E::SessionMetaUpdated { .. }
        | E::ApprovalRequested { .. }
        | E::ApprovalResolved { .. }
        | E::Unknown => panic!("a `Step` makes this one, or the daemon never sends it: {event:?}"),
    }
}
const KINDS: usize = 22;

fn config(cases: u32) -> ProptestConfig {
    let default = ProptestConfig::default();
    ProptestConfig {
        cases: match std::env::var_os("PROPTEST_CASES") {
            Some(_) => default.cases,
            None => cases,
        },
        rng_seed: match default.rng_seed {
            RngSeed::Random => RngSeed::Fixed(1),
            chosen => chosen,
        },
        failure_persistence: None,
        ..default
    }
}

/// The daemon's side of a session.
struct Desk {
    bus: SessionBus,
    run: tokio::runtime::Runtime,
}

impl Desk {
    fn new(ring: usize) -> Self {
        let meta = SessionMeta {
            session_id: "s".to_owned(),
            ..Default::default()
        };
        let ring = RingConfig {
            max_events: ring,
            ..Default::default()
        };
        Self {
            bus: SessionBus::new("epoch".to_owned(), meta, ring),
            run: tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a runtime"),
        }
    }

    /// The state as the daemon sends it. `Client::sees` calculates some of its fields again.
    fn state(&self) -> SessionStateSnapshot {
        sent(&self.run.block_on(self.bus.snapshot()))
    }

    fn emit(&self, event: SessionEventKind) {
        self.take(&Step::Emit(Box::new(event)));
    }

    fn take(&self, step: &Step) {
        self.run.block_on(async {
            match step.clone() {
                Step::Emit(event) => {
                    self.bus.emit(*event).await;
                }
                Step::Ask(id) => {
                    let input = json!({"command": "ls"});
                    self.bus
                        .request_approval(id, "bash".to_owned(), "ls".to_owned(), input)
                        .await;
                }
                Step::Answer(id) => {
                    self.bus
                        .respond_approval(&id, "allow_once".to_owned())
                        .await;
                }
                Step::Mode(mode) => self.bus.set_permission_mode(mode).await,
            }
        });
    }
}

/// A client: its state, and the events that wait for it.
struct Client<'a> {
    desk: &'a Desk,
    state: ClientSessionProjection,
    events: tokio::sync::broadcast::Receiver<std::sync::Arc<zycode_protocol::EventEnvelope>>,
}

impl<'a> Client<'a> {
    fn new(desk: &'a Desk) -> Self {
        let (answer, events) = desk.run.block_on(desk.bus.attach(None, None));
        let mut state = ClientSessionProjection::empty();
        assert_eq!(state.apply_attach(&sent(&answer)), Ok(true));
        Self {
            desk,
            state,
            events,
        }
    }

    /// Attach with the cursor of this client. `true`: the daemon did not have all the events.
    fn attach_again(&mut self) -> Result<bool, ProjectionGap> {
        let cursor = (
            Some(self.state.daemon_epoch.as_str()),
            Some(self.state.last_seq),
        );
        let (answer, events) = self
            .desk
            .run
            .block_on(self.desk.bus.attach(cursor.0, cursor.1));
        self.events = events;
        self.state.apply_attach(&sent(&answer))
    }

    fn follow(&mut self) -> Result<(), ProjectionGap> {
        while let Ok(event) = self.events.try_recv() {
            self.state.apply_event(&sent(&*event))?;
        }
        Ok(())
    }

    fn sees(&self) -> SessionStateSnapshot {
        self.state.to_snapshot().expect("a state")
    }
}

#[test]
fn the_events_here_are_of_every_kind() {
    let mut runner = proptest::test_runner::TestRunner::new(config(1));
    let seen: std::collections::BTreeSet<_> = (0..2000)
        .map(|_| {
            kind(
                &an_event()
                    .new_tree(&mut runner)
                    .expect("an event")
                    .current(),
            )
        })
        .collect();
    assert_eq!(seen, (0..KINDS).collect());
}

proptest! {
    #![proptest_config(config(400))]

    /// One client is there all the time. The other one goes after `before` steps, and comes back
    /// after `away` steps.
    #[test]
    fn a_client_that_was_away_sees_the_same_as_one_that_was_there(
        before in prop::collection::vec(step(), 0..25),
        away in prop::collection::vec(step(), 0..25),
        after in prop::collection::vec(step(), 0..8),
        ring in 1..16usize,
    ) {
        let desk = Desk::new(ring);
        let mut there = Client::new(&desk);
        let mut away_client = Client::new(&desk);
        for step in &before {
            desk.take(step);
        }
        prop_assert_eq!(away_client.follow(), Ok(()));
        let cursor = away_client.state.last_seq;
        for step in &away {
            desk.take(step);
        }

        let gap = away_client.attach_again();

        prop_assert_eq!(there.follow(), Ok(()));
        let missed = there.state.last_seq - cursor;
        prop_assert_eq!(gap, Ok(missed > ring as u64), "it missed {} events", missed);
        prop_assert_eq!(away_client.sees(), there.sees());
        for step in &after {
            desk.take(step);
            prop_assert_eq!(there.follow(), Ok(()));
            prop_assert_eq!(away_client.follow(), Ok(()));
            prop_assert_eq!(away_client.sees(), there.sees());
        }
        // A client that comes now sees it too.
        prop_assert_eq!(Client::new(&desk).sees(), there.sees());
        prop_assert_eq!(desk.state(), there.sees());
    }
}

/// A client can attach before the first event of a session. An event that it does not get then is a
/// hole as any other: without this, its state is wrong and nothing tells it.
#[test]
fn a_hole_before_the_first_event_is_a_hole() {
    let desk = Desk::new(16);
    let mut there = Client::new(&desk);
    assert_eq!(there.state.last_seq, 0);
    for text in ["one", "two"] {
        desk.emit(SessionEventKind::TextDelta {
            delta: text.to_owned(),
        });
    }
    there.events.try_recv().expect("the event that is lost");
    let hole = ProjectionGap::MissingEvents {
        expected_seq: 1,
        got_seq: 2,
    };
    assert_eq!(there.follow(), Err(hole));
    assert_eq!(there.attach_again(), Ok(false));
    assert_eq!(there.sees(), Client::new(&desk).sees());
}

/// The state has the last messages only, and the daemon drops the oldest one of a very long session.
/// `history_start_index` tells a client which page comes before the messages that it has.
#[test]
fn a_session_with_more_messages_than_the_state_or_the_daemon_keeps() {
    let desk = Desk::new(16);
    let mut there = Client::new(&desk);
    let near = |limit: usize, n: usize| n.abs_diff(limit) <= 2;
    for n in 1..=MAX_RETAINED_MESSAGES + 3 {
        desk.emit(SessionEventKind::MessageCommitted {
            message: CommittedMessage {
                id: format!("m{n}"),
                role: "user".to_owned(),
                ..Default::default()
            },
        });
        assert_eq!(there.follow(), Ok(()));
        if near(DEFAULT_COMMITTED_WINDOW, n) || near(MAX_RETAINED_MESSAGES, n) {
            let now = Client::new(&desk).sees();
            assert_eq!(there.sees(), now, "after {n} messages");
            assert_eq!(desk.state(), now, "after {n} messages");
        }
    }
    let page = desk.run.block_on(
        desk.bus
            .history_page(Some(there.sees().history_start_index), 1),
    );
    let first = &there.sees().committed_messages[0].id;
    assert_eq!(
        (page.messages[0].id.as_str(), first.as_str()),
        ("m4803", "m4804")
    );
}
