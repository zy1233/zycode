//! The typed session service with a client in the same process (Phase 3, step S2): the question
//! about the project, permission questions, the modes and side questions reach a client that
//! is not ACP, and the events come numbered in order.

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use zycode_acp::agent::Agent;
use zycode_acp::service::PiSessionService;
use zycode_core::StreamFn;
use zycode_llm::MockStream;
use zycode_llm::mock::ScriptedCall;
use zycode_session::{
    BackendEvent, BtwCancelRequest, BtwRequest, EventKind, ServiceResult, SessionClient,
    SessionService, acp,
};

/// A client that keeps every event and question. It trusts the project, and answers every other
/// question with `answer`.
struct Client {
    answer: &'static str,
    events: Mutex<Vec<Arc<BackendEvent>>>,
    asked: Mutex<Vec<acp::RequestPermissionRequest>>,
}

impl Client {
    fn new(answer: &'static str) -> Arc<Self> {
        Arc::new(Self {
            answer,
            events: Mutex::new(Vec::new()),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn events(&self) -> Vec<Arc<BackendEvent>> {
        self.events.lock().unwrap().clone()
    }

    fn updates(&self) -> Vec<acp::SessionUpdate> {
        self.events()
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::Session(n) => Some(n.update.clone()),
                _ => None,
            })
            .collect()
    }
}

#[async_trait]
impl SessionClient for Client {
    fn event(&self, event: Arc<BackendEvent>) {
        self.events.lock().unwrap().push(event);
    }

    async fn request_permission(
        &self,
        request: acp::RequestPermissionRequest,
    ) -> ServiceResult<acp::RequestPermissionResponse> {
        let trust = request
            .options
            .iter()
            .any(|o| o.option_id.0.as_ref() == "trust-project");
        self.asked.lock().unwrap().push(request);
        let choice = if trust { "trust-project" } else { self.answer };
        Ok(acp::RequestPermissionResponse::new(
            acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(choice)),
        ))
    }
}

fn service(client: Arc<Client>, home: &Path, stream: Arc<dyn StreamFn>) -> PiSessionService {
    let client: Arc<dyn SessionClient> = client;
    PiSessionService::in_process(Arc::new(Agent::with_client(
        client,
        home.to_path_buf(),
        stream,
        true,
    )))
}

fn text(update: &acp::SessionUpdate) -> Option<&str> {
    match update {
        acp::SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
            acp::ContentBlock::Text(t) => Some(&t.text),
            _ => None,
        },
        _ => None,
    }
}

fn assert_in_order(client: &Client) {
    let seqs: Vec<u64> = client.events().iter().map(|e| e.seq).collect();
    assert!(!seqs.is_empty());
    assert_eq!(seqs[0], 1, "the numbers start at 1");
    assert!(
        seqs.windows(2).all(|w| w[1] == w[0] + 1),
        "one number after the other: {seqs:?}"
    );
}

#[tokio::test]
async fn the_project_question_and_a_refused_write_reach_the_client() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    std::fs::create_dir(cwd.path().join(".pi")).unwrap();
    std::fs::write(cwd.path().join(".pi/SYSTEM.md"), "Be brief.\n").unwrap();
    let call = ScriptedCall::parse(
        r#"{"name": "write", "arguments": {"path": "a.txt", "content": "hi\n"}}"#,
    )
    .unwrap();
    let client = Client::new("reject-once");
    let service = service(
        client.clone(),
        home.path(),
        Arc::new(MockStream::with_tool_call(call)),
    );

    let session = service
        .new_session(acp::NewSessionRequest::new(cwd.path()))
        .await
        .unwrap();
    let answer = service
        .prompt(acp::PromptRequest::new(
            session.session_id.clone(),
            vec![acp::ContentBlock::Text(acp::TextContent::new("write it"))],
        ))
        .await
        .unwrap();
    assert_eq!(answer.stop_reason, acp::StopReason::EndTurn);

    let asked = client.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2, "the project, then the write: {asked:?}");
    assert!(
        asked[0]
            .tool_call
            .fields
            .title
            .as_deref()
            .unwrap_or("")
            .contains("project"),
        "the first question is about the project"
    );
    assert!(
        !cwd.path().join("a.txt").exists(),
        "a refused write writes nothing"
    );
    assert!(
        client
            .updates()
            .iter()
            .any(|u| matches!(u, acp::SessionUpdate::ToolCallUpdate(_))),
        "the client sees the tool call end"
    );
    assert_in_order(&client);
}

#[tokio::test]
async fn modes_config_options_and_side_questions() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let client = Client::new("allow-once");
    let service = service(client.clone(), home.path(), Arc::new(MockStream::new()));
    let session = service
        .new_session(acp::NewSessionRequest::new(cwd.path()))
        .await
        .unwrap();
    let id = session.session_id.clone();

    // Auto: the entry message goes to the client.
    service
        .set_mode(acp::SetSessionModeRequest::new(id.clone(), "auto"))
        .await
        .unwrap();
    assert!(
        client
            .updates()
            .iter()
            .filter_map(text)
            .any(|t| t.contains("Auto")),
        "entering Auto says so"
    );
    // A client cannot choose always-approve.
    let refused = service
        .set_mode(acp::SetSessionModeRequest::new(
            id.clone(),
            "always-approve",
        ))
        .await
        .unwrap_err();
    assert_eq!(refused.code, -32602);

    let options = service
        .set_config_option(acp::SetSessionConfigOptionRequest::new(
            id.clone(),
            "thinking_level",
            "high",
        ))
        .await
        .unwrap();
    let thinking = options
        .config_options
        .iter()
        .find(|o| o.id.0.as_ref() == "thinking_level")
        .expect("the thinking option");
    let thinking = serde_json::to_value(thinking).unwrap();
    assert_eq!(thinking["currentValue"], "high");
    let unknown = service
        .set_config_option(acp::SetSessionConfigOptionRequest::new(
            id.clone(),
            "model",
            "no-such-model",
        ))
        .await
        .unwrap_err();
    assert_eq!(unknown.code, -32602);

    // The pager's own setting: every open session, with a config_option_update.
    let before = client.updates().len();
    service
        .set_default_mode(acp::SessionModeId::new("always-approve"))
        .await;
    assert!(
        client.updates()[before..]
            .iter()
            .any(|u| matches!(u, acp::SessionUpdate::ConfigOptionUpdate(_))),
        "the client hears of the new mode"
    );

    // A side question streams `_pi/btw_update` and writes nothing to the session.
    let answer = service
        .btw(BtwRequest {
            session_id: id.clone(),
            btw_id: "b1".into(),
            prompt: vec![acp::ContentBlock::Text(acp::TextContent::new("side?"))],
            history: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(answer.stop_reason, "end_turn");
    assert!(
        client.events().iter().any(|e| matches!(
            &e.kind,
            EventKind::Extension { method, params }
                if method == "_pi/btw_update" && params["btwId"] == "b1"
        )),
        "the side answer streams"
    );
    let empty = service
        .btw(BtwRequest {
            session_id: id.clone(),
            btw_id: "b2".into(),
            prompt: Vec::new(),
            history: Vec::new(),
        })
        .await
        .unwrap_err();
    assert_eq!(empty.code, -32602);
    let cancelled = service
        .btw_cancel(BtwCancelRequest {
            session_id: id.clone(),
            btw_id: "b9".into(),
        })
        .await
        .unwrap();
    assert!(cancelled.cancelled);
    assert_in_order(&client);
}
