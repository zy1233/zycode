//! Unit tests for X9 mid-turn steering and X10 ephemeral `/btw` handling in `pi-pager`.

use super::*;
use crate::app::actions::{Action, Effect};
use crate::app::dispatch::dispatch;
use pi_acp_lib::extensions::btw::{
    BTW_UPDATE_NOTIFICATION, BtwHistoryRole, BtwHistoryTurn, BtwUpdateKind, BtwUpdateNotification,
};
use pi_acp_lib::extensions::steer::{
    QUEUE_UPDATE_NOTIFICATION, QueueUpdateNotification,
};

#[test]
fn trim_btw_history_enforces_32kib_utf8_byte_budget() {
    let mut history = vec![
        BtwHistoryTurn {
            role: BtwHistoryRole::User,
            text: "q1".to_string(),
        },
        BtwHistoryTurn {
            role: BtwHistoryRole::Assistant,
            // 24 KiB UTF-8 (8000 x 3-byte char)
            text: "\u{4f60}".repeat(8000),
        },
        BtwHistoryTurn {
            role: BtwHistoryRole::User,
            text: "q2".to_string(),
        },
        BtwHistoryTurn {
            role: BtwHistoryRole::Assistant,
            // 24 KiB UTF-8
            text: "\u{597d}".repeat(8000),
        },
    ];
    trim_btw_history(&mut history);
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].text, "q2");
    let total_bytes: usize = history.iter().map(|t| t.text.len()).sum();
    assert!(total_bytes <= BTW_MAX_HISTORY_BYTES);
}

#[test]
fn queue_update_cleared_by_abort_prepends_to_non_empty_prompt_draft() {
    let mut app = make_app_with_agent("s-steer-restore");
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent
            .pending_steers
            .push(("st-1".to_string(), "focus on tests".to_string()));
        agent.prompt.set_text("already typing something");
    }

    let payload = QueueUpdateNotification {
        session_id: "s-steer-restore".to_string(),
        steer: vec![],
        cleared_by_abort: true,
        cleared_steer_ids: vec!["st-1".to_string()],
    };
    let raw = serde_json::value::to_raw_value(&payload).unwrap();
    let notif = acp::ExtNotification::new(QUEUE_UPDATE_NOTIFICATION, std::sync::Arc::from(raw));

    assert!(handle_queue_update_notification(&notif, &mut app));
    let agent = &app.agents[&id];
    assert!(agent.pending_steers.is_empty());
    assert_eq!(
        agent.prompt.text(),
        "focus on tests\nalready typing something"
    );
}

#[test]
fn busy_submit_emits_steer_and_btw_runs_in_parallel_without_queueing() {
    let mut app = make_app_with_agent("s-busy");
    app.pi_capabilities.steer = true;
    app.pi_capabilities.btw = true;
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    // 1. Plain prompt while busy emits Effect::SteerSession instead of queueing locally.
    let steer_effects = dispatch(Action::SendPrompt("switch to unit tests".into()), &mut app);
    assert!(steer_effects.iter().any(|e| matches!(
        e,
        Effect::SteerSession {
            session_id,
            display_text,
            ..
        } if session_id.0.as_ref() == "s-busy" && display_text == "switch to unit tests"
    )));
    assert!(app.agents[&id].session.pending_prompts.is_empty());
    assert_eq!(app.agents[&id].pending_steers.len(), 1);

    // 2. `/btw <question>` while busy emits Effect::SendBtw without touching pending_prompts.
    let btw_effects = dispatch(Action::SendPrompt("/btw what failed?".into()), &mut app);
    let sent_btw_id = btw_effects.iter().find_map(|e| match e {
        Effect::SendBtw {
            session_id,
            btw_id,
            question,
            ..
        } if session_id.0.as_ref() == "s-busy" && question == "what failed?" => {
            Some(btw_id.clone())
        }
        _ => None,
    });
    let btw_id = sent_btw_id.expect("expected Effect::SendBtw");
    assert!(app.agents[&id].session.pending_prompts.is_empty());
    assert!(app.agents[&id].btw_state.is_some());

    // 3. Streaming btw deltas and done update overlay and record trimmed history.
    let delta_notif = BtwUpdateNotification {
        session_id: "s-busy".to_string(),
        btw_id: btw_id.clone(),
        kind: BtwUpdateKind::TextDelta,
        delta: "exit 137 is OOM".to_string(),
        error: None,
        stop_reason: None,
    };
    let raw_delta = serde_json::value::to_raw_value(&delta_notif).unwrap();
    assert!(handle_btw_update_notification(
        &acp::ExtNotification::new(BTW_UPDATE_NOTIFICATION, std::sync::Arc::from(raw_delta)),
        &mut app,
    ));

    let done_notif = BtwUpdateNotification {
        session_id: "s-busy".to_string(),
        btw_id,
        kind: BtwUpdateKind::Done,
        delta: String::new(),
        error: None,
        stop_reason: Some("end_turn".to_string()),
    };
    let raw_done = serde_json::value::to_raw_value(&done_notif).unwrap();
    assert!(handle_btw_update_notification(
        &acp::ExtNotification::new(BTW_UPDATE_NOTIFICATION, std::sync::Arc::from(raw_done)),
        &mut app,
    ));

    let agent = &app.agents[&id];
    assert!(agent.active_btw_id.is_none());
    assert_eq!(agent.btw_history.len(), 2);
    assert_eq!(agent.btw_history[0].text, "what failed?");
    assert_eq!(agent.btw_history[1].text, "exit 137 is OOM");
}

fn steer_complete(
    result: Result<pi_acp_lib::extensions::steer::SteerSessionResponse, String>,
) -> Action {
    Action::TaskComplete(crate::app::actions::TaskResult::SteerSessionComplete {
        agent_id: AgentId(0),
        steer_id: "st-1".to_string(),
        display_text: "focus on tests".to_string(),
        result,
    })
}

#[test]
fn rejected_steer_is_prepended_to_a_non_empty_draft_and_never_dropped() {
    use pi_acp_lib::extensions::steer::SteerSessionResponse;

    let rejected = |reason: &str| SteerSessionResponse {
        session_id: "s-steer-rejected".to_string(),
        steer_id: "st-1".to_string(),
        queued: false,
        queue_length: None,
        reason: Some(reason.to_string()),
    };
    for result in [
        Ok(rejected("aborting")),
        Ok(rejected("waiting_for_barriers")),
        Err("boom".to_string()),
    ] {
        let mut app = make_app_with_agent("s-steer-rejected");
        let id = AgentId(0);
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent
                .pending_steers
                .push(("st-1".to_string(), "focus on tests".to_string()));
            agent.prompt.set_text("already typing something");
        }
        dispatch(steer_complete(result), &mut app);
        let agent = &app.agents[&id];
        assert!(agent.pending_steers.is_empty());
        assert_eq!(
            agent.prompt.text(),
            "focus on tests\nalready typing something"
        );
    }
}

#[test]
fn rejected_steer_fills_an_empty_draft() {
    use pi_acp_lib::extensions::steer::SteerSessionResponse;

    let mut app = make_app_with_agent("s-steer-empty");
    let id = AgentId(0);
    dispatch(
        steer_complete(Ok(SteerSessionResponse {
            session_id: "s-steer-empty".to_string(),
            steer_id: "st-1".to_string(),
            queued: false,
            queue_length: None,
            reason: Some("aborting".to_string()),
        })),
        &mut app,
    );
    assert_eq!(app.agents[&id].prompt.text(), "focus on tests");
}

fn resync(method: &str, params: serde_json::Value) -> acp::ExtNotification {
    let raw = serde_json::value::to_raw_value(&params).unwrap();
    acp::ExtNotification::new(method, std::sync::Arc::from(raw))
}

/// pi-rust in this process rebuilds a session's view from a snapshot when the pager fell behind
/// its events (`backend::in_process`): the old view goes, the snapshot's history comes as a
/// replay, and the replay window closes at the end.
#[test]
fn a_resync_clears_the_view_and_replays_the_snapshot() {
    use crate::backend::in_process::{RESYNC_BEGIN, RESYNC_END};
    let mut app = make_app_with_agent("s-resync");
    let id = AgentId(0);
    app.agents
        .get_mut(&id)
        .unwrap()
        .scrollback
        .push_block(RenderBlock::system("before the resync".to_string()));
    assert!(!app.agents[&id].scrollback.is_empty());

    let begin = resync(RESYNC_BEGIN, serde_json::json!({"sessionId": "s-resync"}));
    assert!(handle_ext_notification(&begin, &mut app));
    let agent = &app.agents[&id];
    assert!(agent.scrollback.is_empty());
    assert!(agent.session.loading_replay);

    let end = resync(
        RESYNC_END,
        serde_json::json!({"sessionId": "s-resync", "running": false}),
    );
    assert!(handle_ext_notification(&end, &mut app));
    let agent = &app.agents[&id];
    assert!(!agent.session.loading_replay);
    assert!(agent.accepts_replayed_update(), "a late replay tail still lands");

    // Another session's resync is not this view's.
    let other = resync(RESYNC_BEGIN, serde_json::json!({"sessionId": "s-other"}));
    assert!(!handle_ext_notification(&other, &mut app));
}

/// What `zypi attach` has to say about a session (a lost connection, a mode that the other
/// computer refused) is a line in its view, also when `session/new` did not answer yet.
#[test]
fn a_session_notice_is_a_line_of_its_own() {
    use crate::backend::daemon::SESSION_NOTICE;
    let notice = |session: &str, text: &str| {
        let params = serde_json::json!({"sessionId": session, "text": text});
        resync(SESSION_NOTICE, params)
    };
    let mut app = make_app_with_agent("s-notice");
    let id = AgentId(0);
    let lines = |app: &AppView| -> Vec<String> {
        let blocks = app.agents[&id].scrollback.iter_entries();
        let text = blocks.filter_map(|(_, entry)| match &entry.block {
            RenderBlock::System(line) => Some(line.text.clone()),
            _ => None,
        });
        text.collect()
    };

    assert!(handle_ext_notification(&notice("s-notice", "The network is gone."), &mut app));
    assert_eq!(lines(&app), ["The network is gone."]);
    assert!(!handle_ext_notification(&notice("s-other", "Not here."), &mut app));
    assert_eq!(lines(&app), ["The network is gone."]);

    app.agents.get_mut(&id).unwrap().session.session_id = None;
    assert!(handle_ext_notification(&notice("s-new", "It asks."), &mut app));
    assert_eq!(lines(&app), ["The network is gone.", "It asks."]);
}
