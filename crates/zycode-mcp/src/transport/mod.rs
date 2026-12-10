//! Opening a connection to an MCP server: a child process (stdio) or a URL (Streamable HTTP,
//! SSE). `transport.py`.

pub mod http;
pub mod sse;
pub mod stdio;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::errors::RequestError;
use crate::jsonrpc::{Core, Transport as Wire};
use crate::redact::split_url;
use crate::server::{ClientMcpServer, Transport};
use crate::settings::MAX_LOG_BYTES;

/// Open the transport of `server`. `log` is the file that gets the stderr of a stdio server.
pub async fn open(
    server: &ClientMcpServer,
    core: Arc<Core>,
    cwd: Option<&Path>,
    log: Option<std::fs::File>,
) -> Result<Arc<dyn Wire>, RequestError> {
    match server.transport {
        Transport::Stdio => Ok(Arc::new(stdio::Stdio::spawn(server, core, cwd, log)?)),
        Transport::Http => Ok(Arc::new(http::StreamableHttp::new(server, core)?)),
        Transport::Sse => Ok(Arc::new(sse::Sse::connect(server, core).await?)),
    }
}

/// The file name of the command of a stdio server, without its folder or arguments.
pub fn executable_name(server: &ClientMcpServer) -> String {
    // `PurePosixPath(...).name`: empty and `.` segments do not count.
    let command = server.command.replace('\\', "/");
    command
        .split('/')
        .rfind(|part| !part.is_empty() && *part != ".")
        .map(str::to_string)
        .unwrap_or_else(|| server.command.clone())
}

/// The host of the URL of a remote server (no port, path, query or credentials).
pub fn host_name(server: &ClientMcpServer) -> String {
    split_url(&server.url)
        .and_then(|p| p.hostname())
        .unwrap_or_else(|| "?".into())
}

/// Whether `url` names this machine (`localhost`, `127.0.0.1`, `::1`).
pub fn is_loopback(url: &str) -> bool {
    let Some(host) = split_url(url).and_then(|p| p.hostname()) else {
        return false;
    };
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// `stdio (npx)` or `http (example.com)`: all that may be shown of how a server runs.
pub fn describe_transport(server: &ClientMcpServer) -> String {
    match server.transport {
        Transport::Stdio => format!("stdio ({})", executable_name(server)),
        other => format!("{} ({})", other.as_str(), host_name(server)),
    }
}

/// A file name for the log of the server `name`: safe, and the same name gives the same one.
pub fn log_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    let mut safe = if cleaned.is_empty() {
        "server".to_string()
    } else {
        cleaned
    };
    if safe != name {
        safe.push('-');
        safe.push_str(&hex::encode(Sha256::digest(name.as_bytes()))[..6]);
    }
    safe
}

/// Open the file that gets the stderr of a stdio server, and its path.
///
/// A talkative server must not write into the stderr of this process: the client reads it, and
/// a full pipe stops the agent. The file is appended to (two sessions can run the same server)
/// and started over when it has grown large: `<home>/logs/mcp/<name>.log`. Without a usable
/// file the output is dropped.
pub fn open_server_log(home: &Path, name: &str) -> (Option<std::fs::File>, Option<PathBuf>) {
    use std::io::Write as _;
    let path = home
        .join("logs")
        .join("mcp")
        .join(format!("{}.log", log_stem(name)));
    let opened = (|| -> std::io::Result<std::fs::File> {
        std::fs::create_dir_all(path.parent().unwrap_or(home))?;
        let too_big = std::fs::metadata(&path)
            .map(|m| m.len() > MAX_LOG_BYTES)
            .unwrap_or(false);
        let mut options = std::fs::OpenOptions::new();
        if too_big {
            options.write(true).create(true).truncate(true);
        } else {
            options.append(true).create(true);
        }
        options.open(&path)
    })();
    let Ok(mut file) = opened else {
        return (None, None);
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // A server may print what it was given.
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let _ = writeln!(
        file,
        "--- {} start ---",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    );
    let _ = file.flush();
    (Some(file), Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_may_be_shown() {
        let s = ClientMcpServer::stdio("s", r"C:\Program Files\nodejs\npx.cmd", &["-y", "secret"]);
        assert_eq!(describe_transport(&s), "stdio (npx.cmd)");
        assert_eq!(
            describe_transport(&ClientMcpServer::stdio("s", "/usr/bin/uvx", &[])),
            "stdio (uvx)"
        );
        let h = ClientMcpServer::remote(
            "s",
            Transport::Http,
            "https://user:pw@mcp.example.com:8443/p?k=v",
        );
        assert_eq!(describe_transport(&h), "http (mcp.example.com)");
        assert_eq!(
            describe_transport(&ClientMcpServer::remote("s", Transport::Sse, "http://[bad")),
            "sse (?)"
        );
    }

    #[test]
    fn loopback() {
        for url in [
            "http://localhost:1/x",
            "http://127.0.0.1/",
            "http://[::1]:8/",
            "http://a.localhost/",
            "http://127.3.4.5/",
        ] {
            assert!(is_loopback(url), "{url}");
        }
        for url in [
            "http://example.com/",
            "http://10.0.0.1/",
            "nonsense",
            "http://[bad",
        ] {
            assert!(!is_loopback(url), "{url}");
        }
    }

    #[test]
    fn log_stems() {
        assert_eq!(log_stem("context7"), "context7");
        assert_eq!(log_stem("my-server_1.0"), "my-server_1.0");
        let stem = log_stem("../../etc/passwd");
        assert!(!stem.contains('/') && !stem.contains('\\'));
        assert_eq!(stem, log_stem("../../etc/passwd"));
        assert_ne!(stem, log_stem("../../etc/passwd2"));
        assert_ne!(log_stem("a b"), log_stem("a/b"));
        assert!(!log_stem("").is_empty());
    }

    #[test]
    fn the_log_is_appended_to_and_started_over_when_large() {
        let home = tempfile::tempdir().unwrap();
        let (file, path) = open_server_log(home.path(), "context7");
        drop(file);
        let path = path.unwrap();
        assert_eq!(
            path,
            home.path().join("logs").join("mcp").join("context7.log")
        );
        let (file, _) = open_server_log(home.path(), "context7");
        drop(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(" start ---").count(), 2);
        std::fs::write(&path, vec![b'x'; (MAX_LOG_BYTES + 1) as usize]).unwrap();
        let (file, _) = open_server_log(home.path(), "context7");
        drop(file);
        assert!(std::fs::metadata(&path).unwrap().len() < 100);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
