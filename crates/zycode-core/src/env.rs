//! Environment variables that the agent sees, without changing the environment of the process.
//!
//! `pi-rust` reads `<home>/local.env` (API keys and the like) and the switch
//! `--trust-project-extensions`. It used to put them into the process with `set_var`. That is
//! not safe once other threads run, and when the agent runs inside `zypi` (Phase 3, decision Q2
//! of `docs/specs/2026-12-15-phase3-in-process-pi-rust.md`) every program that `zypi` starts
//! would get the keys. So the values go into an overlay here instead:
//!
//! - a *default* is used only when the process has no variable of that name (`local.env`
//!   never wins over a set variable);
//! - a *forced* value wins over the process (a command-line switch).
//!
//! The agent reads its variables with [`var`] and [`var_os`], and gives the overlay to the
//! programs that it starts itself (the `bash` tool, MCP servers) with [`child_pairs`].

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::sync::{PoisonError, RwLock};

#[derive(Default)]
struct Overlay {
    defaults: BTreeMap<String, String>,
    forced: BTreeMap<String, String>,
}

static OVERLAY: RwLock<Overlay> = RwLock::new(Overlay {
    defaults: BTreeMap::new(),
    forced: BTreeMap::new(),
});

/// Adds defaults: each pair is used only when the process has no variable of that name. A
/// name that is already a default keeps its first value.
pub fn add_defaults<I, K, V>(pairs: I)
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let mut overlay = OVERLAY.write().unwrap_or_else(PoisonError::into_inner);
    for (key, value) in pairs {
        overlay
            .defaults
            .entry(key.into())
            .or_insert_with(|| value.into());
    }
}

/// Forces `name` to `value` for the agent, over the variable of the process.
pub fn force(name: impl Into<String>, value: impl Into<String>) {
    OVERLAY
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .forced
        .insert(name.into(), value.into());
}

/// The variable as the agent sees it: forced, else the process's, else a default.
pub fn var(name: &str) -> Option<String> {
    let overlay = OVERLAY.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(value) = overlay.forced.get(name) {
        return Some(value.clone());
    }
    if let Ok(value) = std::env::var(name) {
        return Some(value);
    }
    overlay.defaults.get(name).cloned()
}

/// [`var`] as an `OsString`; a variable of the process that is not Unicode is kept as it is.
pub fn var_os(name: &str) -> Option<OsString> {
    let overlay = OVERLAY.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(value) = overlay.forced.get(name) {
        return Some(value.into());
    }
    if let Some(value) = std::env::var_os(name) {
        return Some(value);
    }
    overlay.defaults.get(name).map(OsString::from)
}

/// The pairs that a program the agent starts must get on top of the environment it inherits:
/// the forced values, and the defaults that the process does not have.
pub fn child_pairs() -> Vec<(String, String)> {
    let overlay = OVERLAY.read().unwrap_or_else(PoisonError::into_inner);
    let mut pairs: Vec<(String, String)> = overlay
        .defaults
        .iter()
        .filter(|(key, _)| !overlay.forced.contains_key(*key) && std::env::var_os(key).is_none())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    pairs.extend(overlay.forced.iter().map(|(k, v)| (k.clone(), v.clone())));
    pairs
}

/// Every variable as the agent sees it (the process's that are Unicode, with the overlay).
pub fn vars() -> Vec<(String, String)> {
    let mut all: BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    for (key, value) in child_pairs() {
        all.insert(key, value);
    }
    all.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each test uses names of its own: the overlay is global to the test binary.

    #[test]
    fn a_default_is_used_only_when_the_process_has_no_variable() {
        add_defaults([("ZYCODE_ENV_TEST_A", "from-overlay")]);
        assert_eq!(var("ZYCODE_ENV_TEST_A").as_deref(), Some("from-overlay"));
        assert_eq!(
            var_os("ZYCODE_ENV_TEST_A"),
            Some(OsString::from("from-overlay"))
        );
        assert!(
            std::env::var_os("ZYCODE_ENV_TEST_A").is_none(),
            "the process is not changed"
        );
        assert!(child_pairs().contains(&("ZYCODE_ENV_TEST_A".into(), "from-overlay".into())));

        // `PATH` is set in every test environment: a default never wins over it.
        let path = std::env::var("PATH").unwrap();
        add_defaults([("PATH", "/nowhere")]);
        assert_eq!(var("PATH"), Some(path));
        assert!(!child_pairs().iter().any(|(k, _)| k == "PATH"));
    }

    #[test]
    fn the_first_default_stays() {
        add_defaults([("ZYCODE_ENV_TEST_B", "first")]);
        add_defaults([("ZYCODE_ENV_TEST_B", "second")]);
        assert_eq!(var("ZYCODE_ENV_TEST_B").as_deref(), Some("first"));
    }

    #[test]
    fn a_forced_value_wins_over_the_process() {
        // The home variable is set in every test environment, and no other test here reads it.
        let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        assert!(std::env::var_os(home).is_some());
        force(home, "/forced-home");
        assert_eq!(var(home).as_deref(), Some("/forced-home"));
        assert_ne!(
            std::env::var(home).as_deref(),
            Ok("/forced-home"),
            "the process is not changed"
        );

        force("ZYCODE_ENV_TEST_C", "1");
        add_defaults([("ZYCODE_ENV_TEST_C", "0")]);
        assert_eq!(var("ZYCODE_ENV_TEST_C").as_deref(), Some("1"));
        let pairs = child_pairs();
        assert_eq!(
            pairs
                .iter()
                .filter(|(k, _)| k == "ZYCODE_ENV_TEST_C")
                .count(),
            1
        );
        assert!(pairs.contains(&(home.into(), "/forced-home".into())));
        assert!(vars().contains(&("ZYCODE_ENV_TEST_C".into(), "1".into())));
    }

    #[test]
    fn an_unknown_name_is_none() {
        assert_eq!(var("ZYCODE_ENV_TEST_NOT_SET_ANYWHERE"), None);
        assert_eq!(var_os("ZYCODE_ENV_TEST_NOT_SET_ANYWHERE"), None);
    }
}
