//! The PDD Kit environment bridge (`[pdd_kit]`; P1a of
//! `docs/specs/2026-12-20-pdd-kit-integration-research.md`).
//!
//! PDD Kit's skills need its environment in every shell: the pinned Verus first on `PATH`, its
//! Z3 in `VERUS_Z3_PATH`, and the `pdd-kit` command. Agents with a session-start hook load it
//! there; an agent without one makes the model load it inline before each command
//! (`eval "$(pdd-kit tool env)"`), which Auto asks about every time. With `[pdd_kit] enabled`,
//! the session runs `pdd-kit tool env --shell sh` itself, in its own folder, and adds the
//! result to every `bash` call of that session only ([`zycode_tools::SessionEnv`]): the
//! process environment does not change, so two sessions of one daemon never see each other's.
//!
//! The output is never run by a shell. Only two kinds of lines are read, as PDD Kit's
//! `formatSessionEnvironment` writes them, only the names it writes, and only paths outside
//! the project, because they go first on `PATH`. Any other line drops the whole output.
//!
//! After a `bash` call that installs or checks a backend (`pdd-kit tool <backend> install`,
//! `pdd-kit tool <backend> ready`, `pdd-kit update`), the session loads the environment again
//! and says so in that call's result. The system prompt is not built again for it.
//!
//! `[pdd_kit] mcp` (on by default) also gives the session `pdd-kit mcp`, PDD Kit's MCP server of
//! `ast_grep` and `pdd_status`, and `[pdd_kit] pldb` (off by default) the remote paper search
//! that the `pl-research` skill names ([`mcp_servers`]). They join the servers the client passed,
//! so every client gets them, `zypi` too; a server of the same name that the client passed wins.

use std::path::{Path, PathBuf};
use std::time::Duration;

use zycode_tools::SessionEnv;

use zycode_mcp::{ClientMcpServer, Transport};

use crate::config::PddKitConfig;

/// The name of PDD Kit's own MCP server: the model sees its tools as `mcp__pdd-kit__<tool>`.
pub const MCP_SERVER: &str = "pdd-kit";
/// The tool name of `ast_grep` for the model.
pub const AST_GREP_TOOL: &str = "mcp__pdd-kit__ast_grep";
/// The name of the remote paper search (`pldbServer` of PDD Kit's `session.ts`).
pub const PLDB_SERVER: &str = "pldb";
/// Where it is (`pldbServer.url`): read-only, with no sign-in. The words of a search go there.
pub const PLDB_URL: &str = "https://pldb.kirancodes.me/mcp";

/// The names `pdd-kit tool env` writes (`sessionEnvironment` of PDD Kit's `session.ts`, and the
/// Rust that it can pin, `archivedRust` of `account.ts`), besides `PATH`.
const ALLOWED_NAMES: [&str; 5] = [
    "VERUS_Z3_PATH",
    "PDD_KIT_LSC_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "RUSTUP_AUTO_INSTALL",
];

/// The names whose value is a path, which must be absolute and outside the project.
const PATH_NAMES: [&str; 3] = ["VERUS_Z3_PATH", "PDD_KIT_LSC_HOME", "RUSTUP_HOME"];

/// What the session knows of PDD Kit's environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PddStatus {
    /// Loaded, and the pinned Verus is the first folder on `PATH`.
    VerusReady,
    /// Loaded, but no pinned Verus is installed yet (`tool env` names no Verus folder).
    VerusNotInstalled,
}

/// The result of one load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub env: SessionEnv,
    pub status: PddStatus,
}

/// Runs `pdd-kit tool env --shell sh` in `cwd` and reads its lines. `Err` says why nothing was
/// loaded, in one sentence for the user.
pub async fn load(config: &PddKitConfig, cwd: &Path) -> Result<Loaded, String> {
    if cfg!(windows) {
        return Err(
            "The PDD Kit bridge ([pdd_kit] in agent.toml) does not run on Windows yet, so this session has no PDD Kit environment."
                .into(),
        );
    }
    let command = PathBuf::from(zycode_safety::expanduser(&config.command));
    let output = run_tool_env(&command, cwd, config.timeout_seconds).await?;
    let project = real_or_same(cwd);
    let env = parse_env_lines(&output, &project)?;
    let status = verus_status(&env);
    Ok(Loaded { env, status })
}

async fn run_tool_env(command: &Path, cwd: &Path, timeout_seconds: f64) -> Result<String, String> {
    let shown = command.display();
    if !command.is_file() {
        return Err(format!(
            "The PDD Kit bridge found no program at {shown}, so this session has no PDD Kit environment."
        ));
    }
    let mut cmd = tokio::process::Command::new(command);
    cmd.args(["tool", "env", "--shell", "sh"])
        .current_dir(cwd)
        .envs(zycode_core::env::child_pairs())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    // Its own process group, so a stop reaches what it started too.
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd.spawn().map_err(|e| {
        format!("The PDD Kit bridge could not start {shown} ({e}), so this session has no PDD Kit environment.")
    })?;
    let killer = zycode_tools::process::ProcessTreeKiller::new(&child);
    let waited = tokio::time::timeout(
        Duration::from_secs_f64(timeout_seconds),
        child.wait_with_output(),
    )
    .await;
    let output = match waited {
        Err(_) => {
            killer.kill();
            return Err(format!(
                "pdd-kit tool env did not finish in {} seconds, so this session has no PDD Kit environment.",
                timeout_seconds as i64
            ));
        }
        Ok(Err(e)) => {
            return Err(format!(
                "pdd-kit tool env failed ({e}), so this session has no PDD Kit environment."
            ));
        }
        Ok(Ok(output)) => output,
    };
    if !output.status.success() {
        return Err(format!(
            "pdd-kit tool env ended with {}, so this session has no PDD Kit environment.",
            output.status
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| {
        "pdd-kit tool env printed text that is not UTF-8, so this session has no PDD Kit environment."
            .to_string()
    })
}

/// Reads the `export` lines of `pdd-kit tool env --shell sh`. Every line must be one of:
///
/// - `export PATH='<folder>':'<folder>':"$PATH"`
/// - `export <NAME>='<value>'`, with `NAME` one of [`ALLOWED_NAMES`]
///
/// where a quoted word is sh single quoting, a quote inside written `'\''`. Each folder, and
/// each value that is a path, must be absolute and outside `project`. Empty output is an empty
/// environment.
pub fn parse_env_lines(text: &str, project: &Path) -> Result<SessionEnv, String> {
    let mut env = SessionEnv::default();
    let refuse = |why: &str| {
        Err(format!(
            "pdd-kit tool env printed {why}, so the PDD Kit bridge loaded nothing for this session."
        ))
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some(rest) = line.strip_prefix("export ") else {
            return refuse("a line that is not an export line");
        };
        let Some((name, value)) = rest.split_once('=') else {
            return refuse("an export line with no value");
        };
        if name == "PATH" {
            if !env.path_prepend.is_empty() {
                return refuse("two PATH lines");
            }
            let Some(folders) = read_path_value(value) else {
                return refuse("a PATH line in a form the bridge does not read");
            };
            for folder in &folders {
                if folder.contains(':') || !usable_path(folder, project) {
                    return refuse("a PATH folder that is not absolute or is inside the project");
                }
            }
            env.path_prepend = folders;
        } else if ALLOWED_NAMES.contains(&name) {
            let Some((word, end)) = read_sh_word(value) else {
                return refuse("a value in a form the bridge does not read");
            };
            if end != value.len() {
                return refuse("a value in a form the bridge does not read");
            }
            if !value_ok(name, &word, project) {
                return refuse("a value that the bridge does not take");
            }
            if env.vars.iter().any(|(n, _)| n == name) {
                return refuse("a name twice");
            }
            env.vars.push((name.to_string(), word));
        } else {
            return refuse("a name that the bridge does not take");
        }
    }
    Ok(env)
}

/// `'<folder>':'<folder>':"$PATH"`: the folders, in order.
fn read_path_value(value: &str) -> Option<Vec<String>> {
    let mut folders = Vec::new();
    let mut rest = value;
    loop {
        let (word, end) = read_sh_word(rest)?;
        folders.push(word);
        rest = rest[end..].strip_prefix(':')?;
        if rest == "\"$PATH\"" {
            return Some(folders);
        }
    }
}

/// One sh word made of single-quoted parts and `\'`, from the start of `text`: the word and
/// the byte where it ends. `None` when `text` does not start with one.
fn read_sh_word(text: &str) -> Option<(String, usize)> {
    let mut word = String::new();
    let mut i = 0;
    let mut parts = 0;
    loop {
        let rest = &text[i..];
        if let Some(inner) = rest.strip_prefix('\'') {
            let close = inner.find('\'')?;
            word.push_str(&inner[..close]);
            i += close + 2;
        } else if rest.starts_with("\\'") {
            word.push('\'');
            i += 2;
        } else {
            break;
        }
        parts += 1;
    }
    (parts > 0).then_some((word, i))
}

fn value_ok(name: &str, value: &str, project: &Path) -> bool {
    if value.is_empty() || value.chars().any(char::is_control) {
        return false;
    }
    if PATH_NAMES.contains(&name) {
        return usable_path(value, project);
    }
    match name {
        "RUSTUP_TOOLCHAIN" => value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')),
        "RUSTUP_AUTO_INSTALL" => value == "0" || value == "1",
        _ => false,
    }
}

/// An absolute path with no control character, outside `project` once links are followed (a
/// path that does not exist yet is taken as written).
fn usable_path(value: &str, project: &Path) -> bool {
    let path = Path::new(value);
    if !path.is_absolute() || value.chars().any(char::is_control) {
        return false;
    }
    !real_or_same(path).starts_with(project)
}

fn real_or_same(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Ready when the first folder on `PATH` holds `verus` and `cargo-verus` (the check of
/// PDD Kit's `pdd-setup` skill): `tool env` puts a Verus folder first only after it found the
/// pinned release there.
fn verus_status(env: &SessionEnv) -> PddStatus {
    let ready = env.path_prepend.first().is_some_and(|first| {
        let first = Path::new(first);
        first.join("verus").is_file() && first.join("cargo-verus").is_file()
    });
    if ready {
        PddStatus::VerusReady
    } else {
        PddStatus::VerusNotInstalled
    }
}

/// The text the system prompt ends with while the bridge has loaded the environment. The same
/// words are in `pi-python`.
pub fn prompt_block(status: &PddStatus, ast_grep: bool) -> String {
    let verus = match status {
        PddStatus::VerusReady => "The pinned Verus is ready: it is first on PATH.",
        PddStatus::VerusNotInstalled => "The pinned Verus is not installed yet.",
    };
    format!(
        "PDD Kit environment: zycode loaded `pdd-kit tool env` for this session, and every `bash` call gets it.\n\
         {verus}\n\
         Do not load the environment yourself: no `eval` and no `pdd-kit tool env` in a command.\n\
         Run `cargo-verus` and `verus` by name; do not compute the pinned folder from PATH.\n\
         After `pdd-kit tool <backend> install` or `ready`, zycode loads the environment again and says so in that call's result.\n\
         For a request to verify or prove code, start with the `pdd-kit-manual` skill.{}",
        if ast_grep { AST_GREP_LINE } else { "" }
    )
}

/// The line of the prompt block when the session has `pdd-kit mcp`: the skills say `ast_grep`,
/// and the model sees the tool under its MCP name.
const AST_GREP_LINE: &str = "\nThe tool that PDD Kit's skills call `ast_grep` is `mcp__pdd-kit__ast_grep` here; use it for structural code search before text search.";

/// The MCP servers that `[pdd_kit]` adds to those of the client (`from_client`), in this order:
/// `pdd-kit mcp` with `mcp`, then pldb with `pldb`. None while the bridge is off, none on
/// Windows (where the bridge does not run either), and no `pdd-kit mcp` when there is no
/// program at `command` (the bridge already says so). A server whose name the client already
/// passed is not added: the client's is used. `pdd-kit mcp` starts in the session's folder, as
/// every stdio server does, so `ast_grep` resolves a relative path from there.
pub fn mcp_servers(config: &PddKitConfig, from_client: &[ClientMcpServer]) -> Vec<ClientMcpServer> {
    if !config.enabled || cfg!(windows) {
        return Vec::new();
    }
    let taken = |name: &str| from_client.iter().any(|s| s.name == name);
    let mut servers = Vec::new();
    let command = zycode_safety::expanduser(&config.command);
    if config.mcp && !taken(MCP_SERVER) && Path::new(&command).is_file() {
        servers.push(ClientMcpServer::stdio(MCP_SERVER, &command, &["mcp"]));
    }
    if config.pldb && !taken(PLDB_SERVER) {
        servers.push(ClientMcpServer::remote(
            PLDB_SERVER,
            Transport::Http,
            PLDB_URL,
        ));
    }
    servers
}

/// Whether the session has PDD Kit's `ast_grep`, from the servers it was given.
pub fn serves_ast_grep(servers: &[ClientMcpServer]) -> bool {
    servers.iter().any(|s| s.name == MCP_SERVER)
}

/// The line added to the result of a call that reloaded the environment.
pub fn reload_line(outcome: &Result<Loaded, String>) -> String {
    match outcome {
        Ok(loaded) => match loaded.status {
            PddStatus::VerusReady => "PDD Kit environment reloaded for this session: the pinned Verus is ready (first on PATH).".into(),
            PddStatus::VerusNotInstalled => "PDD Kit environment reloaded for this session: the pinned Verus is not installed yet.".into(),
        },
        Err(why) => format!("PDD Kit environment was not reloaded: {why} The session keeps the environment it had."),
    }
}

/// Whether a `bash` command installs or checks a PDD Kit backend, so the environment can have
/// changed: `pdd-kit tool <backend> install`, `pdd-kit tool <backend> ready` or `pdd-kit update`,
/// with `pdd-kit` by name or by a path that ends in it.
pub fn wants_reload(command: &str) -> bool {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .map(|w| w.trim_matches(|c| c == '"' || c == '\''))
        .collect();
    words.iter().enumerate().any(|(i, word)| {
        let is_pdd_kit = *word == "pdd-kit" || word.ends_with("/pdd-kit");
        if !is_pdd_kit {
            return false;
        }
        match words.get(i + 1) {
            Some(&"update") => true,
            Some(&"tool") => matches!(words.get(i + 3), Some(&"install") | Some(&"ready")),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> PathBuf {
        PathBuf::from("/work/project")
    }

    /// [`load`], tried again when the fake program was "busy": a test that runs at the same
    /// time can fork while this one still has the script open for writing, and an `exec` of
    /// the script then fails with ETXTBSY until that child has started its own program.
    #[cfg(unix)]
    async fn load_in_test(config: &PddKitConfig, cwd: &Path) -> Result<Loaded, String> {
        for _ in 0..20 {
            match load(config, cwd).await {
                Err(why) if why.contains("os error 26") => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                other => return other,
            }
        }
        load(config, cwd).await
    }

    /// The output of `pdd-kit tool env --shell sh` on the owner's Mac (2026-12-22, PDD Kit
    /// 0.0.14), with the home folder renamed.
    #[cfg(unix)]
    const REAL: &str = "export PATH='/Users/me/.pdd-kit/tools/verus/0.2026.11.29.f823b28/.verus/verus-arm64-macos':'/Users/me/.pdd-kit/app/packages/core/bin':\"$PATH\"\n\
                        export VERUS_Z3_PATH='/Users/me/.pdd-kit/tools/verus/0.2026.11.29.f823b28/.verus/verus-arm64-macos/z3'\n";

    /// Unix paths: `tool env --shell sh` prints them only there, and the bridge does not run on
    /// Windows ([`load`] refuses), where `/Users/…` is not an absolute path.
    #[cfg(unix)]
    #[test]
    fn the_real_output_is_read() {
        let env = parse_env_lines(REAL, &project()).unwrap();
        assert_eq!(
            env.path_prepend,
            vec![
                "/Users/me/.pdd-kit/tools/verus/0.2026.11.29.f823b28/.verus/verus-arm64-macos",
                "/Users/me/.pdd-kit/app/packages/core/bin",
            ]
        );
        assert_eq!(
            env.vars,
            vec![(
                "VERUS_Z3_PATH".to_string(),
                "/Users/me/.pdd-kit/tools/verus/0.2026.11.29.f823b28/.verus/verus-arm64-macos/z3"
                    .to_string()
            )]
        );
    }

    /// Unix paths: `tool env --shell sh` prints them only there, and the bridge does not run on
    /// Windows ([`load`] refuses), where `/Users/…` is not an absolute path.
    #[cfg(unix)]
    #[test]
    fn quotes_and_spaces_in_a_folder_are_kept() {
        let text = "export PATH='/opt/my tools/it'\\''s':\"$PATH\"\n";
        let env = parse_env_lines(text, &project()).unwrap();
        assert_eq!(env.path_prepend, vec!["/opt/my tools/it's"]);
    }

    #[test]
    fn empty_output_is_an_empty_environment() {
        assert!(parse_env_lines("", &project()).unwrap().is_empty());
        assert!(parse_env_lines("\n\n", &project()).unwrap().is_empty());
    }

    /// Unix paths: `tool env --shell sh` prints them only there, and the bridge does not run on
    /// Windows ([`load`] refuses), where `/Users/…` is not an absolute path.
    #[cfg(unix)]
    #[test]
    fn the_rust_that_pdd_kit_pins_is_taken() {
        let text = "export RUSTUP_HOME='/home/me/.pdd-kit/tools/rust/1.100.0/rustup'\n\
                    export RUSTUP_TOOLCHAIN='1.100.0-aarch64-apple-darwin'\n\
                    export RUSTUP_AUTO_INSTALL='0'\n";
        let env = parse_env_lines(text, &project()).unwrap();
        assert_eq!(env.vars.len(), 3);
    }

    /// Unix paths: `tool env --shell sh` prints them only there, and the bridge does not run on
    /// Windows ([`load`] refuses), where `/Users/…` is not an absolute path.
    #[cfg(unix)]
    #[test]
    fn anything_else_drops_the_whole_output() {
        for bad in [
            // A name it does not take.
            "export LD_PRELOAD='/tmp/x.so'\n",
            // Not an export line.
            "echo hi\n",
            // A command substitution.
            "export PATH=\"$(curl x)\":\"$PATH\"\n",
            // A relative folder.
            "export PATH='bin':\"$PATH\"\n",
            // A folder inside the project.
            "export PATH='/work/project/bin':\"$PATH\"\n",
            // A folder with the separator in it.
            "export PATH='/a:/b':\"$PATH\"\n",
            // The PATH line does not keep the old PATH.
            "export PATH='/opt/a'\n",
            // A value that is not one word.
            "export VERUS_Z3_PATH='/opt/z3' extra\n",
            // A path value inside the project.
            "export VERUS_Z3_PATH='/work/project/z3'\n",
            // A toolchain name that is not one.
            "export RUSTUP_TOOLCHAIN='stable; rm -rf /'\n",
            // A name twice.
            "export VERUS_Z3_PATH='/opt/z3'\nexport VERUS_Z3_PATH='/opt/z4'\n",
        ] {
            let good = "export PATH='/opt/verus':\"$PATH\"\n";
            let text = format!("{good}{bad}");
            assert!(
                parse_env_lines(&text, &project()).is_err(),
                "should refuse: {bad}"
            );
        }
    }

    #[test]
    fn a_reload_follows_installs_and_checks_only() {
        for yes in [
            "pdd-kit tool verus install",
            "\"$HOME/.local/bin/pdd-kit\" tool verus install",
            "/Users/me/.local/bin/pdd-kit tool lean ready && echo ok",
            "cd x; pdd-kit update",
        ] {
            assert!(wants_reload(yes), "{yes}");
        }
        for no in [
            "pdd-kit tool verus knowledge src/lib.rs",
            "pdd-kit tool env",
            "cargo-verus verus verify",
            "echo pdd-kit tool verus install-notes",
            "pdd-kit-other tool verus install",
        ] {
            assert!(!wants_reload(no), "{no}");
        }
    }

    #[test]
    fn verus_is_ready_only_when_the_first_folder_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let verus = dir.path().join("verus-bundle");
        std::fs::create_dir(&verus).unwrap();
        let mut env = SessionEnv {
            path_prepend: vec![verus.to_string_lossy().into_owned()],
            vars: Vec::new(),
        };
        assert_eq!(verus_status(&env), PddStatus::VerusNotInstalled);
        std::fs::write(verus.join("verus"), "").unwrap();
        std::fs::write(verus.join("cargo-verus"), "").unwrap();
        assert_eq!(verus_status(&env), PddStatus::VerusReady);
        env.path_prepend.insert(0, "/opt/pdd-kit/bin".into());
        assert_eq!(verus_status(&env), PddStatus::VerusNotInstalled);
    }

    #[test]
    fn the_prompt_block_names_the_state() {
        assert!(prompt_block(&PddStatus::VerusReady, false).contains("The pinned Verus is ready"));
        assert!(
            prompt_block(&PddStatus::VerusNotInstalled, false)
                .contains("The pinned Verus is not installed yet.")
        );
        assert!(
            prompt_block(&PddStatus::VerusReady, false)
                .contains("start with the `pdd-kit-manual` skill")
        );
        assert!(!prompt_block(&PddStatus::VerusReady, false).contains("ast_grep"));
    }

    /// The whole block with `ast_grep`, word for word: `test_pdd_kit.py` holds the same text,
    /// so the two engines say the same thing.
    #[test]
    fn the_prompt_block_with_ast_grep_is_the_python_text() {
        assert_eq!(
            prompt_block(&PddStatus::VerusReady, true),
            "PDD Kit environment: zycode loaded `pdd-kit tool env` for this session, and every `bash` call gets it.\n\
             The pinned Verus is ready: it is first on PATH.\n\
             Do not load the environment yourself: no `eval` and no `pdd-kit tool env` in a command.\n\
             Run `cargo-verus` and `verus` by name; do not compute the pinned folder from PATH.\n\
             After `pdd-kit tool <backend> install` or `ready`, zycode loads the environment again and says so in that call's result.\n\
             For a request to verify or prove code, start with the `pdd-kit-manual` skill.\n\
             The tool that PDD Kit's skills call `ast_grep` is `mcp__pdd-kit__ast_grep` here; use it for structural code search before text search."
        );
        assert!(prompt_block(&PddStatus::VerusReady, true).contains(AST_GREP_TOOL));
    }

    #[cfg(unix)]
    fn pdd_config(command: &str) -> PddKitConfig {
        PddKitConfig {
            enabled: true,
            command: command.into(),
            ..PddKitConfig::default()
        }
    }

    /// `[pdd_kit]` adds `pdd-kit mcp` (and pldb when asked) after the client's servers, unless
    /// the client passed a server of that name, the bridge is off or there is no program.
    #[cfg(unix)]
    #[test]
    fn the_session_gets_pdd_kit_mcp_and_pldb_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("pdd-kit");
        std::fs::write(&program, "").unwrap();
        let program = program.to_str().unwrap();
        let names = |servers: &[ClientMcpServer]| -> Vec<String> {
            servers.iter().map(|s| s.name.clone()).collect()
        };

        let added = mcp_servers(&pdd_config(program), &[]);
        assert_eq!(names(&added), ["pdd-kit"]);
        assert_eq!(added[0].transport, Transport::Stdio);
        assert_eq!(
            (added[0].command.as_str(), added[0].args.as_slice()),
            (program, &["mcp".to_string()][..])
        );
        assert!(serves_ast_grep(&added));

        let with_pldb = PddKitConfig {
            pldb: true,
            ..pdd_config(program)
        };
        let added = mcp_servers(&with_pldb, &[]);
        assert_eq!(names(&added), ["pdd-kit", "pldb"]);
        assert_eq!(
            (added[1].transport, added[1].url.as_str()),
            (Transport::Http, PLDB_URL)
        );

        // The client's servers of the same names win.
        let theirs = [
            ClientMcpServer::stdio("pdd-kit", "/their/pdd-kit", &["mcp"]),
            ClientMcpServer::remote("pldb", Transport::Http, "https://example.invalid/mcp"),
        ];
        assert!(mcp_servers(&with_pldb, &theirs).is_empty());
        assert!(
            mcp_servers(&with_pldb, &theirs[..1])
                .iter()
                .all(|s| s.name == "pldb")
        );

        // Off, `mcp = false`, or no program: no `pdd-kit mcp`.
        let off = PddKitConfig {
            enabled: false,
            pldb: true,
            ..pdd_config(program)
        };
        assert!(mcp_servers(&off, &[]).is_empty());
        let no_mcp = PddKitConfig {
            mcp: false,
            ..pdd_config(program)
        };
        assert!(mcp_servers(&no_mcp, &[]).is_empty());
        let missing = dir.path().join("nothing").to_str().unwrap().to_string();
        assert!(mcp_servers(&pdd_config(&missing), &[]).is_empty());
        assert!(!serves_ast_grep(&[]));
    }

    /// A fake `pdd-kit` prints fixed lines; the bridge reads them, and a failing one leaves a
    /// sentence for the user.
    #[cfg(unix)]
    #[tokio::test]
    async fn load_runs_the_program_in_the_session_folder() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let tools = dir.path().join("tools");
        std::fs::create_dir(&tools).unwrap();
        let fake = dir.path().join("pdd-kit");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\n[ \"$*\" = \"tool env --shell sh\" ] || exit 9\n[ \"$(pwd -P)\" = \"{}\" ] || exit 8\necho \"export PATH='{}':\\\"\\$PATH\\\"\"\n",
                dunce::canonicalize(&project).unwrap().display(),
                tools.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = PddKitConfig {
            enabled: true,
            command: fake.to_string_lossy().into_owned(),
            timeout_seconds: 10.0,
            ..PddKitConfig::default()
        };
        let loaded = load_in_test(&config, &project).await.unwrap();
        assert_eq!(
            loaded.env.path_prepend,
            vec![tools.to_string_lossy().into_owned()]
        );
        assert_eq!(loaded.status, PddStatus::VerusNotInstalled);

        std::fs::write(&fake, "#!/bin/sh\nexit 3\n").unwrap();
        let why = load_in_test(&config, &project).await.unwrap_err();
        assert!(why.contains("pdd-kit tool env ended with"), "{why}");

        let missing = PddKitConfig {
            command: dir.path().join("nothing").to_string_lossy().into_owned(),
            ..config.clone()
        };
        let why = load(&missing, &project).await.unwrap_err();
        assert!(why.contains("found no program"), "{why}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_program_is_stopped() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("pdd-kit");
        let pid_file = dir.path().join("sleep.pid");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nsleep 30 &\necho $! > '{}'\nwait\n",
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = PddKitConfig {
            enabled: true,
            command: fake.to_string_lossy().into_owned(),
            timeout_seconds: 1.0,
            ..PddKitConfig::default()
        };
        let started = std::time::Instant::now();
        let why = load_in_test(&config, dir.path()).await.unwrap_err();
        assert!(why.contains("did not finish in 1 seconds"), "{why}");
        assert!(started.elapsed() < Duration::from_secs(10));
        // What it started is stopped too.
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        // A process that ended and that nobody waited for (a zombie) counts as stopped.
        let ps = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid.trim()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&ps.stdout).trim().to_string();
        assert!(
            state.is_empty() || state.starts_with('Z'),
            "the sleep still runs: {state}"
        );
    }
}
