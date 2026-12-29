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
            client: client_from_env(zycode_core::env::var),
            retry_base_delay: Duration::from_secs(1),
            retry_max_delay: Duration::from_secs(30),
        }
    }
}

/// The root certificates that `SSL_CERT_FILE`, else `SSL_CERT_DIR`, names, as httpx reads
/// them for the Python agent (`trust_env`; an empty value counts as unset). `None`: neither is
/// set, so the built-in roots (`webpki-roots`, the Mozilla set that certifi also ships) apply.
///
/// A proxy that re-signs TLS (a company proxy, a cloud sandbox) works only with this. A file
/// that cannot be read, or holds no certificate, is skipped with a warning; httpx stops there
/// instead (plan §6).
pub fn ca_from_env(get: impl Fn(&str) -> Option<String>) -> Option<Vec<reqwest::Certificate>> {
    let set = |name: &str| get(name).filter(|v| !v.is_empty());
    let files: Vec<std::path::PathBuf> = if let Some(file) = set("SSL_CERT_FILE") {
        vec![file.into()]
    } else {
        let dir = set("SSL_CERT_DIR")?;
        let mut files: Vec<_> = match std::fs::read_dir(&dir) {
            Ok(entries) => entries.flatten().map(|e| e.path()).collect(),
            Err(e) => {
                tracing::warn!(%dir, error = %e, "SSL_CERT_DIR cannot be read; using the built-in roots");
                return None;
            }
        };
        files.sort();
        files
    };
    let mut certs = Vec::new();
    for file in &files {
        if !file.is_file() {
            continue;
        }
        let bundle = std::fs::read(file)
            .map_err(|e| e.to_string())
            .and_then(|pem| reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| e.to_string()));
        match bundle {
            Ok(found) => certs.extend(found),
            Err(e) => tracing::warn!(file = %file.display(), error = %e, "skipping a CA file"),
        }
    }
    if certs.is_empty() {
        tracing::warn!(
            "SSL_CERT_FILE / SSL_CERT_DIR hold no certificate; using the built-in roots"
        );
        return None;
    }
    Some(certs)
}

/// An HTTP client that trusts the roots of [`ca_from_env`] (instead of the built-in ones, as
/// httpx does) and follows `HTTPS_PROXY` / `NO_PROXY` (reqwest's default).
pub fn client_from_env(get: impl Fn(&str) -> Option<String>) -> reqwest::Client {
    let mut builder = reqwest::Client::builder();
    if let Some(certs) = ca_from_env(get) {
        builder = builder.tls_built_in_root_certs(false);
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder.build().unwrap_or_else(|e| {
        tracing::warn!(error = %error_chain(&e), "HTTP client setup failed; using the defaults");
        reqwest::Client::new()
    })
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
    parse_retry_after(response.headers().get("retry-after")?.to_str().ok()?)
}

/// A `Retry-After` value in seconds. A date or a negative or broken value gives `None`.
pub fn parse_retry_after(value: &str) -> Option<Duration> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        // `from_secs_f64` panics above about 1.8e19 s; the caller clamps to the max delay.
        .map(|s| Duration::try_from_secs_f64(s).unwrap_or(Duration::MAX))
}

/// How much of an error body is read: the message keeps 2000 characters of it.
const ERROR_BODY_LIMIT: usize = 8 * 1024;

/// The start of an error body, at most [`ERROR_BODY_LIMIT`] bytes. `None`: a cancel came
/// first. The client has no timeout, so the cancel is the only way out of a stalled body.
async fn error_body(response: reqwest::Response, signal: &CancellationToken) -> Option<String> {
    let mut bytes = response.bytes_stream();
    let mut body = Vec::new();
    loop {
        let next = tokio::select! {
            biased;
            _ = signal.cancelled() => return None,
            n = bytes.next() => n,
        };
        match next {
            Some(Ok(chunk)) => {
                body.extend_from_slice(&chunk);
                if body.len() >= ERROR_BODY_LIMIT {
                    body.truncate(ERROR_BODY_LIMIT);
                    break;
                }
            }
            Some(Err(_)) | None => break,
        }
    }
    Some(String::from_utf8_lossy(&body).into_owned())
}

/// `text` for a log line: every `http://` or `https://` URL in it loses its user name, its
/// password, its query and its fragment, which can hold a key (`?key=...`, `user:key@host`).
/// The scheme, the host and the path stay, so the line still says which endpoint failed.
pub fn text_for_log(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = find_url(rest) {
        out.push_str(&rest[..at]);
        let url = &rest[at..];
        let end = url
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '<' | '>'))
            .unwrap_or(url.len());
        out.push_str(&url_for_log(&url[..end]));
        rest = &url[end..];
    }
    out.push_str(rest);
    out
}

fn find_url(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    [lower.find("https://"), lower.find("http://")]
        .into_iter()
        .flatten()
        .min()
}

/// One URL for a log line, as [`text_for_log`] writes it.
pub fn url_for_log(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let (scheme, rest) = url.split_at(scheme_end + 3);
    let rest = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let host_end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(host_end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{scheme}{host}{path}")
}

/// `error` and each of its sources, joined with ": ". reqwest's own text ("error sending
/// request for url ...") leaves out the cause (a refused connection, an unknown TLS issuer).
pub fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let part = cause.to_string();
        if !text.contains(&part) {
            text.push_str(": ");
            text.push_str(&part);
        }
        source = cause.source();
    }
    text
}

/// Whether a failed send may work on a second try. A bad request (`is_builder`) and a server
/// certificate that this machine does not trust never do, so they fail at once instead of
/// after the retry waits. `pi-python` retries every connection error (plan §6).
pub fn send_error_is_retryable(error: &reqwest::Error, chain: &str) -> bool {
    if error.is_builder() {
        return false;
    }
    let chain = chain.to_ascii_lowercase();
    !(chain.contains("invalid peer certificate") || chain.contains("certificate verify failed"))
}

/// POST `body` with `headers`; retry a retryable failure up to `max_retries` times. On a final
/// failure or a cancel, the builder gets its end event and `Ended` comes back.
#[allow(
    clippy::too_many_arguments,
    reason = "the parts of one HTTP call, with its retries and its cancel"
)]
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
    let never = |_: u16, _: &str| false;
    match post_with(http, url, headers, body, max_retries, signal, b, tx, &never).await {
        Ok(outcome) => outcome,
        Err(_) => unreachable!("`never` refuses nothing"),
    }
}

/// [`post`], and an answer that `refused` takes (status, body) is handed back as `Err` with
/// its message: the builder is not ended, so the caller can change the request and send it
/// again (`langchain_stream.py` asks again without `reasoning_content`).
#[allow(
    clippy::too_many_arguments,
    reason = "the parts of one HTTP call, with its retries and its cancel"
)]
pub async fn post_with(
    http: &HttpSettings,
    url: &str,
    headers: &[(&str, String)],
    body: &Value,
    max_retries: u32,
    signal: &CancellationToken,
    b: &mut PartialBuilder,
    tx: &UnboundedSender<AssistantMessageEvent>,
    refused: &(dyn Fn(u16, &str) -> bool + Sync),
) -> Result<Outcome, String> {
    let mut attempt = 0u32;
    loop {
        // A cancelled run sends no request (the loop asks for one more answer after a cancel).
        if signal.is_cancelled() {
            b.fail(true, ABORTED);
            send_all(b, tx);
            return Ok(Outcome::Ended);
        }
        let mut request = http.client.post(url).json(body);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let sent = tokio::select! {
            biased;
            _ = signal.cancelled() => {
                b.fail(true, ABORTED);
                send_all(b, tx);
                return Ok(Outcome::Ended);
            }
            r = request.send() => r,
        };
        let (message, retryable, server_wait) = match sent {
            Ok(response) if response.status().is_success() => {
                return Ok(Outcome::Response(response));
            }
            Ok(response) => {
                let status = response.status().as_u16();
                let wait = retry_after(&response);
                let Some(text) = error_body(response, signal).await else {
                    b.fail(true, ABORTED);
                    send_all(b, tx);
                    return Ok(Outcome::Ended);
                };
                let text: String = text.chars().take(2000).collect();
                if refused(status, &text) {
                    return Err(format!("HTTP {status}: {}", text.trim()));
                }
                (
                    format!("HTTP {status}: {}", text.trim()),
                    RETRYABLE_STATUS.contains(&status),
                    wait,
                )
            }
            Err(e) => {
                let text = error_chain(&e);
                let retryable = send_error_is_retryable(&e, &text);
                (format!("Request failed: {text}"), retryable, None)
            }
        };
        if !retryable || attempt >= max_retries {
            b.fail(false, message);
            send_all(b, tx);
            return Ok(Outcome::Ended);
        }
        let delay = server_wait
            .unwrap_or_else(|| http.retry_base_delay * 2u32.saturating_pow(attempt))
            .min(http.retry_max_delay);
        attempt += 1;
        tracing::debug!(message = %text_for_log(&message), attempt, "retrying the model request");
        tokio::select! {
            biased;
            _ = signal.cancelled() => {
                b.fail(true, ABORTED);
                send_all(b, tx);
                return Ok(Outcome::Ended);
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
    on_event: impl FnMut(&mut PartialBuilder, &Value) -> bool,
) -> bool {
    let never = |_: u16, _: &str| false;
    read_sse_with(response, signal, b, tx, on_event, &never)
        .await
        .unwrap_or(false)
}

/// [`read_sse`], and an error that is the first payload goes to `refused` with its `code`, as the
/// status of [`post_with`] does: a server can start its answer (HTTP 200) before it knows that
/// the provider behind it refuses the request. `Err`: `refused` took it, and the builder is not
/// ended.
pub async fn read_sse_with(
    response: reqwest::Response,
    signal: &CancellationToken,
    b: &mut PartialBuilder,
    tx: &UnboundedSender<AssistantMessageEvent>,
    mut on_event: impl FnMut(&mut PartialBuilder, &Value) -> bool,
    refused: &(dyn Fn(u16, &str) -> bool + Sync),
) -> Result<bool, String> {
    let mut first = true;
    let mut bytes = response.bytes_stream();
    let mut decoder = SseDecoder::default();
    loop {
        let next = tokio::select! {
            biased;
            _ = signal.cancelled() => {
                b.fail(true, ABORTED);
                send_all(b, tx);
                return Ok(false);
            }
            n = bytes.next() => n,
        };
        let (payloads, last) = match next {
            Some(Ok(chunk)) => (decoder.feed(&chunk), false),
            Some(Err(e)) => {
                b.fail(false, format!("Stream failed: {e}"));
                send_all(b, tx);
                return Ok(false);
            }
            None => (decoder.finish().into_iter().collect(), true),
        };
        for payload in payloads {
            if payload.trim() == "[DONE]" {
                return Ok(true);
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
                let code = err.get("code").and_then(Value::as_u64);
                if first
                    && refused(
                        code.and_then(|c| u16::try_from(c).ok()).unwrap_or(0),
                        &err.to_string(),
                    )
                {
                    return Err(message);
                }
                b.fail(false, message);
                send_all(b, tx);
                return Ok(false);
            }
            first = false;
            let go_on = on_event(b, &event);
            send_all(b, tx);
            if !go_on {
                return Ok(true);
            }
        }
        if last {
            return Ok(true);
        }
    }
}

/// The receiving end of a provider's event channel, as an `AssistantStream`.
pub fn receiver_stream<T: Send + 'static>(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<T>,
) -> impl futures::Stream<Item = T> + Send {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx))
}
