//! How the pager reaches an agent (roadmap §4.3, Phase 3 step W1).
//!
//! The pager sends each request through a [`SessionBackend`]. The only backend now is
//! [`ExternalAcpBackend`]: it sends ACP requests to an agent process over the channel of the
//! stdio bridge (`acp/spawn.rs`), as the pager did before this step. Step W2 adds a backend that
//! calls pi-rust's session service in this process, with no ACP and no child process.
//!
//! The methods take and give ACP types and the pi extension types of `pi_acp_lib`, so a backend
//! that is not ACP does not encode JSON. The extension requests (steer, `/btw`, the context
//! breakdown, delete, the permission mode) are typed methods here; only [`ExternalAcpBackend`]
//! turns them into `ExtRequest` and `ExtNotification`.
//!
//! What the agent sends to the pager (session updates, permission questions, file and terminal
//! requests) still comes through the `AcpClientRx` of [`crate::acp::AcpConnection`]. W2 adds the
//! event path of the in-process backend.

pub mod daemon;
pub mod daemon_map;
pub mod in_process;
pub mod user_mcp;

use std::fmt;
use std::sync::Arc;

use agent_client_protocol as acp;
use pi_acp_lib::extensions::{btw, context, steer};
use pi_acp_lib::{AcpAgentTx, AcpResult, acp_internal_error, acp_send};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Which kind of backend the pager talks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// An agent in a child process, over ACP on its stdio.
    ExternalAcp,
    /// pi-rust in this process, through its typed session service ([`in_process`]).
    InProcessPiRust,
    /// A session in the local zycode-daemon, through `zycode-client` ([`daemon`]).
    DaemonClient,
}

/// Delete a saved session (`pi/session/delete`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionRequest {
    pub session_id: String,
    pub cwd: String,
    /// Which view asked (the picker, `/delete`).
    pub source: String,
}

/// The permission mode changed in the pager's settings (`pi/yolo_mode_changed`). The agent
/// applies it to its open sessions and to the sessions that open later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PermissionModeChanged {
    /// The mode is `always-approve`.
    pub yolo_mode: bool,
    /// The mode is `auto`.
    pub auto_mode: bool,
    /// The canonical name of the mode.
    pub permission_mode: String,
}

/// The requests that the pager sends to an agent. Each error is an ACP error, so the pager
/// handles the errors of all backends in one way.
#[async_trait::async_trait]
pub trait SessionBackend: Send + Sync {
    fn kind(&self) -> BackendKind;

    /// The name of the other computer that the sessions are on. None: this computer.
    fn computer(&self) -> Option<&str> {
        None
    }

    /// Why no session of this backend can be in always-approve. None: a session can.
    fn always_approve_block(&self) -> Option<&'static str> {
        None
    }

    async fn initialize(
        &self,
        request: acp::InitializeRequest,
    ) -> AcpResult<acp::InitializeResponse>;

    async fn authenticate(
        &self,
        request: acp::AuthenticateRequest,
    ) -> AcpResult<acp::AuthenticateResponse>;

    async fn new_session(
        &self,
        request: acp::NewSessionRequest,
    ) -> AcpResult<acp::NewSessionResponse>;

    async fn load_session(
        &self,
        request: acp::LoadSessionRequest,
    ) -> AcpResult<acp::LoadSessionResponse>;

    async fn list_sessions(
        &self,
        request: acp::ListSessionsRequest,
    ) -> AcpResult<acp::ListSessionsResponse>;

    async fn delete_session(&self, request: DeleteSessionRequest) -> AcpResult<()>;

    /// Run one prompt to its end.
    async fn prompt(&self, request: acp::PromptRequest) -> AcpResult<acp::PromptResponse>;

    async fn cancel(&self, notification: acp::CancelNotification) -> AcpResult<()>;

    async fn set_session_mode(
        &self,
        request: acp::SetSessionModeRequest,
    ) -> AcpResult<acp::SetSessionModeResponse>;

    async fn set_session_model(
        &self,
        request: acp::SetSessionModelRequest,
    ) -> AcpResult<acp::SetSessionModelResponse>;

    async fn set_session_config_option(
        &self,
        request: acp::SetSessionConfigOptionRequest,
    ) -> AcpResult<acp::SetSessionConfigOptionResponse>;

    /// Put a user message into the running prompt.
    async fn steer(
        &self,
        request: steer::SteerSessionRequest,
    ) -> AcpResult<steer::SteerSessionResponse>;

    /// Ask a side question.
    async fn btw(&self, request: btw::BtwRequest) -> AcpResult<btw::BtwResponse>;

    async fn btw_cancel(&self, request: btw::BtwCancelRequest) -> AcpResult<()>;

    async fn context_breakdown(
        &self,
        request: context::ContextBreakdownRequest,
    ) -> AcpResult<context::ContextBreakdownResponse>;

    async fn permission_mode_changed(&self, change: PermissionModeChanged) -> AcpResult<()>;
}

/// The backend that the pager holds: cheap to clone, shared by the views and the tasks.
#[derive(Clone)]
pub struct Backend(Arc<dyn SessionBackend>);

impl Backend {
    pub fn new(backend: impl SessionBackend + 'static) -> Self {
        Self(Arc::new(backend))
    }

    /// A backend that other owners hold too (a stop thread, for one).
    pub fn shared(backend: Arc<dyn SessionBackend>) -> Self {
        Self(backend)
    }
}

impl std::ops::Deref for Backend {
    type Target = dyn SessionBackend;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

impl fmt::Debug for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Backend").field(&self.0.kind()).finish()
    }
}

/// The channel of an ACP agent, as the tests and the stdio bridge give it.
impl From<AcpAgentTx> for Backend {
    fn from(tx: AcpAgentTx) -> Self {
        Self::new(ExternalAcpBackend::new(tx))
    }
}

/// An agent in a child process. Each request goes over the channel of the stdio bridge, which
/// encodes it as JSON-RPC on the agent's stdin.
#[derive(Debug, Clone)]
pub struct ExternalAcpBackend {
    tx: AcpAgentTx,
}

impl ExternalAcpBackend {
    pub fn new(tx: AcpAgentTx) -> Self {
        Self { tx }
    }

    async fn ext_method<T: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &T,
    ) -> AcpResult<R> {
        let response = acp_send(acp::ExtRequest::new(method, to_raw(params)?), &self.tx).await?;
        serde_json::to_value(&response)
            .and_then(serde_json::from_value)
            .map_err(|error| acp_internal_error(error.to_string()))
    }
}

fn to_raw<T: Serialize>(params: &T) -> AcpResult<Arc<serde_json::value::RawValue>> {
    serde_json::value::to_raw_value(params)
        .map(Arc::from)
        .map_err(|error| acp_internal_error(error.to_string()))
}

#[async_trait::async_trait]
impl SessionBackend for ExternalAcpBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::ExternalAcp
    }

    async fn initialize(
        &self,
        request: acp::InitializeRequest,
    ) -> AcpResult<acp::InitializeResponse> {
        acp_send(request, &self.tx).await
    }

    async fn authenticate(
        &self,
        request: acp::AuthenticateRequest,
    ) -> AcpResult<acp::AuthenticateResponse> {
        acp_send(request, &self.tx).await
    }

    async fn new_session(
        &self,
        request: acp::NewSessionRequest,
    ) -> AcpResult<acp::NewSessionResponse> {
        acp_send(request, &self.tx).await
    }

    async fn load_session(
        &self,
        request: acp::LoadSessionRequest,
    ) -> AcpResult<acp::LoadSessionResponse> {
        acp_send(request, &self.tx).await
    }

    async fn list_sessions(
        &self,
        request: acp::ListSessionsRequest,
    ) -> AcpResult<acp::ListSessionsResponse> {
        acp_send(request, &self.tx).await
    }

    async fn delete_session(&self, request: DeleteSessionRequest) -> AcpResult<()> {
        acp_send(
            acp::ExtRequest::new("pi/session/delete", to_raw(&request)?),
            &self.tx,
        )
        .await
        .map(drop)
    }

    async fn prompt(&self, request: acp::PromptRequest) -> AcpResult<acp::PromptResponse> {
        acp_send(request, &self.tx).await
    }

    async fn cancel(&self, notification: acp::CancelNotification) -> AcpResult<()> {
        acp_send(notification, &self.tx).await
    }

    async fn set_session_mode(
        &self,
        request: acp::SetSessionModeRequest,
    ) -> AcpResult<acp::SetSessionModeResponse> {
        acp_send(request, &self.tx).await
    }

    async fn set_session_model(
        &self,
        request: acp::SetSessionModelRequest,
    ) -> AcpResult<acp::SetSessionModelResponse> {
        acp_send(request, &self.tx).await
    }

    async fn set_session_config_option(
        &self,
        request: acp::SetSessionConfigOptionRequest,
    ) -> AcpResult<acp::SetSessionConfigOptionResponse> {
        acp_send(request, &self.tx).await
    }

    async fn steer(
        &self,
        request: steer::SteerSessionRequest,
    ) -> AcpResult<steer::SteerSessionResponse> {
        self.ext_method(steer::STEER_METHOD, &request).await
    }

    async fn btw(&self, request: btw::BtwRequest) -> AcpResult<btw::BtwResponse> {
        self.ext_method(btw::BTW_METHOD, &request).await
    }

    async fn btw_cancel(&self, request: btw::BtwCancelRequest) -> AcpResult<()> {
        acp_send(
            acp::ExtRequest::new(btw::BTW_CANCEL_METHOD, to_raw(&request)?),
            &self.tx,
        )
        .await
        .map(drop)
    }

    async fn context_breakdown(
        &self,
        request: context::ContextBreakdownRequest,
    ) -> AcpResult<context::ContextBreakdownResponse> {
        self.ext_method(context::CONTEXT_METHOD, &request).await
    }

    async fn permission_mode_changed(&self, change: PermissionModeChanged) -> AcpResult<()> {
        acp_send(
            acp::ExtNotification::new("pi/yolo_mode_changed", to_raw(&change)?),
            &self.tx,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pi_acp_lib::AcpAgentMessage;

    /// What the backend puts on the channel: the method and the parameters, as JSON.
    async fn sent<F, Fut>(call: F) -> (String, serde_json::Value)
    where
        F: FnOnce(Backend) -> Fut,
        Fut: std::future::Future + Send + 'static,
        Fut::Output: Send,
    {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let backend = Backend::from(tx);
        let call = tokio::spawn(call(backend));
        let message = rx.recv().await.expect("a request");
        let seen = match message {
            AcpAgentMessage::ExtMethod(args) => {
                let seen = (
                    args.request.method.to_string(),
                    serde_json::from_str(args.request.params.get()).unwrap(),
                );
                let answer = serde_json::value::to_raw_value(&serde_json::json!({})).unwrap();
                let _ = args
                    .response_tx
                    .send(Ok(acp::ExtResponse::new(answer.into())));
                seen
            }
            AcpAgentMessage::ExtNotification(args) => {
                let seen = (
                    args.request.method.to_string(),
                    serde_json::from_str(args.request.params.get()).unwrap(),
                );
                let _ = args.response_tx.send(Ok(()));
                seen
            }
            other => panic!("not an extension: {other:?}"),
        };
        let _ = call.await;
        seen
    }

    #[tokio::test]
    async fn a_delete_has_the_wire_form_of_before() {
        let (method, params) = sent(|backend| async move {
            backend
                .delete_session(DeleteSessionRequest {
                    session_id: "s1".into(),
                    cwd: "/w".into(),
                    source: "picker".into(),
                })
                .await
        })
        .await;
        assert_eq!(method, "pi/session/delete");
        assert_eq!(
            params,
            serde_json::json!({"sessionId": "s1", "cwd": "/w", "source": "picker"})
        );
    }

    #[tokio::test]
    async fn a_permission_mode_change_has_the_wire_form_of_before() {
        let (method, params) = sent(|backend| async move {
            backend
                .permission_mode_changed(PermissionModeChanged {
                    yolo_mode: false,
                    auto_mode: true,
                    permission_mode: "auto".into(),
                })
                .await
        })
        .await;
        assert_eq!(method, "pi/yolo_mode_changed");
        assert_eq!(
            params,
            serde_json::json!({"yolo_mode": false, "auto_mode": true, "permission_mode": "auto"})
        );
    }

    #[tokio::test]
    async fn a_btw_cancel_goes_as_an_extension_request() {
        let (method, params) = sent(|backend| async move {
            backend
                .btw_cancel(btw::BtwCancelRequest {
                    session_id: "s1".into(),
                    btw_id: "b1".into(),
                })
                .await
        })
        .await;
        assert_eq!(method, btw::BTW_CANCEL_METHOD);
        assert_eq!(params["btwId"], "b1");
    }

    #[test]
    fn the_backend_of_a_channel_is_the_external_acp_backend() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(Backend::from(tx).kind(), BackendKind::ExternalAcp);
    }
}
