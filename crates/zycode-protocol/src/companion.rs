//! The state machine of the companion: what one session does ([`derive_companion_state`]) and what
//! all sessions together do ([`derive_companion_overview`]).
//!
//! The desktop app, the phone app and the daemon (its `companion.json`) read the same functions, so
//! they never show different states for the same session.

use serde::{Deserialize, Serialize};

use crate::avatar::AvatarMood;
use crate::progress::ToolProgress;
use crate::snapshot::{InFlightAssistant, RunningTool, SessionMeta, SessionStatus, ToolCallRecord};

/// Connection state between a client surface and its daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanionLinkState {
    #[default]
    Offline,
    Connecting,
    Online,
}

/// Fine-grained activity driving visual indicators (dot color, ring style, status text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanionActivity {
    #[default]
    Idle,
    Offline,
    Connecting,
    Thinking,
    Responding,
    Tool,
    Swarm,
    Approval,
    Question,
    Done,
    Error,
}

/// Canonical companion state consumed directly by desktop and mobile UI renderers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionState {
    pub mood: AvatarMood,
    pub activity: CompanionActivity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swarm_done: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swarm_total: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_count: Option<usize>,
}

impl Default for CompanionState {
    fn default() -> Self {
        Self::idle()
    }
}

impl CompanionState {
    pub const fn idle() -> Self {
        Self {
            mood: AvatarMood::Idle,
            activity: CompanionActivity::Idle,
            tool_name: None,
            swarm_done: None,
            swarm_total: None,
            waiting_count: None,
        }
    }

    pub const fn offline() -> Self {
        Self {
            mood: AvatarMood::Idle,
            activity: CompanionActivity::Offline,
            tool_name: None,
            swarm_done: None,
            swarm_total: None,
            waiting_count: None,
        }
    }

    pub const fn connecting() -> Self {
        Self {
            mood: AvatarMood::Thinking,
            activity: CompanionActivity::Connecting,
            tool_name: None,
            swarm_done: None,
            swarm_total: None,
            waiting_count: None,
        }
    }
}

/// Flat serializable input accepted by [`derive_companion_state`] from Rust projections
/// or thin UI bridges.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanionInput {
    pub link: CompanionLinkState,
    pub session_status: Option<SessionStatus>,
    pub pending_approvals_count: usize,
    pub pending_questions_count: usize,
    pub running_swarm_done: Option<usize>,
    pub running_swarm_total: Option<usize>,
    pub active_tool_name: Option<String>,
    pub has_in_flight_thinking: bool,
    pub has_in_flight_text: bool,
    pub session_error: Option<String>,
    pub last_stop_reason: Option<String>,
    pub recently_completed: bool,
}

impl CompanionInput {
    /// The signals of a live session, from the state that the daemon keeps of it.
    pub fn of_session<'a>(
        meta: &SessionMeta,
        running_tools: impl IntoIterator<Item = &'a RunningTool>,
        active_tool_calls: &[ToolCallRecord],
        in_flight_assistant: Option<&InFlightAssistant>,
        pending_approvals_count: usize,
        pending_questions_count: usize,
    ) -> Self {
        let active = || {
            active_tool_calls.iter().filter(|call| {
                matches!(call.status.as_str(), "running" | "in_progress" | "pending")
            })
        };
        let board = active().find_map(|call| match &call.progress {
            Some(ToolProgress::Swarm { counts, .. }) => Some(counts),
            _ => None,
        });
        let count = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
        // A call without a name has only a title, and a title can hold the command: it stays out.
        let tool = running_tools
            .into_iter()
            .map(|tool| tool.name.trim())
            .chain(active().filter_map(|call| call.tool_name.as_deref().map(str::trim)))
            .find(|name| !name.is_empty())
            .map(str::to_owned);
        Self {
            link: CompanionLinkState::Online,
            session_status: Some(meta.status),
            pending_approvals_count,
            pending_questions_count,
            running_swarm_done: board.map(|c| count(c.get("done").copied().unwrap_or(0))),
            running_swarm_total: board.map(|c| count(c.values().sum())),
            active_tool_name: tool,
            has_in_flight_thinking: in_flight_assistant
                .is_some_and(|a| !a.thinking.trim().is_empty()),
            has_in_flight_text: in_flight_assistant.is_some_and(|a| !a.text.trim().is_empty()),
            session_error: meta.last_error.clone(),
            last_stop_reason: meta.last_stop_reason.clone(),
            recently_completed: false,
        }
    }
}

/// Single authoritative state-machine projection for companion mood and activity.
///
/// Priority order:
/// 1. Disconnected (`Offline`) -> calm `Idle` mood with `Offline` activity (muted indicator, never green or error).
/// 2. Reconnecting (`Connecting`) -> `Thinking` mood with `Connecting` activity.
/// 3. Pending approvals or user questions -> `WaitingApproval`.
/// 4. Busy session -> `Working` (Swarm / active tool / responding text) or `Thinking`.
/// 5. Session error -> `Error`.
/// 6. Clean turn completion window (excluding cancelled turns) -> `Done`.
/// 7. Online and ready -> `Idle`.
pub fn derive_companion_state(input: &CompanionInput) -> CompanionState {
    match input.link {
        CompanionLinkState::Offline => return CompanionState::offline(),
        CompanionLinkState::Connecting => return CompanionState::connecting(),
        CompanionLinkState::Online => {}
    }

    let waiting_total = input
        .pending_approvals_count
        .saturating_add(input.pending_questions_count);
    if waiting_total > 0 {
        return CompanionState {
            mood: AvatarMood::WaitingApproval,
            activity: if input.pending_questions_count > 0 && input.pending_approvals_count == 0 {
                CompanionActivity::Question
            } else {
                CompanionActivity::Approval
            },
            tool_name: None,
            swarm_done: None,
            swarm_total: None,
            waiting_count: Some(waiting_total),
        };
    }

    let is_busy = matches!(
        input.session_status,
        Some(SessionStatus::Busy | SessionStatus::Aborting)
    );
    if is_busy {
        if input.running_swarm_total.is_some() || input.running_swarm_done.is_some() {
            return CompanionState {
                mood: AvatarMood::Working,
                activity: CompanionActivity::Swarm,
                tool_name: None,
                swarm_done: Some(input.running_swarm_done.unwrap_or(0)),
                swarm_total: Some(input.running_swarm_total.unwrap_or(0)),
                waiting_count: None,
            };
        }

        if let Some(tool) = input
            .active_tool_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return CompanionState {
                mood: AvatarMood::Working,
                activity: CompanionActivity::Tool,
                tool_name: Some(tool.to_owned()),
                swarm_done: None,
                swarm_total: None,
                waiting_count: None,
            };
        }

        if input.has_in_flight_thinking && !input.has_in_flight_text {
            return CompanionState {
                mood: AvatarMood::Thinking,
                activity: CompanionActivity::Thinking,
                tool_name: None,
                swarm_done: None,
                swarm_total: None,
                waiting_count: None,
            };
        }

        if input.has_in_flight_text {
            return CompanionState {
                mood: AvatarMood::Working,
                activity: CompanionActivity::Responding,
                tool_name: None,
                swarm_done: None,
                swarm_total: None,
                waiting_count: None,
            };
        }

        return CompanionState {
            mood: AvatarMood::Thinking,
            activity: CompanionActivity::Thinking,
            tool_name: None,
            swarm_done: None,
            swarm_total: None,
            waiting_count: None,
        };
    }

    let has_error = input
        .session_error
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || input.last_stop_reason.as_deref() == Some("error");
    if has_error {
        return CompanionState {
            mood: AvatarMood::Error,
            activity: CompanionActivity::Error,
            tool_name: None,
            swarm_done: None,
            swarm_total: None,
            waiting_count: None,
        };
    }

    if input.recently_completed && input.last_stop_reason.as_deref() != Some("cancelled") {
        return CompanionState {
            mood: AvatarMood::Done,
            activity: CompanionActivity::Done,
            tool_name: None,
            swarm_done: None,
            swarm_total: None,
            waiting_count: None,
        };
    }

    CompanionState::idle()
}

/// One session, as the overview of all sessions needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanionSession {
    pub session_id: String,
    /// What the user reads: the name of the folder. Never the text of a prompt, because this shows
    /// above all windows, also while the user shares the screen.
    pub label: String,
    /// The signals of this session. Its `link` is not read: the link is one for all sessions.
    #[serde(flatten)]
    pub input: CompanionInput,
    /// Its last turn ended and the user has not looked at it since.
    pub ended_unseen: bool,
}

/// What all sessions together do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionOverview {
    pub state: CompanionState,
    /// The session that `state` is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Sessions with a turn that runs.
    pub busy: usize,
    /// Approvals and questions that wait, in all sessions.
    pub waiting: usize,
}

/// The one state to show for all sessions: the most urgent one.
///
/// 1. The link is offline or connects.
/// 2. A session waits for the user. `waiting_count` counts the requests of all sessions.
/// 3. A session works. A swarm comes before another turn.
/// 4. A turn ended that the user has not seen: an error before a success.
/// 5. Idle. An old error of a session that the user has seen does not count.
///
/// Of two sessions that are equal, the first in the list wins.
pub fn derive_companion_overview(
    link: CompanionLinkState,
    sessions: &[CompanionSession],
) -> CompanionOverview {
    match link {
        CompanionLinkState::Offline => {
            return CompanionOverview {
                state: CompanionState::offline(),
                ..CompanionOverview::default()
            };
        }
        CompanionLinkState::Connecting => {
            return CompanionOverview {
                state: CompanionState::connecting(),
                ..CompanionOverview::default()
            };
        }
        CompanionLinkState::Online => {}
    }

    let mut busy = 0;
    let mut approvals = 0_usize;
    let mut questions = 0_usize;
    let mut best: Option<(u8, CompanionState, &CompanionSession)> = None;
    for session in sessions {
        if matches!(
            session.input.session_status,
            Some(SessionStatus::Busy | SessionStatus::Aborting)
        ) {
            busy += 1;
        }
        approvals = approvals.saturating_add(session.input.pending_approvals_count);
        questions = questions.saturating_add(session.input.pending_questions_count);

        let mut input = session.input.clone();
        input.link = CompanionLinkState::Online;
        input.recently_completed = session.ended_unseen;
        let state = derive_companion_state(&input);
        let rank = match state.activity {
            CompanionActivity::Approval | CompanionActivity::Question => 5,
            CompanionActivity::Swarm => 4,
            CompanionActivity::Tool
            | CompanionActivity::Responding
            | CompanionActivity::Thinking => 3,
            CompanionActivity::Error if session.ended_unseen => 2,
            CompanionActivity::Done => 1,
            _ => continue,
        };
        if best.as_ref().is_none_or(|(top, ..)| rank > *top) {
            best = Some((rank, state, session));
        }
    }

    let waiting = approvals.saturating_add(questions);
    let Some((_, mut state, session)) = best else {
        return CompanionOverview {
            busy,
            ..CompanionOverview::default()
        };
    };
    if waiting > 0 {
        state.waiting_count = Some(waiting);
        state.activity = if approvals > 0 {
            CompanionActivity::Approval
        } else {
            CompanionActivity::Question
        };
    }
    CompanionOverview {
        state,
        session_id: Some(session.session_id.clone()),
        label: (!session.label.is_empty()).then(|| session.label.clone()),
        busy,
        waiting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, status: SessionStatus) -> CompanionSession {
        CompanionSession {
            session_id: id.to_owned(),
            label: format!("{id}-folder"),
            input: CompanionInput {
                session_status: Some(status),
                ..CompanionInput::default()
            },
            ended_unseen: false,
        }
    }

    #[test]
    fn a_live_session_gives_the_name_of_a_tool_and_the_board_of_a_swarm_but_no_command() {
        let meta = SessionMeta {
            status: SessionStatus::Busy,
            ..SessionMeta::default()
        };
        let call = |name: Option<&str>, progress: Option<ToolProgress>| ToolCallRecord {
            title: "rm -rf secret".to_owned(),
            tool_name: name.map(str::to_owned),
            status: "running".to_owned(),
            progress,
            ..ToolCallRecord::default()
        };
        let nameless = CompanionInput::of_session(&meta, [], &[call(None, None)], None, 0, 0);
        assert_eq!(nameless.active_tool_name, None);

        let board = ToolProgress::Swarm {
            goal: "secret goal".to_owned(),
            counts: [("done", 2), ("doing", 1), ("todo", 4)]
                .map(|(status, n)| (status.to_owned(), n))
                .into(),
            tasks: Vec::new(),
            more: 0,
        };
        let swarm =
            CompanionInput::of_session(&meta, [], &[call(Some("swarm"), Some(board))], None, 0, 0);
        assert_eq!(
            (swarm.running_swarm_done, swarm.running_swarm_total),
            (Some(2), Some(7))
        );
        let text = serde_json::to_string(&derive_companion_state(&swarm)).unwrap();
        assert!(!text.contains("secret"), "{text}");
    }

    fn online(sessions: &[CompanionSession]) -> CompanionOverview {
        derive_companion_overview(CompanionLinkState::Online, sessions)
    }

    #[test]
    fn a_link_that_is_down_hides_what_the_sessions_did_last() {
        let busy = [session("a", SessionStatus::Busy)];
        let off = derive_companion_overview(CompanionLinkState::Offline, &busy);
        assert_eq!(off.state, CompanionState::offline());
        assert_eq!((off.busy, off.session_id), (0, None));
        let connecting = derive_companion_overview(CompanionLinkState::Connecting, &busy);
        assert_eq!(connecting.state, CompanionState::connecting());
    }

    #[test]
    fn a_session_that_waits_comes_before_one_that_works_and_all_requests_count() {
        let mut asks = session("asks", SessionStatus::Busy);
        asks.input.pending_questions_count = 1;
        let mut approves = session("approves", SessionStatus::Busy);
        approves.input.pending_approvals_count = 2;
        let mut swarm = session("swarm", SessionStatus::Busy);
        swarm.input.running_swarm_total = Some(5);

        let all = online(&[swarm.clone(), asks.clone(), approves]);
        assert_eq!(all.state.mood, AvatarMood::WaitingApproval);
        assert_eq!(all.state.activity, CompanionActivity::Approval);
        assert_eq!(all.state.waiting_count, Some(3));
        assert_eq!(all.session_id.as_deref(), Some("asks"), "the first one");
        assert_eq!((all.busy, all.waiting), (3, 3));

        let one = online(&[swarm, asks]);
        assert_eq!(one.state.activity, CompanionActivity::Question);
        assert_eq!(one.state.waiting_count, Some(1));
    }

    #[test]
    fn a_swarm_comes_before_another_turn_and_work_before_a_turn_that_ended() {
        let mut done = session("done", SessionStatus::Idle);
        done.ended_unseen = true;
        let turn = session("turn", SessionStatus::Busy);
        let mut swarm = session("swarm", SessionStatus::Aborting);
        swarm.input.running_swarm_done = Some(1);
        swarm.input.running_swarm_total = Some(4);

        let all = online(&[done.clone(), turn.clone(), swarm]);
        assert_eq!(all.session_id.as_deref(), Some("swarm"));
        assert_eq!(all.state.swarm_total, Some(4));
        assert_eq!(all.busy, 2);
        assert_eq!(all.label.as_deref(), Some("swarm-folder"));

        let two = online(&[done, turn]);
        assert_eq!(two.session_id.as_deref(), Some("turn"));
        assert_eq!(two.state.activity, CompanionActivity::Thinking);
    }

    #[test]
    fn an_end_shows_until_the_user_has_seen_it() {
        let mut failed = session("failed", SessionStatus::Idle);
        failed.input.session_error = Some("500 upstream".to_owned());
        let mut done = session("done", SessionStatus::Idle);
        done.input.last_stop_reason = Some("end_turn".to_owned());

        // Seen: an old error of one session does not stay for ever.
        let seen = online(&[failed.clone(), done.clone()]);
        assert_eq!(seen.state, CompanionState::idle());
        assert_eq!(seen.session_id, None);

        failed.ended_unseen = true;
        done.ended_unseen = true;
        let unseen = online(&[done.clone(), failed]);
        assert_eq!(unseen.state.mood, AvatarMood::Error, "an error first");
        assert_eq!(unseen.session_id.as_deref(), Some("failed"));
        assert_eq!(online(&[done]).state.mood, AvatarMood::Done);
    }

    #[test]
    fn a_turn_that_the_user_stopped_is_not_a_success() {
        let mut stopped = session("a", SessionStatus::Idle);
        stopped.ended_unseen = true;
        stopped.input.last_stop_reason = Some("cancelled".to_owned());
        assert_eq!(online(&[stopped]).state, CompanionState::idle());
    }
}
