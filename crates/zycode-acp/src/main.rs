//! `pi-rust`: the Rust ACP agent of zycode, over stdio.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use zycode_acp::agent::{AGENT_NAME, Agent, resolve_home};
use zycode_acp::config::load_local_env;
use zycode_acp::rpc::{Connection, RpcError};
use zycode_acp::service::{btw_request, prompt_request};
use zycode_core::StreamFn;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("{AGENT_NAME} {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    for arg in &args {
        if arg == "--trust-project-extensions" {
            // As in `pi-python`: `PI_TRUST_PROJECT_EXTENSIONS=1` for the agent and the programs
            // that it starts (the overlay of `zycode_core::env`, not `set_var`).
            zycode_core::env::force(zycode_acp::trust::TRUST_ENV, "1");
        } else {
            eprintln!("{AGENT_NAME}: unknown argument {arg} (pi-rust speaks ACP on stdio)");
            std::process::exit(2);
        }
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("PI_RUST_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .init();
    let home = resolve_home();
    load_local_env(&home);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime");
    let code = runtime.block_on(serve(home));
    runtime.shutdown_timeout(Duration::from_secs(1));
    std::process::exit(code);
}

/// The mock model of `PI_USE_MOCK=1`. `PI_TEST_TOOL_CALL` (the JSON of
/// `packages/pi-agent-cli/tests/_tool_agent.py`) makes it call one tool in each turn that has
/// no tool result yet; the tool tests over stdio use it. A value that does not parse is
/// reported and the mock model answers as usual.
fn mock_stream() -> zycode_llm::MockStream {
    let Ok(text) = std::env::var("PI_TEST_TOOL_CALL") else {
        return zycode_llm::MockStream::new();
    };
    match zycode_llm::mock::ScriptedCall::parse(&text) {
        Ok(call) => zycode_llm::MockStream::with_tool_call(call),
        Err(error) => {
            tracing::error!(%error, "PI_TEST_TOOL_CALL is not a tool call; it is not used");
            zycode_llm::MockStream::new()
        }
    }
}

/// The most that the writer puts together for one write to stdout.
const WRITE_BATCH_BYTES: usize = 1 << 20;

async fn serve(home: std::path::PathBuf) -> i32 {
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        let mut buffer = Vec::new();
        while let Some(line) = rx.recv().await {
            // Each write of tokio's stdout is a hand-off to a blocking thread: the lines that
            // are already waiting go out in one write and one flush (a replay of a long chat
            // is thousands of lines). The bytes and their order do not change.
            buffer.clear();
            buffer.extend_from_slice(line.as_bytes());
            buffer.push(b'\n');
            while buffer.len() < WRITE_BATCH_BYTES {
                let Ok(line) = rx.try_recv() else { break };
                buffer.extend_from_slice(line.as_bytes());
                buffer.push(b'\n');
            }
            if out.write_all(&buffer).await.is_err() || out.flush().await.is_err() {
                return;
            }
        }
    });
    let conn = Arc::new(Connection::new(tx));
    let mock = std::env::var("PI_USE_MOCK").as_deref() == Ok("1");
    let stream_fn: Arc<dyn StreamFn> = if mock {
        Arc::new(mock_stream())
    } else {
        Arc::new(zycode_llm::ProviderRouter::default())
    };
    let agent = Arc::new(Agent::new(conn.clone(), home, stream_fn, mock));
    let mut prompts = tokio::task::JoinSet::new();
    let mut input = BufReader::new(tokio::io::stdin());
    let mut raw = Vec::new();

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
        raw.clear();
        let read = tokio::select! {
            read = input.read_until(b'\n', &mut raw) => read,
            _ = stop => break,
        };
        match read {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                tracing::error!(error = %e, "reading stdin failed");
                break;
            }
        }
        // A line that is not UTF-8 is read with U+FFFD, not taken for the end of the input.
        let line = String::from_utf8_lossy(&raw);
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
                // The turn is registered before the next line is read; it runs while other
                // requests (and `session/cancel`) are read.
                let turn = match prompt_request(&params).and_then(|r| agent.start_prompt(&r)) {
                    Ok(turn) => turn,
                    Err(e) => {
                        conn.respond(id, Err(e));
                        continue;
                    }
                };
                let agent = agent.clone();
                let conn = conn.clone();
                prompts.spawn(async move {
                    let result = agent.run_turn(turn).await;
                    conn.respond(
                        id,
                        result.map(|r| serde_json::to_value(r).unwrap_or(Value::Null)),
                    );
                });
            }
            (Some(method), Some(id)) if method == "_pi/session/btw" => {
                // X10: the checks and the slot before the next line is read; the side chat
                // runs while other requests (a prompt, `btw_cancel`) are read.
                let run = match btw_request(&params, |id| agent.session_exists(id))
                    .and_then(|r| agent.start_btw(&r))
                {
                    Ok(run) => run,
                    Err(e) => {
                        conn.respond(id, Err(e));
                        continue;
                    }
                };
                let agent = agent.clone();
                let conn = conn.clone();
                prompts.spawn(async move {
                    let result = agent.run_btw(run).await;
                    conn.respond(id, result.map(|r| r.to_json()));
                });
            }
            (Some(method), Some(id)) if method == "session/set_config_option" => {
                // It can wait for the chat lock (2 s at most); the reader goes on meanwhile, as
                // each request is a task of its own in Python (review finding 29).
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
                // The notices of a session that was just set up go out after its response.
                agent.send_notices();
            }
            (Some(method), None) => agent.handle_notification(&method, params).await,
            (None, Some(_)) => conn.take_response(&message),
            (None, None) => {}
        }
        while let Some(joined) = prompts.try_join_next() {
            if let Err(e) = joined {
                tracing::error!(error = %e, "a prompt task failed");
            }
        }
    }

    // The client went away: stop the turns (their `bash` calls kill their process groups),
    // answer what can be answered, and exit 0.
    agent.cancel_all();
    conn.drop_pending();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while prompts.join_next().await.is_some() {}
    })
    .await;
    // The MCP servers of the sessions: a stdio server is a child process, which would outlive
    // this one (as `asyncio.run` ends the tasks of `pi-mcp`, whose transports end their servers).
    let _ = tokio::time::timeout(Duration::from_secs(10), agent.close_all_mcp()).await;
    drop(agent);
    drop(conn);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    0
}
