//! Controls which environment variables agent subprocesses (bash tool,
//! terminals) inherit. Default is a no-op (inherit everything); enforced at the
//! shell spawn sites on macOS, Linux, and Windows.

use serde::Deserialize;
use std::collections::HashMap;
use wildmatch::WildMatchPattern;

/// Case-insensitive environment-variable-name glob (`*`, `?`).
pub(crate) type EnvironmentVariablePattern = WildMatchPattern<'*', '?'>;

fn deserialize_patterns<'de, D>(
    deserializer: D,
) -> Result<Vec<EnvironmentVariablePattern>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let globs = Vec::<String>::deserialize(deserializer)?;
    Ok(globs
        .iter()
        .map(|s| EnvironmentVariablePattern::new_case_insensitive(s))
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShellEnvironmentPolicyInherit {
    /// Core platform variables only (PATH, HOME, SHELL, ...).
    Core,
    #[default]
    All,
    None,
}

/// How to build the environment for agent subprocesses. Applied in order: start
/// from `inherit`; if `ignore_default_excludes` is false, drop the secret
/// patterns `*KEY*`/`*SECRET*`/`*TOKEN*`; drop `exclude`; insert `set`; if
/// `include_only` is non-empty, keep only those. Patterns are case-insensitive
/// globs (`*`, `?`).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct ShellEnvironmentPolicy {
    pub inherit: ShellEnvironmentPolicyInherit,
    /// Skip the built-in secret excludes (default `true`).
    pub ignore_default_excludes: bool,
    #[serde(deserialize_with = "deserialize_patterns")]
    pub exclude: Vec<EnvironmentVariablePattern>,
    /// Values inserted into the base environment before `include_only` filtering
    /// (an unmatched name is then dropped). These seed the base; request env
    /// layered at spawn can still override them.
    pub set: HashMap<String, String>,
    #[serde(deserialize_with = "deserialize_patterns")]
    pub include_only: Vec<EnvironmentVariablePattern>,
}

impl Default for ShellEnvironmentPolicy {
    fn default() -> Self {
        Self {
            inherit: ShellEnvironmentPolicyInherit::All,
            ignore_default_excludes: true,
            exclude: Vec::new(),
            set: HashMap::new(),
            include_only: Vec::new(),
        }
    }
}

impl ShellEnvironmentPolicy {}







