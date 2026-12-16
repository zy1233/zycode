//! Agent scopes (Phase 3, step S5 of docs/specs/2026-12-15-phase3-in-process-pi-rust.md): a
//! panic of the agent, reached through the session service in this process, happens in an agent
//! scope, so that `zypi`'s panic hook lets it come to the agent's `catch_unwind` instead of
//! ending the process.
//!
//! This test binary installs a hook like `zypi`'s, but it records a panic outside a scope
//! instead of ending the process: a test then fails with the panic named, instead of the whole
//! binary stopping.

use std::path::Path;
use std::sync::{Arc, Mutex, Once};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_acp::agent::Agent;
use zycode_acp::service::PiSessionService;
use zycode_core::model::Model;
use zycode_core::panic_scope;
use zycode_core::stream::{AssistantStream, LlmContext, StreamOptions};
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, StreamFn, ToolResult};
use zycode_llm::MockStream;
use zycode_llm::mock::ScriptedCall;
use zycode_session::{BackendEvent, ServiceResult, SessionClient, SessionService, acp};

/// The panics that happened outside an agent scope.
static OUTSIDE: Mutex<Vec<String>> = Mutex::new(Vec::new());
static HOOK: Once = Once::new();

fn install_hook() {
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !panic_scope::in_agent_scope() {
                let text = info
                    .payload()
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| info.payload().downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                OUTSIDE.lock().unwrap().push(text);
            }
            previous(info);
        }));
    });
}

fn outside(marker: &str) -> Vec<String> {
    OUTSIDE
        .lock()
        .unwrap()
        .iter()
        .filter(|t| t.contains(marker))
        .cloned()
        .collect()
}

#[derive(Default)]
struct Client {
    events: Mutex<Vec<Arc<BackendEvent>>>,
}

#[async_trait]
impl SessionClient for Client {
    fn event(&self, event: Arc<BackendEvent>) {
        self.events.lock().unwrap().push(event);
    }

    async fn request_permission(
        &self,
        _request: acp::RequestPermissionRequest,
    ) -> ServiceResult<acp::RequestPermissionResponse> {
        Ok(acp::RequestPermissionResponse::new(
            acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(
                "allow-once",
            )),
        ))
    }
}

impl Client {
    fn updates(&self) -> Vec<Value> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|e| zycode_acp::service::wire_event(&e.kind).1)
            .collect()
    }
}

/// A tool that panics, here or in a task that it starts.
struct Boom;

#[async_trait]
impl AgentTool for Boom {
    fn name(&self) -> &str {
        "boom"
    }
    fn description(&self) -> &str {
        "Panics (test)"
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {"in_task": {"type": "boolean"}}})
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        args: Value,
        _signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        if args["in_task"] == true {
            // A task of the agent: the scope goes with it, and the panic ends the task only.
            let task = panic_scope::spawn(async { panic!("boom in a task (test)") });
            let error = task.await.unwrap_err();
            assert!(error.is_panic());
            return Ok(ToolResult::text("the task panicked"));
        }
        panic!("boom (test)")
    }
}

/// A model that panics.
struct PanickingModel;

#[async_trait]
impl StreamFn for PanickingModel {
    async fn stream(
        &self,
        _model: &Model,
        _context: LlmContext,
        _options: StreamOptions,
    ) -> AssistantStream {
        panic!("the model panicked (test)")
    }
}

fn service(client: Arc<Client>, home: &Path, stream: Arc<dyn StreamFn>) -> PiSessionService {
    let client: Arc<dyn SessionClient> = client;
    let agent = Agent::with_client(client, home.to_path_buf(), stream, true)
        .with_tools(vec![Arc::new(Boom)]);
    PiSessionService::in_process(Arc::new(agent))
}

fn prompt(session: &acp::SessionId, text: &str) -> acp::PromptRequest {
    acp::PromptRequest::new(
        session.clone(),
        vec![acp::ContentBlock::Text(acp::TextContent::new(text))],
    )
}

async fn tool_call_panics(in_task: bool) -> (ServiceResult<acp::PromptResponse>, Vec<Value>) {
    install_hook();
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let call = json!({"name": "boom", "arguments": {"in_task": in_task}});
    let stream = MockStream::with_tool_call(ScriptedCall::parse(&call.to_string()).unwrap());
    let client = Arc::new(Client::default());
    let service = service(client.clone(), home.path(), Arc::new(stream));
    let session = service
        .new_session(acp::NewSessionRequest::new(cwd.path()))
        .await
        .unwrap()
        .session_id;
    let answer = service.prompt(prompt(&session, "go")).await;
    (answer, client.updates())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_that_panics_is_a_tool_error_and_the_turn_goes_on() {
    let (answer, updates) = tool_call_panics(false).await;
    assert_eq!(answer.unwrap().stop_reason, acp::StopReason::EndTurn);
    let failed = updates
        .iter()
        .find(|u| u["update"]["status"] == "failed" && u["update"]["toolCallId"].is_string())
        .unwrap_or_else(|| panic!("a failed tool call: {updates:#?}"));
    assert!(
        failed.to_string().contains("boom (test)"),
        "the model sees the panic: {failed}"
    );
    assert_eq!(outside("boom (test)"), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_of_the_agent_that_panics_is_in_a_scope() {
    let (answer, updates) = tool_call_panics(true).await;
    assert_eq!(answer.unwrap().stop_reason, acp::StopReason::EndTurn);
    assert!(
        updates
            .iter()
            .any(|u| u.to_string().contains("the task panicked")),
        "{updates:#?}"
    );
    assert_eq!(outside("boom in a task"), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_that_panics_ends_the_turn_with_an_error_and_the_service_goes_on() {
    install_hook();
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let client = Arc::new(Client::default());
    let service = service(client, home.path(), Arc::new(PanickingModel));
    let session = service
        .new_session(acp::NewSessionRequest::new(cwd.path()))
        .await
        .unwrap()
        .session_id;
    let error = service.prompt(prompt(&session, "go")).await.unwrap_err();
    let error = error.to_json().to_string();
    assert!(error.contains("-32603"), "{error}");
    assert!(error.contains("the model panicked (test)"), "{error}");
    // The session and the service still work.
    let error = service.prompt(prompt(&session, "again")).await.unwrap_err();
    assert!(error.to_json().to_string().contains("the model panicked"));
    let list = service
        .list_sessions(acp::ListSessionsRequest::new())
        .await
        .unwrap();
    assert_eq!(list.sessions.len(), 1);
    assert_eq!(outside("the model panicked"), Vec::<String>::new());
}
