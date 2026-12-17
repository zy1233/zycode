use super::*;

// Crate-shared lock serializing tests that mutate the global process
// environment so concurrent test threads can't race on shared env state.
// Shared so `GROK_HOME`/`HOME` mutations here also serialize against the
// other env-mutating test modules under single-process `cargo test --lib`.

// The crate-shared generic env-var guard (one definition in `lib.rs`),
// aliased here so the existing `EnvVarGuard::set/unset` call sites are unchanged.

// ═══════════════════════════════════════════════════════════════════════
// Phase 4: Integration / Precedence Tests
// ═══════════════════════════════════════════════════════════════════════

// ═══════════════════════════════════════════════════════════════════════
// defaultMode + resolve_claude_permissions tests
// ═══════════════════════════════════════════════════════════════════════

// ═══════════════════════════════════════════════════════════════════════
// Environment variable loading tests
// ═══════════════════════════════════════════════════════════════════════

// ── requirements.toml / managed-settings.json permission tests ────

// ── managed-settings.json tests ──────────────────────────────────

// ── serverName MCP policy matching ───────────────────────────────

// ═══════════════════════════════════════════════════════════════════════
// Bare tool name parsing tests
// ═══════════════════════════════════════════════════════════════════════

// ═══════════════════════════════════════════════════════════════════════
// Cross-file permission merging tests
// ═══════════════════════════════════════════════════════════════════════

// ═══════════════════════════════════════════════════════════════════════
// bypassPermissions defaultMode tests
// ═══════════════════════════════════════════════════════════════════════

// yolo_disabled_by_policy predicate tests (pure inner)

/// Build a `(path, value)` layer for the predicate; the path only feeds
/// non-bool warnings.
fn layer(toml_str: &str) -> toml::Value {
    toml::from_str(toml_str).unwrap()
}

#[test]
fn yolo_policy_block_from_requirements_layer() {
    let p = Path::new("test-requirements.toml");
    let pinned = layer("[ui]\ndisable_bypass_permissions_mode = true\n");
    let enabled = layer("[ui]\ndisable_bypass_permissions_mode = false\n");
    let unrelated = layer("[features]\ntelemetry = false\n");

    // Any layer setting the key true activates the block; false/unrelated don't.
    assert_eq!(
        resolve_yolo_policy_block([(p, &unrelated), (p, &pinned)].into_iter()),
        Some(YOLO_PIN_REASON_REQUIREMENTS),
    );
    assert_eq!(
        resolve_yolo_policy_block([(p, &enabled), (p, &unrelated)].into_iter()),
        None
    );
    assert_eq!(resolve_yolo_policy_block(std::iter::empty()), None);
}

/// The native `[ui] disable_bypass_permissions_mode` key locks when true
/// (default false). `permission_mode` is intentionally not a lock key.
#[test]
fn disable_bypass_permissions_mode_locks_when_true() {
    let p = Path::new("test-requirements.toml");
    let locked = layer("[ui]\ndisable_bypass_permissions_mode = true\n");
    let unlocked = layer("[ui]\ndisable_bypass_permissions_mode = false\n");
    let absent = layer("[ui]\npermission_mode = \"always-approve\"\n");

    assert_eq!(
        resolve_yolo_policy_block([(p, &locked)].into_iter()),
        Some(YOLO_PIN_REASON_REQUIREMENTS),
    );
    // Explicit false (the default) does not lock.
    assert_eq!(
        resolve_yolo_policy_block([(p, &unlocked)].into_iter()),
        None
    );
    // `permission_mode` is a switchable default, never a lock.
    assert_eq!(resolve_yolo_policy_block([(p, &absent)].into_iter()), None);
}

/// Back-compat: `[ui] yolo = false` in requirements.toml still pins (legacy
/// alias for pre-rename configs); `yolo = true` does not. The documented key
/// is `disable_bypass_permissions_mode`.
#[test]
fn legacy_yolo_false_still_locks() {
    let p = Path::new("test-requirements.toml");
    let off = layer("[ui]\nyolo = false\n");
    assert_eq!(
        resolve_yolo_policy_block([(p, &off)].into_iter()),
        Some(YOLO_PIN_REASON_LEGACY_YOLO),
    );
    let on = layer("[ui]\nyolo = true\n");
    assert_eq!(resolve_yolo_policy_block([(p, &on)].into_iter()), None);
}

/// A non-bool lock value is a misconfiguration: it must NOT lock (so it
/// can't accidentally pin), AND it must emit a WARN naming the key + layer
/// so the admin sees the lock isn't taking effect.
#[test]
fn non_bool_lock_key_warns_and_does_not_lock() {
    #[derive(Clone, Default)]
    struct CapturingWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for CapturingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturingWriter {
        type Writer = CapturingWriter;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    let p = Path::new("/etc/grok/requirements.toml");
    let bad = layer("[ui]\ndisable_bypass_permissions_mode = \"true\"\n");

    let writer = CapturingWriter::default();
    let buf = writer.0.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(writer)
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .finish();
    let result = tracing::subscriber::with_default(subscriber, || {
        resolve_yolo_policy_block([(p, &bad)].into_iter())
    });

    // A misconfigured (non-bool) lock must NOT silently pin.
    assert_eq!(
        result, None,
        "non-bool lock value must not activate the pin"
    );

    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert!(out.contains("WARN"), "no WARN level in: {out}");
    assert!(
        out.contains("disable_bypass_permissions_mode") && out.contains("must be a boolean"),
        "missing non-bool warning in: {out}"
    );
    assert!(
        out.contains("/etc/grok/requirements.toml"),
        "non-bool warning must name the layer in: {out}"
    );
}

// Catch-all `Allow Any` drop from untrusted sources under the pin

// ═══════════════════════════════════════════════════════════════════════
// Additional tool prefix tests
// ═══════════════════════════════════════════════════════════════════════

// ═══════════════════════════════════════════════════════════════════════
// Escaped parentheses tests
// ═══════════════════════════════════════════════════════════════════════

// ═══════════════════════════════════════════════════════════════════════
// Bash(*) and Bash() normalization tests
// ═══════════════════════════════════════════════════════════════════════

