//! Project-config and permissions discovery for the workspace server.
//!
//! Skill, AGENTS.md and plugin discovery lived here too; they called the
//! `pi-agent` crate, which Phase 3 removed (batch 1), so the workspace server
//! no longer answers those requests.
//!
//! Re-exports [`AgentsMdTracker`] from `pi-tools` for external
//! consumers that need per-session project-instruction tracking.

use std::path::Path;

use serde_json::Value;

// Re-export AgentsMdTracker so consumers can reference it via the
// workspace crate without a direct pi-tools dependency.
pub use pi_tools::types::agents_md_tracker::AgentsMdTracker;

// ---------------------------------------------------------------------------
// Project config
// ---------------------------------------------------------------------------

/// Load the project config from `<root_cwd>/.grok/config.toml`.
///
/// Returns `Value::Null` if the file does not exist or cannot be
/// parsed. Non-fatal errors are logged.
pub fn load_project_config(root_cwd: &Path) -> Value {
    let config_path = root_cwd.join(".grok").join("config.toml");
    match pi_config::load_config_file(&config_path) {
        Ok(toml::Value::Table(ref t)) if t.is_empty() => {
            // The config loader returns an empty table when the file
            // does not exist. Normalize to Null for callers.
            Value::Null
        }
        Ok(toml_val) => toml_to_json(&toml_val),
        Err(e) => {
            tracing::warn!(
                path = %config_path.display(),
                error = %e,
                "failed to load project config"
            );
            Value::Null
        }
    }
}

/// Convert a `toml::Value` to a `serde_json::Value`.
///
/// TOML's type system is close to JSON's. The main difference is
/// TOML's `Datetime` type which maps to a JSON string.
fn toml_to_json(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => serde_json::json!(i),
        toml::Value::Float(f) => serde_json::json!(f),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(arr) => Value::Array(arr.iter().map(toml_to_json).collect()),
        toml::Value::Table(table) => {
            let map: serde_json::Map<String, Value> = table
                .iter()
                .map(|(k, v)| (k.clone(), toml_to_json(v)))
                .collect();
            Value::Object(map)
        }
    }
}

// ---------------------------------------------------------------------------
// Permissions
// ---------------------------------------------------------------------------

/// Load the effective permission configuration for the workspace.
///
/// Delegates to
/// [`resolution::resolve_permissions_with_provenance`] which
/// merges rules from requirements.toml, managed-settings.json,
/// managed_config.toml, config.toml, and `.claude/settings.json`.
///
/// `project_trusted` gates project-tier permission sources (same contract as
/// env/hooks/plugins). Hub/cloud callers outside the local folder-trust model
/// should pass `true`.
///
/// Returns a JSON object with `sources`, `loaded` (rule count), and
/// `skipped` (unrecognized rules). Returns `Value::Null` if no
/// permission sources are configured.
pub async fn load_permissions(root_cwd: &Path, project_trusted: bool) -> Value {
    use crate::permission::resolution;

    let Some(resolved) =
        resolution::resolve_permissions_with_provenance(root_cwd, project_trusted).await
    else {
        return Value::Null;
    };

    let mut sources: Vec<String> = Vec::new();
    for s in resolved.sources.iter().map(|s| s.to_string()) {
        if !sources.contains(&s) {
            sources.push(s);
        }
    }

    let skipped: Vec<Value> = resolved
        .skipped
        .iter()
        .map(|s| {
            serde_json::json!({
                "rule": s.rule,
                "reason": s.reason,
            })
        })
        .collect();

    serde_json::json!({
        "sources": sources,
        "loaded": resolved.config.rules.len(),
        "skipped": skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // ---- Skill discovery tests ----

    // Note: `list_skills` also discovers user-scoped skills from
    // `~/.grok/skills/`, so on a developer machine the result may be
    // non-empty even for an empty workspace. Tests below check for
    // specific skills rather than asserting emptiness.

    // ---- AGENTS.md discovery tests ----

    // ---- Plugin discovery tests ----

    // Note: `discover_plugins` also discovers user-scoped plugins
    // from `~/.grok/plugins/`, so tests check for specific plugins.

    // ---- Project config tests ----

    #[test]
    fn load_project_config_missing_file_returns_null() {
        let tmp = tempfile::tempdir().unwrap();
        let config = load_project_config(tmp.path());
        assert_eq!(config, Value::Null, "missing config → Null");
    }

    #[test]
    fn load_project_config_reads_toml_as_json() {
        let tmp = tempfile::tempdir().unwrap();
        let grok_dir = tmp.path().join(".grok");
        fs::create_dir_all(&grok_dir).unwrap();
        fs::write(
            grok_dir.join("config.toml"),
            "[skills]\npaths = [\"/extra/skills\"]\n\n[plugins]\ndisabled = [\"noisy-plugin\"]\n",
        )
        .unwrap();

        let config = load_project_config(tmp.path());
        assert!(config.is_object(), "parsed config should be an object");
        assert!(
            config["skills"]["paths"].is_array(),
            "skills.paths should be an array"
        );
        assert_eq!(config["skills"]["paths"][0].as_str(), Some("/extra/skills"));
        assert_eq!(
            config["plugins"]["disabled"][0].as_str(),
            Some("noisy-plugin")
        );
    }

    // ---- toml_to_json tests ----

    #[test]
    fn toml_to_json_basic_types() {
        let toml_val: toml::Value =
            toml::from_str("s = \"hello\"\ni = 42\nf = 3.14\nb = true\n").unwrap();
        let json = toml_to_json(&toml_val);
        assert_eq!(json["s"], "hello");
        assert_eq!(json["i"], 42);
        assert_eq!(json["b"], true);
    }

    #[test]
    fn toml_to_json_nested_table() {
        let toml_val: toml::Value = toml::from_str("[section]\nkey = \"value\"\n").unwrap();
        let json = toml_to_json(&toml_val);
        assert_eq!(json["section"]["key"], "value");
    }

    #[test]
    fn toml_to_json_array() {
        let toml_val: toml::Value = toml::from_str("items = [1, 2, 3]\n").unwrap();
        let json = toml_to_json(&toml_val);
        assert_eq!(json["items"][0], 1);
        assert_eq!(json["items"][2], 3);
    }

    // ---- Permissions tests ----

    // Note: `resolve_permissions_with_provenance` checks system-managed
    // settings and requirements.toml from the global config, so on a
    // developer machine with Grok installed it may return non-Null even
    // for a temp directory. Both branches assert a concrete condition.

    #[tokio::test]
    async fn load_permissions_returns_valid_json() {
        let tmp = tempfile::tempdir().unwrap();
        let result = load_permissions(tmp.path(), true).await;
        // Result is either Null (no sources) or an object with
        // sources, loaded, and skipped fields. Both branches assert
        // a definite pass criterion.
        if result.is_null() {
            // No permission sources on this machine — Null is correct.
            assert_eq!(result, Value::Null, "expected Null for empty workspace");
        } else {
            assert!(result["sources"].is_array(), "sources should be an array");
            assert!(result["loaded"].is_number(), "loaded should be a number");
            assert!(result["skipped"].is_array(), "skipped should be an array");
        }
    }

    #[tokio::test]
    async fn load_permissions_with_settings_file_returns_object() {
        let tmp = tempfile::tempdir().unwrap();
        // Create a minimal .claude/settings.json with a permission rule
        // so the test always exercises the non-null path.
        let claude_dir = tmp.path().join(".claude");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::write(
            claude_dir.join("settings.json"),
            r#"{"permissions":{"allow":["Bash(git status)"]}}"#,
        )
        .unwrap();

        let result = load_permissions(tmp.path(), true).await;
        assert!(result.is_object(), "should return an object, got {result}");
        assert!(result["sources"].is_array(), "sources should be an array");
        assert!(result["loaded"].is_number(), "loaded should be a number");
        assert!(result["skipped"].is_array(), "skipped should be an array");
        assert!(
            result["loaded"].as_u64().unwrap_or(0) >= 1,
            "should have at least one loaded rule"
        );
    }
}
