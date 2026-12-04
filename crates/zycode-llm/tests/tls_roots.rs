//! The model request over TLS: a fake server whose certificate a test CA signed. The built-in
//! roots refuse it (as they refuse a proxy that re-signs TLS); `SSL_CERT_FILE` or
//! `SSL_CERT_DIR` naming the test CA makes it work, as httpx does for the Python agent.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::StreamExt;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use zycode_core::stream::{LlmContext, StreamOptions};
use zycode_core::{Message, Model, StopReason, StreamFn, UserMessage};
use zycode_llm::OpenAiStream;
use zycode_llm::http::{HttpSettings, ca_from_env, client_from_env};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/tls")
        .join(name)
}

/// An HTTPS server on 127.0.0.1 that answers each connection with one SSE reply.
async fn tls_server() -> String {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(fixture("server.pem"))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let key = PrivateKeyDer::from_pem_file(fixture("server.key")).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "https://127.0.0.1:{}/v1",
        listener.local_addr().unwrap().port()
    );
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                // A client that refuses the certificate ends the handshake here.
                let Ok(mut tls) = acceptor.accept(socket).await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                let start = loop {
                    let n = tls.read(&mut tmp).await.unwrap();
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..start]).to_lowercase();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .map(|v| v.trim().parse().unwrap())
                    .unwrap_or(0);
                while buf.len() < start + len {
                    let n = tls.read(&mut tmp).await.unwrap();
                    buf.extend_from_slice(&tmp[..n]);
                }
                let body = format!(
                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                    json!({"choices": [{"delta": {"content": "over TLS"}}]}),
                    json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
                );
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                tls.write_all(reply.as_bytes()).await.unwrap();
                let _ = tls.shutdown().await;
            });
        }
    });
    url
}

/// One request through `client`; the text of the answer, or the error message.
async fn ask(url: &str, client: reqwest::Client) -> Result<String, String> {
    ask_with_retries(url, client, 0).await
}

async fn ask_with_retries(
    url: &str,
    client: reqwest::Client,
    max_retries: u32,
) -> Result<String, String> {
    let stream_fn = OpenAiStream {
        http: HttpSettings {
            client,
            ..HttpSettings::default()
        },
    };
    let mut model = Model::new("openai", "tls-model");
    model.base_url = Some(url.to_string());
    let ctx = LlmContext {
        system_prompt: None,
        messages: vec![Message::User(UserMessage::text("hi"))],
        tools: vec![],
    };
    let options = StreamOptions {
        api_key: Some("k-test".into()),
        max_retries,
        ..Default::default()
    };
    let mut stream = stream_fn.stream(&model, ctx, options).await;
    let mut last = None;
    while let Some(e) = stream.next().await {
        last = Some(e.partial);
    }
    let m = last.unwrap();
    if m.stop_reason == StopReason::Error {
        return Err(m.error_message.unwrap_or_default());
    }
    Ok(m.content
        .iter()
        .filter_map(|b| b.as_text())
        .collect::<String>())
}

fn env(pairs: &[(&str, String)]) -> impl Fn(&str) -> Option<String> {
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    move |name| {
        pairs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }
}

fn ca_file() -> String {
    fixture("ca.pem").display().to_string()
}

#[tokio::test]
async fn built_in_roots_refuse_an_unknown_issuer_and_say_why() {
    let url = tls_server().await;
    let err = ask(&url, client_from_env(env(&[]))).await.unwrap_err();
    // The cause, not only reqwest's "error sending request".
    assert!(err.contains("UnknownIssuer"), "{err}");
}

#[tokio::test]
async fn an_untrusted_certificate_is_not_retried() {
    // Two retries would wait 1 s and 2 s (HttpSettings::default); a retry cannot fix trust.
    let url = tls_server().await;
    let started = std::time::Instant::now();
    let err = ask_with_retries(&url, client_from_env(env(&[])), 2)
        .await
        .unwrap_err();
    assert!(err.contains("UnknownIssuer"), "{err}");
    assert!(
        started.elapsed() < std::time::Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn ssl_cert_file_names_the_roots() {
    let url = tls_server().await;
    let client = client_from_env(env(&[("SSL_CERT_FILE", ca_file())]));
    assert_eq!(ask(&url, client).await.unwrap(), "over TLS");
}

#[tokio::test]
async fn ssl_cert_dir_names_the_roots() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture("ca.pem"), dir.path().join("test-ca.pem")).unwrap();
    std::fs::write(dir.path().join("README"), "not a certificate").unwrap();
    let url = tls_server().await;
    let client = client_from_env(env(&[("SSL_CERT_DIR", dir.path().display().to_string())]));
    assert_eq!(ask(&url, client).await.unwrap(), "over TLS");
}

#[test]
fn file_wins_over_dir_and_empty_or_bad_values_mean_built_in_roots() {
    let empty = tempfile::tempdir().unwrap();
    // httpx: SSL_CERT_FILE first, SSL_CERT_DIR only when the file is unset.
    let both = ca_from_env(env(&[
        ("SSL_CERT_FILE", ca_file()),
        ("SSL_CERT_DIR", empty.path().display().to_string()),
    ]));
    assert_eq!(both.map(|c| c.len()), Some(1));
    // An empty value counts as unset.
    assert!(ca_from_env(env(&[("SSL_CERT_FILE", String::new())])).is_none());
    // A missing file, or a folder with no certificate: the built-in roots, not none at all.
    let missing = empty.path().join("missing.pem").display().to_string();
    assert!(ca_from_env(env(&[("SSL_CERT_FILE", missing)])).is_none());
    assert!(ca_from_env(env(&[("SSL_CERT_DIR", empty.path().display().to_string())])).is_none());
}
