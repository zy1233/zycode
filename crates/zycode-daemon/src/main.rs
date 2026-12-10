//! Standalone `zycode-daemon` executable entrypoint (RM-2 independent OS process).

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use zycode_daemon::engine::Engine;
use zycode_daemon::lifecycle::LifecycleError;
use zycode_daemon::{DaemonConfig, DaemonError, DaemonServer};

/// Exit code returned when another `zycode-daemon` already holds `daemon.lock` (RM-2).
const EXIT_ALREADY_RUNNING: u8 = 0;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let mut cfg = DaemonConfig::default();
    let mut idle_timeout_overridden = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--home" => {
                if let Some(val) = args.next() {
                    cfg.home = Some(PathBuf::from(val));
                }
            }
            "--ws-port" => {
                if let Some(val) = args.next()
                    && let Ok(port) = val.parse::<u16>()
                {
                    cfg.ws_port = port;
                }
            }
            "--idle-timeout-secs" => {
                if let Some(val) = args.next()
                    && let Ok(secs) = val.parse::<u64>()
                {
                    idle_timeout_overridden = true;
                    cfg.idle_timeout = if secs == 0 {
                        None
                    } else {
                        Some(Duration::from_secs(secs))
                    };
                }
            }
            "--ahp" => {
                cfg.ahp.get_or_insert_with(Default::default);
            }
            "--ahp-port" => {
                if let Some(val) = args.next()
                    && let Ok(port) = val.parse::<u16>()
                {
                    cfg.ahp.get_or_insert_with(Default::default).port = port;
                }
            }
            "--ahp-origin" => {
                if let Some(val) = args.next() {
                    cfg.ahp
                        .get_or_insert_with(Default::default)
                        .extra_origins
                        .push(val);
                }
            }
            "--mock-engine" => {
                cfg.use_mock_engine = true;
            }
            "--pi-use-mock" => {
                // Both agents read it: every model is the mock one, with no network.
                for worker in [&mut cfg.python_worker, &mut cfg.rust_worker] {
                    worker
                        .extra_env
                        .push(("PI_USE_MOCK".to_owned(), "1".to_owned()));
                }
            }
            "--python-bin" => {
                if let Some(val) = args.next() {
                    cfg.python_worker.program = val;
                    cfg.python_worker.args = vec!["-m".to_owned(), "pi_agent_cli".to_owned()];
                }
            }
            "--engine" => {
                let val = args.next().unwrap_or_default();
                match Engine::parse(&val) {
                    Some(engine) => cfg.default_engine = engine,
                    None => {
                        eprintln!("zycode-daemon: --engine must be python or rust, not {val:?}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            "--rust-bin" => {
                if let Some(val) = args.next() {
                    cfg.rust_worker.program = val;
                    cfg.rust_worker.args = Vec::new();
                }
            }
            "--version" | "-V" => {
                println!("zycode-daemon {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {}
        }
    }

    if !idle_timeout_overridden
        && let Some(resolved) = zycode_protocol::resolve_home(cfg.home.as_deref())
        && let Some(secs) = zycode_protocol::read_daemon_idle_timeout_secs(&resolved.write_path)
    {
        cfg.idle_timeout = if secs == 0 {
            None
        } else {
            Some(Duration::from_secs(secs))
        };
    }

    zycode_daemon::lifecycle::enrich_gui_path_once();
    let reaped = zycode_daemon::lifecycle::reap_stale_socket_dirs();
    if reaped > 0 {
        tracing::info!(reaped, "cleaned up stale zycode-daemon socket directories");
    }

    match DaemonServer::start(cfg).await {
        Ok(server) => {
            tracing::info!(
                epoch = %server.discovery().daemon_epoch,
                ipc = %server.discovery().ipc_endpoint,
                ws_port = server.discovery().ws_port,
                ahp_port = ?server.discovery().ahp_port,
                "zycode-daemon listening"
            );
            let st = server.state();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                st.request_shutdown();
            });
            server.run_until_shutdown().await;
            ExitCode::SUCCESS
        }
        Err(DaemonError::Lifecycle(LifecycleError::AlreadyRunning(lock_path))) => {
            tracing::info!(lock = %lock_path.display(), "another zycode-daemon already owns lock; exiting cleanly");
            ExitCode::from(EXIT_ALREADY_RUNNING)
        }
        Err(err) => {
            eprintln!("zycode-daemon failed to start: {err}");
            ExitCode::FAILURE
        }
    }
}
