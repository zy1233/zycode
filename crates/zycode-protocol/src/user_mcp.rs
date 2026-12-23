//! The user's MCP servers (`<home>/mcp.json`) as an ACP client passes them to an engine.

use std::path::Path;

use serde_json::{Value, json};

use crate::home::{collect_referenced_secret_envs, load_user_mcp_servers};

/// `${NAME}` in *raw*, each replaced with `lookup(NAME)` (nothing when it has no value). Text
/// that is not a well-formed placeholder stays as it is.
pub fn expand_env_placeholders(raw: &str, lookup: &impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after_brace = &rest[start + 2..];
        if let Some(end) = after_brace.find('}') {
            let var_name = &after_brace[..end];
            if !var_name.is_empty()
                && var_name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                if let Some(val) = lookup(var_name) {
                    out.push_str(&val);
                }
                rest = &after_brace[end + 1..];
                continue;
            }
        }
        out.push_str("${");
        rest = after_brace;
    }
    out.push_str(rest);
    out
}

/// The enabled servers of `<home>/mcp.json` as ACP `mcpServers` (the JSON of `session/new`).
///
/// `${NAME}` in an `env` value or a header is replaced with the secret of that name: from the
/// OS keychain, then `<home>/local.env`, then the process environment; a name with no value
/// becomes empty. A server with no command (stdio) or no URL (http, sse) is left out. The daemon
/// and `zypi` both send this list, so the desktop app, `zypi attach` and `zypi` give the engine
/// the same servers.
pub fn acp_mcp_servers(home: &Path) -> Vec<Value> {
    let servers = load_user_mcp_servers(home);
    let secret_envs = collect_referenced_secret_envs(home);
    let secrets = crate::keychain::load_secrets_for_env_names(home, &secret_envs);
    let lookup = |env_name: &str| -> Option<String> {
        secrets
            .get(env_name)
            .cloned()
            .or_else(|| std::env::var(env_name).ok())
            .filter(|v| !v.is_empty())
    };
    let mut out = Vec::new();
    for s in servers {
        if !s.enabled {
            continue;
        }
        let transport = s.transport.trim().to_ascii_lowercase();
        if transport == "http" || transport == "sse" {
            let Some(url) = s.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else {
                continue;
            };
            let headers: Vec<Value> = s
                .headers
                .into_iter()
                .map(|(name, value)| {
                    json!({
                        "name": name,
                        "value": expand_env_placeholders(&value, &lookup),
                    })
                })
                .collect();
            out.push(json!({
                "type": transport,
                "name": s.name,
                "url": url,
                "headers": headers,
            }));
        } else {
            let Some(command) = s
                .command
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
            else {
                continue;
            };
            let env: Vec<Value> = s
                .env
                .into_iter()
                .map(|(name, value)| {
                    json!({
                        "name": name,
                        "value": expand_env_placeholders(&value, &lookup),
                    })
                })
                .collect();
            out.push(json!({
                "name": s.name,
                "command": command,
                "args": s.args,
                "env": env,
            }));
        }
    }
    out
}
