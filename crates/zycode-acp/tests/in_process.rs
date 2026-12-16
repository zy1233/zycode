//! The typed session service with a client in the same process (Phase 3, steps S2 and S3): the
//! question about the project, permission questions, the modes and side questions reach a client
//! that is not ACP, and the events come numbered in order; sessions are listed, loaded, closed
//! and deleted, and a snapshot is what a load shows.

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use zycode_acp::agent::Agent;
use zycode_acp::service::PiSessionService;
use zycode_core::StreamFn;
use zycode_llm::MockStream;
use zycode_llm::mock::ScriptedCall;
use zycode_session::{
    BackendEvent, BtwCancelRequest, BtwRequest, DeleteSessionRequest, EventKind, ServiceResult,
    SessionClient, SessionService, SnapshotRequest, acp,
};

/// A client that keeps every event and question. It trusts the project, and answers every other
/// question with `answer`.
struct Client {
    answer: &'static str,
    events: Mutex<Vec<Arc<BackendEvent>>>,
    asked: Mutex<Vec<acp::RequestPermissionRequest>>,
    /// With a gate, a question other than the project's waits: the first `Notify` says that it
    /// came, the second lets it go on.
    gate: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}

impl Client {
    fn new(answer: &'static str) -> Arc<Self> {
        Arc::new(Self {
            answer,
            events: Mutex::new(Vec::new()),
            asked: Mutex::new(Vec::new()),
            gate: None,
        })
    }

    fn gated(answer: &'static str) -> Arc<Self> {
        Arc::new(Self {
            answer,
            events: Mutex::new(Vec::new()),
            asked: Mutex::new(Vec::new()),
            gate: Some(Default::default()),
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
        if let (false, Some((came, go))) = (trust, &self.gate) {
            came.notify_one();
            go.notified().await;
        }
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

fn wire<T: serde::Serialize>(value: &T) -> serde_json::Value {
    serde_json::to_value(value).unwrap()
}

#[tokio::test]
async fn sessions_are_listed_loaded_closed_and_deleted_and_a_snapshot_is_what_a_load_shows() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let call = ScriptedCall::parse(
        r#"{"name": "write", "arguments": {"path": "a.txt", "content": "hi\n"}}"#,
    )
    .unwrap();
    let client = Client::gated("reject-once");
    let service = service(
        client.clone(),
        home.path(),
        Arc::new(MockStream::with_tool_call(call)),
    );
    let session = service
        .new_session(acp::NewSessionRequest::new(cwd.path()))
        .await
        .unwrap();
    let id = session.session_id.clone();
    let snapshot = |id: &acp::SessionId| {
        service.snapshot_session(SnapshotRequest {
            session_id: id.clone(),
        })
    };

    // While the write waits for its question: a prompt runs, and the chat has the prompt and the
    // call that waits.
    let (came, go) = client.gate.clone().unwrap();
    let prompt = service.prompt(acp::PromptRequest::new(
        id.clone(),
        vec![acp::ContentBlock::Text(acp::TextContent::new("write it"))],
    ));
    let during = async {
        came.notified().await;
        let during = snapshot(&id).await.unwrap();
        go.notify_one();
        during
    };
    let (answer, during) = tokio::join!(prompt, during);
    assert_eq!(answer.unwrap().stop_reason, acp::StopReason::EndTurn);
    assert!(during.running);
    assert!(during.seq > 0);
    assert!(
        during.history.iter().any(|u| matches!(
            u,
            acp::SessionUpdate::UserMessageChunk(c)
                if matches!(&c.content, acp::ContentBlock::Text(t) if t.text == "write it")
        )),
        "{:?}",
        during.history
    );
    assert!(
        during
            .history
            .iter()
            .any(|u| matches!(u, acp::SessionUpdate::ToolCall(_))),
        "{:?}",
        during.history
    );
    assert!(!during.commands.is_empty(), "the setup sent the commands");
    assert_eq!(during.modes.unwrap().current_mode_id.0.as_ref(), "ask");

    // After the prompt, the snapshot is what a load of the session shows.
    let after = snapshot(&id).await.unwrap();
    assert!(!after.running);
    assert!(after.steer_queue.is_empty());
    let listed = service
        .list_sessions(acp::ListSessionsRequest::new())
        .await
        .unwrap();
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].session_id, id);
    assert_eq!(listed.sessions[0].title.as_deref(), Some("write it"));
    assert!(listed.next_cursor.is_none());
    let refused = service
        .list_sessions(acp::ListSessionsRequest::new().cursor("nope".to_string()))
        .await
        .unwrap_err();
    assert_eq!(refused.code, -32602);

    service
        .close_session(acp::CloseSessionRequest::new(id.clone()))
        .await
        .unwrap();
    assert!(
        snapshot(&id).await.is_err(),
        "a closed session has no snapshot"
    );
    let before = client.events().len();
    let loaded = service
        .load_session(acp::LoadSessionRequest::new(id.clone(), cwd.path()))
        .await
        .unwrap();
    assert!(loaded.config_options.is_some());
    let replayed: Vec<acp::SessionUpdate> = client.events()[before..]
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Session(n) => match &n.update {
                acp::SessionUpdate::AvailableCommandsUpdate(_)
                | acp::SessionUpdate::ConfigOptionUpdate(_)
                | acp::SessionUpdate::UsageUpdate(_) => None,
                update => Some(update.clone()),
            },
            _ => None,
        })
        .collect();
    assert!(!replayed.is_empty());
    assert_eq!(wire(&after.history), wire(&replayed));
    // A load leaves nothing shown that the file does not have.
    let reloaded = snapshot(&id).await.unwrap();
    assert_eq!(wire(&reloaded.history), wire(&replayed));
    assert!(reloaded.seq > after.seq);

    // Resume binds the session again with no replay.
    let before = client.events().len();
    service
        .resume_session(acp::ResumeSessionRequest::new(id.clone(), cwd.path()))
        .await
        .unwrap();
    assert!(client.events()[before..].iter().all(|e| match &e.kind {
        EventKind::Session(n) => !matches!(n.update, acp::SessionUpdate::UserMessageChunk(_)),
        _ => true,
    }));

    // An unknown id that is not a UUID is not found; delete is idempotent.
    let missing = service
        .load_session(acp::LoadSessionRequest::new("nope".to_string(), cwd.path()))
        .await
        .unwrap_err();
    assert_eq!(missing.code, -32002);
    for _ in 0..2 {
        let deleted = service
            .delete_session(DeleteSessionRequest {
                session_id: id.clone(),
            })
            .await
            .unwrap();
        assert!(deleted.deleted);
        assert_eq!(
            deleted.to_json(),
            serde_json::json!({"sessionId": id.0.as_ref(), "deleted": true})
        );
    }
    let listed = service
        .list_sessions(acp::ListSessionsRequest::new())
        .await
        .unwrap();
    assert!(listed.sessions.is_empty());
    assert_in_order(&client);
}
