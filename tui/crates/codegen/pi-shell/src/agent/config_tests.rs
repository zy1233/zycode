use super::*;
use pi_test_support::EnvGuard;
use serial_test::serial;
/// `AutoModeConfig` parses identically from a local `[auto_mode]` TOML table
/// and an equivalent remote settings JSON object (serde is format-agnostic). The
/// lean shape is all scalars/enums, so no custom tolerant deser is needed.
#[test]
fn auto_mode_config_parses_from_toml_and_json_equivalently() {
    use pi_workspace::permission::ClassifierPromptType;
    let toml_src = r#"
enabled = true
prompt_type = "no_user_tool_prefix"
classifier_model = "grok-4.5"
classify_timeout_ms = 45000
reasoning_effort = "low"
"#;
    let from_toml: AutoModeConfig = toml::from_str(toml_src).unwrap();
    let json = serde_json::json!({
        "enabled": true,
        "prompt_type": "no_user_tool_prefix",
        "classifier_model": "grok-4.5",
        "classify_timeout_ms": 45000,
        "reasoning_effort": "low"
    });
    let from_json: AutoModeConfig = serde_json::from_value(json).unwrap();
    assert_eq!(
        serde_json::to_value(&from_toml).unwrap(),
        serde_json::to_value(&from_json).unwrap()
    );
    for cfg in [&from_toml, &from_json] {
        assert_eq!(cfg.enabled, Some(true));
        assert_eq!(
            cfg.prompt_type,
            Some(ClassifierPromptType::NoUserToolPrefix)
        );
        assert_eq!(cfg.classifier_model.as_deref(), Some("grok-4.5"));
        assert_eq!(cfg.classify_timeout_ms, Some(45_000));
        assert_eq!(cfg.reasoning_effort, Some(ReasoningEffort::Low));
    }
    let empty: AutoModeConfig = toml::from_str("").unwrap();
    assert_eq!(serde_json::to_value(&empty).unwrap(), serde_json::json!({}));
}
/// `prompt_type` wire values are the snake_case `ClassifierPromptType` names.
#[test]
fn auto_mode_prompt_type_parses_snake_case() {
    use pi_workspace::permission::ClassifierPromptType;
    for (s, variant) in [
        ("full", ClassifierPromptType::Full),
        (
            "no_user_tool_prefix",
            ClassifierPromptType::NoUserToolPrefix,
        ),
        ("bare_instructions", ClassifierPromptType::BareInstructions),
        ("just_command", ClassifierPromptType::JustCommand),
    ] {
        let cfg: AutoModeConfig = toml::from_str(&format!("prompt_type = \"{s}\"")).unwrap();
        assert_eq!(cfg.prompt_type, Some(variant));
    }
}
#[test]
fn laziness_detector_default_is_all_disabled() {
    let cfg = LazinessDetectorPerModelConfig::default();
    assert!(!cfg.enabled);
    assert_eq!(cfg.max_nudges_per_session, 0);
    assert_eq!(cfg.idle_threshold_ms, None);
    assert_eq!(cfg.min_confidence, None);
    assert_eq!(
        cfg.include_reasoning, None,
        "include_reasoning defaults to None so the harness default applies",
    );
}
#[test]
fn laziness_detector_absent_block_deserializes_to_default() {
    let json = serde_json::json!({
        "model": "test",
        "base_url": "https://test.api/v1",
        "context_window": 200_000,
    });
    let entry: ModelEntryConfig =
        serde_json::from_value(json).expect("ModelEntryConfig deserializes without detector");
    assert_eq!(
        entry.laziness_detector,
        LazinessDetectorPerModelConfig::default()
    );
}
#[test]
fn laziness_detector_block_round_trips_through_serde() {
    let json = serde_json::json!({
        "enabled": true,
        "max_nudges_per_session": 3,
        "idle_threshold_ms": 15_000,
        "min_confidence": 0.8,
        "include_reasoning": false,
    });
    let cfg: LazinessDetectorPerModelConfig =
        serde_json::from_value(json).expect("deserialize populated block");
    assert!(cfg.enabled);
    assert_eq!(cfg.max_nudges_per_session, 3);
    assert_eq!(cfg.idle_threshold_ms, Some(15_000));
    assert_eq!(cfg.min_confidence, Some(0.8));
    assert_eq!(cfg.include_reasoning, Some(false));
}
/// Pins all three states of the per-model `include_reasoning`
/// override (`Some(true)`, `Some(false)`, absent → `None`) so a
/// future drift on the `#[serde(default)]` attribute or the field
/// type fails the test rather than silently changing the resolved
/// default.
#[test]
fn laziness_detector_include_reasoning_serde_states() {
    let some_true: LazinessDetectorPerModelConfig =
        serde_json::from_value(serde_json::json!({ "include_reasoning": true }))
            .expect("Some(true)");
    assert_eq!(some_true.include_reasoning, Some(true));
    let some_false: LazinessDetectorPerModelConfig =
        serde_json::from_value(serde_json::json!({ "include_reasoning": false }))
            .expect("Some(false)");
    assert_eq!(some_false.include_reasoning, Some(false));
    let absent: LazinessDetectorPerModelConfig =
        serde_json::from_value(serde_json::json!({})).expect("absent → None");
    assert_eq!(absent.include_reasoning, None);
}
#[test]
fn shell_environment_policy_known_keys_track_the_policy_struct() {
    let pi_tools::util::ShellEnvironmentPolicy {
        inherit: _,
        ignore_default_excludes: _,
        exclude: _,
        set: _,
        include_only: _,
    } = pi_tools::util::ShellEnvironmentPolicy::default();
    let ShellEnvironmentPolicyKnownKeys {
        inherit: _,
        ignore_default_excludes: _,
        exclude: _,
        set: _,
        include_only: _,
    } = ShellEnvironmentPolicyKnownKeys::default();
}
#[test]
fn env_keys_deser_string_or_array() {
    let one: EnvKeys = serde_json::from_str(r#""ANTHROPIC_AUTH_TOKEN""#).unwrap();
    assert_eq!(one.names(), vec!["ANTHROPIC_AUTH_TOKEN"]);
    let many: EnvKeys =
        serde_json::from_str(r#"["ANTHROPIC_AUTH_TOKEN", "LC_ANTHROPIC_AUTH_TOKEN"]"#).unwrap();
    assert_eq!(
        many.names(),
        vec!["ANTHROPIC_AUTH_TOKEN", "LC_ANTHROPIC_AUTH_TOKEN"]
    );
    let ser = serde_json::to_value(&one).unwrap();
    assert_eq!(ser, serde_json::json!("ANTHROPIC_AUTH_TOKEN"));
    let ser_many = serde_json::to_value(&many).unwrap();
    assert_eq!(
        ser_many,
        serde_json::json!(["ANTHROPIC_AUTH_TOKEN", "LC_ANTHROPIC_AUTH_TOKEN"])
    );
}
#[test]
fn env_keys_single_and_array_are_semantically_equal() {
    let from_array: EnvKeys = serde_json::from_str(r#"["X"]"#).unwrap();
    assert_eq!(EnvKeys::new(["X"]), from_array);
    let from_string: EnvKeys = serde_json::from_str(r#""X""#).unwrap();
    assert_eq!(EnvKeys::new(["X"]), from_string);
}
/// Pinning a team via `force_login_team_uuid` implies API-key auth is
/// disabled even without an explicit `disable_api_key_auth` (team
/// membership can't be verified from a bare API key, so it needs IdP login).
#[test]
fn force_login_team_uuid_implies_api_key_auth_disabled() {
    use crate::auth::{ForceLoginTeam, GrokComConfig};
    let base = GrokComConfig {
        disable_api_key_auth: None,
        force_login_team_uuid: None,
        ..GrokComConfig::default()
    };
    assert!(!base.api_key_auth_disabled());
    assert!(
        GrokComConfig {
            disable_api_key_auth: Some(true),
            ..base.clone()
        }
        .api_key_auth_disabled()
    );
    assert!(
        GrokComConfig {
            force_login_team_uuid: Some(ForceLoginTeam::Single("team-x".into())),
            ..base
        }
        .api_key_auth_disabled()
    );
}
#[test]
fn config_models_default_is_not_overwritten_by_default_models_json() {
    let config_default = Some("custom-byok-model");
    let remote_settings_default = Some("remote-settings-model");
    let resolved = resolve_string_flag(
        None,
        "GROK_DEFAULT_MODEL_TEST_NONEXISTENT",
        config_default,
        remote_settings_default,
    );
    let resolved = resolved.expect("should resolve to a value");
    assert_eq!(resolved.value, "custom-byok-model");
    assert_eq!(
        resolved.source,
        ConfigSource::Config,
        "[models] default from config.toml must beat remote settings and compiled-in defaults"
    );
}
fn isolate_compat_env() -> Vec<EnvGuard> {
    COMPAT_CELLS
        .into_iter()
        .map(|cell| EnvGuard::unset(cell.env_var()))
        .collect()
}
fn parse_compat(source: &str) -> CompatConfigToml {
    let raw: toml::Value = toml::from_str(source).unwrap();
    raw.get("compat").unwrap().clone().try_into().unwrap()
}
fn assert_session_one_disabled(config: CompatConfig, expected: CompatVendor) {
    for cell in COMPAT_CELLS {
        if cell.surface() == CompatSurface::Sessions {
            assert_eq!(
                config.value(cell),
                cell.vendor() != expected,
                "{}.sessions",
                cell.vendor().as_str()
            );
        }
    }
}
fn remote_settings_with(key: CompatRemoteKey, value: bool) -> crate::util::config::RemoteSettings {
    let mut remote = crate::util::config::RemoteSettings::default();
    match key {
        CompatRemoteKey::CursorSkills => remote.cursor_skills_enabled = Some(value),
        CompatRemoteKey::CursorRules => remote.cursor_rules_enabled = Some(value),
        CompatRemoteKey::CursorAgents => remote.cursor_agents_enabled = Some(value),
        CompatRemoteKey::CursorMcps => remote.cursor_mcps_enabled = Some(value),
        CompatRemoteKey::CursorHooks => remote.cursor_hooks_enabled = Some(value),
        CompatRemoteKey::CursorSessions => remote.cursor_sessions_enabled = Some(value),
        CompatRemoteKey::ClaudeSkills => remote.claude_skills_enabled = Some(value),
        CompatRemoteKey::ClaudeRules => remote.claude_rules_enabled = Some(value),
        CompatRemoteKey::ClaudeAgents => remote.claude_agents_enabled = Some(value),
        CompatRemoteKey::ClaudeMcps => remote.claude_mcps_enabled = Some(value),
        CompatRemoteKey::ClaudeHooks => remote.claude_hooks_enabled = Some(value),
        CompatRemoteKey::ClaudeSessions => remote.claude_sessions_enabled = Some(value),
        CompatRemoteKey::CodexSessions => remote.codex_sessions_enabled = Some(value),
    }
    remote
}
#[test]
#[serial]
fn resolve_compat_defaults_match_registry() {
    let _env = isolate_compat_env();
    assert_eq!(
        resolve_compat_config(&CompatConfigToml::default(), None),
        CompatConfig::default()
    );
}
#[test]
#[serial]
fn resolve_compat_toml_sessions_disable_independently() {
    let _env = isolate_compat_env();
    for (vendor, section) in [
        (CompatVendor::Cursor, "cursor"),
        (CompatVendor::Claude, "claude"),
        (CompatVendor::Codex, "codex"),
    ] {
        let config = parse_compat(&format!("[compat.{section}]\nsessions = false"));
        assert_session_one_disabled(resolve_compat_config(&config, None), vendor);
    }
}
#[test]
#[serial]
fn resolve_raw_compat_sessions_fails_closed_per_vendor() {
    let _env = isolate_compat_env();
    let raw: toml::Value = toml::from_str(
        r#"
[compat.cursor]
sessions = "malformed"
[compat.claude]
sessions = false
[compat.codex]
hooks = "unrelated malformed field"
"#,
    )
    .unwrap();
    let resolved = resolve_compat_sessions_from_raw(Ok(&raw), None);
    assert!(!resolved.cursor.sessions);
    assert!(!resolved.claude.sessions);
    assert!(resolved.codex.sessions);
}
#[test]
#[serial]
fn resolve_raw_compat_sessions_keeps_absent_and_valid_cells_independent() {
    let _env = isolate_compat_env();
    let raw: toml::Value = toml::from_str(
        r#"
[compat.cursor]
sessions = false
hooks = "malformed but irrelevant"
[compat.claude]
sessions = true
"#,
    )
    .unwrap();
    let remote = crate::util::config::RemoteSettings {
        codex_sessions_enabled: Some(false),
        ..Default::default()
    };
    let resolved = resolve_compat_sessions_from_raw(Ok(&raw), Some(&remote));
    assert!(!resolved.cursor.sessions);
    assert!(resolved.claude.sessions);
    assert!(!resolved.codex.sessions);
}
#[test]
fn compat_config_cell_is_tolerant_and_fail_closed_per_cell() {
    let raw: toml::Value = toml::from_str(
        r#"
[compat.cursor]
skills = false
rules = "malformed"
[compat.claude]
hooks = true
"#,
    )
    .unwrap();
    let cell = |vendor, surface| {
        COMPAT_CELLS
            .into_iter()
            .find(|cell| cell.vendor() == vendor && cell.surface() == surface)
            .unwrap()
    };
    assert_eq!(
        compat_config_cell(Ok(&raw), cell(CompatVendor::Cursor, CompatSurface::Skills)),
        Ok(Some(false))
    );
    assert_eq!(
        compat_config_cell(Ok(&raw), cell(CompatVendor::Cursor, CompatSurface::Rules)),
        Err(CompatConfigCellError::Malformed)
    );
    assert_eq!(
        compat_config_cell(Ok(&raw), cell(CompatVendor::Claude, CompatSurface::Hooks)),
        Ok(Some(true))
    );
    assert_eq!(
        compat_config_cell(Ok(&raw), cell(CompatVendor::Codex, CompatSurface::Sessions)),
        Ok(None)
    );
    assert_eq!(
        compat_config_cell(Err(()), cell(CompatVendor::Claude, CompatSurface::Sessions)),
        Err(CompatConfigCellError::Unavailable)
    );
}
#[test]
#[serial]
fn resolve_raw_compat_sessions_load_failure_fails_closed() {
    let _env = isolate_compat_env();
    let resolved = resolve_compat_sessions_from_raw(Err(()), None);
    assert!(!resolved.cursor.sessions);
    assert!(!resolved.claude.sessions);
    assert!(!resolved.codex.sessions);
}
#[test]
#[serial]
fn resolve_raw_compat_sessions_load_failure_allows_env_override() {
    let _env = isolate_compat_env();
    let _codex = EnvGuard::set("GROK_CODEX_SESSIONS_ENABLED", "true");
    let resolved = resolve_compat_sessions_from_raw(Err(()), None);
    assert!(!resolved.cursor.sessions);
    assert!(!resolved.claude.sessions);
    assert!(resolved.codex.sessions);
}
#[test]
#[serial]
fn resolve_raw_compat_sessions_valid_empty_uses_remote_and_defaults() {
    let _env = isolate_compat_env();
    let raw = toml::Value::Table(Default::default());
    let remote = crate::util::config::RemoteSettings {
        claude_sessions_enabled: Some(false),
        ..Default::default()
    };
    let resolved = resolve_compat_sessions_from_raw(Ok(&raw), Some(&remote));
    assert!(resolved.cursor.sessions);
    assert!(!resolved.claude.sessions);
    assert!(resolved.codex.sessions);
}
#[test]
#[serial]
fn remote_keys_are_one_hot_and_false_overrides_default() {
    let _env = isolate_compat_env();
    for key in COMPAT_CELLS
        .into_iter()
        .filter_map(|cell| cell.remote_key())
    {
        let remote = remote_settings_with(key, false);
        for cell in COMPAT_CELLS {
            assert_eq!(
                remote_compat_value(Some(&remote), cell.remote_key()),
                (cell.remote_key() == Some(key)).then_some(false),
                "{key:?} mapped to {}.{}",
                cell.vendor().as_str(),
                cell.surface().as_str()
            );
        }
    }
    let remote = remote_settings_with(CompatRemoteKey::CursorSkills, false);
    assert!(CompatConfig::default().cursor.skills);
    assert!(
        !resolve_compat_config(&CompatConfigToml::default(), Some(&remote))
            .cursor
            .skills
    );
}
#[test]
#[serial]
fn resolve_compat_env_sessions_disable_independently() {
    let _env = isolate_compat_env();
    for (vendor, env_var) in [
        (CompatVendor::Cursor, "GROK_CURSOR_SESSIONS_ENABLED"),
        (CompatVendor::Claude, "GROK_CLAUDE_SESSIONS_ENABLED"),
        (CompatVendor::Codex, "GROK_CODEX_SESSIONS_ENABLED"),
    ] {
        let _disabled = EnvGuard::set(env_var, "false");
        assert_session_one_disabled(
            resolve_compat_config(&CompatConfigToml::default(), None),
            vendor,
        );
    }
}
#[test]
#[serial]
fn resolve_compat_precedence_and_reserved_codex_hook() {
    let _env = isolate_compat_env();
    let config = parse_compat("[compat.cursor]\nsessions = false\n[compat.codex]\nhooks = false");
    let remote = crate::util::config::RemoteSettings {
        cursor_sessions_enabled: Some(true),
        ..Default::default()
    };
    let resolved = resolve_compat_config(&config, Some(&remote));
    assert!(!resolved.cursor.sessions);
    assert!(!resolved.codex.hooks);
    assert!(resolved.cursor.hooks);
    assert!(resolved.claude.hooks);
    let _session = EnvGuard::set("GROK_CURSOR_SESSIONS_ENABLED", "true");
    let _hook = EnvGuard::set("GROK_CODEX_HOOKS_ENABLED", "true");
    let resolved = resolve_compat_config(&config, Some(&remote));
    assert!(resolved.cursor.sessions);
    assert!(resolved.codex.hooks);
}
#[test]
fn telemetry_mode_toml_roundtrip() {
    let cfg: Features = toml::from_str("telemetry = true").unwrap();
    assert_eq!(cfg.telemetry, Some(TelemetryMode::Enabled));
    let cfg: Features = toml::from_str("telemetry = false").unwrap();
    assert_eq!(cfg.telemetry, Some(TelemetryMode::Disabled));
    let cfg: Features = toml::from_str(r#"telemetry = "session_metrics""#).unwrap();
    assert_eq!(cfg.telemetry, Some(TelemetryMode::SessionMetrics));
    let cfg: Features =
        toml::from_str(r#"telemetry = "metrics_v3""#).expect("unknown string must not error");
    assert_eq!(cfg.telemetry, Some(TelemetryMode::Disabled));
    assert!(toml::from_str::<Features>("telemetry = 42").is_err());
}
#[test]
#[serial]
fn mcp_push_server_status_default_is_true() {
    unsafe { std::env::remove_var("GROK_MCP_PUSH_SERVER_STATUS") };
    let r = resolve_mcp_push_server_status(None, None, None, None, None);
    assert!(r.value, "default-on by spec");
    assert_eq!(r.source, ConfigSource::Default);
}
#[test]
#[serial]
fn mcp_push_server_status_requirement_wins_over_everything() {
    unsafe { std::env::set_var("GROK_MCP_PUSH_SERVER_STATUS", "true") };
    let r =
        resolve_mcp_push_server_status(Some(false), Some(true), Some(true), Some(true), Some(true));
    unsafe { std::env::remove_var("GROK_MCP_PUSH_SERVER_STATUS") };
    assert!(!r.value, "requirement overrides every other layer");
    assert_eq!(r.source, ConfigSource::Requirement);
}
#[test]
#[serial]
fn mcp_push_server_status_cli_wins_over_env_and_below() {
    unsafe { std::env::set_var("GROK_MCP_PUSH_SERVER_STATUS", "true") };
    let r = resolve_mcp_push_server_status(None, Some(false), Some(true), Some(true), Some(true));
    unsafe { std::env::remove_var("GROK_MCP_PUSH_SERVER_STATUS") };
    assert!(!r.value);
    assert_eq!(r.source, ConfigSource::Cli);
}
#[test]
#[serial]
fn mcp_push_server_status_env_wins_over_config_and_below() {
    unsafe { std::env::set_var("GROK_MCP_PUSH_SERVER_STATUS", "false") };
    let r = resolve_mcp_push_server_status(None, None, Some(true), Some(true), Some(true));
    unsafe { std::env::remove_var("GROK_MCP_PUSH_SERVER_STATUS") };
    assert!(!r.value);
    assert_eq!(r.source, ConfigSource::Env);
}
#[test]
#[serial]
fn mcp_push_server_status_config_wins_over_managed_and_feature_flag() {
    unsafe { std::env::remove_var("GROK_MCP_PUSH_SERVER_STATUS") };
    let r = resolve_mcp_push_server_status(None, None, Some(false), Some(true), Some(true));
    assert!(!r.value);
    assert_eq!(r.source, ConfigSource::Config);
}
#[test]
#[serial]
fn mcp_push_server_status_managed_wins_over_feature_flag() {
    unsafe { std::env::remove_var("GROK_MCP_PUSH_SERVER_STATUS") };
    let r = resolve_mcp_push_server_status(None, None, None, Some(false), Some(true));
    assert!(!r.value);
    assert_eq!(r.source, ConfigSource::ManagedConfig);
}
#[test]
#[serial]
fn mcp_push_server_status_feature_flag_used_when_no_higher_layer() {
    unsafe { std::env::remove_var("GROK_MCP_PUSH_SERVER_STATUS") };
    let r = resolve_mcp_push_server_status(None, None, None, None, Some(false));
    assert!(!r.value);
    assert_eq!(r.source, ConfigSource::Remote);
}
