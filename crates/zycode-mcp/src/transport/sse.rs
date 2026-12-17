//! The old SSE transport (`sse_client` of the MCP SDK): one GET stream brings the messages of
//! the server; its first event, `endpoint`, says where to POST the messages of the client.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use futures::StreamExt as _;
use reqwest::header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE};
use serde_json::Value;

use super::http::{client, describe, status_error};
use crate::errors::RequestError;
use crate::jsonrpc::{CONNECTION_CLOSED, Core, Transport};
use crate::server::ClientMcpServer;

/// One event of a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// `message` when the stream names none.
    pub event: String,
    pub data: String,
}

/// Bytes in, events out (`event:` and `data:`; `id:`, `retry:` and comments are not used).
#[derive(Default)]
pub struct SseParser {
    buffer: Vec<u8>,
    event: String,
    data: Vec<String>,
}

impl SseParser {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(pos) = self.buffer.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw[..raw.len() - 1]).into_owned();
            let line = line.strip_suffix('\r').unwrap_or(&line);
            if line.is_empty() {
                if !self.data.is_empty() || !self.event.is_empty() {
                    events.push(SseEvent {
                        event: if self.event.is_empty() {
                            "message".into()
                        } else {
                            std::mem::take(&mut self.event)
                        },
                        data: std::mem::take(&mut self.data).join("\n"),
                    });
                }
                self.event.clear();
                continue;
            }
            let (field, value) = match line.split_once(':') {
                Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
                None => (line, ""),
            };
            match field {
                "event" => self.event = value.to_string(),
                "data" => self.data.push(value.to_string()),
                _ => {}
            }
        }
        events
    }

    /// The event that the stream ended without a blank line after.
    pub fn finish(&mut self) -> Option<SseEvent> {
        let rest = std::mem::take(&mut self.buffer);
        let mut events = self.feed(&rest);
        events.extend(self.feed(b"\n\n"));
        events.pop()
    }
}

pub struct Sse {
    client: reqwest::Client,
    endpoint: String,
    core: Arc<Core>,
    reader: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Sse {
    /// Open the stream and wait for the `endpoint` event.
    pub async fn connect(server: &ClientMcpServer, core: Arc<Core>) -> Result<Self, RequestError> {
        // The limits of `langchain-mcp-adapters` for SSE: 5 s to connect, 5 minutes to read.
        let client = client(server, Duration::from_secs(5))?;
        let response = client
            .get(&server.url)
            .header(ACCEPT, "text/event-stream")
            .header(CACHE_CONTROL, "no-store")
            .send()
            .await
            .map_err(|e| RequestError::Unsent(describe(e)))?;
        if !response.status().is_success() {
            return Err(RequestError::Unsent(status_error(
                response.status(),
                &server.url,
            )));
        }
        let base = url::Url::parse(&server.url).map_err(|e| RequestError::Unsent(e.to_string()))?;
        let mut stream = response.bytes_stream();
        let mut parser = SseParser::default();
        let mut early: Vec<SseEvent> = Vec::new();
        let endpoint = 'found: loop {
            let Some(chunk) = stream.next().await else {
                return Err(RequestError::Unsent(CONNECTION_CLOSED.into()));
            };
            let bytes = chunk.map_err(|e| RequestError::Unsent(describe(e)))?;
            let mut events = parser.feed(&bytes).into_iter();
            while let Some(event) = events.next() {
                if event.event == "endpoint" {
                    let joined = base
                        .join(&event.data)
                        .map_err(|e| RequestError::Unsent(e.to_string()))?;
                    if joined.origin() != base.origin() {
                        return Err(RequestError::Unsent(format!(
                            "Endpoint origin does not match connection origin: {joined}"
                        )));
                    }
                    early.extend(events);
                    break 'found joined.to_string();
                }
                early.push(event);
            }
        };
        let reader_core = core.clone();
        let reader = zycode_core::panic_scope::spawn(async move {
            let handle = |event: SseEvent| match event.event.as_str() {
                "message" if !event.data.is_empty() => {
                    match serde_json::from_str::<Value>(&event.data) {
                        Ok(message) => reader_core.deliver(message),
                        Err(error) => {
                            tracing::debug!(%error, "an MCP server sent a message that is not JSON")
                        }
                    }
                }
                "message" => {}
                other => tracing::warn!(event = %other, "Unknown SSE event"),
            };
            for event in early {
                handle(event);
            }
            let mut reason = CONNECTION_CLOSED.to_string();
            while let Some(chunk) = stream.next().await {
                match chunk {
                    Ok(bytes) => parser.feed(&bytes).into_iter().for_each(&handle),
                    Err(error) => {
                        reason = describe(error);
                        break;
                    }
                }
            }
            reader_core.end(&reason);
        });
        Ok(Self {
            client,
            endpoint,
            core,
            reader: Mutex::new(Some(reader)),
        })
    }
}

#[async_trait]
impl Transport for Sse {
    async fn send(&self, message: Value) -> Result<(), RequestError> {
        let body = serde_json::to_vec(&message).unwrap_or_default();
        let response = match self
            .client
            .post(&self.endpoint)
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) if error.is_connect() => {
                return Err(RequestError::Unsent(describe(error)));
            }
            Err(error) => {
                let text = describe(error);
                self.core.end(&text);
                return Err(RequestError::Lost(text));
            }
        };
        if !response.status().is_success() {
            let text = status_error(response.status(), &self.endpoint);
            self.core.end(&text);
            return Err(RequestError::Lost(text));
        }
        Ok(())
    }

    async fn close(&self) {
        let reader = self.reader.lock_ignore_poison().take();
        if let Some(reader) = reader {
            reader.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_with_names_across_chunks() {
        let mut p = SseParser::default();
        assert!(
            p.feed(b"event: endpoint\r\ndata: /messages?session_id=1")
                .is_empty()
        );
        assert_eq!(
            p.feed(b"\r\n\r\ndata: {\"a\":1}\n\n: comment\n\n"),
            [
                SseEvent {
                    event: "endpoint".into(),
                    data: "/messages?session_id=1".into()
                },
                SseEvent {
                    event: "message".into(),
                    data: "{\"a\":1}".into()
                },
            ]
        );
        assert!(p.feed(b"data: x").is_empty());
        assert_eq!(
            p.finish(),
            Some(SseEvent {
                event: "message".into(),
                data: "x".into()
            })
        );
    }
}
