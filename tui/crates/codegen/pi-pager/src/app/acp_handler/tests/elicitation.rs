//! The agent's form question (`ask_user_question`): the extension request `pi/elicitation`
//! opens the question view on the session's agent, and the view's answer goes back to the agent
//! as the ACP result.

use super::*;
use crate::views::question_view::QuestionSelection;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn request(session_id: &str) -> acp::ExtRequest {
    let params = serde_json::json!({
        "sessionId": session_id, "toolCallId": "c1", "mode": "form",
        "message": "Which database?",
        "requestedSchema": {"type": "object", "required": ["q1"], "properties": {
            "q1": {"type": "string", "title": "Which database?",
                "oneOf": [{"const": "SQLite", "title": "SQLite"}, {"const": "Postgres", "title": "Postgres"}]},
        }},
    });
    let raw = serde_json::value::to_raw_value(&params).unwrap();
    acp::ExtRequest::new(crate::backend::in_process::ELICITATION_EXT, raw.into())
}

#[tokio::test]
async fn a_form_question_opens_the_view_and_the_answer_goes_back() {
    let mut app = make_app_with_agent("s1");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let msg = AcpClientMessage::ExtMethod(pi_acp_lib::AcpArgs {
        request: request("s1"),
        response_tx: tx,
    });
    assert!(handle(msg, &mut app));
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    let mut view = agent
        .question_view
        .take()
        .expect("the question view is open");
    assert_eq!(view.questions[0].question, "Which database?");
    assert_eq!(view.questions[0].options[1].label, "Postgres");
    view.selections[0] = QuestionSelection::Single(Some(1));
    let answer = view.build_accepted_response();
    assert!(view.send_ext_response(answer));
    let response = tokio::time::timeout(std::time::Duration::from_secs(5), rx)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let result: serde_json::Value = serde_json::from_str(response.0.get()).unwrap();
    assert_eq!(
        result,
        serde_json::json!({"action": "accept", "content": {"q1": "Postgres"}})
    );
}

#[tokio::test]
async fn a_form_question_for_no_known_session_is_closed() {
    let mut app = make_app_with_agent("s1");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let msg = AcpClientMessage::ExtMethod(pi_acp_lib::AcpArgs {
        request: request("other"),
        response_tx: tx,
    });
    assert!(!handle(msg, &mut app));
    let response = rx.await.unwrap().unwrap();
    let result: serde_json::Value = serde_json::from_str(response.0.get()).unwrap();
    assert_eq!(result, serde_json::json!({"action": "cancel"}));
}

/// Open a form question on the agent of `s1`; the agent waits for the answer on the receiver.
fn ask(
    app: &mut AppView,
) -> tokio::sync::oneshot::Receiver<pi_acp_lib::AcpResult<acp::ExtResponse>> {
    let (response_tx, answered) = tokio::sync::oneshot::channel();
    let question = AcpClientMessage::ExtMethod(pi_acp_lib::AcpArgs {
        request: request("s1"),
        response_tx,
    });
    assert!(handle(question, app));
    answered
}

fn withdrawn(session: &str, calls: &[&str]) -> acp::ExtNotification {
    let params = serde_json::json!({ "sessionId": session, "toolCallIds": calls });
    let raw = serde_json::value::to_raw_value(&params).unwrap();
    acp::ExtNotification::new(crate::backend::daemon::QUESTIONS_WITHDRAWN, raw.into())
}

/// `zypi attach`: another client answered. The question goes, and the user has the draft back.
#[tokio::test]
async fn a_form_question_that_was_answered_elsewhere_goes_and_the_draft_comes_back() {
    let mut app = make_app_with_agent("s1");
    let agent = AgentId(0);
    app.agents[&agent].prompt.set_text("my draft");
    let _answered = ask(&mut app);
    assert_eq!(app.agents[&agent].prompt.text(), "");

    // Another session, another question, and a permission question: this one stays.
    assert!(!handle_ext_notification(
        &withdrawn("s-other", &["c1"]),
        &mut app
    ));
    assert!(!handle_ext_notification(
        &withdrawn("s1", &["c2"]),
        &mut app
    ));
    assert!(!handle_ext_notification(&withdrawn("s1", &[]), &mut app));
    assert!(app.agents[&agent].question_view.is_some());

    assert!(handle_ext_notification(&withdrawn("s1", &["c1"]), &mut app));
    assert!(app.agents[&agent].question_view.is_none());
    assert_eq!(app.agents[&agent].prompt.text(), "my draft");
}

/// The user quits with the question open: the view goes, and nobody answered.
#[tokio::test]
async fn a_view_that_goes_with_the_pager_gives_no_answer() {
    let mut app = make_app_with_agent("s1");
    let answered = ask(&mut app);

    drop(app);

    let answer = tokio::time::timeout(std::time::Duration::from_secs(5), answered)
        .await
        .expect("the agent still waits");
    assert!(answer.is_err(), "the quit answered: {answer:?}");
}

#[tokio::test]
async fn a_question_that_the_user_closes_is_cancelled() {
    let mut app = make_app_with_agent("s1");
    let answered = ask(&mut app);

    let key = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    agent.handle_question_key_for_test(&key);

    assert!(agent.question_view.is_none());
    let response = tokio::time::timeout(std::time::Duration::from_secs(5), answered)
        .await
        .expect("the agent still waits")
        .expect("an answer")
        .unwrap();
    let result: serde_json::Value = serde_json::from_str(response.0.get()).unwrap();
    assert_eq!(result, serde_json::json!({"action": "cancel"}));
}
