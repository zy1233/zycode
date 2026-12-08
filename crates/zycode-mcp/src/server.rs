//! The MCP servers that a client passes, as plain data (`ClientMcpServer`, `client_mcp.py`).
//!
//! ACP lets a client hand an agent MCP servers in `session/new`, `session/load` and
//! `session/resume`. A server's `env`, `headers`, `args` and `url` routinely hold tokens. Nothing
//! here logs them: a record skipped for being malformed is named, and that is all.

use serde_json::Value;
use zycode_safety::pytext;

/// How a server is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Stdio,
    Http,
    Sse,
}

impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

/// One server that the client passed. Its `Debug` shows the name and the transport only: the
/// other fields can hold tokens, so printing a whole record in a log is safe.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientMcpServer {
    pub name: String,
    pub transport: Transport,
    /// stdio
    pub command: String,
    /// stdio
    pub args: Vec<String>,
    /// stdio
    pub env: Vec<(String, String)>,
    /// http, sse
    pub url: String,
    /// http, sse
    pub headers: Vec<(String, String)>,
}

impl std::fmt::Debug for ClientMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientMcpServer")
            .field("name", &self.name)
            .field("transport", &self.transport)
            .finish_non_exhaustive()
    }
}

impl ClientMcpServer {
    pub fn stdio(name: &str, command: &str, args: &[&str]) -> Self {
        Self {
            name: name.into(),
            transport: Transport::Stdio,
            command: command.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: Vec::new(),
            url: String::new(),
            headers: Vec::new(),
        }
    }

    pub fn remote(name: &str, transport: Transport, url: &str) -> Self {
        Self {
            name: name.into(),
            transport,
            command: String::new(),
            args: Vec::new(),
            env: Vec::new(),
            url: url.into(),
            headers: Vec::new(),
        }
    }
}

/// Turn what the client passed (`mcpServers`) into records.
///
/// Names are made usable: a missing or blank name becomes `server-<position>`, and a name that
/// an earlier server has already gets `-2`, `-3` ... so a name identifies one server in a
/// session. A server that cannot be used (a stdio server with no command, a remote one with no
/// URL, a type this code does not know) is skipped with a warning that names it.
pub fn client_mcp_servers(servers: Option<&Value>) -> Vec<ClientMcpServer> {
    let mut records: Vec<ClientMcpServer> = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    let items = servers
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (index, server) in items.iter().enumerate() {
        let position = index + 1;
        let cleaned = clean_name(server.get("name"));
        let base = if cleaned.is_empty() {
            format!("server-{position}")
        } else {
            cleaned
        };
        let name = unique_name(&base, &taken);
        let Some(record) = convert(server, &name) else {
            continue;
        };
        taken.push(name);
        records.push(record);
    }
    records
}

fn convert(server: &Value, name: &str) -> Option<ClientMcpServer> {
    let kind = server.get("type").filter(|v| !v.is_null());
    let kind_str = kind.and_then(Value::as_str);
    if matches!(kind_str, Some("http") | Some("sse")) {
        let url = server
            .get("url")
            .and_then(Value::as_str)
            .map(pytext::strip)
            .unwrap_or("");
        if url.is_empty() {
            tracing::warn!(server = %name, "Skipping the MCP server the client passed: it has no URL");
            return None;
        }
        let transport = if kind_str == Some("http") {
            Transport::Http
        } else {
            Transport::Sse
        };
        return Some(ClientMcpServer {
            url: url.to_string(),
            headers: pairs(server.get("headers")),
            ..ClientMcpServer::remote(name, transport, "")
        });
    }
    let stdio_kind = kind.is_none() || kind_str == Some("stdio");
    let command = server
        .get("command")
        .and_then(Value::as_str)
        .map(pytext::strip)
        .unwrap_or("");
    if stdio_kind && !command.is_empty() {
        let args = server
            .get("args")
            .and_then(Value::as_array)
            .map(|items| items.iter().map(py_str).collect())
            .unwrap_or_default();
        return Some(ClientMcpServer {
            name: name.to_string(),
            transport: Transport::Stdio,
            command: command.to_string(),
            args,
            env: pairs(server.get("env")),
            url: String::new(),
            headers: Vec::new(),
        });
    }
    if stdio_kind {
        tracing::warn!(server = %name, "Skipping the MCP server the client passed: it has no command");
    } else {
        tracing::warn!(server = %name, "Skipping the MCP server the client passed: its type is not known");
    }
    None
}

/// `str(value)` of Python for a JSON value: a string as it is.
fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

/// `[{name, value}, ...]` (ACP's `EnvVariable` / `HttpHeader`) or an object, as pairs.
fn pairs(items: Option<&Value>) -> Vec<(String, String)> {
    match items {
        Some(Value::Object(map)) => map.iter().map(|(k, v)| (k.clone(), py_str(v))).collect(),
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|item| {
                let key = item.get("name").and_then(Value::as_str)?;
                let value = item.get("value").filter(|v| !v.is_null())?;
                (!key.is_empty()).then(|| (key.to_string(), py_str(value)))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// One line of printable text: a name goes into logs, notices and tool names.
fn clean_name(name: Option<&Value>) -> String {
    let Some(name) = name.and_then(Value::as_str) else {
        return String::new();
    };
    let printable: String = name
        .chars()
        .map(|c| if pytext::is_printable(c) { c } else { ' ' })
        .collect();
    pytext::split(&printable).collect::<Vec<_>>().join(" ")
}

fn unique_name(name: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == name) {
        return name.to_string();
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{name}-{suffix}");
        if !taken.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_debug_text_of_a_server_shows_no_secret() {
        let mut server = ClientMcpServer::remote("s", Transport::Http, "https://h/x?token=secret");
        server
            .headers
            .push(("Authorization".into(), "Bearer secret".into()));
        let text = format!("{server:?}");
        assert!(text.contains("\"s\"") && !text.contains("secret"), "{text}");
    }

    #[test]
    fn names_are_made_unique_and_unusable_servers_are_skipped() {
        let servers = json!([
            {"name": "a", "command": "x", "args": ["1", 2], "env": [{"name": "K", "value": "v"}]},
            {"name": "a", "command": "y", "args": [], "env": []},
            {"name": "  ", "type": "http", "url": " http://h/ ", "headers": [{"name": "H", "value": "1"}]},
            {"name": "b", "type": "sse", "url": ""},
            {"name": "c\nd", "command": "  "},
            {"name": "e", "type": "ws", "url": "ws://h"},
            {"command": "z"},
        ]);
        let records = client_mcp_servers(Some(&servers));
        let names: Vec<&str> = records.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["a", "a-2", "server-3", "server-7"]);
        assert_eq!(records[0].args, ["1", "2"]);
        assert_eq!(records[0].env, [("K".to_string(), "v".to_string())]);
        assert_eq!(records[2].transport, Transport::Http);
        assert_eq!(records[2].url, "http://h/");
        assert_eq!(records[2].headers, [("H".to_string(), "1".to_string())]);
    }
}
