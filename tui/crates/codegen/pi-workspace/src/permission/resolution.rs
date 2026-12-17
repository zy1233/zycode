//! Permission resolution engine: merges native `.grok/config.toml`,
//! managed/enterprise settings, and (via `claude_settings`) `.claude`
//! settings into the effective `PermissionConfig`; MCP/marketplace
//! allowlists; always-approve policy.

use std::path::{Path, PathBuf};

use tracing::warn;

// ═════════════════════════════════════════════════════════════════════════════
// Fallback Resolver
// ═════════════════════════════════════════════════════════════════════════════

// ═════════════════════════════════════════════════════════════════════════════
// managed-settings.json
// ═════════════════════════════════════════════════════════════════════════════

/// Shared pin-reason literals ([`yolo_disabled_by_policy`]); the named source
/// tells an admin which file activated the lock.
pub const YOLO_PIN_REASON_REQUIREMENTS: &str = "always-approve disabled by managed policy ([ui] disable_bypass_permissions_mode = true in requirements.toml)";
/// Back-compat: the legacy `[ui] yolo = false` requirements key still locks.
pub(crate) const YOLO_PIN_REASON_LEGACY_YOLO: &str =
    "always-approve disabled by managed policy ([ui] yolo = false in requirements.toml)";

/// Hard-lock predicate (client gates, permission manager, vendor bypass gate):
/// `Some(reason)` iff a requirements layer sets `[ui]
/// disable_bypass_permissions_mode = true` (or legacy `[ui] yolo = false`).
/// Vendor `managed-settings.json` `disableBypassPermissionsMode` is deliberately
/// not consulted: grok must not inherit a host-wide always-approve lockdown from
/// that file. grok still honors that file's permission rules / MCP / marketplace
/// allowlists, and the user's own `--yolo` / `[ui] permission_mode` / runtime
/// toggle drive always-approve; to disable it in grok use a root-owned
/// `requirements.toml`. Fails open on user-writable layers.
pub fn yolo_disabled_by_policy() -> Option<&'static str> {
    let layers = pi_config::requirements_layers();
    // The source label only names the layer in the non-bool warning; materialize
    // it as a PathBuf so the borrowed iterator below outlives the temporaries.
    let labeled: Vec<(PathBuf, &toml::Value)> = layers
        .iter()
        .map(|l| (PathBuf::from(l.source.label().as_ref()), &l.value))
        .collect();
    resolve_yolo_policy_block(labeled.iter().map(|(p, v)| (p.as_path(), *v)))
}

/// Read `[ui] <key>` as a bool; a non-bool value warns (naming key + layer)
/// rather than silently failing to lock.
fn requirements_lock_bool(ui: Option<&toml::Value>, key: &str, path: &Path) -> Option<bool> {
    let value = ui?.get(key)?;
    match value.as_bool() {
        Some(b) => Some(b),
        None => {
            warn!(
                path = %path.display(),
                key,
                "[ui] {key} must be a boolean; ignoring non-bool value \
                 (always-approve lock not applied from this key in this layer)"
            );
            None
        }
    }
}

/// Pure form of [`yolo_disabled_by_policy`] over pre-loaded layers (testable
/// without `~/.grok`); `path` only names the layer in a non-bool warning.
fn resolve_yolo_policy_block<'a>(
    requirement_layers: impl Iterator<Item = (&'a Path, &'a toml::Value)>,
) -> Option<&'static str> {
    for (path, layer) in requirement_layers {
        let ui = layer.get("ui");
        // Native lock key (default false). `true` pins always-approve off.
        if requirements_lock_bool(ui, "disable_bypass_permissions_mode", path) == Some(true) {
            return Some(YOLO_PIN_REASON_REQUIREMENTS);
        }
        // Back-compat alias: `[ui] yolo = false` in requirements.toml still pins
        // (pre-rename configs). A config.toml `yolo` is unaffected (not read here).
        if requirements_lock_bool(ui, "yolo", path) == Some(false) {
            return Some(YOLO_PIN_REASON_LEGACY_YOLO);
        }
    }
    None
}

#[cfg(test)]
#[path = "resolution_tests.rs"]
mod tests;
