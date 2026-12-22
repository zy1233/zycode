//! The typed session service of pi-rust ([`zycode_session::SessionService`]) and the ACP adapter
//! around it (Phase 3, steps S1 to S3; S5 runs each call in an agent scope).
//!
//! [`PiSessionService`] is the service: create a session, prompt, cancel, steer (S1); the mode,
//! the config options and side questions (S2); load, resume, close, list, delete and snapshots
//! (S3). The ACP program
//! reads a JSON-RPC request leniently, as it always did (an image with no `mimeType` is a PNG, a
//! steer may say `session_id`, an MCP server may give `env` as an object), makes the typed
//! request of it, calls the service, and sends the typed answer and events as JSON
//! ([`AcpClient`]).

use std::sync::Arc;

use serde_json::{Map, Value, json};
use zycode_session::{
    BackendEvent, BtwCancelRequest, BtwCancelResponse, BtwRequest, BtwResponse,
    DeleteSessionRequest, DeleteSessionResponse, EventKind, ServiceError, ServiceResult,
    SessionClient, SessionService, SessionSnapshot, SnapshotRequest, SteerRequest, SteerResponse,
    acp,
};

use zycode_core::panic_scope;

use crate::agent::{Agent, require_session_id};
use crate::btw::parse_btw_history;
use crate::rpc::Connection;

/// The service of one [`Agent`].
#[derive(Clone)]
pub struct PiSessionService {
    agent: Arc<Agent>,
    /// The ACP program writes the response of `session/new` and then sends the session's setup
    /// ([`Agent::send_notices`]); a client in this process has the response when the call returns.
    acp: bool,
}

impl PiSessionService {
    /// For a client in this process: the setup of a new session (the command list, the notices
    /// and the question about the project) starts when [`SessionService::new_session`] returns.
    pub fn in_process(agent: Arc<Agent>) -> Self {
        Self { agent, acp: false }
    }

    /// For the ACP program, which calls [`Agent::send_notices`] after it writes a response.
    pub fn acp(agent: Arc<Agent>) -> Self {
        Self { agent, acp: true }
    }

    pub fn agent(&self) -> &Arc<Agent> {
        &self.agent
    }
}

/// Run one call of the service in an agent scope (`panic_scope`, Phase 3 step S5): a program
/// that embeds the agent lets a panic of the agent come here, and the call answers an internal
/// error (-32603), as Python answers an uncaught error. A prompt also catches a panic of its
/// turn itself, with the same answer.
async fn guard<T>(
    method: &str,
    call: impl std::future::Future<Output = ServiceResult<T>>,
) -> ServiceResult<T> {
    panic_scope::catch_future(call)
        .await
        .unwrap_or_else(|payload| {
            let text = panic_scope::panic_text(payload.as_ref());
            tracing::error!(method, %text, "a call of the session service panicked");
            Err(ServiceError::internal(format!("{method} failed: {text}")))
        })
}

/// [`guard`] for a call that has no answer.
async fn guard_unit(method: &str, call: impl std::future::Future<Output = ()>) {
    if let Err(payload) = panic_scope::catch_future(call).await {
        let text = panic_scope::panic_text(payload.as_ref());
        tracing::error!(method, %text, "a call of the session service panicked");
    }
}

#[async_trait::async_trait]
impl SessionService for PiSessionService {
    async fn new_session(
        &self,
        request: acp::NewSessionRequest,
    ) -> ServiceResult<acp::NewSessionResponse> {
        guard("new_session", async move {
            // The client's servers, as the ACP program reads them (names made unique, a server with
            // no command or URL skipped).
            let servers = serde_json::to_value(&request.mcp_servers).unwrap_or(Value::Null);
            let servers = zycode_mcp::client_mcp_servers(Some(&servers));
            let cwd = request.cwd.to_string_lossy().into_owned();
            let response = self
                .agent
                .create_session(cwd, request.meta.as_ref(), servers)
                .await?;
            if !self.acp {
                self.agent.send_notices();
            }
            Ok(response)
        })
        .await
    }

    async fn prompt(&self, request: acp::PromptRequest) -> ServiceResult<acp::PromptResponse> {
        guard("prompt", async move {
            let turn = self.agent.start_prompt(&request)?;
            self.agent.run_turn(turn).await
        })
        .await
    }

    async fn cancel(&self, notification: acp::CancelNotification) {
        guard_unit("cancel", async move {
            self.agent.cancel_session(&notification.session_id.0);
        })
        .await
    }

    async fn steer(&self, request: SteerRequest) -> ServiceResult<SteerResponse> {
        guard("steer", async move { self.agent.steer(request) }).await
    }

    async fn set_mode(
        &self,
        request: acp::SetSessionModeRequest,
    ) -> ServiceResult<acp::SetSessionModeResponse> {
        guard("set_mode", async move {
            self.agent.set_mode(&request).await?;
            Ok(acp::SetSessionModeResponse::default())
        })
        .await
    }

    async fn set_config_option(
        &self,
        request: acp::SetSessionConfigOptionRequest,
    ) -> ServiceResult<acp::SetSessionConfigOptionResponse> {
        guard("set_config_option", async move {
            let options = self.agent.set_config_option(&request).await?;
            Ok(acp::SetSessionConfigOptionResponse::new(options))
        })
        .await
    }

    async fn set_default_mode(&self, mode: acp::SessionModeId) {
        guard_unit("set_default_mode", async move {
            self.agent.set_default_mode(&mode.0).await;
        })
        .await
    }

    async fn btw(&self, request: BtwRequest) -> ServiceResult<BtwResponse> {
        guard("btw", async move {
            let run = self.agent.start_btw(&request)?;
            self.agent.run_btw(run).await
        })
        .await
    }

    async fn btw_cancel(&self, request: BtwCancelRequest) -> ServiceResult<BtwCancelResponse> {
        guard("btw_cancel", async move { self.agent.btw_cancel(&request) }).await
    }

    async fn load_session(
        &self,
        request: acp::LoadSessionRequest,
    ) -> ServiceResult<acp::LoadSessionResponse> {
        guard("load_session", async move {
            let response = self
                .bind(
                    &request.session_id,
                    &request.cwd,
                    request.meta.as_ref(),
                    &request.mcp_servers,
                    true,
                )
                .await?;
            from_answer(response)
        })
        .await
    }

    async fn resume_session(
        &self,
        request: acp::ResumeSessionRequest,
    ) -> ServiceResult<acp::ResumeSessionResponse> {
        guard("resume_session", async move {
            let response = self
                .bind(
                    &request.session_id,
                    &request.cwd,
                    request.meta.as_ref(),
                    &request.mcp_servers,
                    false,
                )
                .await?;
            from_answer(response)
        })
        .await
    }

    async fn close_session(
        &self,
        request: acp::CloseSessionRequest,
    ) -> ServiceResult<acp::CloseSessionResponse> {
        guard("close_session", async move {
            self.agent.close_session(&request.session_id.0).await?;
            Ok(acp::CloseSessionResponse::default())
        })
        .await
    }

    async fn list_sessions(
        &self,
        request: acp::ListSessionsRequest,
    ) -> ServiceResult<acp::ListSessionsResponse> {
        guard("list_sessions", async move {
            let cwd = request
                .cwd
                .as_ref()
                .map(|c| c.to_string_lossy().into_owned());
            self.agent
                .list_sessions(request.cursor.as_deref(), cwd.as_deref())
        })
        .await
    }

    async fn delete_session(
        &self,
        request: DeleteSessionRequest,
    ) -> ServiceResult<DeleteSessionResponse> {
        guard("delete_session", async move {
            self.agent.delete_session(&request.session_id.0).await?;
            Ok(DeleteSessionResponse {
                session_id: request.session_id,
                deleted: true,
            })
        })
        .await
    }

    async fn snapshot_session(&self, request: SnapshotRequest) -> ServiceResult<SessionSnapshot> {
        guard("snapshot_session", async move {
            self.agent.snapshot_session(&request.session_id.0).await
        })
        .await
    }
}

impl PiSessionService {
    /// Load or resume: the client's servers are read as the ACP program reads them, and a client
    /// in this process gets the session's setup before the call returns, as for a new session.
    async fn bind(
        &self,
        id: &acp::SessionId,
        cwd: &std::path::Path,
        meta: Option<&Map<String, Value>>,
        servers: &[acp::McpServer],
        replay: bool,
    ) -> ServiceResult<Value> {
        let servers = serde_json::to_value(servers).unwrap_or(Value::Null);
        let servers = zycode_mcp::client_mcp_servers(Some(&servers));
        let response = self
            .agent
            .load_session(&id.0, &cwd.to_string_lossy(), meta, servers, replay)
            .await?;
        if !self.acp {
            self.agent.send_notices();
        }
        Ok(response)
    }
}

/// A typed answer of JSON that pi-rust builds.
fn from_answer<T: serde::de::DeserializeOwned>(value: Value) -> ServiceResult<T> {
    serde_json::from_value(value)
        .map_err(|e| ServiceError::internal(format!("an answer has no ACP type: {e}")))
}

/// `session/load`: `sessionId` is needed; `cwd` (used for a new empty session), `_meta` and
/// `mcpServers` are read as before.
pub fn load_session_request(params: &Value) -> ServiceResult<acp::LoadSessionRequest> {
    let id = require_session_id(params)?;
    let cwd = params.get("cwd").and_then(Value::as_str).unwrap_or("");
    Ok(acp::LoadSessionRequest::new(id, cwd)
        .mcp_servers(mcp_servers(params.get("mcpServers")))
        .meta(params.get("_meta").and_then(Value::as_object).cloned()))
}

/// `session/resume`, read as `session/load`.
pub fn resume_session_request(params: &Value) -> ServiceResult<acp::ResumeSessionRequest> {
    let id = require_session_id(params)?;
    let cwd = params.get("cwd").and_then(Value::as_str).unwrap_or("");
    Ok(acp::ResumeSessionRequest::new(id, cwd)
        .mcp_servers(mcp_servers(params.get("mcpServers")))
        .meta(params.get("_meta").and_then(Value::as_object).cloned()))
}

/// `session/close`: `sessionId` is needed.
pub fn close_session_request(params: &Value) -> ServiceResult<acp::CloseSessionRequest> {
    Ok(acp::CloseSessionRequest::new(require_session_id(params)?))
}

/// `session/list`: an optional `cursor` and `cwd`, each a string. Nothing here is refused; a
/// cursor that this agent did not issue is refused by the list.
pub fn list_sessions_request(params: &Value) -> acp::ListSessionsRequest {
    let text = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_string);
    acp::ListSessionsRequest::new()
        .cursor(text("cursor"))
        .cwd(text("cwd").map(std::path::PathBuf::from))
}

/// `_pi/session/delete` (X1): `sessionId` or `session_id`, trimmed, is needed.
pub fn delete_session_request(params: &Value) -> ServiceResult<DeleteSessionRequest> {
    let id = trimmed(params, "sessionId", "session_id").ok_or_else(|| {
        ServiceError::invalid_params(
            json!({"reason": "sessionId is required", "method": "pi/session/delete"}),
        )
    })?;
    Ok(DeleteSessionRequest {
        session_id: id.into(),
    })
}

/// The id of a request, trimmed; `None` when it is missing or empty. Both spellings are read.
fn trimmed(params: &Value, name: &str, snake: &str) -> Option<String> {
    params
        .get(name)
        .or_else(|| params.get(snake))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `_pi/session/btw`, read in the order of the old checks: the session id, the session (with
/// `session`, so that an unknown session is reported before the other errors), the btw id, the
/// prompt, its content, the history.
pub fn btw_request<T>(
    params: &Value,
    session: impl Fn(&str) -> ServiceResult<T>,
) -> ServiceResult<BtwRequest> {
    let invalid = |reason: &str| {
        ServiceError::invalid_params(json!({"reason": reason, "method": "pi/session/btw"}))
    };
    let id = trimmed(params, "sessionId", "session_id")
        .ok_or_else(|| invalid("sessionId is required"))?;
    session(&id)?;
    let btw_id = trimmed(params, "btwId", "btw_id").ok_or_else(|| invalid("btwId is required"))?;
    let blocks = params
        .get("prompt")
        .and_then(Value::as_array)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| invalid("prompt must be a non-empty list"))?;
    let prompt = prompt_blocks(blocks);
    let has_content = prompt.iter().any(|block| match block {
        acp::ContentBlock::Text(text) => !text.text.trim().is_empty(),
        acp::ContentBlock::Image(_) => true,
        _ => false,
    });
    if !has_content {
        return Err(invalid("prompt must contain text or image content"));
    }
    let history = parse_btw_history(params.get("history")).map_err(|e| invalid(&e))?;
    Ok(BtwRequest {
        session_id: id.into(),
        btw_id,
        prompt,
        history,
    })
}

/// `_pi/session/btw_cancel`.
pub fn btw_cancel_request(params: &Value) -> ServiceResult<BtwCancelRequest> {
    let invalid = |reason: &str| {
        ServiceError::invalid_params(json!({"reason": reason, "method": "pi/session/btw_cancel"}))
    };
    let id = trimmed(params, "sessionId", "session_id")
        .ok_or_else(|| invalid("sessionId is required"))?;
    let btw_id = trimmed(params, "btwId", "btw_id").ok_or_else(|| invalid("btwId is required"))?;
    Ok(BtwCancelRequest {
        session_id: id.into(),
        btw_id,
    })
}

/// `session/set_mode`: a missing `modeId` is the empty mode, which is refused as unknown.
pub fn set_mode_request<T>(
    params: &Value,
    session: impl Fn(&str) -> ServiceResult<T>,
) -> ServiceResult<acp::SetSessionModeRequest> {
    let id = require_session_id(params)?;
    session(&id)?;
    let mode = params.get("modeId").and_then(Value::as_str).unwrap_or("");
    Ok(acp::SetSessionModeRequest::new(id, mode.to_string()))
}

/// `session/set_config_option`: a string value is a value id, a boolean a boolean; any other
/// value is the empty value id, which every option refuses.
pub fn set_config_option_request(
    params: &Value,
) -> ServiceResult<acp::SetSessionConfigOptionRequest> {
    let id = require_session_id(params)?;
    let config_id = params.get("configId").and_then(Value::as_str).unwrap_or("");
    let value = match params.get("value") {
        Some(Value::String(text)) => acp::SessionConfigOptionValue::value_id(text.clone()),
        Some(Value::Bool(flag)) => acp::SessionConfigOptionValue::boolean(*flag),
        _ => acp::SessionConfigOptionValue::value_id(String::new()),
    };
    Ok(acp::SetSessionConfigOptionRequest::new(
        id,
        config_id.to_string(),
        value,
    ))
}

/// The text and image blocks of a prompt, as pi-rust reads them; other kinds are dropped
/// (`_prompt_to_text_images` reads no other kind). An image with no `mimeType` is a PNG.
pub fn prompt_blocks(blocks: &[Value]) -> Vec<acp::ContentBlock> {
    blocks
        .iter()
        .filter_map(|block| {
            let field = |key: &str| block.get(key).and_then(Value::as_str);
            match field("type") {
                Some("text") => Some(acp::ContentBlock::Text(acp::TextContent::new(
                    field("text").unwrap_or(""),
                ))),
                Some("image") => Some(acp::ContentBlock::Image(acp::ImageContent::new(
                    field("data").unwrap_or(""),
                    field("mimeType").unwrap_or("image/png"),
                ))),
                _ => None,
            }
        })
        .collect()
}

/// The client's MCP servers in their ACP form, after pi-rust's lenient reading. Reading them
/// again ([`zycode_mcp::client_mcp_servers`]) gives the same servers.
pub fn mcp_servers(raw: Option<&Value>) -> Vec<acp::McpServer> {
    zycode_mcp::client_mcp_servers(raw)
        .into_iter()
        .map(|server| match server.transport {
            zycode_mcp::Transport::Stdio => acp::McpServer::Stdio(
                acp::McpServerStdio::new(server.name, server.command)
                    .args(server.args)
                    .env(
                        server
                            .env
                            .into_iter()
                            .map(|(name, value)| acp::EnvVariable::new(name, value))
                            .collect(),
                    ),
            ),
            transport => {
                let headers: Vec<acp::HttpHeader> = server
                    .headers
                    .into_iter()
                    .map(|(name, value)| acp::HttpHeader::new(name, value))
                    .collect();
                if transport == zycode_mcp::Transport::Http {
                    acp::McpServer::Http(
                        acp::McpServerHttp::new(server.name, server.url).headers(headers),
                    )
                } else {
                    acp::McpServer::Sse(
                        acp::McpServerSse::new(server.name, server.url).headers(headers),
                    )
                }
            }
        })
        .collect()
}

/// The parameters of `session/new`, read as the ACP program always read them.
pub fn new_session_request(params: &Value) -> Result<acp::NewSessionRequest, ServiceError> {
    let cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .ok_or_else(|| ServiceError::invalid_params(json!({"reason": "cwd is required"})))?;
    Ok(acp::NewSessionRequest::new(cwd)
        .mcp_servers(mcp_servers(params.get("mcpServers")))
        .meta(params.get("_meta").and_then(Value::as_object).cloned()))
}

/// The parameters of `session/prompt`.
pub fn prompt_request(params: &Value) -> Result<acp::PromptRequest, ServiceError> {
    let id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| ServiceError::invalid_params(json!({"reason": "sessionId is required"})))?;
    let blocks = params
        .get("prompt")
        .and_then(Value::as_array)
        .map(|b| prompt_blocks(b))
        .unwrap_or_default();
    Ok(acp::PromptRequest::new(id.to_string(), blocks))
}

/// A string parameter by its ACP name or its snake_case name, trimmed; `None` when blank.
fn trimmed_param(params: &Value, name: &str, snake: &str) -> Option<String> {
    params
        .get(name)
        .or_else(|| params.get(snake))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The parameters of `_pi/session/steer` (X9, `_handle_steer`), and the checks that the wire
/// form needs.
pub fn steer_request(params: &Value) -> Result<SteerRequest, ServiceError> {
    let invalid = |reason: &str| {
        ServiceError::invalid_params(json!({"reason": reason, "method": "pi/session/steer"}))
    };
    let session_id = trimmed_param(params, "sessionId", "session_id")
        .ok_or_else(|| invalid("sessionId is required"))?;
    let blocks = params
        .get("prompt")
        .and_then(Value::as_array)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| invalid("prompt must be a non-empty list"))?;
    Ok(SteerRequest {
        session_id: session_id.into(),
        prompt: prompt_blocks(blocks),
        steer_id: trimmed_param(params, "steerId", "steer_id"),
    })
}

/// The ACP client of the service: its events go out as notifications, its permission
/// questions as `session/request_permission`.
pub struct AcpClient {
    conn: Arc<Connection>,
}

impl AcpClient {
    pub fn new(conn: Arc<Connection>) -> Self {
        Self { conn }
    }
}

#[async_trait::async_trait]
impl SessionClient for AcpClient {
    fn event(&self, event: Arc<BackendEvent>) {
        let (method, params) = wire_event(&event.kind);
        self.conn.notify(method, params);
    }

    async fn request_permission(
        &self,
        request: acp::RequestPermissionRequest,
    ) -> ServiceResult<acp::RequestPermissionResponse> {
        let params =
            serde_json::to_value(&request).map_err(|e| ServiceError::internal(e.to_string()))?;
        match self
            .conn
            .request("session/request_permission", params)
            .await
        {
            None => Err(ServiceError::client_gone()),
            Some(Err(error)) => Err(error),
            Some(Ok(result)) => Ok(permission_response(&result)),
        }
    }

    async fn elicit(&self, request: Value) -> ServiceResult<Value> {
        match self
            .conn
            .request(zycode_session::ELICITATION_METHOD, request)
            .await
        {
            None => Err(ServiceError::client_gone()),
            Some(Err(error)) => Err(error),
            Some(Ok(result)) => Ok(result),
        }
    }
}

/// The client's answer to `session/request_permission`, read as pi-rust always read it: an
/// option that the client selected (`optionId`, or `option_id`), else no option.
pub fn permission_response(result: &Value) -> acp::RequestPermissionResponse {
    let outcome = result.get("outcome").and_then(Value::as_object);
    let selected = outcome
        .filter(|o| o.get("outcome").and_then(Value::as_str) == Some("selected"))
        .and_then(|o| o.get("optionId").or_else(|| o.get("option_id")))
        .and_then(Value::as_str);
    let outcome = match selected {
        Some(id) => acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(
            id.to_string(),
        )),
        None => acp::RequestPermissionOutcome::Cancelled,
    };
    acp::RequestPermissionResponse::new(outcome)
}

/// The selected option of an answer, or `None`.
pub fn selected_option(response: &acp::RequestPermissionResponse) -> Option<&str> {
    match &response.outcome {
        acp::RequestPermissionOutcome::Selected(selected) => Some(&selected.option_id.0),
        _ => None,
    }
}

/// The method and parameters of an event on the wire.
pub fn wire_event(kind: &EventKind) -> (&str, Value) {
    match kind {
        EventKind::Session(notification) => {
            let mut params = serde_json::to_value(notification).unwrap_or(Value::Null);
            if let Some(update) = params.get_mut("update") {
                keep_old_wire(update);
            }
            ("session/update", params)
        }
        EventKind::Queue(update) => (
            "_pi/queue_update",
            serde_json::to_value(update).unwrap_or(Value::Null),
        ),
        EventKind::Extension { method, params } => (method.as_str(), params.clone()),
    }
}

/// Keep the wire as pi-rust sent it before the ACP types. The types leave out a field that has
/// its default value, but pi-rust always sent the status and the kind of a new tool call (an old
/// client may read them with no default). And the types send `"oldText": null` for the diff of a
/// new file, where pi-rust sent no `oldText`.
fn keep_old_wire(update: &mut Value) {
    let Some(update) = update.as_object_mut() else {
        return;
    };
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .map(str::to_string);
    let kind = kind.as_deref();
    if kind == Some("tool_call") {
        fill(update, "kind", "other");
        fill(update, "status", "pending");
    }
    if matches!(kind, Some("tool_call" | "tool_call_update"))
        && let Some(content) = update.get_mut("content").and_then(Value::as_array_mut)
    {
        for item in content.iter_mut().filter_map(Value::as_object_mut) {
            if item.get("type").and_then(Value::as_str) == Some("diff")
                && item.get("oldText").is_some_and(Value::is_null)
            {
                item.remove("oldText");
            }
        }
    }
}

fn fill(object: &mut Map<String, Value>, key: &str, value: &str) {
    if !object.contains_key(key) {
        object.insert(key.into(), value.into());
    }
}

/// A session update that pi-rust builds as JSON (`projection`), as its ACP type. An update that
/// the type cannot read goes out as it is, so that no update is lost. A debug build stops
/// instead, so that the tests (which run debug builds) find such an update.
pub fn session_update(session_id: &str, update: Value) -> EventKind {
    match serde_json::from_value::<acp::SessionUpdate>(update.clone()) {
        Ok(typed) => EventKind::Session(Box::new(acp::SessionNotification::new(
            session_id.to_string(),
            typed,
        ))),
        Err(error) => {
            debug_assert!(false, "a session update has no ACP type: {error}: {update}");
            tracing::warn!(%error, "a session update has no ACP type; sent as it is");
            EventKind::Extension {
                method: "session/update".into(),
                params: json!({"sessionId": session_id, "update": update}),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_keeps_text_and_images_and_gives_an_image_its_default_type() {
        let blocks = prompt_blocks(&[
            json!({"type": "text", "text": "a"}),
            json!({"type": "image", "data": "AAA"}),
            json!({"type": "audio", "data": "x"}),
        ]);
        assert_eq!(
            serde_json::to_value(&blocks).unwrap(),
            json!([{"type": "text", "text": "a"},
                   {"type": "image", "data": "AAA", "mimeType": "image/png"}])
        );
    }

    #[test]
    fn mcp_servers_read_twice_are_the_same_servers() {
        let raw = json!([
            {"name": "", "command": " node ", "args": ["a", 1], "env": {"K": "v"}},
            {"name": "web", "type": "http", "url": "https://x", "headers": [{"name": "A", "value": "b"}]},
            {"name": "web", "type": "sse", "url": "https://y", "headers": []},
            {"name": "broken"},
        ]);
        let first = zycode_mcp::client_mcp_servers(Some(&raw));
        let typed = mcp_servers(Some(&raw));
        let again = zycode_mcp::client_mcp_servers(Some(&serde_json::to_value(&typed).unwrap()));
        assert_eq!(first, again);
        assert_eq!(first.len(), 3);
    }

    #[test]
    fn an_answer_is_read_leniently() {
        let read = |v: Value| {
            let response = permission_response(&v);
            selected_option(&response).map(str::to_string)
        };
        assert_eq!(
            read(json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})).as_deref(),
            Some("allow-once")
        );
        assert_eq!(
            read(json!({"outcome": {"outcome": "selected", "option_id": " x "}})).as_deref(),
            Some(" x ")
        );
        assert_eq!(read(json!({"outcome": {"outcome": "cancelled"}})), None);
        assert_eq!(read(json!({"outcome": "selected"})), None);
        assert_eq!(read(json!(null)), None);
    }

    #[test]
    fn a_new_tool_call_keeps_its_status_and_kind_on_the_wire() {
        let kind = session_update(
            "s",
            json!({"sessionUpdate": "tool_call", "toolCallId": "c", "title": "t",
                   "kind": "other", "status": "pending"}),
        );
        let (method, params) = wire_event(&kind);
        assert_eq!(method, "session/update");
        assert_eq!(params["update"]["status"], "pending");
        assert_eq!(params["update"]["kind"], "other");
    }

    /// Each kind of update that pi-rust sends is read by its ACP type, and goes out as it came.
    #[test]
    fn the_updates_of_pi_rust_have_acp_types_and_keep_their_wire_form() {
        let updates = [
            crate::projection::chunk("agent_message_chunk", "a", None),
            crate::projection::chunk("agent_thought_chunk", "b", Some(json!({"pi/x": 1}))),
            crate::projection::chunk("user_message_chunk", "c", None),
            crate::context_usage::usage_update(10, 200),
            json!({"sessionUpdate": "tool_call", "toolCallId": "c", "title": "echo", "kind": "execute",
                   "status": "pending", "content": [{"type": "terminal", "terminalId": "c"}],
                   "rawInput": {"command": "echo"}, "_meta": {"pi/toolName": "bash"}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "failed",
                   "content": [{"type": "content", "content": {"type": "text", "text": "x"}}],
                   "rawOutput": {"content": [], "details": {}}}),
            json!({"sessionUpdate": "available_commands_update",
                   "availableCommands": [{"name": "mcp", "description": "d", "input": {"hint": "<args>"}}]}),
            json!({"sessionUpdate": "config_option_update", "configOptions": [
                {"id": "mode", "name": "Mode", "type": "select", "currentValue": "ask",
                 "options": [{"value": "ask", "name": "Ask", "description": "x"}]},
                {"id": "thinking_level", "name": "Thinking", "category": "thought_level",
                 "type": "select", "currentValue": "off", "options": [{"value": "off", "name": "Off"}]}]}),
        ];
        for update in updates {
            let kind = session_update("s", update.clone());
            assert!(matches!(kind, EventKind::Session(_)), "{update}");
            let (_, params) = wire_event(&kind);
            assert_eq!(params["update"], update);
        }
    }

    #[test]
    fn the_diff_of_a_new_file_has_no_old_text_on_the_wire() {
        let kind = session_update(
            "s",
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "completed",
                   "content": [{"type": "diff", "path": "a", "newText": "b"},
                               {"type": "diff", "path": "a", "oldText": "x", "newText": "b"}]}),
        );
        let (_, params) = wire_event(&kind);
        let content = params["update"]["content"].as_array().unwrap();
        assert!(content[0].get("oldText").is_none());
        assert_eq!(content[1]["oldText"], "x");
    }
}
