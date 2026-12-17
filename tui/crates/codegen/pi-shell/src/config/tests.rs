#![cfg_attr(rustfmt, rustfmt::skip)]
use super::*;
/// Mutex to serialize tests that touch the GROK_MEMORY env var.
/// Env vars are process-global, so parallel tests race on them.
static MEMORY_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Run `f` with `name` set to `value` (Some) or removed (None).
/// Saves and restores the previous value, even on panic.
fn with_env_var_opt<T>(name: &str, value: Option<&str>, f: impl FnOnce() -> T) -> T {
    let previous = std::env::var(name).ok();
    match value {
        Some(v) => unsafe { std::env::set_var(name, v) }
        None => unsafe { std::env::remove_var(name) }
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    match previous {
        Some(prev) => unsafe { std::env::set_var(name, prev) }
        None => unsafe { std::env::remove_var(name) }
    }
    result.unwrap_or_else(|p| std::panic::resume_unwind(p))
}
/// Run `f` with GROK_MEMORY explicitly unset.
fn without_grok_memory<T>(f: impl FnOnce() -> T) -> T {
    let _guard = MEMORY_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    with_env_var_opt("GROK_MEMORY", None, f)
}
/// Run `f` with GROK_MEMORY set to a specific value.
fn with_grok_memory<T>(value: &str, f: impl FnOnce() -> T) -> T {
    let _guard = MEMORY_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    with_env_var_opt("GROK_MEMORY", Some(value), f)
}
#[test]
fn memory_config_default_disabled() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(!mem.enabled);
    });
}
#[test]
fn memory_config_legacy_wrapper_matches_tri_state_override() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let enabled = MemoryConfig::resolve(true, false, &config, None);
        let disabled = MemoryConfig::resolve(true, true, &config, None);
        let deferred = MemoryConfig::resolve(false, false, &config, None);
        assert_eq!(
                enabled,
                MemoryConfig::resolve_with_override(Some(true), &config, None)
            );
        assert_eq!(
                disabled,
                MemoryConfig::resolve_with_override(Some(false), &config, None)
            );
        assert_eq!(
                deferred,
                MemoryConfig::resolve_with_override(None, &config, None)
            );
    });
}
#[test]
fn memory_config_from_toml() {
    without_grok_memory(|| {
        let config: toml::Value = toml::from_str("[memory]\nenabled = true").unwrap();
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(mem.enabled);
    });
}
#[test]
fn public_memory_config_deserializes_with_skipped_defaults() {
    let config: crate::config::MemoryConfig = toml::from_str(
            "enabled = true\n[search]\nmax_results = 9\n[flush]\nenabled = false",
        )
        .unwrap();
    assert!(config.enabled);
    assert_eq!(config.search.max_results, 9);
    assert_eq!(config.flush, MemoryFlushConfig::default());
    assert_eq!(config.pruning, PruningConfig::default());
    assert_eq!(config.root_dir_override, None);
    assert!(!config.flat_memory_root);
}
#[test]
fn memory_config_toml_disabled() {
    without_grok_memory(|| {
        let config: toml::Value = toml::from_str("[memory]\nenabled = false").unwrap();
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(!mem.enabled);
    });
}
#[test]
fn memory_config_env_var_enables() {
    with_grok_memory(
        "1",
        || {
            let config = toml::Value::Table(toml::map::Map::new());
            let mem = MemoryConfig::resolve(false, false, &config, None);
            assert!(mem.enabled);
        },
    );
}
#[test]
fn memory_config_env_var_true_enables() {
    with_grok_memory(
        "true",
        || {
            let config = toml::Value::Table(toml::map::Map::new());
            let mem = MemoryConfig::resolve(false, false, &config, None);
            assert!(mem.enabled);
        },
    );
}
#[test]
fn memory_config_env_var_zero_does_not_enable() {
    with_grok_memory(
        "0",
        || {
            let config = toml::Value::Table(toml::map::Map::new());
            let mem = MemoryConfig::resolve(false, false, &config, None);
            assert!(!mem.enabled, "GROK_MEMORY=0 should not enable memory");
        },
    );
}
#[test]
fn memory_config_env_var_false_does_not_enable() {
    with_grok_memory(
        "false",
        || {
            let config = toml::Value::Table(toml::map::Map::new());
            let mem = MemoryConfig::resolve(false, false, &config, None);
            assert!(!mem.enabled, "GROK_MEMORY=false should not enable memory");
        },
    );
}
#[test]
fn memory_config_cli_overrides_toml_disabled() {
    without_grok_memory(|| {
        let config: toml::Value = toml::from_str("[memory]\nenabled = false").unwrap();
        let mem = MemoryConfig::resolve(true, false, &config, None);
        assert!(mem.enabled, "CLI flag should override config file");
    });
}
#[test]
fn memory_config_env_zero_force_disables_toml_enabled() {
    with_grok_memory(
        "0",
        || {
            let config: toml::Value = toml::from_str("[memory]\nenabled = true")
                .unwrap();
            let mem = MemoryConfig::resolve(false, false, &config, None);
            assert!(
                !mem.enabled,
                "GROK_MEMORY=0 should force-disable even when TOML enables memory"
            );
        },
    );
}
#[test]
fn memory_config_env_false_force_disables_toml_enabled() {
    with_grok_memory(
        "false",
        || {
            let config: toml::Value = toml::from_str("[memory]\nenabled = true")
                .unwrap();
            let mem = MemoryConfig::resolve(false, false, &config, None);
            assert!(
                !mem.enabled,
                "GROK_MEMORY=false should force-disable even when TOML enables memory"
            );
        },
    );
}
#[test]
fn memory_config_cli_flag_overrides_env_disable() {
    with_grok_memory(
        "0",
        || {
            let config = toml::Value::Table(toml::map::Map::new());
            let mem = MemoryConfig::resolve(true, false, &config, None);
            assert!(
                mem.enabled,
                "CLI --experimental-memory should override GROK_MEMORY=0"
            );
        },
    );
}
#[test]
fn memory_config_no_memory_alone_disables() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let mem = MemoryConfig::resolve(false, true, &config, None);
        assert!(!mem.enabled, "--no-memory alone should disable");
    });
}
#[test]
fn memory_config_no_memory_overrides_env_enable() {
    with_grok_memory(
        "1",
        || {
            let config = toml::Value::Table(toml::map::Map::new());
            let mem = MemoryConfig::resolve(false, true, &config, None);
            assert!(!mem.enabled, "--no-memory should override GROK_MEMORY=1");
        },
    );
}
#[test]
fn memory_config_no_memory_overrides_toml_enabled() {
    without_grok_memory(|| {
        let config: toml::Value = toml::from_str("[memory]\nenabled = true").unwrap();
        let mem = MemoryConfig::resolve(false, true, &config, None);
        assert!(!mem.enabled, "--no-memory should override TOML enabled=true");
    });
}
#[test]
fn memory_config_no_memory_overrides_remote_enabled() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            memory_enabled: Some(true),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, true, &config, Some(&remote));
        assert!(
                !mem.enabled,
                "--no-memory should override remote memory_enabled=true"
            );
    });
}
#[test]
fn memory_config_defaults_are_correct() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert_eq!(mem.index.max_chunk_chars, 1600);
        assert_eq!(mem.index.chunk_overlap_chars, 320);
        assert_eq!(mem.embedding.provider, "api");
        assert_eq!(mem.embedding.model, None);
        assert_eq!(mem.embedding.dimensions, 1024);
        assert_eq!(mem.search.max_results, 6);
        assert!((mem.search.min_score - 0.7).abs() < f32::EPSILON);
        assert!((mem.search.vector_weight - 0.7).abs() < f32::EPSILON);
        assert!((mem.search.text_weight - 0.3).abs() < f32::EPSILON);
        assert!((mem.search.recency_decay - 0.95).abs() < f32::EPSILON);
        assert!(mem.search.temporal_decay.enabled);
        assert!((mem.search.temporal_decay.half_life_days - 30.0).abs() < f64::EPSILON);
        assert!(mem.search.mmr.enabled);
        assert!((mem.search.mmr.lambda - 0.7).abs() < f64::EPSILON);
        assert!((mem.search.source_weights["workspace"] - 1.0).abs() < f32::EPSILON);
        assert!((mem.search.source_weights["session"] - 1.0).abs() < f32::EPSILON);
        assert!((mem.search.source_weights["global"] - 1.0).abs() < f32::EPSILON);
        assert!(mem.initial_injection.enabled);
        assert_eq!(mem.initial_injection.min_score, Some(0.9));
        assert!(mem.session.save_on_end);
        assert!(mem.flush.enabled);
        assert_eq!(mem.flush.soft_threshold_tokens, 4000);
        assert!(mem.flush.flush_model.is_none());
        assert_eq!(mem.flush.max_flush_write_chars, 8000);
        assert_eq!(mem.flush.idle_timeout_secs, Some(300));
        assert!(mem.pruning.enabled);
        assert_eq!(mem.pruning.keep_last_n_turns, 3);
        assert_eq!(mem.pruning.soft_trim_threshold, 4000);
        assert_eq!(mem.pruning.soft_trim_head, 1500);
        assert_eq!(mem.pruning.soft_trim_tail, 1500);
        assert_eq!(mem.pruning.hard_clear_age_turns, 10);
        assert!(mem.watcher.enabled);
        assert_eq!(mem.watcher.stale_claim_secs, 60);
        assert!(mem.dream.enabled);
        assert_eq!(mem.dream.min_hours, 24);
        assert_eq!(mem.dream.min_sessions, 5);
        assert_eq!(mem.dream.stale_lock_secs, 3600);
        assert_eq!(mem.dream.check_interval_secs, Some(3600));
    });
}
/// `debounce_ms` was a dead field on `MemoryWatcherConfig` that was never
/// read by any watcher or search path.  Verify that existing TOML config
/// files that contain `debounce_ms` are still parsed without error
/// (unknown fields are silently ignored by serde default).
#[test]
fn memory_config_watcher_debounce_ms_in_toml_is_silently_ignored() {
    without_grok_memory(|| {
        let toml_str = "[memory.watcher]\nenabled = true\ndebounce_ms = 2000\n";
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(mem.watcher.enabled);
        assert_eq!(mem.watcher.stale_claim_secs, 60);
    });
}
#[test]
fn memory_config_full_toml_parsing() {
    without_grok_memory(|| {
        let toml_str = r#"
[memory]
enabled = true

[memory.index]
max_chunk_chars = 2000
chunk_overlap_chars = 400

[memory.embedding]
provider = "local"
model = "all-MiniLM-L6-v2"
dimensions = 384

[memory.search]
max_results = 10
min_score = 0.5
vector_weight = 0.6
text_weight = 0.4
recency_decay = 0.9

[memory.initial_injection]
enabled = false
min_score = 0.8

[memory.search.temporal_decay]
enabled = true
half_life_days = 14.0

[memory.search.source_weights]
workspace = 1.0
session = 0.8
global = 0.5

[memory.session]
save_on_end = false

[compaction.memory_flush]
enabled = false
soft_threshold_tokens = 8000
flush_model = "grok-4"
max_flush_write_chars = 16000
idle_timeout_secs = 300
semantic_dedup_threshold = 0.85

[compaction.pruning]
enabled = false
keep_last_n_turns = 5
soft_trim_threshold = 8000
soft_trim_head = 3000
soft_trim_tail = 3000
hard_clear_age_turns = 20
"#;
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(mem.enabled);
        assert_eq!(mem.index.max_chunk_chars, 2000);
        assert_eq!(mem.index.chunk_overlap_chars, 400);
        assert_eq!(mem.embedding.provider, "local");
        assert_eq!(
                mem.embedding.model.as_deref(),
                Some("all-MiniLM-L6-v2")
            );
        assert_eq!(mem.embedding.dimensions, 384);
        assert_eq!(mem.search.max_results, 10);
        assert!((mem.search.min_score - 0.5).abs() < f32::EPSILON);
        assert!(!mem.initial_injection.enabled);
        assert_eq!(mem.initial_injection.min_score, Some(0.8));
        assert!(mem.search.temporal_decay.enabled);
        assert!((mem.search.temporal_decay.half_life_days - 14.0).abs() < f64::EPSILON);
        assert!((mem.search.source_weights["global"] - 0.5).abs() < f32::EPSILON);
        assert!(!mem.session.save_on_end);
        assert!(!mem.flush.enabled);
        assert_eq!(mem.flush.soft_threshold_tokens, 8000);
        assert_eq!(mem.flush.flush_model.as_deref(), Some("grok-4"));
        assert_eq!(mem.flush.max_flush_write_chars, 16000);
        assert_eq!(mem.flush.idle_timeout_secs, Some(300));
        assert_eq!(mem.flush.semantic_dedup_threshold, Some(0.85));
        assert!(!mem.pruning.enabled);
        assert_eq!(mem.pruning.keep_last_n_turns, 5);
        assert_eq!(mem.pruning.hard_clear_age_turns, 20);
    });
}
#[test]
fn memory_config_partial_toml_uses_defaults_for_missing() {
    without_grok_memory(|| {
        let toml_str = r#"
[memory]
enabled = true

[memory.index]
max_chunk_chars = 3200
"#;
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(mem.enabled);
        assert_eq!(mem.index.max_chunk_chars, 3200);
        assert_eq!(mem.index.chunk_overlap_chars, 320);
        assert_eq!(mem.embedding.dimensions, 1024);
        assert_eq!(mem.search.max_results, 6);
        assert!(mem.flush.enabled);
        assert!(mem.pruning.enabled);
    });
}
#[test]
fn memory_config_remote_settings_enable() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            memory_enabled: Some(true),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(
                mem.enabled,
                "remote memory_enabled=true should enable memory"
            );
    });
}
#[test]
fn memory_config_remote_settings_pruning() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            pruning_enabled: Some(true),
            pruning_keep_last_n_turns: Some(5),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(mem.pruning.enabled);
        assert_eq!(mem.pruning.keep_last_n_turns, 5);
    });
}
#[test]
fn partial_embedding_injection_and_watcher_use_remote_for_missing_fields() {
    without_grok_memory(|| {
        let config: toml::Value = toml::from_str(
                "[memory.embedding]\ndimensions = 384\n[memory.initial_injection]\nenabled = false\n[memory.watcher]\nstale_claim_secs = 75",
            )
            .unwrap();
        let remote = crate::util::config::RemoteSettings {
            memory_embedding_model: Some("remote-model".to_owned()),
            memory_embedding_dimensions: Some(768),
            memory_initial_injection_enabled: Some(true),
            memory_initial_injection_min_score: Some(0.77),
            memory_watcher_enabled: Some(false),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert_eq!(mem.embedding.model.as_deref(), Some("remote-model"));
        assert_eq!(mem.embedding.dimensions, 384);
        assert!(!mem.initial_injection.enabled);
        assert_eq!(mem.initial_injection.min_score, Some(0.77));
        assert!(!mem.watcher.enabled);
        assert_eq!(mem.watcher.stale_claim_secs, 75);
    });
}
#[test]
fn memory_config_local_initial_injection_overrides_remote() {
    without_grok_memory(|| {
        let toml_str = r#"
[memory.initial_injection]
enabled = true
min_score = 0.25
"#;
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let remote = crate::util::config::RemoteSettings {
            memory_initial_injection_enabled: Some(false),
            memory_initial_injection_min_score: Some(0.77),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(mem.initial_injection.enabled);
        assert_eq!(mem.initial_injection.min_score, Some(0.25));
    });
}
#[test]
fn memory_config_local_disabled_blocks_remote_enable() {
    without_grok_memory(|| {
        let config: toml::Value = toml::from_str("[memory]\nenabled = false").unwrap();
        let remote = crate::util::config::RemoteSettings {
            memory_enabled: Some(true),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(
                !mem.enabled,
                "local [memory] enabled=false should block remote enable"
            );
    });
}
#[test]
fn memory_config_partial_search_uses_remote_for_missing_field() {
    without_grok_memory(|| {
        let config: toml::Value = toml::from_str("[memory.search]\nmax_results = 20")
            .unwrap();
        let remote = crate::util::config::RemoteSettings {
            memory_search_max_results: Some(5),
            memory_search_min_score: Some(0.82),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert_eq!(mem.search.max_results, 20);
        assert!((mem.search.min_score - 0.82).abs() < f32::EPSILON);
    });
}
#[test]
fn memory_config_remote_none_is_noop() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let mem_without = MemoryConfig::resolve(false, false, &config, None);
        let mem_with_empty = MemoryConfig::resolve(
            false,
            false,
            &config,
            Some(&crate::util::config::RemoteSettings::default()),
        );
        assert_eq!(
                mem_without.search.max_results,
                mem_with_empty.search.max_results
            );
        assert_eq!(mem_without.enabled, mem_with_empty.enabled);
    });
}
#[test]
fn flush_semantic_dedup_threshold_from_remote_when_no_local_flush() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            flush_semantic_dedup_threshold: Some(0.85),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert_eq!(
                mem.flush.semantic_dedup_threshold,
                Some(0.85),
                "remote threshold should apply when no local flush config"
            );
    });
}
#[test]
fn flush_semantic_dedup_threshold_clamped_from_remote() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            flush_semantic_dedup_threshold: Some(1.5),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert_eq!(
                mem.flush.semantic_dedup_threshold,
                Some(1.0),
                "remote threshold above 1.0 should be clamped"
            );
        let remote_neg = crate::util::config::RemoteSettings {
            flush_semantic_dedup_threshold: Some(-0.5),
            ..Default::default()
        };
        let mem_neg = MemoryConfig::resolve(false, false, &config, Some(&remote_neg));
        assert_eq!(
                mem_neg.flush.semantic_dedup_threshold,
                Some(0.0),
                "remote threshold below 0.0 should be clamped"
            );
    });
}
#[test]
fn partial_flush_and_pruning_use_remote_for_missing_fields() {
    without_grok_memory(|| {
        let config: toml::Value = toml::from_str(
                "[compaction.memory_flush]\nsemantic_dedup_threshold = 0.88\n[compaction.pruning]\nkeep_last_n_turns = 7",
            )
            .unwrap();
        let remote = crate::util::config::RemoteSettings {
            flush_enabled: Some(false),
            flush_semantic_dedup_threshold: Some(0.70),
            pruning_enabled: Some(false),
            pruning_keep_last_n_turns: Some(2),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(!mem.flush.enabled);
        assert_eq!(mem.flush.semantic_dedup_threshold, Some(0.88));
        assert!(!mem.pruning.enabled);
        assert_eq!(mem.pruning.keep_last_n_turns, 7);
    });
}
#[test]
fn flush_semantic_dedup_threshold_defaults_to_none() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert_eq!(
                mem.flush.semantic_dedup_threshold, None,
                "threshold should default to None (fallback to compiled-in constant)"
            );
    });
}
#[test]
fn memory_dream_config_defaults() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(mem.dream.enabled);
        assert_eq!(mem.dream.min_hours, 24);
        assert_eq!(mem.dream.min_sessions, 5);
        assert_eq!(mem.dream.stale_lock_secs, 3600);
        assert_eq!(mem.dream.check_interval_secs, Some(3600));
    });
}
#[test]
fn memory_dream_config_toml_parsing() {
    without_grok_memory(|| {
        let toml_str = r#"
[memory.dream]
enabled = true
min_hours = 12
min_sessions = 3
stale_lock_secs = 1800
check_interval_secs = 600
"#;
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(mem.dream.enabled);
        assert_eq!(mem.dream.min_hours, 12);
        assert_eq!(mem.dream.min_sessions, 3);
        assert_eq!(mem.dream.stale_lock_secs, 1800);
        assert_eq!(mem.dream.check_interval_secs, Some(600));
    });
}
#[test]
fn memory_dream_config_remote_override_when_toml_absent() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            dream_enabled: Some(true),
            dream_min_hours: Some(48),
            dream_min_sessions: Some(10),
            dream_check_interval_secs: Some(900),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(mem.dream.enabled);
        assert_eq!(mem.dream.min_hours, 48);
        assert_eq!(mem.dream.min_sessions, 10);
        assert_eq!(mem.dream.stale_lock_secs, 3600);
        assert_eq!(mem.dream.check_interval_secs, Some(900));
    });
}
#[test]
fn memory_dream_config_partial_toml_uses_remote_for_missing_fields() {
    without_grok_memory(|| {
        let toml_str = r#"
[memory.dream]
enabled = false
min_hours = 6
"#;
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let remote = crate::util::config::RemoteSettings {
            dream_enabled: Some(true),
            dream_min_hours: Some(48),
            dream_min_sessions: Some(10),
            dream_check_interval_secs: Some(300),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(!mem.dream.enabled, "local TOML should win over remote");
        assert_eq!(mem.dream.min_hours, 6);
        assert_eq!(mem.dream.min_sessions, 10);
        assert_eq!(mem.dream.check_interval_secs, Some(300));
    });
}
#[test]
fn effective_half_life_temporal_decay_enabled() {
    let config = MemorySearchConfig {
        temporal_decay: TemporalDecayConfig {
            enabled: true,
            half_life_days: 14.0,
        },
        ..Default::default()
    };
    assert_eq!(config.effective_half_life_days(), Some(14.0));
}
#[test]
fn effective_half_life_temporal_decay_enabled_zero_disables() {
    let config = MemorySearchConfig {
        temporal_decay: TemporalDecayConfig {
            enabled: true,
            half_life_days: 0.0,
        },
        ..Default::default()
    };
    assert_eq!(
            config.effective_half_life_days(),
            None,
            "zero half_life_days should disable decay"
        );
}
#[test]
fn effective_half_life_temporal_decay_enabled_negative_disables() {
    let config = MemorySearchConfig {
        temporal_decay: TemporalDecayConfig {
            enabled: true,
            half_life_days: -5.0,
        },
        ..Default::default()
    };
    assert_eq!(
            config.effective_half_life_days(),
            None,
            "negative half_life_days should disable decay"
        );
}
#[test]
fn effective_half_life_disabled_default_recency_returns_none() {
    let config = MemorySearchConfig {
        temporal_decay: TemporalDecayConfig {
            enabled: false,
            half_life_days: 30.0,
        },
        recency_decay: DEFAULT_RECENCY_DECAY,
        ..Default::default()
    };
    assert_eq!(
            config.effective_half_life_days(),
            None,
            "disabled + default recency_decay should return None"
        );
}
#[test]
fn effective_half_life_disabled_legacy_recency_converts() {
    let config = MemorySearchConfig {
        temporal_decay: TemporalDecayConfig {
            enabled: false,
            half_life_days: 30.0,
        },
        recency_decay: 0.9,
        ..Default::default()
    };
    let half_life = config
        .effective_half_life_days()
        .expect("should convert legacy recency_decay=0.9");
    assert!(
            (half_life - 6.58).abs() < 0.1,
            "recency_decay=0.9 should convert to ~6.58 day half-life, got {half_life}"
        );
}
#[test]
fn effective_half_life_disabled_legacy_recency_098() {
    let config = MemorySearchConfig {
        temporal_decay: TemporalDecayConfig {
            enabled: false,
            half_life_days: 30.0,
        },
        recency_decay: 0.98,
        ..Default::default()
    };
    let half_life = config
        .effective_half_life_days()
        .expect("should convert legacy recency_decay=0.98");
    assert!(
            (half_life - 34.3).abs() < 0.5,
            "recency_decay=0.98 should convert to ~34.3 day half-life, got {half_life}"
        );
}
#[test]
fn effective_half_life_disabled_legacy_recency_out_of_range_ignored() {
    for bad_value in [0.0_f32, 1.0, -0.5, 1.5] {
        let config = MemorySearchConfig {
            temporal_decay: TemporalDecayConfig {
                enabled: false,
                half_life_days: 30.0,
            },
            recency_decay: bad_value,
            ..Default::default()
        };
        assert_eq!(
                config.effective_half_life_days(),
                None,
                "recency_decay={bad_value} should not convert"
            );
    }
}
#[test]
fn mmr_lambda_clamped_above_one() {
    without_grok_memory(|| {
        let toml_str = r#"
[memory]
enabled = true

[memory.search.mmr]
enabled = true
lambda = 2.0
"#;
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(mem.search.mmr.enabled);
        assert!(
                (mem.search.mmr.lambda - 1.0).abs() < f64::EPSILON,
                "lambda=2.0 should clamp to 1.0, got {}",
                mem.search.mmr.lambda
            );
    });
}
#[test]
fn mmr_lambda_clamped_below_zero() {
    without_grok_memory(|| {
        let toml_str = r#"
[memory]
enabled = true

[memory.search.mmr]
enabled = true
lambda = -0.5
"#;
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let mem = MemoryConfig::resolve(false, false, &config, None);
        assert!(mem.search.mmr.enabled);
        assert!(
                mem.search.mmr.lambda.abs() < f64::EPSILON,
                "lambda=-0.5 should clamp to 0.0, got {}",
                mem.search.mmr.lambda
            );
    });
}
#[test]
fn memory_config_remote_temporal_decay() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            memory_temporal_decay_enabled: Some(false),
            memory_temporal_decay_half_life_days: Some(14.0),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(!mem.search.temporal_decay.enabled);
        assert!((mem.search.temporal_decay.half_life_days - 14.0).abs() < f64::EPSILON);
    });
}
#[test]
fn memory_config_remote_mmr() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            memory_mmr_enabled: Some(true),
            memory_mmr_lambda: Some(0.5),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(mem.search.mmr.enabled);
        assert!((mem.search.mmr.lambda - 0.5).abs() < f64::EPSILON);
    });
}
#[test]
fn memory_config_remote_mmr_lambda_clamped() {
    without_grok_memory(|| {
        let config = toml::Value::Table(toml::map::Map::new());
        let remote = crate::util::config::RemoteSettings {
            memory_mmr_lambda: Some(5.0),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(
                (mem.search.mmr.lambda - 1.0).abs() < f64::EPSILON,
                "remote mmr_lambda=5.0 should be clamped to 1.0"
            );
    });
}
#[test]
fn memory_config_partial_search_uses_remote_temporal_decay_and_mmr() {
    without_grok_memory(|| {
        let toml_str = r#"
[memory.search]
max_results = 8
"#;
        let config: toml::Value = toml::from_str(toml_str).unwrap();
        let remote = crate::util::config::RemoteSettings {
            memory_temporal_decay_enabled: Some(false),
            memory_mmr_enabled: Some(true),
            memory_mmr_lambda: Some(0.3),
            ..Default::default()
        };
        let mem = MemoryConfig::resolve(false, false, &config, Some(&remote));
        assert!(!mem.search.temporal_decay.enabled);
        assert!(mem.search.mmr.enabled);
        assert!((mem.search.mmr.lambda - 0.3).abs() < f64::EPSILON);
    });
}
#[test]
fn roles_default_to_empty() {
    let cfg: SubagentsConfig = toml::from_str("").unwrap();
    assert!(cfg.roles.is_empty());
}
#[test]
fn personas_default_to_empty() {
    let cfg: SubagentsConfig = toml::from_str("").unwrap();
    assert!(cfg.personas.is_empty());
}
#[test]
fn render_io_summary_shows_bundled_for_bundled_personas() {
    let persona = SubagentPersona {
        instructions: Some("Bundled instructions".to_string()),
        source_path: Some("/tmp/home/.grok/bundled/personas/reviewer.toml".to_string()),
        ..Default::default()
    };
    let summary = persona.render_io_summary("reviewer");
    assert!(summary.contains("[bundled]"));
}
/// `GROK_SANDBOX` is process-global; serialize the tests that read it.
static SANDBOX_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Run `f` with `GROK_SANDBOX` set to `value` (Some) or removed (None).
fn with_grok_sandbox<T>(value: Option<&str>, f: impl FnOnce() -> T) -> T {
    let _guard = SANDBOX_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    with_env_var_opt("GROK_SANDBOX", value, f)
}
fn sandbox_settings(profile: Option<&str>) -> crate::agent::config::SandboxSettingsConfig {
    crate::agent::config::SandboxSettingsConfig {
        profile: profile.map(str::to_owned),
        auto_allow_bash: None,
    }
}
fn requested(profile: &str, source: &str, overridable: bool) -> Option<RequestedSandbox> {
    Some(RequestedSandbox {
        profile: profile.to_owned(),
        source: source.to_owned(),
        overridable,
    })
}
#[test]
fn no_sandbox_is_requested_unless_a_layer_asks_for_one() {
    with_grok_sandbox(None, || {
        assert_eq!(requested_sandbox(&sandbox_settings(None), None, None), None);
        assert_eq!(requested_sandbox(&sandbox_settings(Some("")), None, None), None);
        assert_eq!(requested_sandbox(&sandbox_settings(Some("off")), None, None), None);
        assert_eq!(requested_sandbox(&sandbox_settings(Some("none")), None, None), None);
    });
}
#[test]
fn a_requested_sandbox_names_the_layer_that_asked_for_it() {
    with_grok_sandbox(None, || {
        let ask = |config: Option<&str>, cli: Option<&str>| {
            requested_sandbox(&sandbox_settings(config), cli, None)
        };
        assert_eq!(ask(None, Some("workspace")), requested("workspace", "cli", true));
        assert_eq!(ask(Some("strict"), None), requested("strict", "config", true));
        assert_eq!(ask(Some("strict"), Some("devbox")), requested("devbox", "cli", true));
        // A name that is not built in is a custom profile; `apply_sandbox` refuses to run
        // without it, so it is a request too.
        assert_eq!(ask(Some("mine"), None), requested("mine", "config", true));
    });
    with_grok_sandbox(Some("read-only"), || {
        assert_eq!(
            requested_sandbox(&sandbox_settings(Some("strict")), None, None),
            requested("read-only", "env", true),
            "the environment wins over the config file"
        );
    });
}
#[test]
fn an_explicit_off_lifts_a_configured_sandbox_but_not_a_required_one() {
    with_grok_sandbox(Some("strict"), || {
        assert_eq!(
            requested_sandbox(&sandbox_settings(Some("strict")), Some("off"), None),
            None,
            "--sandbox off wins over GROK_SANDBOX and [sandbox].profile"
        );
        assert_eq!(
            requested_sandbox(&sandbox_settings(None), Some("off"), Some("workspace")),
            requested("workspace", "requirement", false),
            "a deployment requirement wins over everything and cannot be lifted"
        );
    });
}
