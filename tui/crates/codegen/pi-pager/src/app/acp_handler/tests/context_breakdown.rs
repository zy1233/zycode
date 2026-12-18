//! `/context` and the context chip (ACP extension X13, `pi/session/context`).

use super::*;
use crate::app::actions::{Action, Effect, TaskResult};
use crate::app::dispatch::dispatch;
use pi_acp_lib::extensions::context::{ContextBreakdownResponse, ContextCounter, ContextPart};

fn breakdown_blocks(app: &AppView) -> usize {
    let view = &app.agents[&AgentId(0)];
    (0..view.scrollback.len())
        .filter(|&i| {
            view.scrollback
                .get(i)
                .is_some_and(|e| matches!(e.block, RenderBlock::ContextBreakdown(_)))
        })
        .count()
}

#[test]
fn an_agent_without_the_capability_gets_a_line_and_no_request() {
    let mut app = make_app_with_agent("s-ctx");
    let before = app.agents[&AgentId(0)].scrollback.len();
    let effects = dispatch(Action::ShowContextBreakdown { exact: false }, &mut app);
    assert!(effects.is_empty());
    assert_eq!(app.agents[&AgentId(0)].scrollback.len(), before + 1);
}

#[test]
fn the_slash_command_asks_the_agent_and_the_answer_lands_as_a_block() {
    let mut app = make_app_with_agent("s-ctx");
    app.pi_capabilities.context_breakdown = true;

    let effects = dispatch(Action::SendPrompt("/context".into()), &mut app);
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::FetchContextBreakdown { session_id, exact: false, .. }
                if session_id.0.as_ref() == "s-ctx"
        )),
        "expected a context request, got {effects:?}"
    );
    assert!(app.agents[&AgentId(0)].session.pending_prompts.is_empty());

    let snapshot = ContextBreakdownResponse {
        session_id: "s-ctx".into(),
        estimator: "chars/4".into(),
        counter: ContextCounter::default(),
        parts: vec![ContextPart {
            kind: "system_prompt".into(),
            tokens: 100,
            count: None,
            method: "estimate".into(),
        }],
        estimated_tokens: 100,
        prefix_tokens: 100,
        used: Some(120),
        size: Some(1000),
        context_files: Vec::new(),
        context_files_hint: None,
    };
    dispatch(
        Action::TaskComplete(TaskResult::ContextBreakdownFetched {
            agent_id: AgentId(0),
            result: Ok(snapshot),
        }),
        &mut app,
    );
    assert_eq!(breakdown_blocks(&app), 1);
}

#[test]
fn a_failed_request_adds_no_block() {
    let mut app = make_app_with_agent("s-ctx");
    dispatch(
        Action::TaskComplete(TaskResult::ContextBreakdownFetched {
            agent_id: AgentId(0),
            result: Err("boom".into()),
        }),
        &mut app,
    );
    assert_eq!(breakdown_blocks(&app), 0);
}

/// `/context exact` asks the agent for the provider's counts; another argument is refused and
/// sends nothing.
#[test]
fn context_exact_asks_for_the_provider_count() {
    let mut app = make_app_with_agent("s-ctx");
    app.pi_capabilities.context_breakdown = true;

    let effects = dispatch(Action::SendPrompt("/context exact".into()), &mut app);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::FetchContextBreakdown { exact: true, .. })),
        "expected an exact context request, got {effects:?}"
    );

    let effects = dispatch(Action::SendPrompt("/context nonsense".into()), &mut app);
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::FetchContextBreakdown { .. })),
        "an unknown argument sends no request, got {effects:?}"
    );
    assert!(app.agents[&AgentId(0)].session.pending_prompts.is_empty());
}
