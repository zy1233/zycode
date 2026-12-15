//! Project trust (Invariant 9): `extension_trust.py`, `trust_fingerprint.py`, `trust_store.py`
//! and `trust_prompt.py` of `pi_agent_cli`.
//!
//! What a project ships can speak for the user: `.pi/SYSTEM.md` and `.pi/APPEND_SYSTEM.md`
//! decide what the model is told, project-relative skills add instructions (and scripts), and
//! `git status` runs the program that the project's `.git/config` names. `pi-rust` uses none of
//! them until the project is trusted, and it reads that decision only from the user's home,
//! never from a file inside the project.
//!
//! The decisions are the ones `pi-python` keeps (`<home>/agent/trust.json`), and a decision is
//! bound to the same fingerprint, so a "yes" in one agent holds in the other. That is why the
//! list of what a project asks to be trusted for includes the Python extensions and saved
//! workflows (`.pi-python/extensions`, `.pi-python/workflows`), though `pi-rust` loads
//! neither: the remembered answer covers them in `pi-python`. `pi-rust` asks only when the
//! project has something it uses itself (a prompt file or skills).

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::config::{AgentConfig, DefaultProjectTrust};

pub const TRUST_ENV: &str = "PI_TRUST_PROJECT_EXTENSIONS";
pub const STORE_VERSION: i64 = 1;
/// A project's own extensions, workflows and skills are a handful of small files; past these
/// bounds there is no fingerprint (`MAX_ENTRIES`, `MAX_BYTES`).
pub const MAX_ENTRIES: i64 = 2000;
pub const MAX_BYTES: i64 = 64 * 1024 * 1024;
const SKIPPED_NAMES: [&str; 2] = ["__pycache__", ".git"];
const EXTENSIONS_LABEL: &str = ".pi-python/extensions";
const WORKFLOWS_LABEL: &str = ".pi-python/workflows";
pub const SYSTEM_PROMPT_FILE: &str = ".pi/SYSTEM.md";
pub const APPEND_SYSTEM_PROMPT_FILE: &str = ".pi/APPEND_SYSTEM.md";

// --- paths ---------------------------------------------------------------------------------

/// `os.path.realpath`: links resolved where the path exists; the rest made absolute and
/// folded by text.
pub fn realpath(path: &Path) -> PathBuf {
    if let Ok(real) = dunce::canonicalize(path) {
        return real;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    // The longest part that exists is resolved; what follows is added by text.
    let mut existing = absolute.clone();
    let mut rest = Vec::new();
    while !existing.exists() {
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                existing = parent.to_path_buf();
            }
            _ => break,
        }
    }
    let mut out = dunce::canonicalize(&existing).unwrap_or(existing);
    for name in rest.into_iter().rev() {
        out.push(name);
    }
    fold(&out)
}

/// `.` and `..` folded by text.
fn fold(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `os.path.normcase`: lowercase with backslashes on Windows, unchanged elsewhere.
pub fn normcase(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    if cfg!(windows) {
        text.replace('/', "\\").to_lowercase()
    } else {
        text
    }
}

/// What identifies a project directory (`project_key`).
pub fn project_key(project: &Path) -> String {
    normcase(&realpath(project))
}

/// `os.path.expanduser` for `~` and `~/…`.
pub fn expand_user(raw: &str) -> PathBuf {
    let home = || {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
    };
    if raw == "~" {
        return home().unwrap_or_else(|| PathBuf::from(raw));
    }
    for prefix in ["~/", "~\\"] {
        if let Some(rest) = raw.strip_prefix(prefix)
            && (prefix == "~/" || cfg!(windows))
            && let Some(home) = home()
        {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

/// `expand_config_path`: `~` expanded, a relative entry taken from `cwd`, links resolved.
pub fn expand_config_path(raw: &str, cwd: &Path) -> PathBuf {
    let path = expand_user(raw);
    let path = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    realpath(&path)
}

/// Does `expand_config_path` take `raw` from the project (`is_project_relative_path`)?
pub fn is_project_relative_path(raw: &str) -> bool {
    !expand_user(raw).is_absolute()
}

fn same_directory(a: &Path, b: &Path) -> bool {
    normcase(&realpath(a)) == normcase(&realpath(b))
}

// --- what a project asks to be trusted for --------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResourceKind {
    Extensions,
    Workflows,
    Prompt,
    Skills,
}

impl ResourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Extensions => "extensions",
            Self::Workflows => "workflows",
            Self::Prompt => "prompt",
            Self::Skills => "skills",
        }
    }

    /// Whether `pi-rust` itself loads this kind (it has no Python extensions or workflows).
    pub fn used_by_pi_rust(self) -> bool {
        matches!(self, Self::Prompt | Self::Skills)
    }
}

/// One thing in the project that needs the user's trust (`GatedResource`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatedResource {
    pub kind: ResourceKind,
    /// Its identity, independent of where the project is.
    pub label: String,
    pub path: PathBuf,
    /// For people only (the extension modules it holds).
    pub detail: String,
}

impl GatedResource {
    pub fn describe(&self) -> String {
        let text = format!("{}: {}", self.kind.as_str(), self.label);
        if self.detail.is_empty() {
            text
        } else {
            format!("{text} ({})", self.detail)
        }
    }
}

/// The entries of a directory, sorted by name (Python's `sorted(path.iterdir())`).
fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = listing.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort_by_key(|p| normcase(p));
    entries
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// What a scan of an extensions directory would import (`extension_module_names`): the
/// `*.py` files whose name does not start with `_`, and the packages (`<name>/__init__.py`).
pub fn extension_module_names(dir: &Path) -> Vec<String> {
    if !dir.is_dir() {
        return Vec::new();
    }
    sorted_entries(dir)
        .into_iter()
        .filter(|item| {
            let name = name_of(item);
            (item.is_file()
                && item.extension().is_some_and(|e| e == "py")
                && !name.starts_with('_'))
                || (item.is_dir() && item.join("__init__.py").is_file())
        })
        .map(|item| name_of(&item))
        .collect()
}

/// The scripts of a saved-workflows directory (`_workflow_script_names`): the `*.py` files
/// directly inside it.
fn workflow_script_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = sorted_entries(dir)
        .into_iter()
        .filter(|p| {
            p.is_file()
                && p.extension().is_some_and(|e| {
                    if cfg!(windows) {
                        e.eq_ignore_ascii_case("py")
                    } else {
                        e == "py"
                    }
                })
        })
        .map(|p| name_of(&p))
        .collect();
    names.sort();
    names
}

/// Everything in this project that would apply if it were trusted, in a fixed order:
/// extensions, saved workflows, prompt files, skills (`gated_project_resources`). A prompt
/// that the user's own config sets is not listed (the project's file is never read), nor a
/// skills entry that is absolute or `~`-relative (that is the user's).
pub fn gated_project_resources(config: &AgentConfig, cwd: &Path) -> Vec<GatedResource> {
    let project = realpath(cwd);
    let mut found = Vec::new();

    let extensions = project.join(".pi-python").join("extensions");
    if !same_directory(&extensions, &config.home.join("extensions")) {
        let names = extension_module_names(&extensions);
        if !names.is_empty() {
            found.push(GatedResource {
                kind: ResourceKind::Extensions,
                label: EXTENSIONS_LABEL.into(),
                path: extensions,
                detail: names.join(", "),
            });
        }
    }
    let workflows = project.join(".pi-python").join("workflows");
    if !same_directory(&workflows, &config.home.join("workflows")) {
        let scripts = workflow_script_names(&workflows);
        if !scripts.is_empty() {
            found.push(GatedResource {
                kind: ResourceKind::Workflows,
                label: WORKFLOWS_LABEL.into(),
                path: workflows,
                detail: scripts.join(", "),
            });
        }
    }
    if config.custom_system_prompt.is_none() && config.custom_system_prompt_file.is_none() {
        let system = project.join(SYSTEM_PROMPT_FILE);
        if system.is_file() {
            found.push(GatedResource {
                kind: ResourceKind::Prompt,
                label: SYSTEM_PROMPT_FILE.into(),
                path: system,
                detail: String::new(),
            });
        }
    }
    if config.append_system_prompt.is_none() && config.append_system_prompt_file.is_none() {
        let append = project.join(APPEND_SYSTEM_PROMPT_FILE);
        if append.is_file() {
            found.push(GatedResource {
                kind: ResourceKind::Prompt,
                label: APPEND_SYSTEM_PROMPT_FILE.into(),
                path: append,
                detail: String::new(),
            });
        }
    }
    for entry in &config.skills_dirs {
        if !is_project_relative_path(entry) {
            continue;
        }
        let path = expand_config_path(entry, &project);
        if path.exists() {
            found.push(GatedResource {
                kind: ResourceKind::Skills,
                label: entry.clone(),
                path,
                detail: String::new(),
            });
        }
    }
    found
}

// --- the fingerprint -------------------------------------------------------------------------

/// The contents cannot be pinned: too large, or something in them cannot be read.
struct Unfingerprintable;

struct Budget {
    entries: i64,
    bytes: i64,
}

impl Budget {
    fn take_entry(&mut self) -> Result<(), Unfingerprintable> {
        self.entries -= 1;
        if self.entries < 0 {
            return Err(Unfingerprintable);
        }
        Ok(())
    }
}

/// A string as Python's `json.dumps` writes it with `ensure_ascii=True`.
fn python_ascii_json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            other => {
                let mut units = [0u16; 2];
                for unit in other.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
    out
}

fn hash_file(path: &Path, budget: &mut Budget) -> Result<String, Unfingerprintable> {
    let mut file = std::fs::File::open(path).map_err(|_| Unfingerprintable)?;
    let mut digest = Sha256::new();
    let mut size: i64 = 0;
    let mut chunk = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut chunk).map_err(|_| Unfingerprintable)?;
        if n == 0 {
            break;
        }
        size += n as i64;
        if size > budget.bytes {
            return Err(Unfingerprintable);
        }
        digest.update(&chunk[..n]);
    }
    budget.bytes -= size;
    Ok(hex(&digest.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// `(path inside the resource, digest)` for everything in one resource (`_digests`).
fn digests(root: &Path, budget: &mut Budget) -> Result<Vec<(String, String)>, Unfingerprintable> {
    let meta = std::fs::metadata(root).map_err(|_| Unfingerprintable)?;
    if meta.is_file() {
        budget.take_entry()?;
        return Ok(vec![(String::new(), hash_file(root, budget)?)]);
    }
    if !meta.is_dir() {
        return Err(Unfingerprintable);
    }
    let mut found = Vec::new();
    // Each directory carries the real paths of the directories above it, so a link back up
    // the tree ends the walk.
    let mut pending: Vec<(PathBuf, String, HashSet<PathBuf>)> =
        vec![(root.to_path_buf(), String::new(), HashSet::new())];
    while let Some((dir, prefix, ancestors)) = pending.pop() {
        let real = realpath(&dir);
        if ancestors.contains(&real) {
            continue;
        }
        let mut ancestors = ancestors;
        ancestors.insert(real);
        let listing = std::fs::read_dir(&dir).map_err(|_| Unfingerprintable)?;
        let entries: Vec<std::fs::DirEntry> = listing
            .collect::<Result<_, _>>()
            .map_err(|_| Unfingerprintable)?;
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_string();
            if SKIPPED_NAMES.contains(&name.as_str()) {
                continue;
            }
            let relative = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            budget.take_entry()?;
            // Follows a link: what is there is what counts.
            let meta = match std::fs::metadata(entry.path()) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(Unfingerprintable),
            };
            if meta.is_dir() {
                pending.push((entry.path(), relative, ancestors.clone()));
            } else if meta.is_file() {
                found.push((relative, hash_file(&entry.path(), budget)?));
            }
            // A pipe, a socket or a device is not content, and reading it could block.
        }
    }
    Ok(found)
}

/// `sha256:<hex>` over the contents of the resources (`fingerprint_resources`); `None` when
/// they cannot be pinned. The same bytes as `pi-python`'s, so a saved decision holds in both.
pub fn fingerprint_resources(resources: &[GatedResource]) -> Option<String> {
    fingerprint_with_limits(resources, MAX_ENTRIES, MAX_BYTES)
}

pub fn fingerprint_with_limits(
    resources: &[GatedResource],
    max_entries: i64,
    max_bytes: i64,
) -> Option<String> {
    let mut budget = Budget {
        entries: max_entries,
        bytes: max_bytes,
    };
    let mut records: Vec<(String, String, String, String)> = Vec::new();
    for resource in resources {
        let Ok(items) = digests(&resource.path, &mut budget) else {
            return None;
        };
        for (relative, digest) in items {
            records.push((
                resource.kind.as_str().to_string(),
                resource.label.clone(),
                relative,
                digest,
            ));
        }
    }
    records.sort();
    let mut overall = Sha256::new();
    overall.update(b"pi-python project trust v1\n");
    for (kind, label, relative, digest) in records {
        let line = format!(
            "[{}, {}, {}, {}]\n",
            python_ascii_json_string(&kind),
            python_ascii_json_string(&label),
            python_ascii_json_string(&relative),
            python_ascii_json_string(&digest),
        );
        overall.update(line.as_bytes());
    }
    Some(format!("sha256:{}", hex(&overall.finalize())))
}

// --- the saved decisions -----------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustRecord {
    pub project: String,
    pub fingerprint: String,
    pub trusted_at: String,
    pub resources: Vec<String>,
}

enum LoadState {
    Ok,
    Missing,
    Corrupt,
    Unreadable,
}

/// `<home>/agent/trust.json` (`TrustStore`). Every call reads the file afresh, so two sessions
/// (or two processes, or the two agents) see each other's decisions. It fails closed: a file
/// that is missing, unreadable, not JSON, of the wrong shape or from a newer version grants
/// nothing.
pub struct TrustStore {
    pub path: PathBuf,
}

impl TrustStore {
    pub fn new(home: &Path) -> Self {
        Self {
            path: home.join("agent").join("trust.json"),
        }
    }

    /// The saved decision for exactly this directory.
    pub fn get(&self, project: &Path) -> Option<TrustRecord> {
        let key = project_key(project);
        self.records()
            .into_iter()
            .find(|r| normcase(Path::new(&r.project)) == key)
    }

    pub fn records(&self) -> Vec<TrustRecord> {
        let (projects, _) = self.load();
        projects
            .iter()
            .filter_map(|(path, entry)| parse_record(path, entry))
            .collect()
    }

    /// Save the decision to trust `project` with these contents. An error when the file
    /// cannot be read or written: the session is trusted regardless, only the next one asks.
    pub fn remember(
        &self,
        project: &Path,
        fingerprint: &str,
        resources: &[String],
    ) -> std::io::Result<TrustRecord> {
        let projects = self.load_for_update()?;
        let key = project_key(project);
        let real = realpath(project).to_string_lossy().to_string();
        let mut kept: Map<String, Value> = projects
            .into_iter()
            .filter(|(p, _)| normcase(Path::new(p)) != key)
            .collect();
        let record = TrustRecord {
            project: real.clone(),
            fingerprint: fingerprint.to_string(),
            trusted_at: zycode_harness::time::iso_now_seconds(),
            resources: resources.to_vec(),
        };
        kept.insert(
            real,
            json!({
                "fingerprint": record.fingerprint,
                "trusted_at": record.trusted_at,
                "resources": record.resources,
            }),
        );
        self.write(kept)?;
        Ok(record)
    }

    /// Drop the decision for `project`; `true` if there was one.
    pub fn forget(&self, project: &Path) -> std::io::Result<bool> {
        let projects = self.load_for_update()?;
        let key = project_key(project);
        let before = projects.len();
        let kept: Map<String, Value> = projects
            .into_iter()
            .filter(|(p, _)| normcase(Path::new(p)) != key)
            .collect();
        if kept.len() == before {
            return Ok(false);
        }
        self.write(kept)?;
        Ok(true)
    }

    fn load(&self) -> (Map<String, Value>, LoadState) {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return (Map::new(), LoadState::Missing);
            }
            Err(e) => {
                tracing::warn!(path = %self.path.display(), error = %e, "ignoring the trust file: it cannot be read");
                return (Map::new(), LoadState::Unreadable);
            }
        };
        let Ok(text) = String::from_utf8(bytes) else {
            tracing::warn!(path = %self.path.display(), "ignoring the trust file: it is not UTF-8 text");
            return (Map::new(), LoadState::Corrupt);
        };
        let Ok(data) = serde_json::from_str::<Value>(&text) else {
            tracing::warn!(path = %self.path.display(), "ignoring the trust file: it is not valid JSON");
            return (Map::new(), LoadState::Corrupt);
        };
        // A JSON integer 1 only: `true` or `1.0` is not version 1.
        let version_ok = data
            .get("version")
            .is_some_and(|v| v.is_i64() && v.as_i64() == Some(STORE_VERSION));
        match data.get("projects") {
            Some(Value::Object(projects)) if version_ok => (projects.clone(), LoadState::Ok),
            _ => {
                tracing::warn!(
                    path = %self.path.display(),
                    "ignoring the trust file: not a version {STORE_VERSION} trust file (a newer agent may have written it)"
                );
                (Map::new(), LoadState::Corrupt)
            }
        }
    }

    fn load_for_update(&self) -> std::io::Result<Map<String, Value>> {
        let (projects, state) = self.load();
        match state {
            LoadState::Unreadable => Err(std::io::Error::other(format!(
                "cannot read the existing {}",
                self.path.display()
            ))),
            LoadState::Corrupt => {
                // A hand-edited file with a typo must not cost the user the rest of it.
                let aside = self.path.with_file_name("trust.json.corrupt");
                std::fs::rename(&self.path, &aside).map_err(|e| {
                    std::io::Error::other(format!(
                        "cannot set aside the unusable {}: {e}",
                        self.path.display()
                    ))
                })?;
                tracing::warn!(path = %self.path.display(), aside = %aside.display(), "kept the unusable trust file aside");
                Ok(projects)
            }
            LoadState::Ok | LoadState::Missing => Ok(projects),
        }
    }

    /// Atomic: a temporary file in the same folder (readable by the user alone), then a
    /// rename, so a crash cannot leave half a file.
    fn write(&self, projects: Map<String, Value>) -> std::io::Result<()> {
        let dir = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        std::fs::create_dir_all(&dir)?;
        let data = json!({"version": STORE_VERSION, "projects": projects});
        let mut text = serde_json::to_string_pretty(&data).map_err(std::io::Error::other)?;
        text.push('\n');
        let tmp = dir.join(format!("trust.{}.tmp", uuid::Uuid::new_v4().simple()));
        let result = (|| {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.flush()?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &self.path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

fn parse_record(path: &str, entry: &Value) -> Option<TrustRecord> {
    let entry = entry.as_object()?;
    let fingerprint = entry
        .get("fingerprint")
        .and_then(Value::as_str)
        .filter(|f| !f.is_empty())?;
    Some(TrustRecord {
        project: path.to_string(),
        fingerprint: fingerprint.to_string(),
        trusted_at: entry
            .get("trusted_at")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        resources: entry
            .get("resources")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|i| i.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

// --- the decision ------------------------------------------------------------------------------

/// Why a project is, or is not, trusted (`TrustReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustReason {
    /// `PI_TRUST_PROJECT_EXTENSIONS`.
    Override,
    /// `default_project_trust = "always"` (or the older global switch).
    Always,
    /// `trusted_projects`.
    AllowList,
    /// Remembered from a prompt, and the files are unchanged.
    Saved,
    /// The project ships nothing that needs trust.
    Nothing,
    Undecided,
    /// Remembered once, but a file has changed since.
    Changed,
    /// `default_project_trust = "never"`.
    Never,
    /// Too many, too large or unreadable to fingerprint, so it cannot be remembered.
    Unpinnable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectTrustDecision {
    pub reason: TrustReason,
    pub resources: Vec<GatedResource>,
    pub fingerprint: Option<String>,
}

impl ProjectTrustDecision {
    fn of(reason: TrustReason) -> Self {
        Self {
            reason,
            resources: Vec::new(),
            fingerprint: None,
        }
    }

    pub fn trusted(&self) -> bool {
        matches!(
            self.reason,
            TrustReason::Override
                | TrustReason::Always
                | TrustReason::AllowList
                | TrustReason::Saved
        )
    }

    /// May the user be offered the choice? (Undecided or changed.)
    pub fn can_ask(&self) -> bool {
        matches!(self.reason, TrustReason::Undecided | TrustReason::Changed)
    }

    /// Whether `pi-rust` asks: the user may be asked, and the project has something that
    /// `pi-rust` itself would load. A question about Python extensions alone changes nothing
    /// here; `pi-python` asks it when it opens the project.
    pub fn pi_rust_asks(&self) -> bool {
        self.can_ask()
            && self.fingerprint.is_some()
            && self.resources.iter().any(|r| r.kind.used_by_pi_rust())
    }
}

/// `effective_default_trust`: the setting, else `always` when the older
/// `trust_project_extensions` switch is on, else `ask`.
pub fn effective_default_trust(config: &AgentConfig) -> DefaultProjectTrust {
    config
        .default_project_trust
        .unwrap_or(if config.trust_project_extensions {
            DefaultProjectTrust::Always
        } else {
            DefaultProjectTrust::Ask
        })
}

fn configured_trust(config: &AgentConfig, cwd: &Path) -> Option<TrustReason> {
    let env = zycode_core::env::var(TRUST_ENV).unwrap_or_default();
    if matches!(
        env.trim().to_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    ) {
        return Some(TrustReason::Override);
    }
    if effective_default_trust(config) == DefaultProjectTrust::Always {
        return Some(TrustReason::Always);
    }
    let target = PathBuf::from(normcase(&realpath(cwd)));
    for entry in &config.trusted_projects {
        let expanded = expand_user(entry);
        if !expanded.is_absolute() {
            // Taken from the process's folder, it would trust wherever the agent started.
            tracing::warn!(entry = %entry, "a trusted_projects entry is not an absolute path; ignored");
            continue;
        }
        let root = PathBuf::from(normcase(&realpath(&expanded)));
        if target == root || target.starts_with(&root) {
            return Some(TrustReason::AllowList);
        }
    }
    None
}

/// Is this project trusted by the environment or the user's config alone? No files are read.
pub fn project_trusted_by_config(config: &AgentConfig, cwd: &Path) -> bool {
    configured_trust(config, cwd).is_some()
}

/// Decide how far this project is trusted, without asking anyone (`decide_project_trust`).
/// It reads and hashes files: run it off the async threads.
pub fn decide_project_trust(config: &AgentConfig, cwd: &Path) -> ProjectTrustDecision {
    if let Some(reason) = configured_trust(config, cwd) {
        return ProjectTrustDecision::of(reason);
    }
    let resources = gated_project_resources(config, cwd);
    if resources.is_empty() {
        return ProjectTrustDecision::of(TrustReason::Nothing);
    }
    let Some(fingerprint) = fingerprint_resources(&resources) else {
        return ProjectTrustDecision {
            reason: TrustReason::Unpinnable,
            resources,
            fingerprint: None,
        };
    };
    let record = TrustStore::new(&config.home).get(cwd);
    let reason = match &record {
        Some(r) if r.fingerprint == fingerprint => TrustReason::Saved,
        _ if effective_default_trust(config) == DefaultProjectTrust::Never => TrustReason::Never,
        Some(_) => TrustReason::Changed,
        None => TrustReason::Undecided,
    };
    ProjectTrustDecision {
        reason,
        resources,
        fingerprint: Some(fingerprint),
    }
}

/// Why an untrusted project's resources were left out (`NoticeReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeReason {
    Undecided,
    Changed,
    Modified,
    Declined,
    Unasked,
    Never,
    Unpinnable,
}

impl NoticeReason {
    fn why(self) -> &'static str {
        match self {
            Self::Undecided => "this project is not trusted",
            Self::Changed => "this project has changed since you last trusted it",
            Self::Modified => {
                "this project's files changed while you were being asked, so your answer was not applied"
            }
            Self::Declined => "you chose not to trust this project",
            Self::Unasked => {
                "this project is not trusted, and the client could not be asked about it"
            }
            Self::Never => "`default_project_trust` is set to `never`",
            Self::Unpinnable => {
                "this project is not trusted, and its files are too many, too large or unreadable to be checked, so a decision about them cannot be remembered"
            }
        }
    }
}

/// `notice_reason`: as far as the decision alone can say.
pub fn notice_reason(decision: &ProjectTrustDecision) -> Option<NoticeReason> {
    match decision.reason {
        TrustReason::Undecided => Some(NoticeReason::Undecided),
        TrustReason::Changed => Some(NoticeReason::Changed),
        TrustReason::Never => Some(NoticeReason::Never),
        TrustReason::Unpinnable => Some(NoticeReason::Unpinnable),
        _ => None,
    }
}

/// The project resources that `pi-rust` would have used but leaves out
/// (`skipped_project_resources`, without the Python extensions and workflows, which
/// `pi-rust` never loads).
pub fn skipped_project_resources(config: &AgentConfig, cwd: &Path, trusted: bool) -> Vec<PathBuf> {
    if trusted {
        return Vec::new();
    }
    gated_project_resources(config, cwd)
        .into_iter()
        .filter(|r| r.kind.used_by_pi_rust())
        .map(|r| r.path)
        .collect()
}

fn posix(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// `untrusted_project_notice`: what was skipped, why, and how to enable it.
pub fn untrusted_project_notice(
    resources: &[PathBuf],
    cwd: &Path,
    agent_toml: &Path,
    why: Option<NoticeReason>,
) -> Option<String> {
    if resources.is_empty() {
        return None;
    }
    let parts: Vec<String> = resources.iter().map(|p| p.display().to_string()).collect();
    Some(format!(
        "Skipped project resources ({}). Extensions run arbitrary Python when loaded, saved \
         workflows add commands that have the model run their scripts, and prompt files and \
         skills change what the model is told, and {}. To load them, add \"{}\" to \
         `trusted_projects` under `[extensions]` in {}, or start the agent with \
         --trust-project-extensions (or set {TRUST_ENV}=1).",
        parts.join("; "),
        why.unwrap_or(NoticeReason::Undecided).why(),
        posix(cwd),
        agent_toml.display(),
    ))
}

/// `unsaved_trust_notice`: the answer holds for this session only.
pub fn unsaved_trust_notice(error: &str, cwd: &Path, agent_toml: &Path) -> String {
    format!(
        "Trusted for this session, but your decision could not be saved ({error}), so you will \
         be asked again next time. To stop that, add \"{}\" to `trusted_projects` under \
         `[extensions]` in {}.",
        posix(cwd),
        agent_toml.display(),
    )
}

// --- the question ------------------------------------------------------------------------------

pub const TRUST_OPTION_ID: &str = "trust-project";
pub const REJECT_OPTION_ID: &str = "dont-trust-project";
const CLOSING: &str = "Trust it only if you trust the people who wrote these files. \"Trust and remember\" keeps the answer for this directory until one of these files changes; then you are asked again.";
const DETAIL_LIMIT: usize = 300;

/// No `allow_once` option, and the refusal first: a client that answers tool permissions for
/// the user (auto-approve, YOLO) does not answer this one (`trust_options`).
pub fn trust_options() -> Value {
    json!([
        {"optionId": REJECT_OPTION_ID, "name": "Don't trust", "kind": "reject_once"},
        {"optionId": TRUST_OPTION_ID, "name": "Trust and remember", "kind": "allow_always"},
    ])
}

fn title_noun(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Extensions => "extensions",
        ResourceKind::Workflows => "saved workflows",
        ResourceKind::Prompt => "prompt files",
        ResourceKind::Skills => "skills",
    }
}

fn what_it_does(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Extensions => "runs Python code as soon as the session opens",
        ResourceKind::Workflows => {
            "adds slash commands that have the model run its scripts as workflows"
        }
        ResourceKind::Prompt => "changes what the model is told",
        ResourceKind::Skills => {
            "adds instructions (and possibly scripts to run) to what the model is told"
        }
    }
}

fn trust_title(decision: &ProjectTrustDecision) -> String {
    let mut kinds: Vec<&str> = Vec::new();
    for resource in &decision.resources {
        let noun = title_noun(resource.kind);
        if !kinds.contains(&noun) {
            kinds.push(noun);
        }
    }
    let listed = match kinds.as_slice() {
        [] => "resources".to_string(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!("loading this project's {listed}")
}

/// The tool call of the question (`trust_tool_call`): no content and none of the `rawInput`
/// keys a client reads a meaning from.
pub fn trust_tool_call(project: &Path, decision: &ProjectTrustDecision) -> Value {
    json!({
        "toolCallId": format!("trust-{}", uuid::Uuid::new_v4().simple()),
        "title": trust_title(decision),
        "kind": "other",
        "status": "pending",
        "rawInput": {
            "project": project.display().to_string(),
            "resources": decision.resources.iter().map(GatedResource::describe).collect::<Vec<_>>(),
            "changed": decision.reason == TrustReason::Changed,
        },
    })
}

/// Is a character printable in Python's sense (`str.isprintable`)? Close enough for the
/// escape: control characters, format characters (direction overrides) and separators other
/// than the space are not.
fn is_printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    if c.is_control() || c.is_whitespace() {
        return false;
    }
    !matches!(c,
        '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{180e}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
        | '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}'
    )
}

/// What Python's `unicode_escape` writes for a character that is not printable.
fn unicode_escape(c: char) -> String {
    match c {
        '\n' => "\\n".into(),
        '\r' => "\\r".into(),
        '\t' => "\\t".into(),
        c if (c as u32) < 0x100 => format!("\\x{:02x}", c as u32),
        c if (c as u32) < 0x10000 => format!("\\u{:04x}", c as u32),
        c => format!("\\U{:08x}", c as u32),
    }
}

/// `text` as an inline code span, whatever it holds (`_code`).
fn code(text: &str, limit: Option<usize>) -> String {
    let mut shown: String = text
        .chars()
        .map(|c| {
            if is_printable(c) {
                c.to_string()
            } else {
                unicode_escape(c)
            }
        })
        .collect();
    if let Some(limit) = limit
        && shown.chars().count() > limit
    {
        shown = shown.chars().take(limit).collect::<String>() + "…";
    }
    let mut longest = 0;
    let mut run = 0;
    for c in shown.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    let pad = if shown.starts_with('`') || shown.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{shown}{pad}{fence}")
}

fn bullet(resource: &GatedResource) -> String {
    let mut text = format!(
        "{}: {}",
        resource.kind.as_str(),
        code(&resource.label, None)
    );
    if !resource.detail.is_empty() {
        text.push_str(&format!(
            " ({})",
            code(&resource.detail, Some(DETAIL_LIMIT))
        ));
    }
    format!("{text} - {}", what_it_does(resource.kind))
}

/// What the user is told before the question (`trust_explanation`).
pub fn trust_explanation(project: &Path, decision: &ProjectTrustDecision) -> String {
    let opening = if decision.reason == TrustReason::Changed {
        "This project was trusted before, but its files have changed since you last trusted it."
    } else {
        "This project wants to load resources of its own."
    };
    let bullets: Vec<String> = decision
        .resources
        .iter()
        .map(|r| format!("- {}", bullet(r)))
        .collect();
    [
        opening.to_string(),
        format!("Project: {}", code(&project.display().to_string(), None)),
        bullets.join("\n"),
        CLOSING.to_string(),
    ]
    .join("\n\n")
}

/// Did the user choose to trust the project? Only the trust option, selected, says yes
/// (`trust_outcome_grants`): an answer this agent does not know is a no.
pub fn trust_outcome_grants(outcome: Option<&Value>) -> bool {
    let Some(outcome) = outcome.and_then(Value::as_object) else {
        return false;
    };
    let option = outcome
        .get("optionId")
        .or_else(|| outcome.get("option_id"))
        .and_then(Value::as_str);
    outcome.get("outcome").and_then(Value::as_str) == Some("selected")
        && option == Some(TRUST_OPTION_ID)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_config;

    fn write(root: &Path, rel: &str, data: &[u8]) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }

    /// The tree of the cross-check with `pi-python` (its digest was computed by
    /// `gated_project_resources` and `fingerprint_resources` of `pi_agent_cli`). Its one test
    /// makes a symbolic link, so it runs on Unix only.
    #[cfg(unix)]
    fn sample_project(root: &Path) {
        write(root, ".pi/SYSTEM.md", b"system\n");
        write(root, ".pi/APPEND_SYSTEM.md", b"append\r\n");
        write(root, ".pi-python/extensions/ext_a.py", b"print('a')\n");
        write(root, ".pi-python/extensions/_private.py", b"x");
        write(root, ".pi-python/extensions/pkg/__init__.py", b"");
        write(root, ".pi-python/extensions/pkg/helper.py", b"h");
        write(
            root,
            ".pi-python/extensions/__pycache__/ext_a.cpython-312.pyc",
            b"junk",
        );
        write(root, ".pi-python/workflows/flow.py", b"w");
        write(root, ".pi-python/workflows/notes.txt", b"n");
        write(
            root,
            "skills/demo/SKILL.md",
            "---\nname: demo\n---\nbody \u{fc}\n".as_bytes(),
        );
        write(root, "skills/demo/run.sh", b"echo");
        write(root, "skills/\u{fc}n\u{ef} \"q\".txt", b"u");
        write(root, "skills/.git/HEAD", b"ignored");
        std::fs::create_dir_all(root.join("skills/empty")).unwrap();
    }

    fn home_with(toml: &str) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("agent.toml"), toml).unwrap();
        home
    }

    #[cfg(unix)]
    #[test]
    fn the_fingerprint_is_the_one_pi_python_computes() {
        let project = tempfile::tempdir().unwrap();
        sample_project(project.path());
        std::os::unix::fs::symlink(
            project.path().join("skills/demo"),
            project.path().join("skills/loop_back"),
        )
        .unwrap();
        let home = home_with("[skills]\npaths = [\"skills\", \"/abs/elsewhere\"]\n");
        let config = load_config(home.path());
        let resources = gated_project_resources(&config, project.path());
        let described: Vec<String> = resources.iter().map(GatedResource::describe).collect();
        assert_eq!(
            described,
            [
                "extensions: .pi-python/extensions (ext_a.py, pkg)",
                "workflows: .pi-python/workflows (flow.py)",
                "prompt: .pi/SYSTEM.md",
                "prompt: .pi/APPEND_SYSTEM.md",
                "skills: skills",
            ]
        );
        assert_eq!(
            fingerprint_resources(&resources).as_deref(),
            Some("sha256:ad3366c89efb0bde2cdb769e4794de6400adde538979a3beff3f8c022df0c02b")
        );
        // A link back up the tree is walked once; tiny limits give no fingerprint.
        assert_eq!(fingerprint_with_limits(&resources, 5, MAX_BYTES), None);
        assert_eq!(fingerprint_with_limits(&resources, MAX_ENTRIES, 10), None);
    }

    #[test]
    fn ascii_json_matches_python() {
        assert_eq!(python_ascii_json_string("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(
            python_ascii_json_string("\u{fc}\n\u{7f}"),
            r#""\u00fc\n\u007f""#
        );
        assert_eq!(python_ascii_json_string("\u{1f600}"), r#""\ud83d\ude00""#);
    }

    #[test]
    fn a_decision_is_saved_against_the_files_and_ends_when_they_change() {
        let project = tempfile::tempdir().unwrap();
        write(project.path(), ".pi/SYSTEM.md", b"one");
        let home = home_with("");
        let config = load_config(home.path());
        if zycode_core::env::var_os(TRUST_ENV).is_some() {
            return; // the environment trusts every project
        }
        let first = decide_project_trust(&config, project.path());
        assert_eq!(first.reason, TrustReason::Undecided);
        assert!(!first.trusted() && first.can_ask() && first.pi_rust_asks());
        assert_eq!(notice_reason(&first), Some(NoticeReason::Undecided));
        let store = TrustStore::new(home.path());
        let described: Vec<String> = first
            .resources
            .iter()
            .map(GatedResource::describe)
            .collect();
        store
            .remember(
                project.path(),
                first.fingerprint.as_deref().unwrap(),
                &described,
            )
            .unwrap();
        let saved = decide_project_trust(&config, project.path());
        assert_eq!(saved.reason, TrustReason::Saved);
        assert!(saved.trusted());
        assert!(skipped_project_resources(&config, project.path(), true).is_empty());

        write(project.path(), ".pi/SYSTEM.md", b"two");
        let changed = decide_project_trust(&config, project.path());
        assert_eq!(changed.reason, TrustReason::Changed);
        assert!(
            trust_explanation(project.path(), &changed)
                .starts_with("This project was trusted before")
        );

        // The file is the one pi-python reads: version 1, the real path as the key.
        let text = std::fs::read_to_string(&store.path).unwrap();
        let data: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(data["version"], 1);
        let key = realpath(project.path()).to_string_lossy().to_string();
        assert_eq!(
            data["projects"][&key]["resources"],
            json!(["prompt: .pi/SYSTEM.md"])
        );
        assert!(text.ends_with("}\n"));
        assert!(store.forget(project.path()).unwrap());
        assert!(!store.forget(project.path()).unwrap());
    }

    #[test]
    fn configuration_trusts_without_reading_the_project() {
        if zycode_core::env::var_os(TRUST_ENV).is_some() {
            return;
        }
        let project = tempfile::tempdir().unwrap();
        write(project.path(), ".pi/SYSTEM.md", b"x");
        let sub = project.path().join("deep/er");
        std::fs::create_dir_all(&sub).unwrap();
        let root = realpath(project.path());
        let home = home_with(&format!(
            "[extensions]\ntrusted_projects = [\"relative/ignored\", {:?}]\n",
            root.to_string_lossy()
        ));
        let config = load_config(home.path());
        assert_eq!(
            decide_project_trust(&config, &sub).reason,
            TrustReason::AllowList
        );
        assert!(project_trusted_by_config(&config, project.path()));

        let always =
            load_config(home_with("[extensions]\ndefault_project_trust = \"always\"\n").path());
        assert_eq!(
            decide_project_trust(&always, project.path()).reason,
            TrustReason::Always
        );
        let legacy =
            load_config(home_with("[extensions]\ntrust_project_extensions = true\n").path());
        assert_eq!(
            decide_project_trust(&legacy, project.path()).reason,
            TrustReason::Always
        );
        let never =
            load_config(home_with("[extensions]\ndefault_project_trust = \"never\"\n").path());
        let decision = decide_project_trust(&never, project.path());
        assert_eq!(decision.reason, TrustReason::Never);
        assert!(!decision.can_ask());
        // An explicit setting wins over the older switch; a typo is as if it were not set.
        let both = load_config(
            home_with(
                "[extensions]\ndefault_project_trust = \"ask\"\ntrust_project_extensions = true\n",
            )
            .path(),
        );
        assert_eq!(
            decide_project_trust(&both, project.path()).reason,
            TrustReason::Undecided
        );
        let typo =
            load_config(home_with("[extensions]\ndefault_project_trust = \"sometimes\"\n").path());
        assert_eq!(typo.default_project_trust, None);

        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            decide_project_trust(&typo, empty.path()).reason,
            TrustReason::Nothing
        );
    }

    #[test]
    fn a_prompt_the_user_sets_and_extensions_alone_are_not_asked_about() {
        if zycode_core::env::var_os(TRUST_ENV).is_some() {
            return;
        }
        let project = tempfile::tempdir().unwrap();
        write(project.path(), ".pi/SYSTEM.md", b"x");
        let config = load_config(home_with("[prompt]\ncustom_system_prompt = \"mine\"\n").path());
        assert_eq!(
            decide_project_trust(&config, project.path()).reason,
            TrustReason::Nothing
        );

        write(project.path(), ".pi-python/extensions/a.py", b"x");
        let decision = decide_project_trust(&config, project.path());
        assert_eq!(decision.reason, TrustReason::Undecided);
        assert!(decision.can_ask());
        assert!(
            !decision.pi_rust_asks(),
            "pi-rust loads no Python extension"
        );
        assert!(skipped_project_resources(&config, project.path(), false).is_empty());
    }

    #[test]
    fn an_unusable_trust_file_grants_nothing_and_is_kept_aside() {
        let home = tempfile::tempdir().unwrap();
        let store = TrustStore::new(home.path());
        std::fs::create_dir_all(store.path.parent().unwrap()).unwrap();
        let project = tempfile::tempdir().unwrap();
        let key = realpath(project.path()).to_string_lossy().to_string();
        for bad in [
            "not json".to_string(),
            json!({"version": true, "projects": {&key: {"fingerprint": "f"}}}).to_string(),
            json!({"version": 2, "projects": {&key: {"fingerprint": "f"}}}).to_string(),
            json!({"version": 1, "projects": []}).to_string(),
        ] {
            std::fs::write(&store.path, &bad).unwrap();
            assert_eq!(store.get(project.path()), None, "{bad}");
        }
        std::fs::write(&store.path, "not json").unwrap();
        store.remember(project.path(), "sha256:x", &[]).unwrap();
        assert_eq!(
            std::fs::read_to_string(store.path.with_file_name("trust.json.corrupt")).unwrap(),
            "not json"
        );
        assert_eq!(store.get(project.path()).unwrap().fingerprint, "sha256:x");
        std::fs::write(
            &store.path,
            json!({"version": 1, "projects": {&key: {"fingerprint": ""}}}).to_string(),
        )
        .unwrap();
        assert_eq!(
            store.get(project.path()),
            None,
            "an empty fingerprint is no decision"
        );
    }

    #[test]
    fn the_question_has_no_allow_once_and_only_the_trust_option_says_yes() {
        let options = trust_options();
        assert_eq!(options[0]["kind"], "reject_once");
        assert!(
            options
                .as_array()
                .unwrap()
                .iter()
                .all(|o| o["kind"] != "allow_once")
        );
        assert!(trust_outcome_grants(Some(
            &json!({"outcome": "selected", "optionId": "trust-project"})
        )));
        for no in [
            json!({"outcome": "selected", "optionId": "allow-once"}),
            json!({"outcome": "selected", "optionId": "dont-trust-project"}),
            json!({"outcome": "cancelled"}),
            json!("trust-project"),
        ] {
            assert!(!trust_outcome_grants(Some(&no)), "{no}");
        }
        assert!(!trust_outcome_grants(None));
    }

    #[test]
    fn names_the_project_chose_cannot_break_out_of_their_code_span() {
        assert_eq!(code("a`b", None), "``a`b``");
        assert_eq!(code("`x`", None), "`` `x` ``");
        assert_eq!(code("line\nnext\u{202e}", None), "`line\\nnext\\u202e`");
        assert_eq!(
            code(&"a".repeat(310), Some(300)),
            format!("`{}…`", "a".repeat(300))
        );
        let decision = ProjectTrustDecision {
            reason: TrustReason::Undecided,
            resources: vec![
                GatedResource {
                    kind: ResourceKind::Prompt,
                    label: SYSTEM_PROMPT_FILE.into(),
                    path: PathBuf::from("/p/.pi/SYSTEM.md"),
                    detail: String::new(),
                },
                GatedResource {
                    kind: ResourceKind::Skills,
                    label: "sk`ills".into(),
                    path: PathBuf::from("/p/sk"),
                    detail: String::new(),
                },
            ],
            fingerprint: Some("sha256:x".into()),
        };
        let call = trust_tool_call(Path::new("/p"), &decision);
        assert_eq!(
            call["title"],
            "loading this project's prompt files and skills"
        );
        assert_eq!(call["rawInput"]["changed"], false);
        assert!(call["toolCallId"].as_str().unwrap().starts_with("trust-"));
        let text = trust_explanation(Path::new("/p"), &decision);
        assert_eq!(
            text,
            "This project wants to load resources of its own.\n\nProject: `/p`\n\n\
             - prompt: `.pi/SYSTEM.md` - changes what the model is told\n\
             - skills: ``sk`ills`` - adds instructions (and possibly scripts to run) to what the model is told\n\n\
             Trust it only if you trust the people who wrote these files. \"Trust and remember\" keeps the answer for this directory until one of these files changes; then you are asked again."
        );
    }
}
