//! What the screen of a session shows, and the changes of it. A phone gets only what changed: a
//! session can have thousands of lines, and the model writes many times a second.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;
use zycode_protocol::{
    ApprovalKind, ApprovalOption, CommittedMessage, DEFAULT_COMMITTED_WINDOW, PendingApproval,
    SessionStatus, ToolCallRecord,
};

use super::parts::parts;
use crate::{
    ClientSessionProjection, CompanionExtras, CompanionLinkState, CompanionState,
    derive_companion_state_from_projection,
};

/// How much of the output of a tool the list shows: its end.
const TOOL_LINES: usize = 8;
const TOOL_CHARS: usize = 1_000;
/// How much of the thinking the list shows: its end.
const THINKING_LINES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    User,
    /// Markdown.
    Assistant,
    Thinking,
    Tool,
    /// What the user wrote in a turn, and the agent did not take yet.
    Waiting,
}

/// One row of the list. A row that did not change is equal to the one before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// The same row keeps its id: the list does not jump.
    pub id: String,
    pub kind: RowKind,
    /// The title for a tool.
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<Tool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tool {
    pub status: String,
    /// The end of its output.
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approval {
    pub request_id: String,
    pub tool: String,
    pub summary: String,
    /// The whole command, or all the arguments: the user decides on what is here.
    pub detail: String,
    /// Empty: only the user of the computer can answer (the project trust).
    pub options: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Choice {
    pub id: String,
    pub name: String,
    /// `allow_once` or `reject_once`.
    pub kind: String,
}

/// The connection to the computer.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Link {
    #[default]
    Connecting,
    Online,
    /// `retry`: it tries again. Without it, the user has something to do, and `why` says what.
    Offline {
        why: String,
        retry: bool,
    },
}

impl From<&Link> for CompanionLinkState {
    fn from(link: &Link) -> Self {
        match link {
            Link::Connecting => Self::Connecting,
            Link::Online => Self::Online,
            Link::Offline { .. } => Self::Offline,
        }
    }
}

/// All that is not in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    pub link: Link,
    pub cwd: String,
    pub busy: bool,
    pub model: Option<String>,
    pub permission_mode: String,
    pub error: Option<String>,
    pub approvals: Vec<Approval>,
    pub companion: CompanionState,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            link: Link::Connecting,
            cwd: String::new(),
            busy: false,
            model: None,
            permission_mode: String::new(),
            error: None,
            approvals: Vec::new(),
            companion: CompanionState::connecting(),
        }
    }
}

/// The new list is the first `head` rows of the old one, then `rows`, then the last `tail` rows of
/// the old one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub head: usize,
    pub tail: usize,
    pub rows: Vec<Row>,
    /// None: it did not change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
}

/// It remembers what the screen has.
#[derive(Debug, Default)]
pub(super) struct Timeline {
    /// The number of each message that the list has. The daemon gives a message its id at its end,
    /// so the text that the model writes gets the next number, and keeps its rows at the end.
    numbers: HashMap<String, u64>,
    next: u64,
    rows: Vec<Row>,
    status: Option<Status>,
}

impl Timeline {
    /// The change from what the screen has to `session`. None: there is none.
    pub(super) fn change(
        &mut self,
        session: &ClientSessionProjection,
        link: &Link,
    ) -> Option<Change> {
        let rows = self.rows_of(session);
        let same = |(old, new): &(&Row, &Row)| old == new;
        let head = self.rows.iter().zip(&rows).take_while(same).count();
        let old = self.rows[head..].iter().rev();
        let tail = old.zip(rows[head..].iter().rev()).take_while(same).count();
        let status = status_of(session, link);
        let status = (self.status.as_ref() != Some(&status)).then_some(status);
        if let Some(status) = &status {
            self.status = Some(status.clone());
        }
        let nothing = head == rows.len() && rows.len() == self.rows.len();
        self.rows = rows;
        (status.is_some() || !nothing).then(|| Change {
            head,
            tail,
            rows: self.rows[head..self.rows.len() - tail].to_vec(),
            status,
        })
    }

    fn rows_of(&mut self, session: &ClientSessionProjection) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut numbers = HashMap::new();
        let messages = &session.committed_messages;
        let first = messages.len().saturating_sub(DEFAULT_COMMITTED_WINDOW);
        for message in messages.range(first..) {
            let number = self.numbers.get(&message.id).copied().unwrap_or(self.next);
            self.next = self.next.max(number + 1);
            numbers.insert(message.id.clone(), number);
            message_rows(&mut rows, number, message);
        }
        self.numbers = numbers;
        let next = self.next;
        if let Some(turn) = &session.in_flight_assistant {
            assistant_rows(&mut rows, next, Some(&turn.thinking), &turn.text);
        }
        rows.extend(
            session
                .active_tool_calls
                .iter()
                .map(|tool| tool_row(next, tool)),
        );
        rows.extend(session.pending_steers.iter().map(|steer| Row {
            id: format!("waiting:{}", steer.steer_id),
            kind: RowKind::Waiting,
            text: steer.preview.clone(),
            tool: None,
        }));
        rows
    }
}

fn message_rows(rows: &mut Vec<Row>, number: u64, message: &CommittedMessage) {
    if message.role == "assistant" {
        let thinking = message.thinking.as_deref();
        assistant_rows(rows, number, thinking, &message.text);
    } else {
        rows.push(Row {
            id: format!("{number}"),
            kind: RowKind::User,
            text: message.text.clone(),
            tool: None,
        });
    }
    rows.extend(message.tool_calls.iter().map(|tool| tool_row(number, tool)));
}

fn assistant_rows(rows: &mut Vec<Row>, number: u64, thinking: Option<&str>, text: &str) {
    let thinking = end_of(thinking.unwrap_or_default(), THINKING_LINES);
    if !thinking.is_empty() {
        rows.push(Row {
            id: format!("{number}:thinking"),
            kind: RowKind::Thinking,
            text: thinking.to_owned(),
            tool: None,
        });
    }
    rows.extend(
        parts(text)
            .into_iter()
            .enumerate()
            .map(|(part, shown)| Row {
                id: format!("{number}:{part}"),
                kind: RowKind::Assistant,
                text: shown.text,
                tool: None,
            }),
    );
}

fn tool_row(number: u64, tool: &ToolCallRecord) -> Row {
    Row {
        id: format!("{number}:{}", tool.tool_call_id),
        kind: RowKind::Tool,
        text: tool.title.clone(),
        tool: Some(Tool {
            status: tool.status.clone(),
            output: end_of(&tool.output, TOOL_LINES).to_owned(),
        }),
    }
}

/// The last `lines` lines of `text`, and not more than [`TOOL_CHARS`] of its characters.
fn end_of(text: &str, lines: usize) -> &str {
    let text = text.trim_end();
    let line = text
        .rmatch_indices('\n')
        .nth(lines - 1)
        .map(|(at, _)| at + 1);
    let character = text
        .char_indices()
        .rev()
        .nth(TOOL_CHARS - 1)
        .map(|(at, _)| at);
    &text[line.max(character).unwrap_or(0)..]
}

fn status_of(session: &ClientSessionProjection, link: &Link) -> Status {
    let companion = derive_companion_state_from_projection(
        session,
        CompanionLinkState::from(link),
        CompanionExtras::default(),
    );
    let link = link.clone();
    let Some(meta) = &session.session_meta else {
        return Status {
            link,
            companion,
            ..Status::default()
        };
    };
    Status {
        link,
        cwd: meta.cwd.clone(),
        busy: meta.status != SessionStatus::Idle,
        model: meta.model.clone(),
        permission_mode: meta.permission_mode.clone(),
        error: meta.last_error.clone(),
        approvals: session.pending_approvals.values().map(approval).collect(),
        companion,
    }
}

pub(super) fn approval(asked: &PendingApproval) -> Approval {
    let detail = detail(&asked.payload);
    // The engine can send the arguments as JSON here, on one line. Nobody can read that well.
    let json = serde_json::from_str(&asked.summary);
    let summary = match json {
        Ok(Value::Object(_)) if !detail.is_empty() => detail.clone(),
        _ => asked.summary.clone(),
    };
    Approval {
        request_id: asked.request_id.clone(),
        tool: asked.tool_name.clone(),
        summary,
        detail,
        options: choices(asked),
    }
}

/// What this device can answer. The daemon refuses the rest: the project trust, and what allows
/// more than this call.
fn choices(asked: &PendingApproval) -> Vec<Choice> {
    if asked.kind == ApprovalKind::ProjectTrust {
        return Vec::new();
    }
    let offered: Vec<Choice> = if asked.options.is_empty() {
        // The daemon also looks into what the agent sent.
        let sent = asked.payload.get("options").and_then(Value::as_array);
        let text = |option: &Value, key: &str| option.get(key)?.as_str().map(str::to_owned);
        let choice = |option: &Value| {
            Some(Choice {
                id: text(option, "optionId")?,
                name: text(option, "name")?,
                kind: text(option, "kind")?,
            })
        };
        sent.into_iter().flatten().filter_map(choice).collect()
    } else {
        let options = asked.options.iter().cloned();
        let choice = |option: ApprovalOption| Choice {
            id: option.option_id,
            name: option.name,
            kind: option.kind,
        };
        options.map(choice).collect()
    };
    let once = |choice: &Choice| matches!(choice.kind.as_str(), "allow_once" | "reject_once");
    offered.into_iter().filter(once).collect()
}

/// One argument has a value: an argument that is null was not given.
fn only_one(arguments: &Value) -> bool {
    let all = arguments.as_object();
    all.is_some_and(|all| all.values().filter(|value| !value.is_null()).count() == 1)
}

/// The command of a shell, or the arguments of another tool, or all that the agent sent.
fn detail(payload: &Value) -> String {
    let arguments = payload.pointer("/toolCall/rawInput").unwrap_or(payload);
    match arguments.get("command").and_then(Value::as_str) {
        Some(command) if only_one(arguments) => command.to_owned(),
        _ => serde_json::to_string_pretty(arguments).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;
    use zycode_protocol::{
        EventEnvelope, SessionEventKind as Event, SessionMeta, SessionStateSnapshot,
    };

    fn started() -> ClientSessionProjection {
        let mut session = ClientSessionProjection::empty();
        session.session_meta = Some(SessionMeta::default());
        session
    }

    fn tell(session: &mut ClientSessionProjection, event: Event) {
        let envelope = EventEnvelope {
            session_id: "s".to_owned(),
            daemon_epoch: "e".to_owned(),
            seq: session.last_seq + 1,
            timestamp_ms: 0,
            event,
        };
        session.apply_event(&envelope).unwrap();
    }

    fn text(delta: &str) -> Event {
        let delta = delta.to_owned();
        Event::TextDelta { delta }
    }

    fn committed(id: &str, role: &str, text: &str) -> Event {
        let message = CommittedMessage {
            id: id.to_owned(),
            role: role.to_owned(),
            text: text.to_owned(),
            ..CommittedMessage::default()
        };
        Event::MessageCommitted { message }
    }

    /// The list on the screen: it knows the changes only.
    #[derive(Default)]
    struct Screen {
        timeline: Timeline,
        rows: Vec<Row>,
        status: Option<Status>,
    }

    impl Screen {
        fn show(&mut self, session: &ClientSessionProjection) -> Option<Change> {
            let change = self.timeline.change(session, &Link::Online)?;
            let end = self.rows.len() - change.tail;
            self.rows.splice(change.head..end, change.rows.clone());
            if let Some(status) = &change.status {
                self.status = Some(status.clone());
            }
            Some(change)
        }

        fn shown(&self) -> Vec<(RowKind, &str)> {
            let shown = self.rows.iter().map(|row| (row.kind, row.text.as_str()));
            shown.collect()
        }
    }

    /// The whole point (S2): a long answer costs one row for each change of it.
    #[test]
    fn new_text_sends_the_last_part_only() {
        let (mut session, mut screen) = (started(), Screen::default());
        tell(&mut session, committed("u", "user", "Hi"));
        for line in 0..2_000 {
            tell(&mut session, text(&format!("Paragraph {line}\n\n")));
            let change = screen.show(&session).expect("a change");
            assert_eq!(change.tail, 0);
            let first = if line == 0 { 2 } else { 1 };
            assert_eq!(change.rows.len(), first, "line {line}: {:?}", change.rows);
        }
        assert_eq!(screen.rows.len(), 2_001);
        assert_eq!(screen.show(&session), None, "nothing new");
    }

    /// At the end of the turn the daemon gives the message its id. The rows stay the same ones.
    #[test]
    fn the_end_of_a_turn_does_not_move_the_list() {
        let (mut session, mut screen) = (started(), Screen::default());
        tell(&mut session, committed("u1", "user", "Hi"));
        tell(&mut session, text("One\n\nTwo"));
        screen.show(&session);
        let before = screen.rows.clone();
        tell(&mut session, committed("a1", "assistant", "One\n\nTwo"));
        assert_eq!(screen.show(&session), None);

        // The phone was away: a snapshot takes the place of what it had.
        tell(&mut session, committed("u2", "user", "More"));
        let snapshot: SessionStateSnapshot = session.to_snapshot().unwrap();
        session.replace_from_snapshot(&snapshot);
        let change = screen.show(&session).expect("a change");
        assert_eq!((change.head, change.rows.len()), (3, 1), "{change:?}");
        assert_eq!(screen.rows[..3], before);
    }

    #[test]
    fn a_tool_shows_the_end_of_its_output() {
        let (mut session, mut screen) = (started(), Screen::default());
        let call = || "t1".to_owned();
        tell(
            &mut session,
            Event::ToolStart {
                tool_call_id: call(),
                name: "Run ls".to_owned(),
                tool_name: None,
                raw_input: None,
            },
        );
        let chunk = (1..=20).map(|line| format!("line {line}\n")).collect();
        let tool_call_id = call();
        let output = Event::ToolUpdate {
            tool_call_id,
            chunk,
        };
        tell(&mut session, output);
        screen.show(&session);
        assert_eq!(screen.shown(), [(RowKind::Tool, "Run ls")]);
        let tool = screen.rows[0].tool.clone().unwrap();
        assert_eq!(tool.status, "running");
        assert_eq!(tool.output.lines().next(), Some("line 13"));
        assert_eq!(tool.output.lines().count(), TOOL_LINES);
        assert_eq!(end_of(&"中".repeat(5_000), 8).chars().count(), TOOL_CHARS);
        assert_eq!(end_of("a", 8), "a");
        assert_eq!(end_of("", 8), "");
    }

    /// The rules for a device (design §5): it cannot answer the project trust, and it can allow
    /// one call only.
    #[test]
    fn a_device_can_answer_only_what_the_daemon_takes_from_it() {
        let option = |id: &str, kind: &str| ApprovalOption {
            option_id: id.to_owned(),
            name: id.to_uppercase(),
            kind: kind.to_owned(),
        };
        let mut asked = PendingApproval {
            request_id: "r".to_owned(),
            tool_name: "bash".to_owned(),
            summary: "rm x".to_owned(),
            payload: json!({"toolCall": {"rawInput": {"command": "rm x\nls"}}}),
            options: vec![
                option("yes", "allow_once"),
                option("always", "allow_always"),
                option("no", "reject_once"),
                option("never", "reject_always"),
            ],
            ..PendingApproval::default()
        };
        let shown = approval(&asked);
        let ids: Vec<_> = shown.options.iter().map(|option| &*option.id).collect();
        assert_eq!(ids, ["yes", "no"]);
        assert_eq!(shown.detail, "rm x\nls");

        // What the engine in Python sends.
        asked.payload = json!({"toolCall": {"rawInput": {"command": "rm x", "timeout": null}}});
        asked.summary = r#"{"command":"rm x","timeout":null}"#.to_owned();
        let shown = approval(&asked);
        assert_eq!((&*shown.summary, &*shown.detail), ("rm x", "rm x"));

        // More arguments than the command: the user sees all of them. The options can come in what
        // the agent sent.
        asked.options.clear();
        asked.payload = json!({
            "toolCall": {"rawInput": {"command": "ls", "cwd": "/etc"}},
            "options": [
                {"optionId": "one", "name": "One", "kind": "allow_once"},
                {"optionId": "all", "name": "All", "kind": "allow_always"},
            ],
        });
        let shown = approval(&asked);
        assert!(shown.detail.contains(r#""cwd": "/etc""#), "{shown:?}");
        let ids: Vec<_> = shown.options.iter().map(|option| &*option.id).collect();
        assert_eq!(ids, ["one"]);

        asked.kind = ApprovalKind::ProjectTrust;
        assert_eq!(approval(&asked).options, []);
    }

    fn event() -> impl Strategy<Value = Event> {
        let id = || (0..3u8).prop_map(|id| format!("t{id}"));
        prop_oneof![
            4 => prop::sample::select(vec!["a", "\n\n", "b\n", "```\n", "中"]).prop_map(text),
            1 => Just(Event::ThinkingDelta { delta: "why\n".to_owned() }),
            2 => id().prop_map(|tool_call_id| Event::ToolStart {
                tool_call_id,
                name: "tool".to_owned(),
                tool_name: None,
                raw_input: None,
            }),
            2 => id().prop_map(|tool_call_id| Event::ToolUpdate {
                tool_call_id,
                chunk: "out\n".to_owned(),
            }),
            1 => id().prop_map(|tool_call_id| Event::ToolEnd {
                tool_call_id,
                status: "completed".to_owned(),
                diffs: Vec::new(),
                exit_code: None,
                output: None,
            }),
            1 => any::<u32>().prop_map(|id| committed(&id.to_string(), "user", "Hi")),
            1 => any::<u32>().prop_map(|id| committed(&id.to_string(), "assistant", "a\n\nb")),
            1 => Just(Event::SteerQueued { steer_id: "q".to_owned(), preview: "p".to_owned() }),
            1 => Just(Event::SteerAnnounced { steer_id: "q".to_owned() }),
            1 => Just(Event::TurnFinished { stop_reason: "end_turn".to_owned() }),
        ]
    }

    #[test]
    fn phone_status_companion_reports_offline_without_error() {
        let mut session = started();
        let offline = status_of(
            &session,
            &Link::Offline {
                why: "the computer is off".to_owned(),
                retry: true,
            },
        );
        assert_eq!(offline.companion.mood, zycode_protocol::AvatarMood::Idle);
        assert_eq!(
            offline.companion.activity,
            crate::CompanionActivity::Offline
        );

        let connecting = status_of(&session, &Link::Connecting);
        assert_eq!(
            connecting.companion.mood,
            zycode_protocol::AvatarMood::Thinking
        );
        assert_eq!(
            connecting.companion.activity,
            crate::CompanionActivity::Connecting
        );

        let online_idle = status_of(&session, &Link::Online);
        assert_eq!(
            online_idle.companion.mood,
            zycode_protocol::AvatarMood::Idle
        );
        assert_eq!(
            online_idle.companion.activity,
            crate::CompanionActivity::Idle
        );

        // Busy session with a running tool reports Working/Tool.
        tell(
            &mut session,
            Event::SessionStatusChanged {
                status: SessionStatus::Busy,
            },
        );
        tell(
            &mut session,
            Event::ToolStart {
                tool_call_id: "t1".to_owned(),
                name: "bash".to_owned(),
                tool_name: Some("bash".to_owned()),
                raw_input: None,
            },
        );
        let online_tool = status_of(&session, &Link::Online);
        assert_eq!(
            online_tool.companion.mood,
            zycode_protocol::AvatarMood::Working
        );
        assert_eq!(
            online_tool.companion.activity,
            crate::CompanionActivity::Tool
        );
        assert_eq!(online_tool.companion.tool_name.as_deref(), Some("bash"));
    }

    proptest! {
        /// A screen that got each change shows the same as one that starts now.
        #[test]
        fn the_changes_lead_to_the_state(
            events in prop::collection::vec((event(), any::<bool>()), 0..60)
        ) {
            let (mut session, mut screen) = (started(), Screen::default());
            for (event, look) in events {
                // Each steer has an id of its own.
                if matches!(event, Event::SteerQueued { .. }) && !session.pending_steers.is_empty() {
                    continue;
                }
                tell(&mut session, event);
                if look {
                    screen.show(&session);
                }
            }
            screen.show(&session);
            let mut fresh = Screen::default();
            fresh.show(&session);
            prop_assert_eq!(screen.shown(), fresh.shown());
            prop_assert_eq!(&screen.status, &fresh.status);
            let mut ids: Vec<_> = screen.rows.iter().map(|row| &row.id).collect();
            ids.sort();
            ids.dedup();
            prop_assert_eq!(ids.len(), screen.rows.len(), "two rows have one id: {:?}", screen.rows);
        }
    }
}
