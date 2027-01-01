//! `agent.toml` and `local.env` in the home folder (`pi_agent_cli/config.py`).

use std::path::{Path, PathBuf};

use toml::Value as Toml;
use zycode_core::model::ThinkingFormat;
use zycode_core::{Model, ThinkingLevel};
use zycode_harness::compaction::CompactionSettings;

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
    /// `None`: not written, and the endpoint decides (`Model::replay_reasoning`).
    pub replay_reasoning: Option<bool>,
    pub reasoning: Option<bool>,
    /// The tokenizer that `pi/session/context` counts with: a name of `data/tokenizers.json`,
    /// or `"none"` for the estimate. `None`: not written, and the manifest picks one from the
    /// model id (`token_count::tokenizer_for_model`). Never inherited, as in `pi-python`.
    pub tokenizer: Option<String>,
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
            replay_reasoning: None,
            reasoning: None,
            tokenizer: None,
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
            .find_map(|name| zycode_core::env::var(name).filter(|v| !v.is_empty()))
    }
}

/// `default_project_trust` of `[extensions]`: what to do about a project nobody vouched for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultProjectTrust {
    Ask,
    Never,
    Always,
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub home: PathBuf,
    pub models: Vec<ModelChoice>,
    pub permission: PermissionMode,
    pub thinking_level: ThinkingLevel,
    pub max_turns: Option<u32>,
    /// `auto_compact`: whether the agent compacts by itself; `None` lets
    /// [`AgentConfig::auto_compact_enabled`] decide.
    pub auto_compact: Option<bool>,
    /// `auto_compact_window`: the most context, in tokens, before compaction, whatever the
    /// window of the model ([`compaction_settings`]).
    pub auto_compact_window: Option<u64>,
    /// `[skills] paths` (or `dirs`): folders of skills; a relative entry is the project's.
    pub skills_dirs: Vec<String>,
    /// `[skills] include_builtin`.
    pub include_builtin_skills: bool,
    /// `[skills] disabled`: names of skills that the session leaves out, whatever folder
    /// they come from (`config.py` `disabled_skills`).
    pub disabled_skills: Vec<String>,
    /// `[prompt]`.
    pub no_context_files: bool,
    pub custom_system_prompt: Option<String>,
    pub custom_system_prompt_file: Option<String>,
    pub append_system_prompt: Option<String>,
    pub append_system_prompt_file: Option<String>,
    /// `[prompt] context_files_hint_bytes`: `/context` suggests moving rules into checks when
    /// the project instruction files are larger than this together (rule U3); `0`: no hint.
    pub context_files_hint_bytes: u64,
    /// `[git]`: the `<git_status>` block of the system prompt.
    pub git_enabled: bool,
    pub git_timeout_seconds: f64,
    pub git_max_status_lines: i64,
    /// `[extensions]`: project trust (Invariant 9).
    pub trust_project_extensions: bool,
    pub trusted_projects: Vec<String>,
    pub default_project_trust: Option<DefaultProjectTrust>,
    /// `[btw]`: the `/btw` side chat (register item X10).
    pub btw: BtwConfig,
    /// `[bash] timeout_seconds`: how long a command may run when the model gives no `timeout`
    /// and Auto sets no limit; `0` in the file is `None`, no limit.
    pub bash_timeout_seconds: Option<f64>,
    /// `[auto]`: the Auto permission mode.
    pub auto: AutoConfig,
    /// `[advisor]`: the `advisor` tool (multi-agent spec, phase M2). Off unless `model` names a
    /// configured model.
    pub advisor: AdvisorConfig,
    /// `[swarm]`: the `swarm` tool (multi-agent M4, version 1). Off by default.
    pub swarm: SwarmConfig,
    /// `[codemode]`: the `codemode` tool ([`crate::codemode`]). On by default.
    pub codemode: crate::codemode::Settings,
    /// `[task]`: `enabled = false` removes the `task` tool (for the single-agent row of the
    /// swarm comparison).
    pub task: TaskToolConfig,
    /// `[memory]`: `/remember` and the `remember` tool (on), the search in old sessions (off).
    pub memory: MemoryConfig,
    /// `[post_edit_checks]`: commands that run after `edit` and `write` (rule U1). Off by
    /// default.
    pub post_edit_checks: PostEditChecksConfig,
    /// `[pdd_kit]`: the PDD Kit environment bridge ([`crate::pdd_kit`]). Off by default.
    pub pdd_kit: PddKitConfig,
    /// `[mcp_apps] enabled`: show the pages of MCP tools ([`crate::mcp_apps`]). Off by default.
    pub mcp_apps: bool,
    /// `[intelligent_ui] enabled`: let the model author `iui` interactive views (X18). Off by default.
    pub intelligent_ui: bool,
    /// Notes for the user about settings that were dropped.
    pub notes: Vec<String>,
}

/// `[auto] classifier`: who judges a `bash` call that the rules leave open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoClassifier {
    /// A model (`[auto] model`, else the model of the session).
    Model,
    /// No model: such a call asks.
    Rules,
}

impl AutoClassifier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Rules => "rules",
        }
    }
}

/// What a `bash` call that Auto let through is held to (`[auto] bash_timeout_seconds` and
/// `bash_max_output_mb`). Auto runs only commands that it can show to be harmless, and none of
/// those should take minutes or print without end; the limits are what stops one that does.
pub const DEFAULT_AUTO_BASH_TIMEOUT_SECONDS: f64 = 300.0;
pub const DEFAULT_AUTO_BASH_MAX_OUTPUT_MB: u64 = 64;
/// The largest timeout of the Bash tool (`MAX_TIMEOUT_SECONDS`).
const MAX_BASH_TIMEOUT_SECONDS: f64 = zycode_tools::bash::MAX_TIMEOUT_MS / 1000.0;

/// `[auto]` of `agent.toml` (`AutoConfig`): settings of the Auto permission mode.
///
/// It is read from the home file only, never from a file of the project: what a project can
/// set, a project can loosen (invariant 9). A folder that is not absolute is kept as it is, so
/// that Auto can see it is wrong and ask about every call. The values that were read and not
/// used go to the notes of the config. `problems` are values that Auto cannot work with safely
/// (an entry of `protected` that is not text, for example): while there is one, Auto asks
/// about every call.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoConfig {
    pub classifier: AutoClassifier,
    /// The id of the `[model]` or `[[models]]` entry that judges; empty: the session's model.
    pub model: String,
    /// The seconds that the model has to answer.
    pub timeout_seconds: f64,
    /// The same for a model that thinks before it answers. It is no key of the file: a
    /// `timeout_seconds` in the file sets both.
    pub thinking_timeout_seconds: f64,
    /// Folders that count like the project folder.
    pub extra_roots: Vec<String>,
    /// Globs that always ask, on top of the built-in list.
    pub protected: Vec<String>,
    pub bash_timeout_seconds: f64,
    pub bash_max_output_mb: u64,
    pub problems: Vec<String>,
}

impl Default for AutoConfig {
    fn default() -> Self {
        Self {
            classifier: AutoClassifier::Model,
            model: String::new(),
            timeout_seconds: zycode_safety::classifier::DEFAULT_TIMEOUT_SECONDS,
            thinking_timeout_seconds: zycode_safety::classifier::DEFAULT_THINKING_TIMEOUT_SECONDS,
            extra_roots: Vec::new(),
            protected: Vec::new(),
            bash_timeout_seconds: DEFAULT_AUTO_BASH_TIMEOUT_SECONDS,
            bash_max_output_mb: DEFAULT_AUTO_BASH_MAX_OUTPUT_MB,
            problems: Vec::new(),
        }
    }
}

const AUTO_KEYS: [&str; 7] = [
    "classifier",
    "model",
    "timeout_seconds",
    "extra_roots",
    "protected",
    "bash_timeout_seconds",
    "bash_max_output_mb",
];

/// A number of TOML that is not a boolean (Python: `int` or `float`, not `bool`).
fn toml_number(value: &Toml) -> Option<f64> {
    match value {
        Toml::Integer(n) => Some(*n as f64),
        Toml::Float(f) => Some(*f),
        _ => None,
    }
}

/// `{value:g}` of Python for the defaults of `[auto]` (`8`, `300`).
fn format_g(value: f64) -> String {
    let text = format!("{value}");
    text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
}

/// `_auto_config`: the `[auto]` table. A value that cannot be used is dropped, and a note
/// names it. Dropping is the safe side for what loosens Auto (a folder in `extra_roots`, a
/// limit). What tightens Auto (an entry of `protected`) is not dropped silently: it goes to
/// `problems`, and Auto asks about every call until the file is right. (The keys of a TOML
/// table are read in sorted order here, so two unknown keys can be named in another order than
/// `pi-python` names them.)
fn read_auto(value: Option<&Toml>, notes: &mut Vec<String>) -> AutoConfig {
    use zycode_safety::classifier::{DEFAULT_TIMEOUT_SECONDS, MAX_TIMEOUT_SECONDS};
    use zycode_safety::pytext;

    let mut config = AutoConfig::default();
    let Some(value) = value else {
        return config;
    };
    let Toml::Table(table) = value else {
        notes.push("auto in agent.toml is not a table, and it is ignored.".into());
        return config;
    };
    for key in table.keys() {
        if !AUTO_KEYS.contains(&key.as_str()) {
            notes.push(format!(
                "The key \"{key}\" in [auto] is not known, and it is ignored."
            ));
        }
    }
    // A value that is not one of the two names is read as "rules": the side that sends nothing
    // to a model.
    if let Some(raw) = table.get("classifier") {
        let name = raw
            .as_str()
            .map(|text| pytext::strip(text).to_lowercase())
            .unwrap_or_default();
        config.classifier = match name.as_str() {
            "model" => AutoClassifier::Model,
            "rules" => AutoClassifier::Rules,
            _ => {
                notes.push(
                    "classifier in [auto] must be \"rules\" or \"model\". Auto uses \"rules\"."
                        .into(),
                );
                AutoClassifier::Rules
            }
        };
    }
    if let Some(raw) = table.get("model") {
        match raw.as_str() {
            Some(text) => config.model = pytext::strip(text).to_string(),
            None => notes.push(
                "model in [auto] must be the id of a model of this file, as text. Auto uses the model of the session."
                    .into(),
            ),
        }
    }
    if let Some(raw) = table.get("timeout_seconds") {
        match toml_number(raw) {
            Some(seconds) if seconds > 0.0 && seconds <= MAX_TIMEOUT_SECONDS => {
                config.timeout_seconds = seconds;
                config.thinking_timeout_seconds = seconds;
            }
            _ => notes.push(format!(
                "timeout_seconds in [auto] must be a number above 0 and not above {}. Auto uses {} seconds.",
                MAX_TIMEOUT_SECONDS as i64,
                format_g(DEFAULT_TIMEOUT_SECONDS)
            )),
        }
    }
    match table.get("extra_roots") {
        Some(Toml::Array(items)) => {
            for item in items {
                match item.as_str().map(pytext::strip) {
                    Some(text) if !text.is_empty() => {
                        config.extra_roots.push(zycode_safety::expanduser(text));
                    }
                    _ => notes.push(
                        "An entry of extra_roots in [auto] is not a folder, and it is ignored."
                            .into(),
                    ),
                }
            }
        }
        Some(_) => {
            notes.push("extra_roots in [auto] must be a list of folders, and it is ignored.".into())
        }
        None => {}
    }
    match table.get("protected") {
        Some(Toml::Array(items)) => {
            for item in items {
                match item.as_str().map(pytext::strip) {
                    None => config
                        .problems
                        .push("An entry of protected in [auto] is not text.".into()),
                    Some("") => notes.push(
                        "An entry of protected in [auto] is empty, and it is ignored.".into(),
                    ),
                    Some(text) => config.protected.push(zycode_safety::expanduser(text)),
                }
            }
        }
        Some(_) => config
            .problems
            .push("protected in [auto] must be a list of globs.".into()),
        None => {}
    }
    if let Some(raw) = table.get("bash_timeout_seconds") {
        match toml_number(raw) {
            Some(seconds) if seconds > 0.0 && seconds <= MAX_BASH_TIMEOUT_SECONDS => {
                config.bash_timeout_seconds = seconds;
            }
            _ => notes.push(format!(
                "bash_timeout_seconds in [auto] must be a number above 0 and not above {}. Auto uses {} seconds.",
                MAX_BASH_TIMEOUT_SECONDS as i64,
                format_g(DEFAULT_AUTO_BASH_TIMEOUT_SECONDS)
            )),
        }
    }
    if let Some(raw) = table.get("bash_max_output_mb") {
        match raw {
            Toml::Integer(n) if *n >= 1 => config.bash_max_output_mb = *n as u64,
            _ => notes.push(format!(
                "bash_max_output_mb in [auto] must be a whole number of 1 or more. Auto uses {DEFAULT_AUTO_BASH_MAX_OUTPUT_MB} MB."
            )),
        }
    }
    config
}

/// `[bash]` of `agent.toml` (`_bash_timeout_seconds`): the time limit of a command with no other limit.
/// A value that cannot be used gives the default and a note.
fn read_bash(value: Option<&Toml>, notes: &mut Vec<String>) -> Option<f64> {
    let default = Some(zycode_tools::DEFAULT_TIMEOUT_SECONDS);
    let table = match value {
        None => return default,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("bash in agent.toml is not a table, and it is ignored.".into());
            return default;
        }
    };
    for key in table.keys() {
        if key != "timeout_seconds" {
            notes.push(format!(
                "The key \"{key}\" in [bash] is not known, and it is ignored."
            ));
        }
    }
    let Some(raw) = table.get("timeout_seconds") else {
        return default;
    };
    match toml_number(raw) {
        Some(0.0) => None,
        Some(seconds) if seconds > 0.0 && seconds <= MAX_BASH_TIMEOUT_SECONDS => Some(seconds),
        _ => {
            notes.push(format!(
                "timeout_seconds in [bash] must be 0 (no limit) or a number not above {}. The agent uses {} seconds.",
                MAX_BASH_TIMEOUT_SECONDS as i64,
                format_g(zycode_tools::DEFAULT_TIMEOUT_SECONDS)
            ));
            default
        }
    }
}

/// `[btw]` of `agent.toml` (`BtwConfig`).
#[derive(Debug, Clone, PartialEq)]
pub struct BtwConfig {
    /// The id of a `[model]` / `[[models]]` entry; empty: the session's model.
    pub model: String,
    /// `inherit`: the session's thinking level; else none.
    pub inherit_thinking: bool,
    pub timeout_seconds: f64,
}

pub const DEFAULT_BTW_TIMEOUT_SECONDS: f64 = 120.0;
const MIN_BTW_TIMEOUT_SECONDS: f64 = 5.0;
const MAX_BTW_TIMEOUT_SECONDS: f64 = 600.0;

impl Default for BtwConfig {
    fn default() -> Self {
        Self {
            model: String::new(),
            inherit_thinking: false,
            timeout_seconds: DEFAULT_BTW_TIMEOUT_SECONDS,
        }
    }
}

/// `_btw_config`: an entry that is not valid falls back to the default and leaves a note.
fn read_btw(value: Option<&Toml>, notes: &mut Vec<String>) -> BtwConfig {
    let mut config = BtwConfig::default();
    let table = match value {
        None => return config,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("btw in agent.toml is not a table, and it is ignored.".into());
            return config;
        }
    };
    for key in table.keys() {
        if !["model", "thinking", "timeout_seconds"].contains(&key.as_str()) {
            notes.push(format!(
                "The key \"{key}\" in [btw] is not known, and it is ignored."
            ));
        }
    }
    match table.get("model") {
        None => {}
        Some(Toml::String(model)) => config.model = model.trim().to_string(),
        Some(_) => {
            notes.push("model in [btw] must be a string. The agent uses the session model.".into())
        }
    }
    if let Some(raw) = table.get("thinking") {
        match raw.as_str().map(|t| t.trim().to_lowercase()).as_deref() {
            Some("off") => {}
            Some("inherit") => config.inherit_thinking = true,
            _ => notes.push(
                "thinking in [btw] must be \"off\" or \"inherit\". The agent uses \"off\".".into(),
            ),
        }
    }
    if let Some(raw) = table.get("timeout_seconds") {
        let seconds = match raw {
            Toml::Integer(n) => Some(*n as f64),
            Toml::Float(f) => Some(*f),
            _ => None,
        };
        match seconds {
            Some(s) if (MIN_BTW_TIMEOUT_SECONDS..=MAX_BTW_TIMEOUT_SECONDS).contains(&s) => {
                config.timeout_seconds = s
            }
            _ => notes.push(format!(
                "timeout_seconds in [btw] must be a number from {} to {}. The agent uses {} seconds.",
                MIN_BTW_TIMEOUT_SECONDS as i64, MAX_BTW_TIMEOUT_SECONDS as i64,
                DEFAULT_BTW_TIMEOUT_SECONDS as i64
            )),
        }
    }
    config
}

/// `[swarm]` of `agent.toml` (`SwarmConfig` of `pi-python`): `enabled` puts the `swarm` tool in
/// every turn; without it, the tool is there only while the user has swarm mode on (`/swarm`).
/// `workers` is the default number of workers at the same time, `max_workers` the maximum number
/// of parallel workers allowed (1 to 32, default 6), `rounds` the verifier's fix rounds, and
/// `timeout_seconds` the limit of one worker or verifier run.
#[derive(Debug, Clone, PartialEq)]
pub struct SwarmConfig {
    pub enabled: bool,
    pub workers: u32,
    pub max_workers: u32,
    pub rounds: u32,
    pub timeout_seconds: f64,
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            workers: crate::swarm::DEFAULT_WORKERS,
            max_workers: crate::swarm::MAX_WORKERS,
            rounds: crate::swarm::DEFAULT_ROUNDS,
            timeout_seconds: crate::swarm::DEFAULT_TIMEOUT_SECONDS,
        }
    }
}

impl SwarmConfig {
    pub fn settings(&self) -> crate::swarm::SwarmSettings {
        crate::swarm::SwarmSettings {
            workers: self.workers,
            max_workers: self.max_workers,
            rounds: self.rounds,
            timeout_seconds: self.timeout_seconds,
        }
    }
}

/// `[task]` of `agent.toml` (`TaskToolConfig` of `pi-python`): on by default.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskToolConfig {
    pub enabled: bool,
}

impl Default for TaskToolConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// `[memory]` of `agent.toml` (`MemoryConfig` of `pi-python`).
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryConfig {
    /// `/remember` and the `remember` tool ([`crate::memory`]): nothing is saved without the
    /// user's yes.
    pub remember: bool,
    /// `search_sessions` and `read_session` ([`crate::session_search`]): they give text of old
    /// sessions to the model of this one.
    pub search_sessions: bool,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            remember: true,
            search_sessions: false,
        }
    }
}

/// `_swarm_config`: an entry that is not valid falls back to the default and leaves a note.
fn read_swarm(value: Option<&Toml>, notes: &mut Vec<String>) -> SwarmConfig {
    let mut config = SwarmConfig::default();
    let table = match value {
        None => return config,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("swarm in agent.toml is not a table, and it is ignored.".into());
            return config;
        }
    };
    for key in table.keys() {
        if key == "prefer" {
            notes.push(
                "The key \"prefer\" in [swarm] was removed, and it is ignored. To turn on swarm mode, type /swarm on or /swarm <job>.".into(),
            );
        } else if ![
            "enabled",
            "workers",
            "max_workers",
            "rounds",
            "timeout_seconds",
        ]
        .contains(&key.as_str())
        {
            notes.push(format!(
                "The key \"{key}\" in [swarm] is not known, and it is ignored."
            ));
        }
    }
    config.enabled = match table.get("enabled") {
        None => false,
        Some(Toml::Boolean(b)) => *b,
        Some(_) => {
            notes.push("enabled in [swarm] must be true or false. The swarm uses false.".into());
            false
        }
    };
    let mut whole = |key: &str, default: u32, low: u32, high: u32| -> u32 {
        match table.get(key) {
            None => default,
            Some(Toml::Integer(n)) if (i64::from(low)..=i64::from(high)).contains(n) => *n as u32,
            Some(_) => {
                notes.push(format!(
                    "{key} in [swarm] must be a whole number from {low} to {high}. The swarm uses {default}."
                ));
                default
            }
        }
    };
    config.max_workers = whole(
        "max_workers",
        crate::swarm::MAX_WORKERS,
        1,
        crate::swarm::MAX_WORKERS_LIMIT,
    );
    let default_workers = crate::swarm::DEFAULT_WORKERS.min(config.max_workers);
    config.workers = whole("workers", default_workers, 1, config.max_workers);
    config.rounds = whole(
        "rounds",
        crate::swarm::DEFAULT_ROUNDS,
        0,
        crate::swarm::MAX_ROUNDS,
    );
    if let Some(raw) = table.get("timeout_seconds") {
        let seconds = match raw {
            Toml::Integer(n) => Some(*n as f64),
            Toml::Float(f) => Some(*f),
            _ => None,
        };
        match seconds {
            Some(s) if s > 0.0 => config.timeout_seconds = s,
            _ => notes.push(format!(
                "timeout_seconds in [swarm] must be a number above 0. The swarm uses {}.",
                format_g(crate::swarm::DEFAULT_TIMEOUT_SECONDS)
            )),
        }
    }
    config
}

/// `[codemode]` (`_codemode_config`): the table of `pi-python`, with another default for
/// `require_approval`. `defer_mcp` is a key of `pi-python` only, so it is known and unused.
fn read_codemode(value: Option<&Toml>, notes: &mut Vec<String>) -> crate::codemode::Settings {
    use crate::codemode::{Mode, Settings};
    let defaults = Settings::default();
    let table = match value {
        None => return defaults,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("codemode in agent.toml is not a table, and it is ignored.".into());
            return defaults;
        }
    };
    let keys = [
        "enabled",
        "mode",
        "defer_mcp",
        "require_approval",
        "timeout_seconds",
        "max_tool_calls",
        "max_output_kb",
    ];
    for key in table.keys().filter(|key| !keys.contains(&key.as_str())) {
        notes.push(format!(
            "The key \"{key}\" in [codemode] is not known, and it is ignored."
        ));
    }
    let mut flag = |key: &str, default: bool| match table.get(key) {
        None => default,
        Some(Toml::Boolean(on)) => *on,
        Some(_) => {
            notes.push(format!(
                "{key} in [codemode] must be true or false. The agent uses {default}."
            ));
            default
        }
    };
    let enabled = flag("enabled", defaults.mode != Mode::Off);
    let require_approval = flag("require_approval", defaults.require_approval);
    let on = match table.get("mode").map(|mode| {
        mode.as_str()
            .map(|mode| mode.trim().to_lowercase())
            .unwrap_or_default()
    }) {
        None => Mode::Hybrid,
        Some(mode) if mode == "hybrid" => Mode::Hybrid,
        Some(mode) if mode == "only" => Mode::Only,
        Some(_) => {
            notes.push(
                "mode in [codemode] must be \"hybrid\" or \"only\". The agent uses \"hybrid\"."
                    .into(),
            );
            Mode::Hybrid
        }
    };
    let timeout_seconds = match table.get("timeout_seconds").map(|value| match value {
        Toml::Integer(n) => *n as f64,
        Toml::Float(f) => *f,
        _ => f64::NAN,
    }) {
        None => defaults.timeout_seconds,
        Some(seconds) if (1.0..=600.0).contains(&seconds) => seconds,
        Some(_) => {
            notes.push(format!(
                "timeout_seconds in [codemode] must be a number from 1 to 600. The agent uses {} seconds.",
                format_g(defaults.timeout_seconds)
            ));
            defaults.timeout_seconds
        }
    };
    let mut whole = |key: &str, default: u32, low: u32, high: u32, unit: &str| match table.get(key)
    {
        None => default,
        Some(Toml::Integer(n)) if (i64::from(low)..=i64::from(high)).contains(n) => *n as u32,
        Some(_) => {
            notes.push(format!(
                "{key} in [codemode] must be a whole number from {low} to {high}. The agent uses {default}{unit}."
            ));
            default
        }
    };
    Settings {
        mode: if enabled { on } else { Mode::Off },
        require_approval,
        timeout_seconds,
        max_tool_calls: whole("max_tool_calls", defaults.max_tool_calls, 1, 500, ""),
        max_output_kb: whole("max_output_kb", defaults.max_output_kb, 4, 512, " KB"),
    }
}

/// `_task_tool_config`: only `enabled`.
fn read_task(value: Option<&Toml>, notes: &mut Vec<String>) -> TaskToolConfig {
    let mut config = TaskToolConfig::default();
    let table = match value {
        None => return config,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("task in agent.toml is not a table, and it is ignored.".into());
            return config;
        }
    };
    for key in table.keys() {
        if key != "enabled" {
            notes.push(format!(
                "The key \"{key}\" in [task] is not known, and it is ignored."
            ));
        }
    }
    match table.get("enabled") {
        None => {}
        Some(Toml::Boolean(b)) => config.enabled = *b,
        Some(_) => {
            notes.push("enabled in [task] must be true or false. The task tool stays on.".into())
        }
    }
    config
}

/// `_memory_config`: `remember` and `search_sessions`.
fn read_memory(value: Option<&Toml>, notes: &mut Vec<String>) -> MemoryConfig {
    let mut config = MemoryConfig::default();
    let table = match value {
        None => return config,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("memory in agent.toml is not a table, and it is ignored.".into());
            return config;
        }
    };
    for key in table.keys() {
        if key != "remember" && key != "search_sessions" {
            notes.push(format!(
                "The key \"{key}\" in [memory] is not known, and it is ignored."
            ));
        }
    }
    for (key, flag) in [
        ("remember", &mut config.remember),
        ("search_sessions", &mut config.search_sessions),
    ] {
        match table.get(key) {
            None => {}
            Some(Toml::Boolean(b)) => *flag = *b,
            Some(_) => {
                let stays = if *flag { "on" } else { "off" };
                notes.push(format!(
                    "{key} in [memory] must be true or false. It stays {stays}."
                ));
            }
        }
    }
    config
}

/// `[advisor]` of `agent.toml` (`AdvisorConfig` of `pi-python`).
///
/// The `advisor` tool exists only when `model` names a model of `[model]` or `[[models]]`
/// ([`AgentConfig::advisor_choice`]): it sends the whole conversation to that model. Empty (the
/// default) means no tool. `max_calls_per_turn` counts the calls from a prompt of the user to
/// the agent's answer. `thinking` is the advisor's own level; it reaches the provider only when
/// the model can reason.
#[derive(Debug, Clone, PartialEq)]
pub struct AdvisorConfig {
    pub model: String,
    pub thinking: ThinkingLevel,
    pub max_calls_per_turn: u32,
    pub timeout_seconds: f64,
}

pub const DEFAULT_ADVISOR_MAX_CALLS_PER_TURN: u32 = 3;
pub const MAX_ADVISOR_MAX_CALLS_PER_TURN: u32 = 20;
pub const DEFAULT_ADVISOR_TIMEOUT_SECONDS: f64 = 120.0;

impl Default for AdvisorConfig {
    fn default() -> Self {
        Self {
            model: String::new(),
            thinking: ThinkingLevel::Off,
            max_calls_per_turn: DEFAULT_ADVISOR_MAX_CALLS_PER_TURN,
            timeout_seconds: DEFAULT_ADVISOR_TIMEOUT_SECONDS,
        }
    }
}

/// `_advisor_config`: an entry that is not valid falls back to the default and leaves a note.
fn read_advisor(value: Option<&Toml>, notes: &mut Vec<String>) -> AdvisorConfig {
    let mut config = AdvisorConfig::default();
    let table = match value {
        None => return config,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("advisor in agent.toml is not a table, and it is ignored.".into());
            return config;
        }
    };
    for key in table.keys() {
        if !["model", "thinking", "max_calls_per_turn", "timeout_seconds"].contains(&key.as_str()) {
            notes.push(format!(
                "The key \"{key}\" in [advisor] is not known, and it is ignored."
            ));
        }
    }
    match table.get("model") {
        None => {}
        Some(Toml::String(model)) => config.model = model.trim().to_string(),
        Some(_) => {
            notes.push("model in [advisor] must be a string. The advisor tool is off.".into())
        }
    }
    if let Some(raw) = table.get("thinking") {
        match raw
            .as_str()
            .and_then(|t| ThinkingLevel::parse(&t.trim().to_lowercase()))
        {
            Some(level) => config.thinking = level,
            None => {
                let levels: Vec<String> = ThinkingLevel::ALL_DESC
                    .iter()
                    .rev()
                    .map(|l| format!("\"{}\"", l.as_str()))
                    .collect();
                notes.push(format!(
                    "thinking in [advisor] must be one of {}. The advisor uses \"off\".",
                    levels.join(", ")
                ));
            }
        }
    }
    if let Some(raw) = table.get("max_calls_per_turn") {
        match raw {
            Toml::Integer(n) if (1..=i64::from(MAX_ADVISOR_MAX_CALLS_PER_TURN)).contains(n) => {
                config.max_calls_per_turn = *n as u32
            }
            _ => notes.push(format!(
                "max_calls_per_turn in [advisor] must be a whole number from 1 to {MAX_ADVISOR_MAX_CALLS_PER_TURN}. The agent uses {DEFAULT_ADVISOR_MAX_CALLS_PER_TURN}."
            )),
        }
    }
    if let Some(raw) = table.get("timeout_seconds") {
        let seconds = match raw {
            Toml::Integer(n) => Some(*n as f64),
            Toml::Float(f) => Some(*f),
            _ => None,
        };
        match seconds {
            Some(s) if (MIN_BTW_TIMEOUT_SECONDS..=MAX_BTW_TIMEOUT_SECONDS).contains(&s) => {
                config.timeout_seconds = s
            }
            _ => notes.push(format!(
                "timeout_seconds in [advisor] must be a number from {} to {}. The agent uses {} seconds.",
                MIN_BTW_TIMEOUT_SECONDS as i64, MAX_BTW_TIMEOUT_SECONDS as i64,
                DEFAULT_ADVISOR_TIMEOUT_SECONDS as i64
            )),
        }
    }
    config
}

/// `[pdd_kit]` of `agent.toml`: the PDD Kit environment bridge ([`crate::pdd_kit`]).
///
/// Off by default. Read from the home file only (invariant 9), like every table here. `command`
/// is the `pdd-kit` program: an absolute path or a `~` path, never a bare name, so a file in the
/// project cannot stand in for it. `mcp` (on by default) also starts `pdd-kit mcp`, the server of
/// `ast_grep`; `pldb` (off by default) adds the remote paper search of the `pl-research` skill.
/// Both count only while `enabled` is true.
#[derive(Debug, Clone, PartialEq)]
pub struct PddKitConfig {
    pub enabled: bool,
    pub command: String,
    pub timeout_seconds: f64,
    pub mcp: bool,
    pub pldb: bool,
}

pub const DEFAULT_PDD_KIT_COMMAND: &str = "~/.local/bin/pdd-kit";
pub const DEFAULT_PDD_KIT_TIMEOUT_SECONDS: f64 = 30.0;
pub const MIN_PDD_KIT_TIMEOUT_SECONDS: f64 = 1.0;
pub const MAX_PDD_KIT_TIMEOUT_SECONDS: f64 = 120.0;

impl Default for PddKitConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            command: DEFAULT_PDD_KIT_COMMAND.to_string(),
            timeout_seconds: DEFAULT_PDD_KIT_TIMEOUT_SECONDS,
            mcp: true,
            pldb: false,
        }
    }
}

/// `[pdd_kit]`: an entry that is not valid falls back to the default and leaves a note.
fn read_pdd_kit(value: Option<&Toml>, notes: &mut Vec<String>) -> PddKitConfig {
    let mut config = PddKitConfig::default();
    let table = match value {
        None => return config,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("pdd_kit in agent.toml is not a table, and it is ignored.".into());
            return config;
        }
    };
    for key in table.keys() {
        if !["enabled", "command", "timeout_seconds", "mcp", "pldb"].contains(&key.as_str()) {
            notes.push(format!(
                "The key \"{key}\" in [pdd_kit] is not known, and it is ignored."
            ));
        }
    }
    match table.get("enabled") {
        None => {}
        Some(Toml::Boolean(b)) => config.enabled = *b,
        Some(_) => notes
            .push("enabled in [pdd_kit] must be true or false. The PDD Kit bridge is off.".into()),
    }
    match table.get("mcp") {
        None => {}
        Some(Toml::Boolean(b)) => config.mcp = *b,
        Some(_) => notes.push(
            "mcp in [pdd_kit] must be true or false. The agent starts the PDD Kit MCP server."
                .into(),
        ),
    }
    match table.get("pldb") {
        None => {}
        Some(Toml::Boolean(b)) => config.pldb = *b,
        Some(_) => notes.push(
            "pldb in [pdd_kit] must be true or false. The paper search (pldb) is off.".into(),
        ),
    }
    match table.get("command") {
        None => {}
        Some(Toml::String(text))
            if text.trim().starts_with('/') || text.trim().starts_with("~/") =>
        {
            config.command = text.trim().to_string()
        }
        Some(_) => notes.push(format!(
            "command in [pdd_kit] must be an absolute path or a path that starts with ~/. The agent uses {DEFAULT_PDD_KIT_COMMAND}."
        )),
    }
    if let Some(raw) = table.get("timeout_seconds") {
        let seconds = match raw {
            Toml::Integer(n) => Some(*n as f64),
            Toml::Float(f) => Some(*f),
            _ => None,
        };
        match seconds {
            Some(s) if (MIN_PDD_KIT_TIMEOUT_SECONDS..=MAX_PDD_KIT_TIMEOUT_SECONDS).contains(&s) => {
                config.timeout_seconds = s
            }
            _ => notes.push(format!(
                "timeout_seconds in [pdd_kit] must be a number from {} to {}. The agent uses {} seconds.",
                MIN_PDD_KIT_TIMEOUT_SECONDS as i64,
                MAX_PDD_KIT_TIMEOUT_SECONDS as i64,
                DEFAULT_PDD_KIT_TIMEOUT_SECONDS as i64
            )),
        }
    }
    config
}

/// `[mcp_apps]` of `agent.toml`: `enabled` (off by default). `pi-python` reads the same table.
fn read_mcp_apps(value: Option<&Toml>, notes: &mut Vec<String>) -> bool {
    let table = match value {
        None => return false,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("mcp_apps in agent.toml is not a table, and it is ignored.".into());
            return false;
        }
    };
    for key in table.keys().filter(|key| *key != "enabled") {
        notes.push(format!(
            "The key \"{key}\" in [mcp_apps] is not known, and it is ignored."
        ));
    }
    match table.get("enabled") {
        None => false,
        Some(Toml::Boolean(enabled)) => *enabled,
        Some(_) => {
            notes.push("enabled in [mcp_apps] must be true or false. MCP Apps are off.".into());
            false
        }
    }
}

/// `[intelligent_ui]` of `agent.toml`: `enabled` (off by default). `pi-python` reads the same table.
fn read_intelligent_ui(value: Option<&Toml>, notes: &mut Vec<String>) -> bool {
    let table = match value {
        None => return false,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("intelligent_ui in agent.toml is not a table, and it is ignored.".into());
            return false;
        }
    };
    for key in table.keys().filter(|key| *key != "enabled") {
        notes.push(format!(
            "The key \"{key}\" in [intelligent_ui] is not known, and it is ignored."
        ));
    }
    match table.get("enabled") {
        None => false,
        Some(Toml::Boolean(enabled)) => *enabled,
        Some(_) => {
            notes.push(
                "enabled in [intelligent_ui] must be true or false. Intelligent UI is off.".into(),
            );
            false
        }
    }
}

/// One entry of `[[post_edit_checks.commands]]`: a file glob and a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostEditCheck {
    pub files: String,
    pub command: String,
}

/// `[post_edit_checks]` of `agent.toml` (`PostEditChecksConfig` of `pi-python`; rule U1).
/// Off by default; see [`crate::post_edit`].
#[derive(Debug, Clone, PartialEq)]
pub struct PostEditChecksConfig {
    pub enabled: bool,
    pub commands: Vec<PostEditCheck>,
    pub timeout_seconds: f64,
    pub max_output_bytes: usize,
}

pub const DEFAULT_POST_EDIT_TIMEOUT_SECONDS: f64 = 60.0;
pub const MIN_POST_EDIT_TIMEOUT_SECONDS: f64 = 1.0;
pub const MAX_POST_EDIT_TIMEOUT_SECONDS: f64 = 600.0;
pub const DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES: usize = 4096;
pub const MIN_POST_EDIT_MAX_OUTPUT_BYTES: usize = 256;
pub const MAX_POST_EDIT_MAX_OUTPUT_BYTES: usize = 65536;

impl Default for PostEditChecksConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            commands: Vec::new(),
            timeout_seconds: DEFAULT_POST_EDIT_TIMEOUT_SECONDS,
            max_output_bytes: DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES,
        }
    }
}

impl PostEditChecksConfig {
    /// On, with at least one command.
    pub fn active(&self) -> bool {
        self.enabled && !self.commands.is_empty()
    }
}

/// `_post_edit_checks_config`: an entry that is not valid falls back to the default and
/// leaves a note.
fn read_post_edit_checks(value: Option<&Toml>, notes: &mut Vec<String>) -> PostEditChecksConfig {
    let mut config = PostEditChecksConfig::default();
    let table = match value {
        None => return config,
        Some(Toml::Table(table)) => table,
        Some(_) => {
            notes.push("post_edit_checks in agent.toml is not a table, and it is ignored.".into());
            return config;
        }
    };
    for key in table.keys() {
        if !["enabled", "commands", "timeout_seconds", "max_output_bytes"].contains(&key.as_str()) {
            notes.push(format!(
                "The key \"{key}\" in [post_edit_checks] is not known, and it is ignored."
            ));
        }
    }
    match table.get("enabled") {
        None => {}
        Some(Toml::Boolean(b)) => config.enabled = *b,
        Some(_) => notes.push(
            "enabled in [post_edit_checks] must be true or false. The checks are off.".into(),
        ),
    }
    match table.get("commands") {
        None => {}
        Some(Toml::Array(entries)) => {
            for (number, entry) in entries.iter().enumerate() {
                let field = |name: &str| {
                    entry
                        .get(name)
                        .and_then(Toml::as_str)
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                };
                match (field("files"), field("command")) {
                    (Some(files), Some(command)) => config.commands.push(PostEditCheck {
                        files: files.to_string(),
                        command: command.to_string(),
                    }),
                    _ => notes.push(format!(
                        "Entry {} of [[post_edit_checks.commands]] needs the strings files and command, and it is ignored.",
                        number + 1
                    )),
                }
            }
        }
        Some(_) => notes.push(
            "commands in [post_edit_checks] must be a list of tables ([[post_edit_checks.commands]]), and it is ignored."
                .into(),
        ),
    }
    if let Some(raw) = table.get("timeout_seconds") {
        let seconds = match raw {
            Toml::Integer(n) => Some(*n as f64),
            Toml::Float(f) => Some(*f),
            _ => None,
        };
        match seconds {
            Some(s) if (MIN_POST_EDIT_TIMEOUT_SECONDS..=MAX_POST_EDIT_TIMEOUT_SECONDS).contains(&s) => {
                config.timeout_seconds = s
            }
            _ => notes.push(format!(
                "timeout_seconds in [post_edit_checks] must be a number from {} to {}. The agent uses {} seconds.",
                MIN_POST_EDIT_TIMEOUT_SECONDS as i64,
                MAX_POST_EDIT_TIMEOUT_SECONDS as i64,
                DEFAULT_POST_EDIT_TIMEOUT_SECONDS as i64
            )),
        }
    }
    if let Some(raw) = table.get("max_output_bytes") {
        match raw {
            Toml::Integer(n)
                if (MIN_POST_EDIT_MAX_OUTPUT_BYTES as i64..=MAX_POST_EDIT_MAX_OUTPUT_BYTES as i64)
                    .contains(n) =>
            {
                config.max_output_bytes = *n as usize
            }
            _ => notes.push(format!(
                "max_output_bytes in [post_edit_checks] must be a whole number from {MIN_POST_EDIT_MAX_OUTPUT_BYTES} to {MAX_POST_EDIT_MAX_OUTPUT_BYTES}. The agent uses {DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES}."
            )),
        }
    }
    config
}

/// A session with `max_turns` of this many or more compacts by itself (`factory.py`).
pub const AUTO_COMPACT_MIN_TURNS: u32 = 30;

/// Where compaction starts, as `factory.py` has it (from Claude Code, 2026-12): the context is
/// compacted when it reaches the auto-compact window less the room for the model's answer
/// (20,000 tokens) and a buffer (13,000 tokens). The auto-compact window is the model's window,
/// but at most 400,000 tokens; `auto_compact_window` in agent.toml changes that most.
pub const AUTO_COMPACT_WINDOW: u64 = 400_000;
pub const AUTO_COMPACT_RESERVE: u64 = 20_000 + 13_000;
/// The largest `auto_compact_window` that agent.toml can give (`MAX_CONTEXT_WINDOW`).
pub const MAX_CONTEXT_WINDOW: i64 = 1_000_000_000;

/// `compaction_settings`: compaction starts when the context is larger than the auto-compact
/// window (the model's window, at most `auto_compact_window`, else [`AUTO_COMPACT_WINDOW`]) less
/// [`AUTO_COMPACT_RESERVE`]: 167,000 tokens of a 200,000-token window, about 367,000 of a
/// 1,000,000-token window. A small window keeps a share of itself instead: at most a quarter of
/// it stays free, and at most a third is kept as it is (`keep_recent_tokens`, 20,000 or less).
/// A choice with no window uses the placeholder window of the core, as `pi-python` does.
pub fn compaction_settings(
    choice: &ModelChoice,
    auto_compact: bool,
    auto_compact_window: Option<u64>,
) -> CompactionSettings {
    let defaults = CompactionSettings::default();
    let window = choice
        .context_window
        .unwrap_or_else(|| Model::new(MOCK_PROVIDER, "m").context_window);
    let compact_window = window.min(auto_compact_window.unwrap_or(AUTO_COMPACT_WINDOW));
    let start = compact_window
        .saturating_sub(AUTO_COMPACT_RESERVE.min(compact_window / 4))
        .max(1);
    CompactionSettings {
        auto_compact,
        // The harness compacts when the context is larger than `window - reserve_tokens`.
        reserve_tokens: window.saturating_sub(start).max(1),
        keep_recent_tokens: defaults.keep_recent_tokens.min(compact_window / 3).max(1),
        ..defaults
    }
}

impl AgentConfig {
    /// `auto_model_is_unknown`: `[auto] model` names an id that no `[model]` or `[[models]]`
    /// entry has. Empty means the model of the session, and that is never unknown. With such an
    /// id the model step has no model to ask, and every call that needs a judge asks
    /// (`model.no_model`).
    pub fn auto_model_is_unknown(&self) -> bool {
        let wanted = &self.auto.model;
        !wanted.is_empty() && self.models.iter().all(|m| &m.id != wanted)
    }

    pub fn agent_toml(&self) -> PathBuf {
        self.home.join("agent.toml")
    }

    /// `auto_compact_enabled`: `auto_compact` decides when it is set; else compaction is on
    /// for a session with `max_turns` of [`AUTO_COMPACT_MIN_TURNS`] or more, and for a model
    /// with a declared `context_window`. A model with no window does not compact by itself:
    /// the agent does not guess a window.
    pub fn auto_compact_enabled(&self, choice: &ModelChoice) -> bool {
        if let Some(on) = self.auto_compact {
            return on;
        }
        if self.max_turns.is_some_and(|n| n >= AUTO_COMPACT_MIN_TURNS) {
            return true;
        }
        choice.context_window.is_some()
    }

    pub fn default_choice(&self) -> &ModelChoice {
        &self.models[0]
    }

    pub fn choice(&self, id: &str) -> Option<&ModelChoice> {
        self.models.iter().find(|m| m.id == id)
    }

    /// The model of the `advisor` tool, or `None` when there is no tool: no `[advisor] model`,
    /// or one that no `[model]` or `[[models]]` entry has (rule R3 of the multi-agent spec: the
    /// advisor uses only a provider that the user configured).
    pub fn advisor_choice(&self) -> Option<&ModelChoice> {
        let wanted = &self.advisor.model;
        if wanted.is_empty() {
            return None;
        }
        self.choice(wanted)
    }
}

/// `_as_bool`: a TOML boolean, or a string that says yes (`1`, `true`, `yes`, `on`).
fn as_bool(value: Option<&Toml>, default: bool) -> bool {
    match value {
        None => default,
        Some(Toml::Boolean(b)) => *b,
        Some(Toml::String(s)) => matches!(
            s.trim().to_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Some(Toml::Integer(n)) => *n != 0,
        Some(Toml::Float(f)) => *f != 0.0,
        Some(_) => true,
    }
}

/// `_as_float`: a number, or a string that holds one.
fn as_float(value: Option<&Toml>, default: f64) -> f64 {
    match value {
        Some(Toml::Float(f)) => *f,
        Some(Toml::Integer(n)) => *n as f64,
        Some(Toml::Boolean(b)) => f64::from(u8::from(*b)),
        Some(Toml::String(s)) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}

/// `_as_int`: a whole number, a float (cut toward zero), or a string that holds a whole
/// number.
fn as_int(value: Option<&Toml>, default: i64) -> i64 {
    match value {
        Some(Toml::Integer(n)) => *n,
        Some(Toml::Float(f)) if f.is_finite() => f.trunc() as i64,
        Some(Toml::Boolean(b)) => i64::from(*b),
        Some(Toml::String(s)) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}

/// `_optional_str`: the text of a value, trimmed; nothing when it is empty.
fn optional_str(value: Option<&Toml>) -> Option<String> {
    let text = match value? {
        Toml::String(s) => s.trim().to_string(),
        Toml::Integer(n) => n.to_string(),
        Toml::Float(f) => f.to_string(),
        Toml::Boolean(b) => if *b { "True" } else { "False" }.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

/// The strings of a TOML list, each as Python's `str(item)` gives it, without empty ones.
fn string_list(value: Option<&Toml>, trim: bool) -> Vec<String> {
    let Some(Toml::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let text = match item {
                Toml::String(s) => s.clone(),
                Toml::Integer(n) => n.to_string(),
                Toml::Float(f) => f.to_string(),
                Toml::Boolean(b) => if *b { "True" } else { "False" }.to_string(),
                _ => return None,
            };
            if text.trim().is_empty() {
                return None;
            }
            Some(if trim { text.trim().to_string() } else { text })
        })
        .collect()
}

fn sub_table<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Table> {
    table.get(key).and_then(Toml::as_table)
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
    // `id`, else `model_id` (`config.py`). `model` is not a key of a model entry.
    let Some(id) = str_key(table, "id").or_else(|| str_key(table, "model_id")) else {
        if let Some(model) = str_key(table, "model") {
            notes.push(format!(
                "model = \"{model}\" in a model entry is not read: the key of the model id is \"id\""
            ));
        }
        return None;
    };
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
    let tokenizer = match table.get("tokenizer") {
        None => None,
        Some(Toml::String(name))
            if name == crate::token_count::TOKENIZER_NONE
                || crate::token_count::manifest().get(name).is_some() =>
        {
            Some(name.clone())
        }
        Some(_) => {
            let names: Vec<&str> = crate::token_count::manifest()
                .tokenizers
                .iter()
                .map(|t| t.name.as_str())
                .collect();
            notes.push(format!(
                "tokenizer of model {id} must be one of {} or \"{}\"; the model id picks it",
                names.join(", "),
                crate::token_count::TOKENIZER_NONE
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
        replay_reasoning: table.get("replay_reasoning").and_then(Toml::as_bool),
        reasoning: table.get("reasoning").and_then(Toml::as_bool),
        tokenizer,
        id,
    })
}

/// Where a TOML error is and what it is, without the text of the line: the `Display` of the
/// error quotes the line, and a line of `agent.toml` can hold a key (review finding 33). The
/// note goes to the chat.
fn toml_error_text(text: &str, error: &toml::de::Error) -> String {
    let message = error.message().trim_end_matches('\n');
    match error.span() {
        Some(span) => {
            let before = &text[..span.start.min(text.len())];
            let line = before.matches('\n').count() + 1;
            let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
            format!("line {line}, column {column}: {message}")
        }
        None => message.to_string(),
    }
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
                notes.push(format!(
                    "{} is not valid TOML: {}",
                    path.display(),
                    toml_error_text(&text, &e)
                ));
                None
            }
        })
        .unwrap_or_default();

    let permission = match table.get("permission") {
        None => PermissionMode::Ask,
        Some(raw) => match raw.as_str().and_then(PermissionMode::parse) {
            Some(mode) => mode,
            None => {
                notes.push(
                    "permission in agent.toml must be \"ask\", \"auto\" or \"always-approve\". The agent uses \"ask\"."
                        .into(),
                );
                PermissionMode::Ask
            }
        },
    };
    let thinking_level = match table.get("thinking_level") {
        None => ThinkingLevel::default(),
        Some(raw) => raw
            .as_str()
            .and_then(ThinkingLevel::parse)
            .unwrap_or_else(|| {
                let mut levels: Vec<String> = ThinkingLevel::ALL_DESC
                    .iter()
                    .rev()
                    .map(|l| format!("\"{}\"", l.as_str()))
                    .collect();
                let last = levels.pop().unwrap_or_default();
                notes.push(format!(
                    "thinking_level in agent.toml must be {} or {last}. The agent uses \"off\".",
                    levels.join(", ")
                ));
                ThinkingLevel::default()
            }),
    };

    // The model: `[model]`, with the flat keys of old files (`provider`, `model_id`,
    // `base_url`, `api_key_env` at the top) filling what it leaves out (`config.py`).
    let mut model = match table.get("model") {
        Some(Toml::Table(model)) => model.clone(),
        _ => toml::Table::new(),
    };
    for (flat, key) in [
        ("provider", "provider"),
        ("model_id", "model_id"),
        ("base_url", "base_url"),
        ("api_key_env", "api_key_env"),
    ] {
        if str_key(&model, key).is_none()
            && let Some(value) = table.get(flat).filter(|v| v.is_str())
        {
            model.insert(key.into(), value.clone());
        }
    }
    let mut models = Vec::new();
    if let Some(choice) = read_choice(&model, None, &mut notes) {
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
    let max_turns = match table.get("max_turns") {
        // A number too large for a `u32` is a limit that a session never reaches.
        Some(Toml::Integer(n)) if *n > 0 => u32::try_from(*n).ok(),
        _ => None,
    };
    let auto_compact = match table.get("auto_compact") {
        None => None,
        Some(Toml::Boolean(b)) => Some(*b),
        Some(_) => {
            notes.push(
                "auto_compact in agent.toml must be true or false, and it is ignored.".into(),
            );
            None
        }
    };
    // A float with no fraction counts as the whole number, as `pi-python` reads it.
    let auto_compact_window = match table.get("auto_compact_window") {
        None => None,
        Some(Toml::Integer(n)) if (1..=MAX_CONTEXT_WINDOW).contains(n) => Some(*n as u64),
        Some(Toml::Float(f))
            if f.fract() == 0.0 && *f >= 1.0 && *f <= MAX_CONTEXT_WINDOW as f64 =>
        {
            Some(*f as u64)
        }
        Some(_) => {
            notes.push(format!(
                "auto_compact_window in agent.toml must be a whole number of tokens from 1 to {MAX_CONTEXT_WINDOW}, and it is ignored."
            ));
            None
        }
    };
    let empty = toml::Table::new();
    let skills = sub_table(&table, "skills").unwrap_or(&empty);
    let prompt = sub_table(&table, "prompt").unwrap_or(&empty);
    let git = sub_table(&table, "git").unwrap_or(&empty);
    let extensions = sub_table(&table, "extensions").unwrap_or(&empty);
    // `paths or dirs`: an empty or false `paths` falls through to `dirs`; a value that is not
    // a list gives no folders.
    let truthy = |v: &Toml| match v {
        Toml::Array(a) => !a.is_empty(),
        Toml::String(s) => !s.is_empty(),
        Toml::Table(t) => !t.is_empty(),
        Toml::Boolean(b) => *b,
        Toml::Integer(n) => *n != 0,
        Toml::Float(f) => *f != 0.0,
        Toml::Datetime(_) => true,
    };
    let skills_dirs = match skills.get("paths").filter(|v| truthy(v)) {
        Some(paths) => string_list(Some(paths), false),
        None => string_list(skills.get("dirs"), false),
    };
    let include_builtin_skills = match skills.get("include_builtin") {
        None => true,
        Some(Toml::Boolean(b)) => *b,
        Some(_) => {
            notes.push(
                "include_builtin in [skills] must be true or false, and it is ignored.".into(),
            );
            true
        }
    };
    // `disabled`: a list of names; an empty or false value is no list, any other value is
    // ignored with a note (`skills.get("disabled") or []` in `config.py`).
    let disabled_skills = match skills.get("disabled") {
        Some(Toml::Array(_)) => string_list(skills.get("disabled"), true),
        Some(value) if truthy(value) => {
            notes.push(
                "disabled in [skills] must be a list of skill names, and it is ignored.".into(),
            );
            Vec::new()
        }
        _ => Vec::new(),
    };
    let default_project_trust = extensions
        .get("default_project_trust")
        .and_then(Toml::as_str)
        .and_then(|v| match v.trim().to_lowercase().as_str() {
            "ask" => Some(DefaultProjectTrust::Ask),
            "never" => Some(DefaultProjectTrust::Never),
            "always" => Some(DefaultProjectTrust::Always),
            _ => None,
        });
    let btw = read_btw(table.get("btw"), &mut notes);
    let bash_timeout_seconds = read_bash(table.get("bash"), &mut notes);
    let auto = read_auto(table.get("auto"), &mut notes);
    let advisor = read_advisor(table.get("advisor"), &mut notes);
    let swarm = read_swarm(table.get("swarm"), &mut notes);
    let codemode = read_codemode(table.get("codemode"), &mut notes);
    let task = read_task(table.get("task"), &mut notes);
    let memory = read_memory(table.get("memory"), &mut notes);
    let post_edit_checks = read_post_edit_checks(table.get("post_edit_checks"), &mut notes);
    let pdd_kit = read_pdd_kit(table.get("pdd_kit"), &mut notes);
    let mcp_apps = read_mcp_apps(table.get("mcp_apps"), &mut notes);
    let intelligent_ui = read_intelligent_ui(table.get("intelligent_ui"), &mut notes);
    if !advisor.model.is_empty() && !models.iter().any(|m| m.id == advisor.model) {
        notes.push(format!(
            "model in [advisor] is \"{}\", which is not the id of a model in [model] or [[models]]. The advisor tool is off.",
            advisor.model
        ));
    }
    if !btw.model.is_empty() && !models.iter().any(|m| m.id == btw.model) {
        notes.push(format!(
            "model in [btw] is \"{}\", which is not the id of a model in [model] or [[models]]. /btw falls back to the session model.",
            btw.model
        ));
    }
    AgentConfig {
        home: home.to_path_buf(),
        models,
        permission,
        thinking_level,
        max_turns,
        auto_compact,
        auto_compact_window,
        skills_dirs,
        include_builtin_skills,
        disabled_skills,
        no_context_files: as_bool(prompt.get("no_context_files"), false),
        custom_system_prompt: optional_str(prompt.get("custom_system_prompt")),
        custom_system_prompt_file: optional_str(prompt.get("custom_system_prompt_file")),
        append_system_prompt: optional_str(prompt.get("append_system_prompt")),
        append_system_prompt_file: optional_str(prompt.get("append_system_prompt_file")),
        context_files_hint_bytes: u64::try_from(as_int(
            prompt.get("context_files_hint_bytes"),
            crate::context_usage::CONTEXT_FILES_HINT_BYTES as i64,
        ))
        .unwrap_or(0),
        git_enabled: as_bool(git.get("enabled"), true),
        git_timeout_seconds: as_float(git.get("timeout_seconds"), 2.0),
        git_max_status_lines: as_int(git.get("max_status_lines"), 40),
        trust_project_extensions: as_bool(extensions.get("trust_project_extensions"), false),
        trusted_projects: string_list(extensions.get("trusted_projects"), true),
        default_project_trust,
        btw,
        bash_timeout_seconds,
        auto,
        advisor,
        swarm,
        codemode,
        task,
        memory,
        post_edit_checks,
        pdd_kit,
        mcp_apps,
        intelligent_ui,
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

/// Give the agent the pairs of `<home>/local.env`, never over a set variable. They go into the
/// overlay of [`zycode_core::env`], not into the environment of the process: the agent reads
/// them there and passes them to the programs that it starts, and a host that runs the agent in
/// its own process (`zypi`) keeps them out of its own children.
pub fn load_local_env(home: &Path) {
    let Ok(text) = std::fs::read_to_string(home.join("local.env")) else {
        return;
    };
    // The first line with a name wins (`add_defaults` keeps the first value); a variable of
    // the process wins over both.
    zycode_core::env::add_defaults(text.lines().filter_map(parse_local_env_line));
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
    fn replay_reasoning_is_what_the_entry_says_and_never_inherited() {
        let config = config_of(
            r#"
[model]
provider = "openai"
id = "a"
replay_reasoning = true
[[models]]
id = "b"
[[models]]
id = "c"
replay_reasoning = false
[[models]]
id = "d"
replay_reasoning = "yes"
"#,
        );
        let read: Vec<Option<bool>> = config
            .models
            .iter()
            .map(|m| m.to_model(ThinkingLevel::High).replay_reasoning)
            .collect();
        assert_eq!(read, [Some(true), None, Some(false), None]);
    }

    /// `tokenizer` of a model: a name of the manifest or `none`, never inherited; another value
    /// is a note and the model id picks the tokenizer (`_tokenizer` of `pi-python`).
    #[test]
    fn the_tokenizer_of_a_model_is_read_and_never_inherited() {
        let config = config_of(
            r#"
[model]
provider = "openai"
id = "deepseek-chat"
tokenizer = "deepseek-v3"
[[models]]
id = "b"
[[models]]
id = "c"
tokenizer = "none"
[[models]]
id = "d"
tokenizer = "llama"
"#,
        );
        let tokenizers: Vec<_> = config
            .models
            .iter()
            .map(|m| m.tokenizer.as_deref())
            .collect();
        assert_eq!(tokenizers, [Some("deepseek-v3"), None, Some("none"), None]);
        assert!(
            config
                .notes
                .iter()
                .any(|n| n.starts_with("tokenizer of model d must be one of")),
            "{:?}",
            config.notes
        );
    }

    #[test]
    fn no_file_means_the_mock_model() {
        let dir = tempfile::tempdir().unwrap();
        let config = load_config(dir.path());
        assert_eq!(config.default_choice().provider, MOCK_PROVIDER);
        assert_eq!(config.permission, PermissionMode::Ask);
    }

    fn config_of(text: &str) -> AgentConfig {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("agent.toml"), text).unwrap();
        load_config(dir.path())
    }

    #[test]
    fn codemode_is_on_by_default_and_reads_the_table_of_pi_python() {
        use crate::codemode::{Mode, Settings};
        assert_eq!(config_of("").codemode, Settings::default());
        assert_eq!(Settings::default().mode, Mode::Hybrid);
        assert_eq!(config_of("[codemode]\n").codemode, Settings::default());
        // Off is off, also with a mode.
        let off = config_of("[codemode]\nenabled = false\nmode = \"only\"\ndefer_mcp = false\n");
        assert_eq!(off.codemode.mode, Mode::Off);
        assert!(off.notes.is_empty(), "{:?}", off.notes);
        let set = config_of(
            "[codemode]\nmode = \"only\"\nrequire_approval = true\ntimeout_seconds = 30\nmax_tool_calls = 500\nmax_output_kb = 4\n",
        );
        assert_eq!(
            set.codemode,
            Settings {
                mode: Mode::Only,
                require_approval: true,
                timeout_seconds: 30.0,
                max_tool_calls: 500,
                max_output_kb: 4,
            }
        );
        assert!(set.notes.is_empty(), "{:?}", set.notes);
        let wrong = config_of(
            "[codemode]\nenabled = \"yes\"\nmode = \"all\"\ntimeout_seconds = 601\nmax_tool_calls = 0\nmax_output_kb = 2.5\nextra = 1\n",
        );
        assert_eq!(wrong.codemode, Settings::default());
        assert_eq!(wrong.notes.len(), 6, "{:?}", wrong.notes);
    }

    #[test]
    fn the_swarm_and_task_tables_read_as_in_python() {
        let config = config_of("");
        assert_eq!(config.swarm, SwarmConfig::default());
        assert!(!config.swarm.enabled && config.task.enabled);
        let set = config_of(
            "[swarm]\nenabled = true\nworkers = 5\nrounds = 0\ntimeout_seconds = 60\n[task]\nenabled = false\n",
        );
        assert_eq!(
            set.swarm,
            SwarmConfig {
                enabled: true,
                workers: 5,
                max_workers: 6,
                rounds: 0,
                timeout_seconds: 60.0,
            }
        );
        assert!(!set.task.enabled);
        assert!(set.notes.is_empty(), "{:?}", set.notes);

        let raised = config_of("[swarm]\nmax_workers = 12\nworkers = 8\n");
        assert_eq!(raised.swarm.max_workers, 12);
        assert_eq!(raised.swarm.workers, 8);
        assert!(raised.notes.is_empty(), "{:?}", raised.notes);

        let lowered = config_of("[swarm]\nmax_workers = 2\n");
        assert_eq!(lowered.swarm.max_workers, 2);
        assert_eq!(lowered.swarm.workers, 2);
        assert!(lowered.notes.is_empty(), "{:?}", lowered.notes);

        let bad_max = config_of("[swarm]\nmax_workers = 99\n");
        assert_eq!(bad_max.swarm.max_workers, 6);
        assert_eq!(
            bad_max.notes,
            ["max_workers in [swarm] must be a whole number from 1 to 32. The swarm uses 6."]
        );
        let bad = config_of(
            "[swarm]\nenabled = \"yes\"\nworkers = 9\nrounds = true\ntimeout_seconds = -1\ncolor = \"red\"\n[task]\nenabled = 1\nmode = \"x\"\n",
        );
        assert_eq!(bad.swarm, SwarmConfig::default());
        assert!(bad.task.enabled);
        assert_eq!(
            bad.notes,
            [
                "The key \"color\" in [swarm] is not known, and it is ignored.",
                "enabled in [swarm] must be true or false. The swarm uses false.",
                "workers in [swarm] must be a whole number from 1 to 6. The swarm uses 3.",
                "rounds in [swarm] must be a whole number from 0 to 3. The swarm uses 2.",
                "timeout_seconds in [swarm] must be a number above 0. The swarm uses 1800.",
                "The key \"mode\" in [task] is not known, and it is ignored.",
                "enabled in [task] must be true or false. The task tool stays on.",
            ]
        );
    }

    #[test]
    fn prefer_was_removed() {
        // `test_prefer_was_removed` of `pi-python`: the user turns swarm mode on with `/swarm`.
        let config = config_of("[swarm]\nprefer = true\n");
        assert_eq!(config.swarm, SwarmConfig::default());
        assert_eq!(
            config.notes,
            [
                "The key \"prefer\" in [swarm] was removed, and it is ignored. To turn on swarm mode, type /swarm on or /swarm <job>."
            ]
        );
    }

    #[test]
    fn the_context_files_hint_limit_is_read_from_the_prompt_table() {
        assert_eq!(config_of("").context_files_hint_bytes, 8192);
        let set = config_of("[prompt]\ncontext_files_hint_bytes = 4096\n");
        assert_eq!(set.context_files_hint_bytes, 4096);
        assert_eq!(
            config_of("[prompt]\ncontext_files_hint_bytes = 0\n").context_files_hint_bytes,
            0
        );
        assert_eq!(
            config_of("[prompt]\ncontext_files_hint_bytes = -5\n").context_files_hint_bytes,
            0
        );
    }

    #[test]
    fn model_id_is_read_as_the_id() {
        // `config.py`: `id`, else `model_id`, in `[model]` and in `[[models]]`.
        let config = config_of(
            "[model]\nprovider = \"openai\"\nmodel_id = \"a\"\n[[models]]\nmodel_id = \"b\"\n",
        );
        let ids: Vec<_> = config.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(config.default_choice().provider, "openai");
        let ours = |notes: &[String]| -> Vec<String> {
            notes
                .iter()
                .filter(|n| n.contains("post_edit_checks"))
                .cloned()
                .collect()
        };
        assert!(ours(&config.notes).is_empty(), "{:?}", config.notes);
    }

    #[test]
    fn the_flat_keys_of_old_files_give_the_model() {
        let config = config_of(
            "provider = \"openai\"\nmodel_id = \"flat\"\nbase_url = \"https://gw/v1\"\napi_key_env = \"GW_KEY\"\n",
        );
        let model = config.default_choice();
        assert_eq!(model.id, "flat");
        assert_eq!(model.provider, "openai");
        assert_eq!(model.base_url.as_deref(), Some("https://gw/v1"));
        assert_eq!(model.api_key_env.as_deref(), Some("GW_KEY"));
        // `[model]` wins over a flat key; a flat key fills what it leaves out.
        let config = config_of(
            "provider = \"anthropic\"\nbase_url = \"https://flat/v1\"\n[model]\nprovider = \"openai\"\nid = \"a\"\n",
        );
        assert_eq!(config.default_choice().provider, "openai");
        assert_eq!(
            config.default_choice().base_url.as_deref(),
            Some("https://flat/v1")
        );
    }

    #[test]
    fn a_model_key_is_not_the_id_and_says_so() {
        let config = config_of("[model]\nprovider = \"openai\"\nmodel = \"x\"\n");
        assert_eq!(config.default_choice().provider, MOCK_PROVIDER);
        assert_eq!(
            config.notes,
            ["model = \"x\" in a model entry is not read: the key of the model id is \"id\""]
        );
    }

    #[test]
    fn a_max_turns_too_large_for_the_type_is_no_limit() {
        assert_eq!(config_of("max_turns = 5\n").max_turns, Some(5));
        assert_eq!(config_of("max_turns = 4294967296\n").max_turns, None);
    }

    #[test]
    fn values_that_are_not_used_are_noted() {
        let config = config_of("permission = \"bogus\"\nthinking_level = \"bogus\"\n");
        assert_eq!(config.permission, PermissionMode::Ask);
        assert_eq!(config.thinking_level, ThinkingLevel::Off);
        assert_eq!(
            config.notes,
            [
                "permission in agent.toml must be \"ask\", \"auto\" or \"always-approve\". The agent uses \"ask\".",
                "thinking_level in agent.toml must be \"off\", \"minimal\", \"low\", \"medium\", \"high\", \"xhigh\" or \"max\". The agent uses \"off\".",
            ]
        );
        let config = config_of("permission = \"auto\"\n");
        assert_eq!(config.permission, PermissionMode::Auto);
        let ours = |notes: &[String]| -> Vec<String> {
            notes
                .iter()
                .filter(|n| n.contains("post_edit_checks"))
                .cloned()
                .collect()
        };
        assert!(ours(&config.notes).is_empty(), "{:?}", config.notes);
        let config = config_of("permission = [\n");
        assert_eq!(config.notes.len(), 1);
        assert!(
            config.notes[0].contains("is not valid TOML: line 2, column 1: "),
            "{:?}",
            config.notes
        );
        // The text of the broken line does not reach the note (a key without quotes).
        let config = config_of("[model]\nid = \"m\"\napi_key = sk-SECRETMARKER\n");
        assert_eq!(config.notes.len(), 1);
        assert!(
            config.notes[0].contains("line 3, column "),
            "{:?}",
            config.notes
        );
        assert!(
            !config.notes[0].contains("SECRETMARKER"),
            "{:?}",
            config.notes
        );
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

    /// `local.env` goes into the overlay of `zycode_core::env`, not into the environment of
    /// the process, and a variable of the process wins over it.
    #[test]
    fn local_env_goes_into_the_overlay_not_the_process() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("local.env"),
            "ZYCODE_TEST_LOCAL_ENV_ONLY=from-file\nPATH=/not/the/path\n",
        )
        .unwrap();
        load_local_env(dir.path());
        assert!(std::env::var_os("ZYCODE_TEST_LOCAL_ENV_ONLY").is_none());
        assert_eq!(
            zycode_core::env::var("ZYCODE_TEST_LOCAL_ENV_ONLY").as_deref(),
            Some("from-file")
        );
        assert_eq!(zycode_core::env::var_os("PATH"), std::env::var_os("PATH"));
    }
    /// `auto_compact_enabled` and `compaction_settings` give what `pi-python` gives.
    #[test]
    fn auto_compaction_and_its_limits_follow_the_window() {
        let model = "[model]\nprovider = \"openai\"\nid = \"m\"\n";
        let cases = [
            ("auto_compact = false\n", "context_window = 2000\n", false),
            ("max_turns = 30\n", "", true),
            ("max_turns = 29\n", "", false),
            ("", "context_window = 2000\n", true),
            ("auto_compact = 1\n", "", false),
        ];
        for (top, window, on) in cases {
            let config = config_of(&format!("{top}{model}{window}"));
            let choice = config.default_choice().clone();
            assert_eq!(config.auto_compact_enabled(&choice), on, "{top}{window}");
        }
        let noted = config_of(&format!("auto_compact = 1\n{model}"));
        assert!(noted.notes.contains(
            &"auto_compact in agent.toml must be true or false, and it is ignored.".into()
        ));
        // The numbers `pi-python` gives (`factory.compaction_settings`): compaction starts at
        // 167,000 tokens of a 200,000-token window and at 367,000 of a 1,000,000-token window.
        for (window, most, reserve, keep) in [
            (None, None, 32_000, 20_000),
            (Some(2000), None, 500, 666),
            (Some(3), None, 1, 1),
            (Some(10_000), None, 2_500, 3_333),
            (Some(100_000), None, 25_000, 20_000),
            (Some(132_000), None, 33_000, 20_000),
            (Some(200_000), None, 33_000, 20_000),
            (Some(1_000_000), None, 633_000, 20_000),
            (Some(1_000_000), Some(50_000), 962_500, 16_666),
            (Some(200_000), Some(500_000), 33_000, 20_000),
        ] {
            let mut choice = config_of(model).default_choice().clone();
            choice.context_window = window;
            let settings = compaction_settings(&choice, true, most);
            assert_eq!(
                (settings.reserve_tokens, settings.keep_recent_tokens),
                (reserve, keep),
                "{window:?} {most:?}"
            );
            assert!(settings.auto_compact && settings.enabled);
        }
        assert_eq!(
            config_of("auto_compact_window = 50000\n").auto_compact_window,
            Some(50_000)
        );
        assert_eq!(
            config_of("auto_compact_window = 50000.0\n").auto_compact_window,
            Some(50_000)
        );
        let note = "auto_compact_window in agent.toml must be a whole number of tokens from 1 to 1000000000, and it is ignored.";
        for bad in ["0", "-5", "1.5", "true", "\"9\"", "1000000001", "nan"] {
            let config = config_of(&format!(
                "auto_compact = true\nauto_compact_window = {bad}\n"
            ));
            assert_eq!(config.auto_compact_window, None, "{bad}");
            assert_eq!(config.notes, vec![note.to_string()], "{bad}");
        }
    }
    /// `[bash] timeout_seconds`, as `pi-python` reads it (`_bash_timeout_seconds`), with the same notes.
    #[test]
    fn the_bash_table_sets_the_default_time_limit() {
        for (text, seconds) in [
            ("", Some(600.0)),
            ("[bash]\n", Some(600.0)),
            ("[bash]\ntimeout_seconds = 90.5\n", Some(90.5)),
            ("[bash]\ntimeout_seconds = 2147483\n", Some(2_147_483.0)),
            ("[bash]\ntimeout_seconds = 0\n", None),
        ] {
            let config = config_of(text);
            assert_eq!(config.bash_timeout_seconds, seconds, "{text}");
            assert!(config.notes.is_empty(), "{:?}", config.notes);
        }
        for bad in ["-1", "true", "\"9\"", "nan", "inf", "2147484"] {
            let config = config_of(&format!("[bash]\ntimeout_seconds = {bad}\nmax = 1\n"));
            assert_eq!(config.bash_timeout_seconds, Some(600.0), "{bad}");
            assert_eq!(
                config.notes,
                [
                    "The key \"max\" in [bash] is not known, and it is ignored.",
                    "timeout_seconds in [bash] must be 0 (no limit) or a number not above 2147483. The agent uses 600 seconds.",
                ],
                "{bad}"
            );
        }
        assert_eq!(
            config_of("bash = 5\n").notes,
            ["bash in agent.toml is not a table, and it is ignored."]
        );
    }

    /// `[auto]` as `pi-python` reads it (`_auto_config`), with the same notes and problems.
    #[test]
    fn the_auto_table_is_read_with_notes_and_problems() {
        let config = config_of("");
        assert_eq!(config.auto, AutoConfig::default());
        assert_eq!(config.auto.classifier, AutoClassifier::Model);
        let config = config_of(
            "[auto]\nclassifier = \" RULES \"\nmodel = \" judge \"\ntimeout_seconds = 30\n\
             extra_roots = [\"/srv/data\", \"\", 3]\nprotected = [\"*.pem\", \" \"]\n\
             bash_timeout_seconds = 60.5\nbash_max_output_mb = 2\n",
        );
        let auto = &config.auto;
        assert_eq!(auto.classifier, AutoClassifier::Rules);
        assert_eq!(auto.model, "judge");
        assert_eq!(auto.timeout_seconds, 30.0);
        assert_eq!(auto.thinking_timeout_seconds, 30.0);
        assert_eq!(auto.extra_roots, ["/srv/data"]);
        assert_eq!(auto.protected, ["*.pem"]);
        assert_eq!(auto.bash_timeout_seconds, 60.5);
        assert_eq!(auto.bash_max_output_mb, 2);
        assert!(auto.problems.is_empty());
        assert!(config.auto_model_is_unknown());
        assert_eq!(
            config.notes,
            [
                "An entry of extra_roots in [auto] is not a folder, and it is ignored.",
                "An entry of extra_roots in [auto] is not a folder, and it is ignored.",
                "An entry of protected in [auto] is empty, and it is ignored.",
            ]
        );
        let config = config_of(
            "[auto]\nclassifier = \"llm\"\nmodel = 1\ntimeout_seconds = 0\nextra_roots = \"/x\"\n\
             protected = [1]\nbash_timeout_seconds = true\nbash_max_output_mb = 0.5\nmode = 1\n",
        );
        assert_eq!(config.auto.classifier, AutoClassifier::Rules);
        assert_eq!(config.auto.model, "");
        assert_eq!(
            config.auto.problems,
            ["An entry of protected in [auto] is not text."]
        );
        assert_eq!(
            config.notes,
            [
                "The key \"mode\" in [auto] is not known, and it is ignored.",
                "classifier in [auto] must be \"rules\" or \"model\". Auto uses \"rules\".",
                "model in [auto] must be the id of a model of this file, as text. Auto uses the model of the session.",
                "timeout_seconds in [auto] must be a number above 0 and not above 120. Auto uses 8 seconds.",
                "extra_roots in [auto] must be a list of folders, and it is ignored.",
                "bash_timeout_seconds in [auto] must be a number above 0 and not above 2147483. Auto uses 300 seconds.",
                "bash_max_output_mb in [auto] must be a whole number of 1 or more. Auto uses 64 MB.",
            ]
        );
        let config = config_of("[auto]\nprotected = \"*.pem\"\n");
        assert_eq!(
            config.auto.problems,
            ["protected in [auto] must be a list of globs."]
        );
        assert_eq!(
            config_of("auto = 1\n").notes,
            ["auto in agent.toml is not a table, and it is ignored."]
        );
    }

    /// `[btw]` as `pi-python` reads it, with the same notes.
    #[test]
    fn the_btw_table_is_read_with_notes() {
        let config = config_of(
            "[model]\nprovider = \"openai\"\nid = \"big\"\n[[models]]\nprovider = \"openai\"\nid = \"small\"\n[btw]\nmodel = \"small\"\nthinking = \"inherit\"\ntimeout_seconds = 45\n",
        );
        assert_eq!(
            config.btw,
            BtwConfig {
                model: "small".into(),
                inherit_thinking: true,
                timeout_seconds: 45.0
            }
        );
        let ours = |notes: &[String]| -> Vec<String> {
            notes
                .iter()
                .filter(|n| n.contains("post_edit_checks"))
                .cloned()
                .collect()
        };
        assert!(ours(&config.notes).is_empty(), "{:?}", config.notes);
        let config = config_of(
            "[model]\nprovider = \"openai\"\nid = \"big\"\n[btw]\nthinking = \"max\"\ntimeout_seconds = 1\nunknown_key = true\nmodel = \"nope\"\n",
        );
        assert_eq!(config.btw.timeout_seconds, 120.0);
        assert!(!config.btw.inherit_thinking);
        assert_eq!(
            config.notes,
            vec![
                "The key \"unknown_key\" in [btw] is not known, and it is ignored.",
                "thinking in [btw] must be \"off\" or \"inherit\". The agent uses \"off\".",
                "timeout_seconds in [btw] must be a number from 5 to 600. The agent uses 120 seconds.",
                "model in [btw] is \"nope\", which is not the id of a model in [model] or [[models]]. /btw falls back to the session model.",
            ]
        );
    }

    /// `[post_edit_checks]` as `pi-python` reads it, with the same notes (rule U1). Off by
    /// default.
    #[test]
    fn the_post_edit_checks_table_is_read_with_notes() {
        let config = config_of("");
        assert_eq!(config.post_edit_checks, PostEditChecksConfig::default());
        assert!(!config.post_edit_checks.active());
        let config = config_of(
            "[post_edit_checks]\nenabled = true\ntimeout_seconds = 30\nmax_output_bytes = 1000\n[[post_edit_checks.commands]]\nfiles = \"*.py\"\ncommand = \"ruff check {file}\"\n",
        );
        assert_eq!(
            config.post_edit_checks,
            PostEditChecksConfig {
                enabled: true,
                commands: vec![PostEditCheck {
                    files: "*.py".into(),
                    command: "ruff check {file}".into()
                }],
                timeout_seconds: 30.0,
                max_output_bytes: 1000,
            }
        );
        let ours = |notes: &[String]| -> Vec<String> {
            notes
                .iter()
                .filter(|n| n.contains("post_edit_checks"))
                .cloned()
                .collect()
        };
        assert!(ours(&config.notes).is_empty(), "{:?}", config.notes);
        let config = config_of(
            "[post_edit_checks]\nenabled = \"yes\"\ntimeout_seconds = 0\nmax_output_bytes = 10\nother = 1\n[[post_edit_checks.commands]]\nfiles = \"*.py\"\n[[post_edit_checks.commands]]\nfiles = \"*.rs\"\ncommand = \"cargo check\"\n",
        );
        assert_eq!(
            config.post_edit_checks,
            PostEditChecksConfig {
                commands: vec![PostEditCheck {
                    files: "*.rs".into(),
                    command: "cargo check".into()
                }],
                ..PostEditChecksConfig::default()
            }
        );
        // The same notes as pi-python (`test_the_table_is_read_with_notes`), in its order.
        assert_eq!(
            ours(&config.notes),
            [
                "The key \"other\" in [post_edit_checks] is not known, and it is ignored.",
                "enabled in [post_edit_checks] must be true or false. The checks are off.",
                "Entry 1 of [[post_edit_checks.commands]] needs the strings files and command, and it is ignored.",
                "timeout_seconds in [post_edit_checks] must be a number from 1 to 600. The agent uses 60 seconds.",
                "max_output_bytes in [post_edit_checks] must be a whole number from 256 to 65536. The agent uses 4096.",
            ]
        );
    }

    /// `[pdd_kit]`: off by default; bad values fall back with a note each.
    #[test]
    fn the_pdd_kit_table_is_read_with_notes() {
        assert_eq!(config_of("").pdd_kit, PddKitConfig::default());
        assert!(!PddKitConfig::default().enabled);
        let config = config_of(
            "[pdd_kit]\nenabled = true\ncommand = \"/opt/pdd/bin/pdd-kit\"\ntimeout_seconds = 5\n",
        );
        assert_eq!(
            config.pdd_kit,
            PddKitConfig {
                enabled: true,
                command: "/opt/pdd/bin/pdd-kit".into(),
                timeout_seconds: 5.0,
                mcp: true,
                pldb: false,
            }
        );
        assert!(config.notes.is_empty(), "{:?}", config.notes);
        let config = config_of("[pdd_kit]\nenabled = true\nmcp = false\npldb = true\n");
        assert!(!config.pdd_kit.mcp && config.pdd_kit.pldb);
        assert!(config.notes.is_empty(), "{:?}", config.notes);
        let config = config_of(
            "[pdd_kit]\nenabled = \"yes\"\ncommand = \"pdd-kit\"\ntimeout_seconds = 0\nother = 1\nmcp = 1\npldb = \"no\"\n",
        );
        assert_eq!(config.pdd_kit, PddKitConfig::default());
        assert_eq!(
            config.notes,
            vec![
                "The key \"other\" in [pdd_kit] is not known, and it is ignored.",
                "enabled in [pdd_kit] must be true or false. The PDD Kit bridge is off.",
                "mcp in [pdd_kit] must be true or false. The agent starts the PDD Kit MCP server.",
                "pldb in [pdd_kit] must be true or false. The paper search (pldb) is off.",
                "command in [pdd_kit] must be an absolute path or a path that starts with ~/. The agent uses ~/.local/bin/pdd-kit.",
                "timeout_seconds in [pdd_kit] must be a number from 1 to 120. The agent uses 30 seconds.",
            ]
        );
    }

    /// `[advisor]` as `pi-python` reads it, with the same notes. The tool is off by default.
    #[test]
    fn the_advisor_table_is_read_with_notes() {
        let config = config_of("[model]\nprovider = \"openai\"\nid = \"big\"\n");
        assert_eq!(config.advisor, AdvisorConfig::default());
        assert!(config.advisor_choice().is_none());
        let config = config_of(
            "[model]\nprovider = \"openai\"\nid = \"big\"\n[[models]]\nprovider = \"anthropic\"\nid = \"judge\"\n[advisor]\nmodel = \"judge\"\nthinking = \"high\"\nmax_calls_per_turn = 5\ntimeout_seconds = 30\n",
        );
        assert_eq!(
            config.advisor,
            AdvisorConfig {
                model: "judge".into(),
                thinking: ThinkingLevel::High,
                max_calls_per_turn: 5,
                timeout_seconds: 30.0
            }
        );
        assert_eq!(
            config.advisor_choice().map(|c| c.id.as_str()),
            Some("judge")
        );
        let ours = |notes: &[String]| -> Vec<String> {
            notes
                .iter()
                .filter(|n| n.contains("post_edit_checks"))
                .cloned()
                .collect()
        };
        assert!(ours(&config.notes).is_empty(), "{:?}", config.notes);
        let config = config_of(
            "[model]\nprovider = \"openai\"\nid = \"big\"\n[advisor]\nmodel = \"nope\"\nthinking = \"huge\"\nmax_calls_per_turn = 21\ntimeout_seconds = 1\nextra = 1\n",
        );
        assert_eq!(config.advisor.thinking, ThinkingLevel::Off);
        assert_eq!(config.advisor.max_calls_per_turn, 3);
        assert_eq!(config.advisor.timeout_seconds, 120.0);
        assert!(config.advisor_choice().is_none());
        assert_eq!(
            config.notes,
            vec![
                "The key \"extra\" in [advisor] is not known, and it is ignored.",
                "thinking in [advisor] must be one of \"off\", \"minimal\", \"low\", \"medium\", \"high\", \"xhigh\", \"max\". The advisor uses \"off\".",
                "max_calls_per_turn in [advisor] must be a whole number from 1 to 20. The agent uses 3.",
                "timeout_seconds in [advisor] must be a number from 5 to 600. The agent uses 120 seconds.",
                "model in [advisor] is \"nope\", which is not the id of a model in [model] or [[models]]. The advisor tool is off.",
            ]
        );
    }
}
