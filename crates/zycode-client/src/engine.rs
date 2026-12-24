//! The engine that an app of the daemon asks for in its session requests.
//!
//! The daemon has one default engine for every client (`python`). The desktop app runs its
//! sessions on `pi-rust` (the owner, 2026-12-24), so it names the engine in each request, and
//! the default of the other clients stays as it is.

use std::path::Path;

use zycode_protocol::HandshakeResponse;
use zycode_protocol::home::read_agent_engine;

/// The environment variable that chooses the engine, as for `zypi`.
pub const ENGINE_ENV: &str = "ZYCODE_ENGINE";

const RUST: &str = "rust";
const PYTHON: &str = "python";

/// What a session request of the app says in `engine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEngine {
    pub name: String,
    /// The app wants `rust`, and the daemon found no `pi-rust` program: the session runs on
    /// `python`. It happens with a daemon that another program started, such as the one in the
    /// VS Code extension.
    pub rust_missing: bool,
}

/// The engine the app wants: `ZYCODE_ENGINE`, else `[agent].engine` of `agent.toml`, else
/// `rust`. A value that is not `rust` or `python` is an error, so a typo does not start the
/// other engine.
pub fn app_engine(env: Option<&str>, config: Option<&str>) -> Result<&'static str, String> {
    let named = [
        (env, ENGINE_ENV),
        (config, "engine in [agent] of agent.toml"),
    ];
    for (value, place) in named {
        let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
            continue;
        };
        return match raw.to_ascii_lowercase().as_str() {
            RUST => Ok(RUST),
            PYTHON => Ok(PYTHON),
            _ => Err(format!(
                "{place} is {raw:?}, which is not an engine: use \"rust\" or \"python\""
            )),
        };
    }
    Ok(RUST)
}

/// The engine for a new or reopened session of the app in the daemon of `handshake`. A daemon
/// in mock mode keeps the mock.
pub fn session_engine(handshake: &HandshakeResponse, home: &Path) -> Result<SessionEngine, String> {
    let env = std::env::var(ENGINE_ENV).ok();
    choose(
        handshake,
        env.as_deref(),
        read_agent_engine(home).as_deref(),
    )
}

fn choose(
    handshake: &HandshakeResponse,
    env: Option<&str>,
    config: Option<&str>,
) -> Result<SessionEngine, String> {
    if handshake.engine_default == "mock" {
        return Ok(SessionEngine {
            name: "mock".to_owned(),
            rust_missing: false,
        });
    }
    let wanted = app_engine(env, config)?;
    let rust_missing = wanted == RUST && !handshake.rust_available;
    Ok(SessionEngine {
        name: if rust_missing { PYTHON } else { wanted }.to_owned(),
        rust_missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daemon(engine_default: &str, rust_available: bool) -> HandshakeResponse {
        serde_json::from_value(serde_json::json!({
            "daemon_epoch": "e", "daemon_version": "1", "protocol_version": "1",
            "compatible": true, "engine_default": engine_default, "rust_available": rust_available,
        }))
        .unwrap()
    }

    #[test]
    fn the_app_runs_on_rust_unless_the_user_names_an_engine() {
        assert_eq!(app_engine(None, None), Ok("rust"));
        assert_eq!(app_engine(None, Some("python")), Ok("python"));
        assert_eq!(app_engine(Some("rust"), Some("python")), Ok("rust"));
        assert_eq!(app_engine(Some(" "), Some("Python")), Ok("python"));
        let error = app_engine(None, Some("pyhton")).unwrap_err();
        assert!(
            error.contains("agent.toml") && error.contains("pyhton"),
            "{error}"
        );
    }

    #[test]
    fn a_daemon_with_no_pi_rust_runs_the_session_on_python() {
        let engine = |h: &HandshakeResponse, config| choose(h, None, config).unwrap();
        let chosen = engine(&daemon("python", true), None);
        assert_eq!((chosen.name.as_str(), chosen.rust_missing), ("rust", false));
        let chosen = engine(&daemon("python", false), None);
        assert_eq!(
            (chosen.name.as_str(), chosen.rust_missing),
            ("python", true)
        );
        let chosen = engine(&daemon("python", false), Some("python"));
        assert_eq!(
            (chosen.name.as_str(), chosen.rust_missing),
            ("python", false)
        );
        // A daemon in mock mode, also with a wrong name in agent.toml.
        assert_eq!(engine(&daemon("mock", false), Some("x")).name, "mock");
    }

    #[test]
    fn a_handshake_of_an_older_daemon_says_no_pi_rust() {
        let old: HandshakeResponse = serde_json::from_value(serde_json::json!({
            "daemon_epoch": "e", "daemon_version": "1.10.0", "protocol_version": "1",
            "compatible": true, "engine_default": "python",
        }))
        .unwrap();
        assert!(!old.rust_available);
    }

    #[test]
    fn the_engine_of_agent_toml_is_read() {
        let home = tempfile::TempDir::new().unwrap();
        assert_eq!(read_agent_engine(home.path()), None);
        std::fs::write(
            home.path().join("agent.toml"),
            "[agent]\nengine = \"python\"\n",
        )
        .unwrap();
        assert_eq!(read_agent_engine(home.path()).as_deref(), Some("python"));
    }
}
