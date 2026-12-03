//! `pi-rust`: the Rust ACP agent of zycode, over stdio.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use zycode_acp::agent::{AGENT_NAME, Agent, resolve_home};
use zycode_acp::config::load_local_env;
use zycode_acp::rpc::{Connection, RpcError};
use zycode_core::StreamFn;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("{AGENT_NAME} {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Some(other) = args.first() {
        eprintln!("{AGENT_NAME}: unknown argument {other} (pi-rust speaks ACP on stdio)");
        std::process::exit(2);
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("PI_RUST_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .init();
    let home = resolve_home();
    // Before the runtime starts its threads: this sets environment variables.
    load_local_env(&home);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime");
    let code = runtime.block_on(serve(home));
    runtime.shutdown_timeout(Duration::from_secs(1));
    std::process::exit(code);
}

async fn serve(home: std::path::PathBuf) -> i32 {
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(line) = rx.recv().await {
            if out.write_all(line.as_bytes()).await.is_err()
                || out.write_all(b"\n").await.is_err()
                || out.flush().await.is_err()
            {
                return;
            }
        }
    });
    let conn = Arc::new(Connection::new(tx));
    let mock = std::env::var("PI_USE_MOCK").as_deref() == Ok("1");
    let stream_fn: Arc<dyn StreamFn> = if mock {
        Arc::new(zycode_llm::MockStream)
    } else {
        Arc::new(zycode_llm::ProviderRouter::default())
    };
    let agent = Arc::new(Agent::new(conn.clone(), home, stream_fn, mock));
    let mut prompts = tokio::task::JoinSet::new();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();

    #[cfg(unix)]
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    #[cfg(unix)]
    let mut hup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();

    loop {
        #[cfg(unix)]
        let stop = async {
            match (term.as_mut(), hup.as_mut()) {
                (Some(t), Some(h)) => tokio::select! { _ = t.recv() => {}, _ = h.recv() => {} },
                _ => std::future::pending().await,
            }
        };
        #[cfg(not(unix))]
        let stop = std::future::pending::<()>();
        let line = tokio::select! {
            line = lines.next_line() => line,
            _ = stop => break,
        };
        let Ok(Some(line)) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                conn.respond(Value::Null, Err(RpcError::parse_error()));
                continue;
            }
        };
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string);
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (method, message.get("id").cloned()) {
            (Some(method), Some(id)) if method == "session/prompt" => {
                // A prompt runs while other requests (and `session/cancel`) are read.
                let agent = agent.clone();
                let conn = conn.clone();
                prompts.spawn(async move {
                    let result = agent.handle_request(&method, params).await;
                    conn.respond(id, result);
                });
            }
            (Some(method), Some(id)) => {
                let result = agent.handle_request(&method, params).await;
                conn.respond(id, result);
            }
            (Some(method), None) => agent.handle_notification(&method, params),
            (None, Some(_)) => conn.take_response(&message),
            (None, None) => {}
        }
        while prompts.try_join_next().is_some() {}
    }

    // The client went away: stop the turns (their `bash` calls kill their process groups),
    // answer what can be answered, and exit 0.
    agent.cancel_all();
    conn.drop_pending();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while prompts.join_next().await.is_some() {}
    })
    .await;
    drop(agent);
    drop(conn);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    0
}
