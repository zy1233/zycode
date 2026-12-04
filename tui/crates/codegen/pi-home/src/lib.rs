//! Single source of truth for the zycode / zypi home directory (RM-7 §2.4.1).
//!
//! Precedence (identical to Python `pi_agent_core.home` and TypeScript
//! `vscode/src/core/first-run.ts`, verified by `tests/conformance/home-dir-vectors.json`):
//! 1. Explicit override (when passed to [`resolve_home_from`])
//! 2. `$ZYCODE_HOME` (trimmed; non-empty wins; leading `~`, `~/`, `~\` expanded)
//! 3. `$PI_HOME` (trimmed; non-empty wins; leading `~`, `~/`, `~\` expanded)
//!    (`$GROK_HOME` is ignored.)
//! 4. Default under `<home>`:
//!    - Rule A: `<home>/.zycode` exists -> read & write `<home>/.zycode`
//!      (`dual_home_notice = true` if `<home>/.pi-python` also exists and
//!      `<home>/.zycode/.migrated-from-pi-python` is absent).
//!    - Rule B: else `<home>/.pi-python` exists -> sticky read & write `<home>/.pi-python`.
//!    - Rule C: else (fresh install) -> read & write `<home>/.zycode`.
//!
//! Legacy wrapper names ([`grok_home`], [`user_grok_home`], [`default_grok_home`],
//! [`resolve_grok_home`]) stay exported for existing TUI callers.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const ZYCODE_HOME_ENV: &str = "ZYCODE_HOME";
pub const PI_HOME_ENV: &str = "PI_HOME";
pub const ZYCODE_DIR_NAME: &str = ".zycode";
pub const LEGACY_DIR_NAME: &str = ".pi-python";
pub const MIGRATION_MARKER: &str = ".migrated-from-pi-python";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeSource {
    Override,
    ZycodeHome,
    PiHome,
    DefaultZycode,
    LegacyPiPython,
}

impl HomeSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Override => "override",
            Self::ZycodeHome => "ZYCODE_HOME",
            Self::PiHome => "PI_HOME",
            Self::DefaultZycode => "default_zycode",
            Self::LegacyPiPython => "legacy_pi_python",
        }
    }
}

/// Resolved home directory and its metadata (`read_path == write_path` always).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeResolution {
    pub read_path: PathBuf,
    pub write_path: PathBuf,
    pub source: HomeSource,
    pub dual_home_notice: bool,
    pub legacy_path: Option<PathBuf>,
}

fn canonical_base(home: &Path) -> PathBuf {
    dunce::canonicalize(home).unwrap_or_else(|_| home.to_path_buf())
}

fn expand_tilde_str(raw: &str, os_home: Option<&Path>) -> PathBuf {
    if let Some(home) = os_home {
        if raw == "~" {
            return home.to_path_buf();
        }
        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix(r"~\")) {
            let mut out = home.to_path_buf();
            for part in rest.split(['/', '\\']).filter(|p| !p.is_empty()) {
                out.push(part);
            }
            return out;
        }
    }
    PathBuf::from(raw)
}

fn parse_env_value(raw: Option<&OsStr>, os_home: Option<&Path>) -> Option<PathBuf> {
    let val = raw?;
    if val.is_empty() {
        return None;
    }
    if let Some(s) = val.to_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        return Some(expand_tilde_str(trimmed, os_home));
    }
    Some(PathBuf::from(val))
}

fn resolve_default_in(home: &Path) -> HomeResolution {
    let base = canonical_base(home);
    let zycode_dir = base.join(ZYCODE_DIR_NAME);
    let legacy_dir = base.join(LEGACY_DIR_NAME);
    let zycode_exists = zycode_dir.exists();
    let legacy_exists = legacy_dir.exists();

    if zycode_exists {
        let migrated = zycode_dir.join(MIGRATION_MARKER).exists();
        return HomeResolution {
            read_path: zycode_dir.clone(),
            write_path: zycode_dir,
            source: HomeSource::DefaultZycode,
            dual_home_notice: legacy_exists && !migrated,
            legacy_path: legacy_exists.then_some(legacy_dir),
        };
    }

    if legacy_exists {
        return HomeResolution {
            read_path: legacy_dir.clone(),
            write_path: legacy_dir.clone(),
            source: HomeSource::LegacyPiPython,
            dual_home_notice: false,
            legacy_path: Some(legacy_dir),
        };
    }

    HomeResolution {
        read_path: zycode_dir.clone(),
        write_path: zycode_dir,
        source: HomeSource::DefaultZycode,
        dual_home_notice: false,
        legacy_path: None,
    }
}

/// Resolve the home directory according to RM-7 §2.4.1 without touching process env.
pub fn resolve_home_from(
    override_path: Option<&OsStr>,
    zycode_home_env: Option<&OsStr>,
    pi_home_env: Option<&OsStr>,
    os_home: Option<&Path>,
) -> Option<HomeResolution> {
    if let Some(path) = parse_env_value(override_path, os_home) {
        return Some(HomeResolution {
            read_path: path.clone(),
            write_path: path,
            source: HomeSource::Override,
            dual_home_notice: false,
            legacy_path: None,
        });
    }

    if let Some(path) = parse_env_value(zycode_home_env, os_home) {
        return Some(HomeResolution {
            read_path: path.clone(),
            write_path: path,
            source: HomeSource::ZycodeHome,
            dual_home_notice: false,
            legacy_path: None,
        });
    }

    if let Some(path) = parse_env_value(pi_home_env, os_home) {
        return Some(HomeResolution {
            read_path: path.clone(),
            write_path: path,
            source: HomeSource::PiHome,
            dual_home_notice: false,
            legacy_path: None,
        });
    }

    os_home.map(resolve_default_in)
}

/// Resolve the home directory from process environment (fresh, no cache); `None` if neither resolves.
pub fn resolve_home() -> Option<HomeResolution> {
    let zycode_env: Option<OsString> = std::env::var_os(ZYCODE_HOME_ENV);
    let pi_env: Option<OsString> = std::env::var_os(PI_HOME_ENV);
    resolve_home_from(
        None,
        zycode_env.as_deref(),
        pi_env.as_deref(),
        dirs::home_dir().as_deref(),
    )
}

/// Resolve the home path from the environment (fresh, no cache); `None` if neither resolves.
pub fn resolve_grok_home() -> Option<PathBuf> {
    resolve_home().map(|r| r.read_path)
}

/// Default home under `<home>` (Rule A/B/C), ignoring `$ZYCODE_HOME` and `$PI_HOME`.
pub fn default_grok_home() -> PathBuf {
    resolve_default_in(&dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))).read_path
}

/// The zycode / pi-python home, created if missing and cached for the process; falls back to
/// [`default_grok_home`] when neither env override nor OS home resolves.
pub fn grok_home() -> PathBuf {
    static GROK_HOME: OnceLock<PathBuf> = OnceLock::new();
    GROK_HOME
        .get_or_init(|| {
            let home = resolve_grok_home().unwrap_or_else(default_grok_home);
            if let Err(err) = std::fs::create_dir_all(&home) {
                tracing::warn!(path = %home.display(), %err, "failed to create zycode home");
            }
            home
        })
        .clone()
}

/// Like [`grok_home`], but `None` when no home resolves (no cwd fallback).
pub fn user_grok_home() -> Option<PathBuf> {
    resolve_grok_home().is_some().then(grok_home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn zycode_home_beats_pi_home_and_os_home() {
        let resolved = resolve_home_from(
            None,
            Some(OsStr::new("/custom/zycode")),
            Some(OsStr::new("/custom/pi")),
            Some(Path::new("/home/u")),
        )
        .unwrap();
        assert_eq!(resolved.read_path, PathBuf::from("/custom/zycode"));
        assert_eq!(resolved.source, HomeSource::ZycodeHome);
    }

    #[test]
    fn env_tilde_expands_against_os_home() {
        assert_eq!(
            resolve_home_from(None, Some(OsStr::new("~")), None, Some(Path::new("/home/u")))
                .map(|r| r.read_path),
            Some(PathBuf::from("/home/u"))
        );
        assert_eq!(
            resolve_home_from(
                None,
                None,
                Some(OsStr::new("~/.pi-custom")),
                Some(Path::new("/home/u"))
            )
            .map(|r| r.read_path),
            Some(PathBuf::from("/home/u").join(".pi-custom"))
        );
        assert_eq!(
            resolve_home_from(
                None,
                None,
                Some(OsStr::new(r"~\.pi-custom")),
                Some(Path::new("/home/u"))
            )
            .map(|r| r.read_path),
            Some(PathBuf::from("/home/u").join(".pi-custom"))
        );
    }

    #[test]
    fn env_used_verbatim_even_when_it_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let resolved = resolve_home_from(None, None, Some(tmp.path().as_os_str()), None).unwrap();
        assert_eq!(resolved.read_path, tmp.path().to_path_buf());
    }

    #[test]
    fn whitespace_and_empty_env_fall_through_to_default_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let resolved = resolve_home_from(
            None,
            Some(OsStr::new("   ")),
            Some(&OsString::new()),
            Some(tmp.path()),
        )
        .unwrap();
        assert_eq!(
            resolved.read_path,
            dunce::canonicalize(tmp.path()).unwrap().join(".zycode")
        );
        assert_eq!(resolved.source, HomeSource::DefaultZycode);
    }

    #[test]
    fn default_grok_home_has_no_verbatim_prefix() {
        let home = default_grok_home();
        assert!(!home.to_string_lossy().starts_with(r"\\?\"));
        assert!(home.ends_with(".zycode") || home.ends_with(".pi-python"));
    }

    #[test]
    fn none_when_nothing_resolves() {
        assert_eq!(resolve_home_from(None, None, None, None), None);
    }
}
