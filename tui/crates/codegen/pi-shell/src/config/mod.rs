pub use pi_config_types::{
    DEFAULT_RECENCY_DECAY, MemoryConfig, MemoryDreamConfig, MemoryDreamSettings,
    MemoryEmbeddingConfig, MemoryEmbeddingSettings, MemoryFlushConfig, MemoryFlushSettings,
    MemoryGcConfig, MemoryGcSettings, MemoryIndexConfig, MemoryIndexSettings,
    MemoryInitialInjectionConfig, MemoryInitialInjectionSettings, MemorySearchConfig,
    MemorySearchSettings, MemorySessionConfig, MemorySessionSettings, MemorySettings,
    MemoryWatcherConfig, MemoryWatcherSettings, MmrConfig, MmrSettings, PruningConfig,
    PruningSettings, TemporalDecayConfig, TemporalDecaySettings,
};
use serde::Deserialize;
/// Configuration for subagent (task tool) support.
///
/// Parsed from the `[subagents]` section of `~/.grok/config.toml` or
/// `.grok/config.toml`. Enabled by default; can be disabled via
/// `GROK_SUBAGENTS=0` env var or `[subagents] enabled = false`
/// in config.toml.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SubagentsConfig {
    /// Whether subagent support is enabled.
    pub enabled: bool,
    /// Raw `[subagents] max_depth` (i64 so out-of-range parses; clamped ≥1 at resolve).
    #[serde(default)]
    pub max_depth: Option<i64>,
    #[serde(default)]
    pub max_concurrent: Option<i64>,
    /// Concurrent subagent turn-sampling limit. See [`Self::resolve_sampling_limit`].
    #[serde(default)]
    pub sampling_limit: Option<i64>,
    /// `"queue"` or `"fail"`.
    #[serde(default)]
    pub limit_behavior: Option<String>,
    #[serde(default)]
    pub workflow_max_concurrent: Option<i64>,
    /// Per-subagent model ID overrides.
    /// Keys are agent names, values are model IDs that must exist in the
    /// available models registry. Parsed from `[subagents.models]` in config.toml.
    ///
    /// ```toml
    /// [subagents.models]
    /// explore = "grok-3-fast"
    /// plan = "grok-3"
    /// ```
    #[serde(default)]
    pub models: std::collections::HashMap<String, String>,
    /// Per-subagent enable/disable toggles.
    /// Keys are agent names, values are booleans.
    /// Omitted agents default to enabled (`true`).
    ///
    /// ```toml
    /// [subagents.toggle]
    /// explore = true
    /// plan = false
    /// ```
    #[serde(default)]
    pub toggle: std::collections::HashMap<String, bool>,
    /// Declarative subagent role definitions.
    ///
    /// ```toml
    /// [subagents.roles.researcher]
    /// description = "Deep research agent"
    /// default_capability_mode = "read-only"
    /// model = "grok-3"
    ///
    /// [subagents.roles.implementer]
    /// description = "Implementation agent with full access"
    /// default_capability_mode = "all"
    /// prompt_file = ".grok/prompts/implementer.md"
    /// ```
    #[serde(default)]
    pub roles: std::collections::HashMap<String, SubagentRole>,
    /// Named persona/SOUL definitions.
    ///
    /// ```toml
    /// [subagents.personas.researcher]
    /// instructions = "You are a thorough researcher. Always cite sources."
    ///
    /// [subagents.personas.concise]
    /// instructions = "Be extremely concise. No filler words."
    /// instructions_file = ".grok/personas/concise.md"
    /// ```
    #[serde(default)]
    pub personas: std::collections::HashMap<String, SubagentPersona>,
}
use pi_subagent_resolution::config::{SubagentPersona, SubagentRole};
/// Managed MCP connector fetching config (`[managed_mcps]` in config.toml).
///
/// See [`Self::resolve`] for full priority chain.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ManagedMcpsConfig {
    pub enabled: bool,
    pub gateway_tools_enabled: bool,
}
impl Default for ManagedMcpsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            gateway_tools_enabled: false,
        }
    }
}
/// Resolved model pin for the next-prompt suggestion call (tab-autocomplete
/// ghost text), `env > config.toml > remote` — see
/// [`ModelOverrideConfig::resolve`].
///
/// Unlike the other auxiliary overrides this does not collapse to a plain
/// model string: the consumer (`handle_suggest_prompt`) must distinguish
/// an explicit pin from "unpinned" (where the client hint and the built-in
/// `grok-build-0.1` default apply), and whether the pin came from the env
/// escape hatch. Every effective model except an env pin is catalog-guarded —
/// when the model is not in the shell's catalog (e.g. `grok-build-0.1` for
/// OAuth users, whose catalogs exclude it) the per-turn suggestion request is
/// skipped entirely rather than fired doomed. The env pin is deliberately
/// exempt so `GROK_PROMPT_SUGGESTIONS_MODEL` keeps working for models a
/// catalog does not list (mirrors the pager, which forwards the env value
/// without checking its catalog).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PromptSuggestModelPin {
    /// `GROK_PROMPT_SUGGESTIONS_MODEL` — used verbatim, bypasses the
    /// catalog guard.
    Env(String),
    /// `[models] prompt_suggestion` in config.toml, or the remote
    /// `prompt_suggestion_model` (remote settings) — catalog-guarded.
    Pinned(String),
    /// No explicit pin: the client hint, then the built-in default apply
    /// (both catalog-guarded).
    #[default]
    Unpinned,
}
/// Raw `[tools.media_gen]` counts; resolve via
/// [`ToolsConfig::resolve_max_parallel_image_gen_calls`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MediaGenToolsConfig {
    #[serde(default)]
    pub max_parallel_image_gen_calls: Option<i64>,
    #[serde(default)]
    pub max_parallel_video_gen_calls: Option<i64>,
}
/// Tool behavior configuration (`[tools]` in config.toml).
///
/// Controls cross-cutting tool behavior such as `.gitignore` filtering.
///
/// ```toml
/// [tools]
/// disable_zdr_incompatible_tools = true
/// # [tools.media_gen] — see MediaGenToolsConfig
/// # [tools.zdr_video_output_s3] — see ZdrVideoOutputS3Config
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    /// When `true`, all tools (including `read_file`) filter gitignored
    /// files. When `false` (default), each tool picks its own default.
    pub respect_gitignore: bool,
    /// Restrict tools whose pi API requires server-side artifact storage
    /// (currently just the video tools): without a valid
    /// `[tools.zdr_video_output_s3]` bucket they stay advertised but return
    /// setup guidance at call time. Intended for ZDR-bound teams via
    /// `~/.grok/managed_config.toml`. Defaults to `false`.
    pub disable_zdr_incompatible_tools: bool,
    /// Optional S3 bucket config for ZDR video output. When present (and
    /// valid), video tools presign an upload URL and pass it to the API so
    /// the generated video lands in a team-owned bucket instead of being
    /// downloaded locally. Only effective when `disable_zdr_incompatible_tools`
    /// is `true`. Populated from `[tools.zdr_video_output_s3]` in config.
    pub zdr_video_output_s3:
        Option<pi_tools::implementations::grok_build::video_gen::ZdrVideoOutputS3Config>,
    pub media_gen: MediaGenToolsConfig,
}
/// Storage mode for session persistence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StorageMode {
    /// Local JSONL only (default)
    #[default]
    Local,
    /// Local + HTTP flush at end of turn
    Writeback,
}
/// The `[skills]` table from an effective config, shared by the reload
/// dispatch and `grok inspect`.
/// Effective config: layers + campaign overlay (remote cache + `GROK_CAMPAIGNS_OVERRIDE`).
pub use crate::util::config::load_effective_config;
pub(crate) use pi_config::ConfigLayers;
pub use pi_config::{
    GROK_CONFIG_ENV, GROK_CONFIG_PATH_ENV, MDM_REQUIREMENTS_SOURCE, OverlaySource,
    RequirementsLayer, RequirementsSource, ResolvedOverlay, claude_managed_settings_probe_path,
    load_config_file, load_from_disk, load_managed_config, load_merged_requirements,
    load_system_managed_config, load_toml_file, requirements_layers, resolved_env_overlay,
    system_config_dir, user_grok_home,
};
/// A sandbox profile a launch asks for, as reported by [`requested_sandbox_profile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedSandbox {
    /// The requested profile name. Never `off`.
    pub profile: String,
    /// The layer that asked for it: `requirement`, `cli`, `env` or `config`.
    pub source: String,
    /// False when a deployment requirement fixes the profile, so `--sandbox off` cannot lift it.
    pub overridable: bool,
}
/// The sandbox profile this launch asks for, or `None` when it asks for none (`off`).
///
/// Resolves exactly like [`apply_sandbox`] (deployment requirement > `--sandbox` >
/// `GROK_SANDBOX` > `[sandbox].profile`) but applies nothing. Print mode (`zypi -p`) hands the
/// whole run to the agent process before `apply_sandbox` runs, so its caller uses this to refuse
/// to start instead of running the agent unsandboxed.
pub fn requested_sandbox_profile(cli_profile: Option<&str>) -> Option<RequestedSandbox> {
    let config = crate::agent::config::SandboxSettingsConfig::from_effective_config();
    let req = load_merged_requirements();
    let profile_req = req
        .as_ref()
        .and_then(|v| v.get("sandbox")?.get("profile")?.as_str());
    requested_sandbox(&config, cli_profile, profile_req)
}
fn requested_sandbox(
    config: &crate::agent::config::SandboxSettingsConfig,
    cli_profile: Option<&str>,
    requirement: Option<&str>,
) -> Option<RequestedSandbox> {
    let resolved = config.resolve_profile(cli_profile, requirement);
    // `ProfileName` parsing never fails: a name that is not built in is a custom profile, which
    // `apply_sandbox` refuses to run without. Only `off` (or its alias `none`) means "no sandbox".
    match resolved.value.parse::<pi_sandbox::ProfileName>() {
        Ok(pi_sandbox::ProfileName::Off) => None,
        _ => Some(RequestedSandbox {
            overridable: resolved.source != crate::agent::config::ConfigSource::Requirement,
            source: resolved.source.to_string(),
            profile: resolved.value,
        }),
    }
}
/// Resolve sandbox profile and apply OS-level enforcement. Called once at startup.
///
/// `cli_profile` is the resumed/forced base profile (a resumed session's saved
/// profile, or an explicit `--sandbox`); it wins over a fresh env/config read.
pub fn apply_sandbox(
    sandbox_config: Option<&crate::agent::config::SandboxSettingsConfig>,
    cli_profile: Option<&str>,
    cwd: Option<&std::path::Path>,
) {
    let owned;
    let config = match sandbox_config {
        Some(c) => c,
        None => {
            owned = crate::agent::config::SandboxSettingsConfig::from_effective_config();
            &owned
        }
    };
    let req = load_merged_requirements();
    let profile_req = req
        .as_ref()
        .and_then(|v| v.get("sandbox")?.get("profile")?.as_str());
    let auto_allow_req = req
        .as_ref()
        .and_then(|v| v.get("sandbox")?.get("auto_allow_bash")?.as_bool());
    let resolved = config.resolve_profile(cli_profile, profile_req);
    pi_sandbox::set_auto_allow_bash(config.resolve_auto_allow_bash(auto_allow_req).value);
    let sandbox_profile: pi_sandbox::ProfileName = resolved.value.parse().unwrap_or_else(|e| {
        eprintln!("warning: {e}, defaulting to no sandbox");
        pi_sandbox::ProfileName::Off
    });
    pi_sandbox::set_configured_profile(&resolved.value);
    let workspace = cwd
        .and_then(|p| dunce::canonicalize(p).ok())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    #[cfg(target_os = "linux")]
    let requires_read_deny = pi_sandbox::requires_read_deny(&sandbox_profile, &workspace);
    #[cfg(target_os = "linux")]
    let requires_hook_write_deny =
        pi_sandbox::requires_hook_write_deny(&sandbox_profile, &workspace);
    #[cfg(target_os = "linux")]
    let requires_bwrap = requires_read_deny || requires_hook_write_deny;
    #[cfg(target_os = "linux")]
    {
        let refuse_unprotected = |cause: &str| {
            eprintln!(
                "error: this sandbox could not enforce its deny list on Linux: \
                 {cause} Refusing to start with denied paths unprotected."
            );
        };
        match pi_sandbox::bwrap_reexec_for_profile(&sandbox_profile, &workspace) {
            Some(mut cmd) => {
                use std::os::unix::process::CommandExt;
                let err = cmd.exec();
                if requires_bwrap {
                    refuse_unprotected(&format!(
                        "bwrap exec failed: {err}. Install bubblewrap with \
                         `apt install -y bubblewrap`."
                    ));
                    std::process::exit(1);
                }
                eprintln!(
                    "WARNING: bwrap exec failed: {err}. \
                     Falling back to Landlock sandbox. \
                     Install bubblewrap: apt install -y bubblewrap"
                );
            }
            None if requires_bwrap && pi_sandbox::is_inside_bwrap() => {
                if requires_hook_write_deny
                    && let Err(e) = pi_sandbox::verify_hook_write_deny_enforced()
                {
                    eprintln!(
                        "error: sandbox reports bwrap but required hook write-deny \
                         mounts are missing or writable ({e}); refusing to start \
                         (possible __GROK_INSIDE_BWRAP spoof)"
                    );
                    std::process::exit(1);
                }
            }
            None if requires_bwrap => {
                refuse_unprotected(
                    "the deny list could not be prepared; see the error above \
                     for the specific cause.",
                );
                std::process::exit(1);
            }
            None => {}
        }
    }
    if sandbox_profile != pi_sandbox::ProfileName::Off {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let requires_protection = {
            let is_custom = matches!(sandbox_profile, pi_sandbox::ProfileName::Custom(_));
            let needs_hooks = pi_sandbox::requires_hook_write_deny(&sandbox_profile, &workspace);
            is_custom || needs_hooks
        };
        let mut sandbox = pi_sandbox::SandboxManager::new(sandbox_profile, &workspace);
        if let Err(e) = sandbox.apply(&workspace) {
            eprintln!("warning: sandbox could not be applied: {e}");
        }
        // `apply` also returns `Ok` when the platform cannot enforce the profile (Linux without
        // Landlock) and the run goes on without one. The status bar says so once the TUI is up;
        // this is for the terminal before it and after it.
        if let Some(reason) = sandbox.not_enforced() {
            eprintln!(
                "{}",
                pi_sandbox::not_enforced_warning(&sandbox.profile().to_string(), reason)
            );
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            #[cfg(target_os = "macos")]
            let unappliable = requires_protection && !sandbox.is_applied();
            #[cfg(target_os = "linux")]
            let unappliable =
                requires_protection && !sandbox.is_applied() && !pi_sandbox::is_inside_bwrap();
            if unappliable {
                eprintln!(
                    "error: could not apply the '{}' sandbox profile; see the \
                     warning above for the cause. Refusing to start with its \
                     protections missing.",
                    sandbox.profile()
                );
                std::process::exit(1);
            }
            #[cfg(target_os = "linux")]
            if requires_hook_write_deny
                && pi_sandbox::is_inside_bwrap()
                && let Err(e) = pi_sandbox::verify_hook_write_deny_enforced()
            {
                eprintln!(
                    "error: required hook write-deny mounts not verified after apply ({e}); \
                     refusing to start"
                );
                std::process::exit(1);
            }
        }
        sandbox.install();
    }
}
pub(crate) use pi_config::deep_merge_toml;
#[cfg(test)]
pub(crate) mod test_env_locks;
#[cfg(test)]
mod tests;
