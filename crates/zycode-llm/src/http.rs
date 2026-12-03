//! The part of a streaming request that every provider shares: send, retry before the
//! first byte, and read the response as server-sent events (`langchain_stream.py` retry rules).

use std::time::Duration;

use futures::StreamExt;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;
use zycode_core::AssistantMessageEvent;
use zycode_core::stream::PartialBuilder;

use crate::sse::SseDecoder;

/// Timeouts, rate limits, server errors, Anthropic "overloaded" (529).
pub const RETRYABLE_STATUS: [u16; 7] = [408, 429, 500, 502, 503, 504, 529];

pub const ABORTED: &str = "Operation aborted";

#[derive(Clone)]
pub struct HttpSettings {
    pub client: reqwest::Client,
    pub retry_base_delay: Duration,
    pub retry_max_delay: Duration,
}

impl Default for HttpSettings {
    fn default() -> Self {
        Self {
            client: reqwest::Client::new(),
            retry_base_delay: Duration::from_secs(1),
            retry_max_delay: Duration::from_secs(30),
        }
    }
}

/// Sends the events the builder made since the last call.
pub fn send_all(b: &mut PartialBuilder, tx: &UnboundedSender<AssistantMessageEvent>) {
    for event in b.drain() {
        let _ = tx.send(event);
    }
}

pub enum Outcome {
    Response(reqwest::Response),
    /// The stream already ended (failed or aborted); the builder holds the end event.
    Ended,
}

fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    let value = response.headers().get("retry-after")?.to_str().ok()?;
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(Duration::from_secs_f64)
}

/// POST `body` with `headers`; retry a retryable failure up to `max_retries` times. On a final
/// failure or a cancel, the builder gets its end event and `Ended` comes back.
#[allow(clippy::too_many_arguments)]
pub async fn post(
    http: &HttpSettings,
    url: &str,
    headers: &[(&str, String)],
    body: &Value,
    max_retries: u32,
    signal: &CancellationToken,
    b: &mut PartialBuilder,
    tx: &UnboundedSender<AssistantMessageEvent>,
) -> Outcome {
    let mut attempt = 0u32;
    loop {
        let mut request = http.client.post(url).json(body);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let sent = tokio::select! {
            _ = signal.cancelled() => {
                b.fail(true, ABORTED);
                send_all(b, tx);
                return Outcome::Ended;
            }
            r = request.send() => r,
        };
        let (message, retryable, server_wait) = match sent {
            Ok(response) if response.status().is_success() => return Outcome::Response(response),
            Ok(response) => {
                let status = response.status().as_u16();
                let wait = retry_after(&response);
                let text = response.text().await.unwrap_or_default();
                let text: String = text.chars().take(2000).collect();
                (
                    format!("HTTP {status}: {}", text.trim()),
                    RETRYABLE_STATUS.contains(&status),
                    wait,
                )
            }
            Err(e) => (format!("Request failed: {e}"), true, None),
        };
        if !retryable || attempt >= max_retries {
            b.fail(false, message);
            send_all(b, tx);
            return Outcome::Ended;
        }
        let delay = server_wait
            .unwrap_or_else(|| http.retry_base_delay * 2u32.saturating_pow(attempt))
            .min(http.retry_max_delay);
        attempt += 1;
        tracing::debug!(%message, attempt, "retrying the model request");
        tokio::select! {
            _ = signal.cancelled() => {
                b.fail(true, ABORTED);
                send_all(b, tx);
                return Outcome::Ended;
            }
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

/// Read the response as SSE and give each `data:` payload, parsed, to `on_event`. `on_event`
/// returns `false` to stop. A cancel, a broken stream or a payload with `error` ends the
/// builder with a failure; then `false` comes back.
pub async fn read_sse(
    response: reqwest::Response,
    signal: &CancellationToken,
    b: &mut PartialBuilder,
    tx: &UnboundedSender<AssistantMessageEvent>,
    mut on_event: impl FnMut(&mut PartialBuilder, &Value) -> bool,
) -> bool {
    let mut bytes = response.bytes_stream();
    let mut decoder = SseDecoder::default();
    loop {
        let next = tokio::select! {
            _ = signal.cancelled() => {
                b.fail(true, ABORTED);
                send_all(b, tx);
                return false;
            }
            n = bytes.next() => n,
        };
        let (payloads, last) = match next {
            Some(Ok(chunk)) => (decoder.feed(&chunk), false),
            Some(Err(e)) => {
                b.fail(false, format!("Stream failed: {e}"));
                send_all(b, tx);
                return false;
            }
            None => (decoder.finish().into_iter().collect(), true),
        };
        for payload in payloads {
            if payload.trim() == "[DONE]" {
                return true;
            }
            let Ok(event) = serde_json::from_str::<Value>(&payload) else {
                tracing::debug!("skipping a chunk that is not JSON");
                continue;
            };
            if let Some(err) = event.get("error").filter(|e| !e.is_null()) {
                let message = err
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| err.to_string());
                b.fail(false, message);
                send_all(b, tx);
                return false;
            }
            let go_on = on_event(b, &event);
            send_all(b, tx);
            if !go_on {
                return true;
            }
        }
        if last {
            return true;
        }
    }
}

/// The receiving end of a provider's event channel, as an `AssistantStream`.
pub fn receiver_stream<T: Send + 'static>(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<T>,
) -> impl futures::Stream<Item = T> + Send {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx))
}
