//! The agent's form question (`ask_user_question`): the extension request `pi/elicitation`
//! opens the question view on the session's agent, and the view's answer goes back to the agent
//! as the ACP result.

use super::*;
use crate::views::question_view::QuestionSelection;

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
