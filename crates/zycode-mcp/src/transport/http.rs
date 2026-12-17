//! Streamable HTTP (`streamable_http_client` of the MCP SDK): every message is a POST; the
//! answer of a request is the JSON body, or a stream of events.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use futures::StreamExt as _;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

use super::sse::{SseEvent, SseParser};
use crate::errors::RequestError;
use crate::jsonrpc::{Core, Transport};
use crate::server::ClientMcpServer;

const MCP_SESSION_ID: &str = "mcp-session-id";
const MCP_PROTOCOL_VERSION: &str = "mcp-protocol-version";
const JSON: &str = "application/json";
const EVENT_STREAM: &str = "text/event-stream";
/// The read limit of the SDK's HTTP client: a server may hold a response stream open.
const READ_TIMEOUT: Duration = Duration::from_secs(300);
/// How long the `DELETE` that ends the session of the server may take.
const DELETE_WAIT: Duration = Duration::from_secs(5);

/// The HTTP client for a remote server: its headers on every request, the certificate roots of
/// `SSL_CERT_FILE` / `SSL_CERT_DIR` (as for the model), and no proxy for a server on this
/// machine (design §6.5: a local server must not be sent to the proxy of the user). A redirect
/// is followed only when it keeps the origin and the method (307, 308).
pub(crate) fn client(
    server: &ClientMcpServer,
    connect_timeout: Duration,
) -> Result<reqwest::Client, RequestError> {
    let mut headers = HeaderMap::new();
    for (name, value) in &server.headers {
        let Ok(header) = HeaderName::from_bytes(name.as_bytes()) else {
            return Err(RequestError::Unsent(format!(
                "The header name {} is not valid.",
                zycode_safety::pytext::repr(name)
            )));
        };
        let Ok(value) = HeaderValue::from_str(value) else {
            return Err(RequestError::Unsent(format!(
                "The value of the header {} is not valid.",
                zycode_safety::pytext::repr(name)
            )));
        };
        headers.insert(header, value);
    }
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        let keeps_method = matches!(attempt.status().as_u16(), 307 | 308);
        let same_origin = attempt
            .previous()
            .last()
            .is_some_and(|prev| prev.origin() == attempt.url().origin());
        if attempt.previous().len() > 10 || !keeps_method || !same_origin {
            attempt.stop()
        } else {
            attempt.follow()
        }
    });
    let mut builder = reqwest::Client::builder()
        .default_headers(headers)
        .connect_timeout(connect_timeout)
        .read_timeout(READ_TIMEOUT)
        .redirect(policy);
    if super::is_loopback(&server.url) {
        builder = builder.no_proxy();
    }
    if let Some(certs) = zycode_llm::http::ca_from_env(zycode_core::env::var) {
        builder = builder.tls_built_in_root_certs(false);
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder
        .build()
        .map_err(|e| RequestError::Unsent(zycode_llm::http::error_chain(&e)))
}

/// The text of a failed request, without the URL (it can hold a token).
pub(crate) fn describe(error: reqwest::Error) -> String {
    zycode_llm::http::error_chain(&error.without_url())
}

/// The error of a status that is not a success, as `httpx` words it.
pub(crate) fn status_error(status: reqwest::StatusCode, url: &str) -> String {
    let kind = match status.as_u16() {
        100..=199 => "Informational response",
        300..=399 => "Redirect response",
        400..=499 => "Client error",
        500..=599 => "Server error",
        _ => "Invalid status code",
    };
    let code = status.as_u16();
    let phrase = status.canonical_reason().unwrap_or("");
    format!(
        "{kind} '{code} {phrase}' for url '{url}'\nFor more information check: https://developer.mozilla.org/en-US/docs/Web/HTTP/Status/{code}"
    )
}

fn is_answer(message: &Value) -> bool {
    message.get("method").is_none()
        && message.get("id").is_some_and(|id| !id.is_null())
        && (message.get("result").is_some() || message.get("error").is_some())
}

pub struct StreamableHttp {
    client: reqwest::Client,
    url: String,
    core: Arc<Core>,
    session_id: Mutex<Option<String>>,
    protocol_version: Arc<Mutex<Option<String>>>,
    streams: Mutex<Vec<tokio::task::AbortHandle>>,
}

impl StreamableHttp {
    pub fn new(server: &ClientMcpServer, core: Arc<Core>) -> Result<Self, RequestError> {
        Ok(Self {
            client: client(server, Duration::from_secs(30))?,
            url: server.url.clone(),
            core,
            session_id: Mutex::new(None),
            protocol_version: Arc::new(Mutex::new(None)),
            streams: Mutex::new(Vec::new()),
        })
    }

    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON));
        if let Some(id) = self.session_id.lock_ignore_poison().as_deref()
            && let Ok(value) = HeaderValue::from_str(id)
        {
            headers.insert(MCP_SESSION_ID, value);
        }
        if let Some(version) = self.protocol_version.lock_ignore_poison().as_deref()
            && let Ok(value) = HeaderValue::from_str(version)
        {
            headers.insert(MCP_PROTOCOL_VERSION, value);
        }
        headers
    }

    fn take_version(store: &Mutex<Option<String>>, message: &Value) {
        if let Some(version) = message
            .get("result")
            .and_then(|r| r.get("protocolVersion"))
            .and_then(Value::as_str)
        {
            *store.lock_ignore_poison() = Some(version.to_string());
        }
    }
}

#[async_trait]
impl Transport for StreamableHttp {
    async fn send(&self, message: Value) -> Result<(), RequestError> {
        let method = message.get("method").and_then(Value::as_str);
        let request_id = message
            .get("id")
            .filter(|id| method.is_some() && !id.is_null())
            .cloned();
        let initialize = method == Some("initialize");
        let body = serde_json::to_vec(&message).unwrap_or_default();
        let response = match self
            .client
            .post(&self.url)
            .headers(self.headers())
            .body(body)
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                // No connection was made: nothing was sent.
                if error.is_connect() {
                    return Err(RequestError::Unsent(describe(error)));
                }
                let text = describe(error);
                self.core.end(&text);
                return Err(RequestError::Lost(text));
            }
        };
        let status = response.status();
        if status.as_u16() == 202 {
            return Ok(());
        }
        if status.as_u16() == 404 {
            // The server has ended the session (or never knew it): the request was not taken.
            if request_id.is_some() {
                return Err(RequestError::Unsent("Session terminated".into()));
            }
            return Ok(());
        }
        if !status.is_success() {
            let text = status_error(status, &self.url);
            self.core.end(&text);
            return Err(RequestError::Lost(text));
        }
        if initialize
            && let Some(id) = response
                .headers()
                .get(MCP_SESSION_ID)
                .and_then(|v| v.to_str().ok())
        {
            *self.session_id.lock_ignore_poison() = Some(id.to_string());
        }
        let Some(request_id) = request_id else {
            return Ok(());
        };
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if content_type.starts_with(JSON) {
            let bytes = match response.bytes().await {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.core
                        .fail(&request_id, RequestError::Lost(describe(error)));
                    return Ok(());
                }
            };
            match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Array(messages)) => {
                    for message in messages {
                        self.core.deliver(message);
                    }
                }
                Ok(message) => {
                    if initialize {
                        Self::take_version(&self.protocol_version, &message);
                    }
                    self.core.deliver(message);
                }
                Err(error) => self.core.fail(
                    &request_id,
                    RequestError::Invalid(format!("The answer of the server is not JSON: {error}")),
                ),
            }
            return Ok(());
        }
        if content_type.starts_with(EVENT_STREAM) {
            let core = self.core.clone();
            let versions = self.protocol_version.clone();
            let task = zycode_core::panic_scope::spawn(async move {
                let mut stream = response.bytes_stream();
                let mut parser = SseParser::default();
                let mut done = false;
                let handle = |event: SseEvent| {
                    if event.event != "message" || event.data.is_empty() {
                        return false;
                    }
                    let Ok(message) = serde_json::from_str::<Value>(&event.data) else {
                        return false;
                    };
                    let complete = is_answer(&message);
                    if initialize && complete {
                        Self::take_version(&versions, &message);
                    }
                    core.deliver(message);
                    complete
                };
                while let Some(chunk) = stream.next().await {
                    match chunk {
                        Ok(bytes) => {
                            for event in parser.feed(&bytes) {
                                done |= handle(event);
                            }
                            if done {
                                return;
                            }
                        }
                        Err(error) => {
                            core.fail(&request_id, RequestError::Lost(describe(error)));
                            return;
                        }
                    }
                }
                if let Some(event) = parser.finish() {
                    done |= handle(event);
                }
                if !done {
                    core.fail(
                        &request_id,
                        RequestError::Lost(
                            "The server ended its answer stream before the answer.".into(),
                        ),
                    );
                }
            });
            self.streams.lock_ignore_poison().push(task.abort_handle());
            return Ok(());
        }
        self.core.fail(
            &request_id,
            RequestError::Invalid(format!("Unexpected content type: {content_type}")),
        );
        Ok(())
    }

    /// Stop the answer streams, and end the session of the server (`DELETE`) when it has one.
    async fn close(&self) {
        for stream in self.streams.lock_ignore_poison().drain(..) {
            stream.abort();
        }
        if self.session_id.lock_ignore_poison().is_none() {
            return;
        }
        let request = self.client.delete(&self.url).headers(self.headers()).send();
        match tokio::time::timeout(DELETE_WAIT, request).await {
            Ok(Ok(response)) if !matches!(response.status().as_u16(), 200 | 204 | 405) => {
                tracing::warn!(
                    status = response.status().as_u16(),
                    "MCP session termination failed"
                )
            }
            Ok(Err(error)) => {
                tracing::warn!(error = %describe(error), "MCP session termination failed")
            }
            _ => {}
        }
    }
}
