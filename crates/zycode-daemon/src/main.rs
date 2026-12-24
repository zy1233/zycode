//! Standalone `zycode-daemon` executable entrypoint (RM-2 independent OS process).

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use zycode_daemon::engine::Engine;
use zycode_daemon::lifecycle::LifecycleError;
use zycode_daemon::{DaemonConfig, DaemonError, DaemonServer};

/// Exit code returned when another `zycode-daemon` already holds `daemon.lock` (RM-2).
const EXIT_ALREADY_RUNNING: u8 = 0;

const HELP_TEXT: &str = "\
zycode-daemon — Standalone zycode daemon process

USAGE:
    zycode-daemon [OPTIONS]

OPTIONS:
    --home <PATH>               Override the zycode home directory
    --ws-port <PORT>            Port for the localhost WebSocket listener
    --idle-timeout-secs <SECS>  Shut down after SECS seconds idle (0 disables)
    --ahp                       Enable the AHP HTTP/WebSocket endpoint
    --ahp-port <PORT>           Port for the AHP endpoint
    --ahp-origin <ORIGIN>       Allow an extra Origin header on AHP WebSocket
    --mock-engine               Use the built-in mock engine instead of a worker
    --pi-use-mock               Pass PI_USE_MOCK=1 to spawned agent workers
    --python-bin <PATH>         Path to Python executable for the Python worker
    --engine <python|rust>      Default worker engine
    --rust-bin <PATH>           Path to pi-rust executable for the Rust worker
    -V, --version               Print version information and exit
    -h, --help                  Print this help message and exit";

/// Close the console window when no other process uses it. The task that `zycode daemon
/// install-service` makes gets such a window, and the daemon would stop when the user closes it. A
/// daemon that a person starts in a terminal shares the console with the shell, and keeps it.
#[cfg(windows)]
fn close_own_console() {
    use windows_sys::Win32::System::Console::{
        FreeConsole, GetConsoleMode, GetConsoleProcessList, GetStdHandle, STD_ERROR_HANDLE,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };
    let mut processes = [0_u32; 2];
    let mut mode = 0;
    // SAFETY: the list has room for the two ids that its length says, and `mode` lives for the
    // calls. No other thread uses the standard handles yet: the daemon has not started.
    unsafe {
        if GetConsoleProcessList(processes.as_mut_ptr(), 2) != 1 {
            return;
        }
        for std in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // A handle of the closed console could later name something else. A file or a pipe that
            // the caller gave stays.
            if GetConsoleMode(GetStdHandle(std), &raw mut mode) != 0 {
                SetStdHandle(std, std::ptr::null_mut());
            }
        }
        FreeConsole();
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let mut cfg = DaemonConfig::default();
    let mut idle_timeout_overridden = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{HELP_TEXT}");
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                println!("zycode-daemon {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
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
            other => {
                eprintln!("zycode-daemon: unknown argument {other:?} (run with --help)");
                return ExitCode::FAILURE;
            }
        }
    }

    #[cfg(windows)]
    close_own_console();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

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
