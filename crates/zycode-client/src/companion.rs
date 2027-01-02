//! The companion state of one session, from its live projection.
//!
//! The state machine is `zycode_protocol::companion`, which the daemon reads too.

pub use zycode_protocol::companion::{
    CompanionActivity, CompanionInput, CompanionLinkState, CompanionOverview, CompanionSession,
    CompanionState, derive_companion_overview, derive_companion_state,
};

use crate::ClientSessionProjection;

/// Optional UI-side signals that live outside [`ClientSessionProjection`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompanionExtras {
    pub pending_questions_count: usize,
    pub running_swarm_done: Option<usize>,
    pub running_swarm_total: Option<usize>,
    pub session_error: Option<String>,
    pub recently_completed: bool,
}

/// Derive [`CompanionState`] directly from a live [`ClientSessionProjection`].
pub fn derive_companion_state_from_projection(
    projection: &ClientSessionProjection,
    link: CompanionLinkState,
    extras: CompanionExtras,
) -> CompanionState {
    let active_tool_name = projection
        .running_tools
        .values()
        .find_map(|tool| {
            let trimmed = tool.name.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        })
        .or_else(|| {
            projection.active_tool_calls.iter().find_map(|tc| {
                if !matches!(tc.status.as_str(), "running" | "in_progress" | "pending") {
                    return None;
                }
                let candidate = tc
                    .tool_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| tc.title.trim());
                (!candidate.is_empty()).then(|| candidate.to_owned())
            })
        });

    let has_in_flight_thinking = projection
        .in_flight_assistant
        .as_ref()
        .is_some_and(|a| !a.thinking.trim().is_empty());
    let has_in_flight_text = projection
        .in_flight_assistant
        .as_ref()
        .is_some_and(|a| !a.text.trim().is_empty());

    let session_error = extras
        .session_error
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            projection
                .session_meta
                .as_ref()
                .and_then(|m| m.last_error.clone())
        });

    let input = CompanionInput {
        link,
        session_status: projection.session_meta.as_ref().map(|m| m.status),
        pending_approvals_count: projection.pending_approvals.len(),
        pending_questions_count: extras.pending_questions_count,
        running_swarm_done: extras.running_swarm_done,
        running_swarm_total: extras.running_swarm_total,
        active_tool_name,
        has_in_flight_thinking,
        has_in_flight_text,
        session_error,
        last_stop_reason: projection
            .session_meta
            .as_ref()
            .and_then(|m| m.last_stop_reason.clone()),
        recently_completed: extras.recently_completed,
    };

    derive_companion_state(&input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zycode_protocol::{
        AvatarMood, InFlightAssistant, PendingApproval, RunningTool, SessionMeta, SessionStatus,
    };

    fn meta_with_status(status: SessionStatus) -> SessionMeta {
        SessionMeta {
            session_id: "s1".to_owned(),
            cwd: "/tmp/repo".to_owned(),
            status,
            engine: "rust".to_owned(),
            thinking_level: "off".to_owned(),
            permission_mode: "ask".to_owned(),
            ..SessionMeta::default()
        }
    }

    #[test]
    fn offline_and_connecting_are_consistent_and_never_error_or_online_idle() {
        // Even if cached session metadata looks busy or errored, an offline link reports offline.
        let mut proj = ClientSessionProjection::empty();
        proj.session_meta = Some(SessionMeta {
            last_error: Some("stale error".to_owned()),
            ..meta_with_status(SessionStatus::Busy)
        });

        let offline = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Offline,
            CompanionExtras::default(),
        );
        assert_eq!(offline.mood, AvatarMood::Idle);
        assert_eq!(offline.activity, CompanionActivity::Offline);

        let connecting = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Connecting,
            CompanionExtras::default(),
        );
        assert_eq!(connecting.mood, AvatarMood::Thinking);
        assert_eq!(connecting.activity, CompanionActivity::Connecting);
    }

    #[test]
    fn online_priority_order_matches_across_approvals_swarm_tools_thinking_error_and_done() {
        let mut proj = ClientSessionProjection::empty();
        proj.session_meta = Some(meta_with_status(SessionStatus::Idle));

        // Ready idle
        let idle = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras::default(),
        );
        assert_eq!(idle.mood, AvatarMood::Idle);
        assert_eq!(idle.activity, CompanionActivity::Idle);

        // Busy + thinking only -> thinking
        proj.session_meta = Some(meta_with_status(SessionStatus::Busy));
        proj.in_flight_assistant = Some(InFlightAssistant {
            text: String::new(),
            thinking: "analyzing...".to_owned(),
            partial_tool_calls: Vec::new(),
        });
        let thinking = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras::default(),
        );
        assert_eq!(thinking.mood, AvatarMood::Thinking);
        assert_eq!(thinking.activity, CompanionActivity::Thinking);

        // Busy + text -> responding (working)
        proj.in_flight_assistant.as_mut().unwrap().text = "Here is the fix.".to_owned();
        let responding = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras::default(),
        );
        assert_eq!(responding.mood, AvatarMood::Working);
        assert_eq!(responding.activity, CompanionActivity::Responding);

        // Running tool beats responding
        proj.running_tools.insert(
            "t1".to_owned(),
            RunningTool {
                tool_call_id: "t1".to_owned(),
                name: "bash".to_owned(),
                status: "running".to_owned(),
                output_tail: String::new(),
            },
        );
        let tool = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras::default(),
        );
        assert_eq!(tool.mood, AvatarMood::Working);
        assert_eq!(tool.activity, CompanionActivity::Tool);
        assert_eq!(tool.tool_name.as_deref(), Some("bash"));

        // Running Swarm beats individual tool
        let swarm = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras {
                running_swarm_done: Some(2),
                running_swarm_total: Some(5),
                ..CompanionExtras::default()
            },
        );
        assert_eq!(swarm.mood, AvatarMood::Working);
        assert_eq!(swarm.activity, CompanionActivity::Swarm);
        assert_eq!((swarm.swarm_done, swarm.swarm_total), (Some(2), Some(5)));

        // Pending approval beats busy & Swarm
        proj.pending_approvals.insert(
            "req-1".to_owned(),
            PendingApproval {
                request_id: "req-1".to_owned(),
                ..PendingApproval::default()
            },
        );
        let approval = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras {
                running_swarm_done: Some(2),
                running_swarm_total: Some(5),
                ..CompanionExtras::default()
            },
        );
        assert_eq!(approval.mood, AvatarMood::WaitingApproval);
        assert_eq!(approval.activity, CompanionActivity::Approval);
        assert_eq!(approval.waiting_count, Some(1));

        // Question alone yields Question activity
        proj.pending_approvals.clear();
        let question = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras {
                pending_questions_count: 1,
                ..CompanionExtras::default()
            },
        );
        assert_eq!(question.mood, AvatarMood::WaitingApproval);
        assert_eq!(question.activity, CompanionActivity::Question);
        assert_eq!(question.waiting_count, Some(1));

        // Clean completion -> Done; cancelled suppresses Done
        proj.running_tools.clear();
        proj.in_flight_assistant = None;
        proj.session_meta = Some(SessionMeta {
            last_stop_reason: Some("end_turn".to_owned()),
            ..meta_with_status(SessionStatus::Idle)
        });
        let done = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras {
                recently_completed: true,
                ..CompanionExtras::default()
            },
        );
        assert_eq!(done.mood, AvatarMood::Done);
        assert_eq!(done.activity, CompanionActivity::Done);

        proj.session_meta.as_mut().unwrap().last_stop_reason = Some("cancelled".to_owned());
        let cancelled = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras {
                recently_completed: true,
                ..CompanionExtras::default()
            },
        );
        assert_eq!(cancelled.mood, AvatarMood::Idle);
        assert_eq!(cancelled.activity, CompanionActivity::Idle);

        // Error beats recently_completed
        proj.session_meta.as_mut().unwrap().last_error = Some("500 upstream".to_owned());
        let err = derive_companion_state_from_projection(
            &proj,
            CompanionLinkState::Online,
            CompanionExtras {
                recently_completed: true,
                ..CompanionExtras::default()
            },
        );
        assert_eq!(err.mood, AvatarMood::Error);
        assert_eq!(err.activity, CompanionActivity::Error);
    }
}
