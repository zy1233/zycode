//! `agent.toml` and `local.env` in the home folder (`pi_agent_cli/config.py`).

use std::path::{Path, PathBuf};

use toml::Value as Toml;
use zycode_core::model::ThinkingFormat;
use zycode_core::{Model, ThinkingLevel};

/// The provider of a configuration with no model; also the name of the scripted test model.
pub const MOCK_PROVIDER: &str = "mock";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    Ask,
    Auto,
    AlwaysApprove,
}

impl PermissionMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ask" => Some(Self::Ask),
            "auto" => Some(Self::Auto),
            "always-approve" => Some(Self::AlwaysApprove),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::AlwaysApprove => "always-approve",
        }
    }
}

/// One selectable model (`[model]` and `[[models]]`).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelChoice {
    pub id: String,
    pub name: Option<String>,
    pub provider: String,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
    pub supports_images: Option<bool>,
    pub context_window: Option<u64>,
    pub thinking_format: Option<ThinkingFormat>,
    pub replay_reasoning: bool,
    pub reasoning: Option<bool>,
}

impl ModelChoice {
    pub fn mock() -> Self {
        Self {
            id: MOCK_PROVIDER.into(),
            name: None,
            provider: MOCK_PROVIDER.into(),
            base_url: None,
            api_key_env: None,
            supports_images: None,
            context_window: None,
            thinking_format: None,
            replay_reasoning: false,
            reasoning: None,
        }
    }

    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    /// The core model for this choice at a thinking level.
    pub fn to_model(&self, level: ThinkingLevel) -> Model {
        let mut model = Model::new(&self.provider, &self.id);
        if let Some(window) = self.context_window {
            model.context_window = window;
        }
        if let Some(images) = self.supports_images {
            model.supports_images = images;
        }
        model.base_url = self.base_url.clone();
        model.thinking_format = self.thinking_format;
        model.replay_reasoning = self.replay_reasoning;
        // Unset: any level but "off" says the model can reason.
        model.reasoning = self.reasoning.unwrap_or(level != ThinkingLevel::Off);
        model
    }

    /// The key: the variable the entry names, else the provider's standard variable.
    pub fn api_key(&self) -> Option<String> {
        // The variables the provider's own SDK reads when it is given no key.
        let standard: &[&str] = match self.provider.to_ascii_lowercase().as_str() {
            "openai" => &["OPENAI_API_KEY"],
            "anthropic" => &["ANTHROPIC_API_KEY"],
            "deepseek" => &["DEEPSEEK_API_KEY"],
            "google_genai" | "google" | "gemini" => &["GOOGLE_API_KEY", "GEMINI_API_KEY"],
            _ => &[],
        };
        self.api_key_env
            .as_deref()
            .into_iter()
            .chain(standard.iter().copied())
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
    }
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub home: PathBuf,
    pub models: Vec<ModelChoice>,
    pub permission: PermissionMode,
    pub thinking_level: ThinkingLevel,
    pub max_turns: Option<u32>,
    /// Notes for the user about settings that were dropped.
    pub notes: Vec<String>,
}

impl AgentConfig {
    pub fn agent_toml(&self) -> PathBuf {
        self.home.join("agent.toml")
    }

    pub fn default_choice(&self) -> &ModelChoice {
        &self.models[0]
    }

    pub fn choice(&self, id: &str) -> Option<&ModelChoice> {
        self.models.iter().find(|m| m.id == id)
    }
}

fn str_key(table: &toml::Table, key: &str) -> Option<String> {
    table
        .get(key)
        .and_then(Toml::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn read_choice(
    table: &toml::Table,
    base: Option<&ModelChoice>,
    notes: &mut Vec<String>,
) -> Option<ModelChoice> {
    let id = str_key(table, "id").or_else(|| str_key(table, "model"))?;
    let provider = str_key(table, "provider");
    // base_url, api_key_env and supports_images carry over only within one provider.
    let same_provider = match (&provider, base) {
        (None, Some(_)) => true,
        (Some(p), Some(b)) => p.eq_ignore_ascii_case(&b.provider),
        _ => false,
    };
    let inherit = |own: Option<String>, from: fn(&ModelChoice) -> Option<String>| {
        own.or_else(|| base.filter(|_| same_provider).and_then(from))
    };
    let thinking_format = match str_key(table, "thinking_format").as_deref() {
        None => None,
        Some("openai") => Some(ThinkingFormat::Openai),
        Some("gemini") => Some(ThinkingFormat::Gemini),
        Some(other) => {
            notes.push(format!(
                "thinking_format = \"{other}\" of model {id} is not used"
            ));
            None
        }
    };
    let context_window = match table.get("context_window") {
        None => None,
        Some(Toml::Integer(n)) if *n > 0 => Some(*n as u64),
        Some(_) => {
            notes.push(format!(
                "context_window of model {id} is not a whole number above 0"
            ));
            None
        }
    };
    Some(ModelChoice {
        provider: provider
            .or_else(|| base.map(|b| b.provider.clone()))
            .unwrap_or_else(|| MOCK_PROVIDER.into()),
        name: str_key(table, "name"),
        base_url: inherit(str_key(table, "base_url"), |b| b.base_url.clone()),
        api_key_env: inherit(str_key(table, "api_key_env"), |b| b.api_key_env.clone()),
        supports_images: table
            .get("supports_images")
            .and_then(Toml::as_bool)
            .or_else(|| {
                base.filter(|_| same_provider)
                    .and_then(|b| b.supports_images)
            }),
        context_window,
        thinking_format,
        replay_reasoning: table
            .get("replay_reasoning")
            .and_then(Toml::as_bool)
            .unwrap_or(false),
        reasoning: table.get("reasoning").and_then(Toml::as_bool),
        id,
    })
}

/// Read `agent.toml` (or, when it is missing, the old `config.toml`).
pub fn load_config(home: &Path) -> AgentConfig {
    let mut notes = Vec::new();
    let path = if home.join("agent.toml").is_file() {
        home.join("agent.toml")
    } else {
        home.join("config.toml")
    };
    let table: toml::Table = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| match text.parse::<toml::Table>() {
            Ok(t) => Some(t),
            Err(e) => {
                notes.push(format!("{} is not valid TOML: {e}", path.display()));
                None
            }
        })
        .unwrap_or_default();

    let mut models = Vec::new();
    if let Some(Toml::Table(model)) = table.get("model")
        && let Some(choice) = read_choice(model, None, &mut notes)
    {
        models.push(choice);
    }
    if models.is_empty() {
        models.push(ModelChoice::mock());
    }
    if let Some(Toml::Array(extra)) = table.get("models") {
        let base = models[0].clone();
        for item in extra {
            if let Toml::Table(t) = item
                && let Some(choice) = read_choice(t, Some(&base), &mut notes)
                && !models.iter().any(|m| m.id == choice.id)
            {
                models.push(choice);
            }
        }
    }
    let permission = match table.get("permission").and_then(Toml::as_str) {
        None => PermissionMode::Ask,
        Some(raw) => PermissionMode::parse(raw).unwrap_or_else(|| {
            notes.push(format!(
                "permission = \"{raw}\" is not a mode; using \"ask\""
            ));
            PermissionMode::Ask
        }),
    };
    let thinking_level = table
        .get("thinking_level")
        .and_then(Toml::as_str)
        .and_then(ThinkingLevel::parse)
        .unwrap_or_default();
    let max_turns = match table.get("max_turns") {
        Some(Toml::Integer(n)) if *n > 0 => Some(*n as u32),
        _ => None,
    };
    AgentConfig {
        home: home.to_path_buf(),
        models,
        permission,
        thinking_level,
        max_turns,
        notes,
    }
}

/// One `KEY=value` line of `local.env`.
pub fn parse_local_env_line(raw: &str) -> Option<(String, String)> {
    let mut line = raw.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    if let Some(rest) = line.strip_prefix("export ") {
        line = rest.trim();
    }
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let mut value = value.trim();
    if value.len() >= 2
        && (value.starts_with('"') && value.ends_with('"')
            || value.starts_with('\'') && value.ends_with('\''))
    {
        value = &value[1..value.len() - 1];
    }
    Some((key.to_string(), value.to_string()))
}

/// Put the pairs of `<home>/local.env` into the environment, never over a set variable.
pub fn load_local_env(home: &Path) {
    let Ok(text) = std::fs::read_to_string(home.join("local.env")) else {
        return;
    };
    let mut seen = std::collections::HashSet::new();
    for line in text.lines() {
        if let Some((key, value)) = parse_local_env_line(line)
            && seen.insert(key.clone())
            && std::env::var_os(&key).is_none()
        {
            // SAFETY: called once at start-up, before the runtime starts other threads.
            unsafe { std::env::set_var(key, value) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_inherit_within_one_provider_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("agent.toml"),
            r#"
permission = "always-approve"
thinking_level = "high"
[model]
provider = "openai"
id = "a"
base_url = "https://gw/v1"
api_key_env = "GW_KEY"
context_window = 1000
[[models]]
id = "b"
[[models]]
provider = "anthropic"
id = "c"
"#,
        )
        .unwrap();
        let config = load_config(dir.path());
        assert_eq!(config.permission, PermissionMode::AlwaysApprove);
        assert_eq!(config.thinking_level, ThinkingLevel::High);
        let ids: Vec<_> = config.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert_eq!(config.models[1].base_url.as_deref(), Some("https://gw/v1"));
        assert_eq!(config.models[1].context_window, None);
        assert_eq!(config.models[2].base_url, None);
    }

    #[test]
    fn no_file_means_the_mock_model() {
        let dir = tempfile::tempdir().unwrap();
        let config = load_config(dir.path());
        assert_eq!(config.default_choice().provider, MOCK_PROVIDER);
        assert_eq!(config.permission, PermissionMode::Ask);
    }

    #[test]
    fn local_env_lines() {
        assert_eq!(
            parse_local_env_line("export A = \"x y\""),
            Some(("A".into(), "x y".into()))
        );
        assert_eq!(parse_local_env_line("# c"), None);
        assert_eq!(parse_local_env_line("novalue"), None);
    }
}
