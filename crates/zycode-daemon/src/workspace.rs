//! RM-3 `TrustedRepoGate` and workspace manager (roadmap §3.2.4, Invariant 9 fail-closed).
//!
//! ALL git and worktree operations in `zycode-daemon` MUST pass through [`TrustedRepoGate`].
//! Calling `git` on an untrusted project is rejected with [`WorkspaceError::UntrustedProject`]
//! and spawns **zero** `git` subprocesses.
//!
//! Trust persistence (`<home>/agent/trust.json`) is byte-compatible with `pi-agent-cli`:
//! - Verifies the SHA-256 content fingerprint of gated project resources (`trust_fingerprint.py`)
//!   so a `git pull` that adds/modifies extensions, workflows, prompts, or skills invalidates trust.
//! - Preserves corrupt or future-version `trust.json` aside as `trust.json.corrupt` before writing,
//!   and fails closed without overwriting if the existing file is unreadable.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::process::Command;
use zycode_protocol::{
    GitStatusSummary, WorkspaceCreatePrResponse, WorkspaceRecord, WorktreeInfo, trust_store_path,
    workspaces_path,
};

use crate::lifecycle::{atomic_write_private, now_unix_ms};

const TRUST_STORE_VERSION: u64 = 1;
const DEFAULT_GIT_TIMEOUT: Duration = Duration::from_secs(60);

// Fingerprint bounds matching `packages/pi-agent-cli/pi_agent_cli/trust_fingerprint.py`.
const FINGERPRINT_MAX_ENTRIES: usize = 2000;
const FINGERPRINT_MAX_BYTES: u64 = 64 * 1024 * 1024;
const FINGERPRINT_HEADER: &[u8] = b"pi-python project trust v1\n";
const FINGERPRINT_SKIPPED_DIRS: &[&str] = &["__pycache__", ".git"];
const EXTENSIONS_LABEL: &str = ".pi-python/extensions";
const WORKFLOWS_LABEL: &str = ".pi-python/workflows";
const SYSTEM_PROMPT_LABEL: &str = ".pi/SYSTEM.md";
const APPEND_SYSTEM_PROMPT_LABEL: &str = ".pi/APPEND_SYSTEM.md";

#[derive(Debug, Error)]
pub enum WorkspaceError {
    #[error("project is not trusted: {0}")]
    UntrustedProject(String),
    #[error("workspace path does not exist or is not a directory: {0}")]
    InvalidPath(String),
    #[error("invalid git argument: {0}")]
    InvalidArgument(String),
    #[error("git command timed out after {0:?}")]
    GitTimeout(Duration),
    #[error("git command failed: {0}")]
    GitFailed(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct WorkspacesFile {
    workspaces: BTreeMap<String, u64>,
}

/// Canonical project key matching `pi-agent-cli`'s `project_key` semantics.
pub fn canonical_project_key(path: &Path) -> String {
    let resolved = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

#[derive(Debug, Clone)]
struct GatedResource {
    kind: &'static str,
    label: String,
    path: PathBuf,
}

#[derive(Debug, Default)]
struct HomeTrustConfig {
    has_custom_system_prompt: bool,
    has_append_system_prompt: bool,
    skills_dirs: Vec<String>,
}

fn read_home_trust_config(home: &Path) -> HomeTrustConfig {
    let mut cfg = HomeTrustConfig::default();
    let Ok(raw) = fs::read_to_string(home.join("agent.toml")) else {
        return cfg;
    };
    let Ok(table) = raw.parse::<toml::Table>() else {
        return cfg;
    };

    if let Some(prompt) = table.get("prompt").and_then(toml::Value::as_table) {
        let non_empty = |key: &str| {
            prompt
                .get(key)
                .and_then(toml::Value::as_str)
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        };
        cfg.has_custom_system_prompt =
            non_empty("custom_system_prompt") || non_empty("custom_system_prompt_file");
        cfg.has_append_system_prompt =
            non_empty("append_system_prompt") || non_empty("append_system_prompt_file");
    }

    if let Some(skills) = table.get("skills").and_then(toml::Value::as_table) {
        let raw_paths = skills
            .get("paths")
            .or_else(|| skills.get("dirs"))
            .and_then(toml::Value::as_array);
        if let Some(arr) = raw_paths {
            for item in arr {
                let s = match item {
                    toml::Value::String(v) => v.as_str(),
                    _ => continue,
                };
                if !s.trim().is_empty() {
                    cfg.skills_dirs.push(s.to_owned());
                }
            }
        }
    }

    cfg
}

fn is_project_relative_path(entry: &str) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() || trimmed.starts_with('~') {
        return false;
    }
    if Path::new(trimmed).is_absolute() {
        return false;
    }
    // Reject Windows drive-qualified or UNC paths on all platforms for parity with Python.
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    true
}

fn has_extension_modules(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if path.is_file() && name_str.ends_with(".py") && !name_str.starts_with('_') {
            return true;
        }
        if path.is_dir() && path.join("__init__.py").is_file() {
            return true;
        }
    }
    false
}

fn has_workflow_scripts(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("py") {
            return true;
        }
    }
    false
}

fn discover_gated_resources(home: &Path, project: &Path) -> Vec<GatedResource> {
    let resolved_project = dunce::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
    let cfg = read_home_trust_config(home);
    let mut found = Vec::new();

    let ext_dir = resolved_project.join(".pi-python").join("extensions");
    if canonical_project_key(&ext_dir) != canonical_project_key(&home.join("extensions"))
        && has_extension_modules(&ext_dir)
    {
        found.push(GatedResource {
            kind: "extensions",
            label: EXTENSIONS_LABEL.to_owned(),
            path: ext_dir,
        });
    }

    let wf_dir = resolved_project.join(".pi-python").join("workflows");
    if canonical_project_key(&wf_dir) != canonical_project_key(&home.join("workflows"))
        && has_workflow_scripts(&wf_dir)
    {
        found.push(GatedResource {
            kind: "workflows",
            label: WORKFLOWS_LABEL.to_owned(),
            path: wf_dir,
        });
    }

    if !cfg.has_custom_system_prompt {
        let system = resolved_project.join(".pi").join("SYSTEM.md");
        if system.is_file() {
            found.push(GatedResource {
                kind: "prompt",
                label: SYSTEM_PROMPT_LABEL.to_owned(),
                path: system,
            });
        }
    }

    if !cfg.has_append_system_prompt {
        let append = resolved_project.join(".pi").join("APPEND_SYSTEM.md");
        if append.is_file() {
            found.push(GatedResource {
                kind: "prompt",
                label: APPEND_SYSTEM_PROMPT_LABEL.to_owned(),
                path: append,
            });
        }
    }

    for entry in &cfg.skills_dirs {
        if !is_project_relative_path(entry) {
            continue;
        }
        let path = resolved_project.join(entry);
        if path.exists() {
            found.push(GatedResource {
                kind: "skills",
                label: entry.clone(),
                path,
            });
        }
    }

    found
}

struct FingerprintBudget {
    entries_remaining: usize,
    bytes_remaining: u64,
}

impl FingerprintBudget {
    fn take_entry(&mut self) -> Result<(), ()> {
        if self.entries_remaining == 0 {
            return Err(());
        }
        self.entries_remaining -= 1;
        Ok(())
    }
}

fn hash_file_bounded(path: &Path, budget: &mut FingerprintBudget) -> Result<String, ()> {
    let mut file = File::open(path).map_err(|_| ())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        let chunk_len = n as u64;
        if chunk_len > budget.bytes_remaining {
            return Err(());
        }
        budget.bytes_remaining -= chunk_len;
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn collect_resource_digests(
    root: &Path,
    budget: &mut FingerprintBudget,
) -> Result<Vec<(String, String)>, ()> {
    let meta = fs::metadata(root).map_err(|_| ())?;
    if meta.is_file() {
        budget.take_entry()?;
        let digest = hash_file_bounded(root, budget)?;
        return Ok(vec![(String::new(), digest)]);
    }
    if !meta.is_dir() {
        return Err(());
    }

    let mut found = Vec::new();
    let mut stack: Vec<(PathBuf, String, HashSet<PathBuf>)> =
        vec![(root.to_path_buf(), String::new(), HashSet::new())];

    while let Some((dir, prefix, mut ancestors)) = stack.pop() {
        let real = dunce::canonicalize(&dir).map_err(|_| ())?;
        if !ancestors.insert(real) {
            continue;
        }
        let rd = fs::read_dir(&dir).map_err(|_| ())?;
        for entry_res in rd {
            let entry = entry_res.map_err(|_| ())?;
            let name_os = entry.file_name();
            let name = name_os.to_string_lossy();
            if FINGERPRINT_SKIPPED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            let relative = if prefix.is_empty() {
                name.into_owned()
            } else {
                format!("{prefix}/{name}")
            };
            budget.take_entry()?;
            let entry_path = entry.path();
            let entry_meta = match fs::metadata(&entry_path) {
                Ok(m) => m,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err(()),
            };
            if entry_meta.is_dir() {
                stack.push((entry_path, relative, ancestors.clone()));
            } else if entry_meta.is_file() {
                let digest = hash_file_bounded(&entry_path, budget)?;
                found.push((relative, digest));
            }
            // Skip pipes, sockets, and devices without opening them.
        }
    }

    Ok(found)
}

/// JSON string serializer matching Python's `json.dumps(s, ensure_ascii=True)`.
fn python_json_str_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r"\\"),
            '\u{0008}' => out.push_str(r"\b"),
            '\u{000C}' => out.push_str(r"\f"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if c.is_ascii() => out.push(c),
            c => {
                use std::fmt::Write;
                let mut utf16 = [0u16; 2];
                for unit in c.encode_utf16(&mut utf16) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
    out
}

/// Compute the content fingerprint (`sha256:<hex>`) of `project`'s gated resources.
///
/// Byte-identical to `pi_agent_cli.trust_fingerprint.fingerprint_resources(gated_project_resources(...))`.
/// Returns `None` if a resource exceeds bounds or cannot be read (unpinnable -> fail closed).
pub fn compute_project_fingerprint(home: &Path, project: &Path) -> Option<(String, Vec<String>)> {
    let resources = discover_gated_resources(home, project);
    let mut budget = FingerprintBudget {
        entries_remaining: FINGERPRINT_MAX_ENTRIES,
        bytes_remaining: FINGERPRINT_MAX_BYTES,
    };
    let mut records: Vec<(String, String, String, String)> = Vec::new();
    for res in &resources {
        let digests = collect_resource_digests(&res.path, &mut budget).ok()?;
        for (rel, digest) in digests {
            records.push((res.kind.to_owned(), res.label.clone(), rel, digest));
        }
    }
    records.sort();

    let mut overall = Sha256::new();
    overall.update(FINGERPRINT_HEADER);
    for (kind, label, rel, digest) in &records {
        // Match Python `json.dumps(record).encode("ascii") + b"\n"` (`", "` separators + ASCII escapes).
        let line = format!(
            "[{}, {}, {}, {}]\n",
            python_json_str_ascii(kind),
            python_json_str_ascii(label),
            python_json_str_ascii(rel),
            python_json_str_ascii(digest),
        );
        overall.update(line.as_bytes());
    }

    let labels = resources
        .into_iter()
        .map(|r| format!("{}: {}", r.kind, r.label))
        .collect();
    Some((
        format!("sha256:{}", hex::encode(overall.finalize())),
        labels,
    ))
}

enum TrustLoadOutcome {
    Ok(BTreeMap<String, Value>),
    Missing,
    Corrupt,
    Unreadable(std::io::Error),
}

fn load_trust_projects(store_path: &Path) -> TrustLoadOutcome {
    let bytes = match fs::read(store_path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return TrustLoadOutcome::Missing,
        Err(e) => return TrustLoadOutcome::Unreadable(e),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return TrustLoadOutcome::Corrupt;
    };
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return TrustLoadOutcome::Corrupt;
    };
    let Some(obj) = val.as_object() else {
        return TrustLoadOutcome::Corrupt;
    };
    if obj.get("version").and_then(Value::as_u64) != Some(TRUST_STORE_VERSION) {
        return TrustLoadOutcome::Corrupt;
    }
    let Some(projects_obj) = obj.get("projects").and_then(Value::as_object) else {
        return TrustLoadOutcome::Corrupt;
    };
    let projects = projects_obj
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    TrustLoadOutcome::Ok(projects)
}

fn keep_corrupt_trust_aside(store_path: &Path) -> Result<(), WorkspaceError> {
    let file_name = store_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("trust.json");
    let aside = store_path.with_file_name(format!("{file_name}.corrupt"));
    fs::rename(store_path, &aside)?;
    Ok(())
}

fn validate_no_leading_dash(label: &str, value: &str) -> Result<(), WorkspaceError> {
    if value.is_empty() || value.trim().is_empty() {
        return Err(WorkspaceError::InvalidArgument(format!(
            "{label} must not be empty"
        )));
    }
    if value.contains('\0') {
        return Err(WorkspaceError::InvalidArgument(format!(
            "{label} must not contain NUL bytes"
        )));
    }
    if value.starts_with('-') {
        return Err(WorkspaceError::InvalidArgument(format!(
            "{label} must not start with '-': {value}"
        )));
    }
    Ok(())
}

fn validate_strict_rel_path(label: &str, value: &str) -> Result<(), WorkspaceError> {
    validate_no_leading_dash(label, value)?;
    let p = Path::new(value);
    if p.is_absolute() {
        return Err(WorkspaceError::InvalidArgument(format!(
            "{label} must be relative: {value}"
        )));
    }
    let mut has_normal = false;
    for comp in p.components() {
        match comp {
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => {
                return Err(WorkspaceError::InvalidArgument(format!(
                    "{label} contains forbidden path segment: {value}"
                )));
            }
            std::path::Component::CurDir => {}
            std::path::Component::Normal(seg) => {
                if seg == ".git" {
                    return Err(WorkspaceError::InvalidArgument(format!(
                        "{label} must not target .git metadata: {value}"
                    )));
                }
                has_normal = true;
            }
        }
    }
    if !has_normal {
        return Err(WorkspaceError::InvalidArgument(format!(
            "{label} must identify a file or directory: {value}"
        )));
    }
    Ok(())
}

/// Single mandatory trust gate for all git/worktree operations in `zycode-daemon`.
pub struct TrustedRepoGate {
    home: PathBuf,
    git_spawn_count: AtomicU64,
    git_timeout: Duration,
    repo_locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
}

impl TrustedRepoGate {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            git_spawn_count: AtomicU64::new(0),
            git_timeout: DEFAULT_GIT_TIMEOUT,
            repo_locks: Mutex::new(HashMap::new()),
        }
    }

    fn repo_lock(&self, trusted_root: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.repo_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(trusted_root.to_path_buf())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    pub fn with_git_timeout(mut self, timeout: Duration) -> Self {
        self.git_timeout = timeout;
        self
    }

    /// Number of `git` subprocesses actually spawned by this gate (for RM-3 conformance assertions).
    pub fn git_spawn_count(&self) -> u64 {
        self.git_spawn_count.load(Ordering::SeqCst)
    }

    /// Off-runtime async wrapper for [`Self::trusted_ancestor`] (R2).
    pub async fn trusted_ancestor_async(&self, path: &Path) -> Option<PathBuf> {
        let home = self.home.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || Self::new(home).trusted_ancestor(&path))
            .await
            .ok()
            .flatten()
    }

    /// The nearest folder at or above `path` that is trusted now (its saved fingerprint
    /// still matches), if any. `path` should be canonical. Only the folders on the way up
    /// that are in the trust store get a fingerprint check.
    pub fn trusted_ancestor(&self, path: &Path) -> Option<PathBuf> {
        let store_path = trust_store_path(&self.home);
        let TrustLoadOutcome::Ok(projects) = load_trust_projects(&store_path) else {
            return None;
        };
        let saved: HashMap<String, String> = projects
            .iter()
            .filter_map(|(saved_path, entry)| {
                let fp = entry
                    .as_object()?
                    .get("fingerprint")?
                    .as_str()
                    .filter(|s| !s.is_empty())?;
                Some((canonical_project_key(Path::new(saved_path)), fp.to_owned()))
            })
            .collect();
        path.ancestors().find_map(|folder| {
            let expected = saved.get(&canonical_project_key(folder))?;
            let (current, _) = compute_project_fingerprint(&self.home, folder)?;
            (&current == expected).then(|| folder.to_path_buf())
        })
    }

    /// Off-runtime async wrapper for [`Self::is_trusted`] (R2).
    pub async fn is_trusted_async(&self, project: &Path) -> bool {
        let home = self.home.clone();
        let project = project.to_path_buf();
        tokio::task::spawn_blocking(move || Self::new(home).is_trusted(&project))
            .await
            .unwrap_or(false)
    }

    /// Fail-closed check against `<home>/agent/trust.json` AND live project resource fingerprint.
    ///
    /// Missing, unreadable, corrupt, future-version trust files, unpinnable projects, or
    /// mismatched content fingerprints (e.g. after `git pull` changed extensions/skills/prompts)
    /// ALWAYS return `false`.
    pub fn is_trusted(&self, project: &Path) -> bool {
        let store_path = trust_store_path(&self.home);
        let projects = match load_trust_projects(&store_path) {
            TrustLoadOutcome::Ok(p) => p,
            TrustLoadOutcome::Missing
            | TrustLoadOutcome::Corrupt
            | TrustLoadOutcome::Unreadable(_) => return false,
        };

        let target_key = canonical_project_key(project);
        let saved_fp = projects.iter().find_map(|(saved_path, entry)| {
            if canonical_project_key(Path::new(saved_path)) != target_key {
                return None;
            }
            entry
                .as_object()?
                .get("fingerprint")?
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        });

        let Some(expected_fp) = saved_fp else {
            return false;
        };

        let Some((current_fp, _)) = compute_project_fingerprint(&self.home, project) else {
            return false;
        };
        current_fp == expected_fp
    }

    /// Off-runtime async wrapper for [`Self::set_trusted`] (R2).
    pub async fn set_trusted_async(
        &self,
        project: &Path,
        trusted: bool,
    ) -> Result<bool, WorkspaceError> {
        let home = self.home.clone();
        let project = project.to_path_buf();
        tokio::task::spawn_blocking(move || Self::new(home).set_trusted(&project, trusted))
            .await
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))?
    }

    /// Persist an explicit user trust decision for `project` in `<home>/agent/trust.json`.
    ///
    /// Preserves corrupt or future-version `trust.json` aside as `trust.json.corrupt` instead of
    /// erasing it, and fails without overwriting if the existing file is unreadable.
    pub fn set_trusted(&self, project: &Path, trusted: bool) -> Result<bool, WorkspaceError> {
        if !project.is_dir() {
            return Err(WorkspaceError::InvalidPath(
                project.to_string_lossy().into_owned(),
            ));
        }
        let canonical = dunce::canonicalize(project)?;
        let key_str = canonical.to_string_lossy().into_owned();
        let target_key = canonical_project_key(&canonical);
        let store_path = trust_store_path(&self.home);

        let mut projects = match load_trust_projects(&store_path) {
            TrustLoadOutcome::Ok(p) => p,
            TrustLoadOutcome::Missing => BTreeMap::new(),
            TrustLoadOutcome::Corrupt => {
                keep_corrupt_trust_aside(&store_path)?;
                BTreeMap::new()
            }
            TrustLoadOutcome::Unreadable(e) => return Err(WorkspaceError::Io(e)),
        };

        projects.retain(|k, _| canonical_project_key(Path::new(k)) != target_key);
        if trusted {
            let (fingerprint, mut resources) = compute_project_fingerprint(&self.home, &canonical)
                .ok_or_else(|| {
                    WorkspaceError::InvalidArgument(
                        "project resources cannot be fingerprinted (too large or unreadable)"
                            .to_owned(),
                    )
                })?;
            if resources.is_empty() {
                resources = vec!["git".to_owned(), "worktree".to_owned()];
            }
            projects.insert(
                key_str,
                json!({
                    "fingerprint": fingerprint,
                    "trusted_at": format!("{}", now_unix_ms()),
                    "resources": resources,
                }),
            );
        }

        let payload = serde_json::to_vec_pretty(&json!({
            "version": TRUST_STORE_VERSION,
            "projects": projects,
        }))?;
        atomic_write_private(&store_path, &payload)
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))?;
        Ok(trusted)
    }

    /// Off-runtime async wrapper for [`Self::require_trusted`] (R2).
    pub async fn require_trusted_async(&self, project: &Path) -> Result<PathBuf, WorkspaceError> {
        let home = self.home.clone();
        let project = project.to_path_buf();
        tokio::task::spawn_blocking(move || Self::new(home).require_trusted(&project))
            .await
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))?
    }

    /// Assert `project` is trusted; otherwise fail closed with `UntrustedProject` and 0 git calls.
    pub fn require_trusted(&self, project: &Path) -> Result<PathBuf, WorkspaceError> {
        if !self.is_trusted(project) {
            return Err(WorkspaceError::UntrustedProject(
                project.to_string_lossy().into_owned(),
            ));
        }
        if !project.is_dir() {
            return Err(WorkspaceError::InvalidPath(
                project.to_string_lossy().into_owned(),
            ));
        }
        Ok(dunce::canonicalize(project)?)
    }

    // -----------------------------------------------------------------------
    // Untrusted-allowed bookkeeping (`register`, `list`, `remove`) — 0 git calls
    // -----------------------------------------------------------------------

    pub async fn register_workspace_async(
        &self,
        path: &Path,
    ) -> Result<WorkspaceRecord, WorkspaceError> {
        let home = self.home.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || Self::new(home).register_workspace(&path))
            .await
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))?
    }

    pub fn register_workspace(&self, path: &Path) -> Result<WorkspaceRecord, WorkspaceError> {
        if !path.is_dir() {
            return Err(WorkspaceError::InvalidPath(
                path.to_string_lossy().into_owned(),
            ));
        }
        let canonical = dunce::canonicalize(path)?;
        let key = canonical.to_string_lossy().into_owned();
        let mut data = self.load_workspaces();
        let ts = *data
            .workspaces
            .entry(key.clone())
            .or_insert_with(now_unix_ms);
        self.save_workspaces(&data)?;
        Ok(WorkspaceRecord {
            path: key,
            trusted: self.is_trusted(&canonical),
            registered_at_ms: ts,
        })
    }

    pub async fn list_workspaces_async(&self) -> Vec<WorkspaceRecord> {
        let home = self.home.clone();
        tokio::task::spawn_blocking(move || Self::new(home).list_workspaces())
            .await
            .unwrap_or_default()
    }

    pub fn list_workspaces(&self) -> Vec<WorkspaceRecord> {
        let data = self.load_workspaces();
        data.workspaces
            .into_iter()
            .map(|(path, ts)| {
                let trusted = self.is_trusted(Path::new(&path));
                WorkspaceRecord {
                    path,
                    trusted,
                    registered_at_ms: ts,
                }
            })
            .collect()
    }

    pub async fn remove_workspace_async(&self, path: &Path) -> Result<bool, WorkspaceError> {
        let home = self.home.clone();
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || Self::new(home).remove_workspace(&path))
            .await
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))?
    }

    pub fn remove_workspace(&self, path: &Path) -> Result<bool, WorkspaceError> {
        let target_key = canonical_project_key(path);
        let mut data = self.load_workspaces();
        let before = data.workspaces.len();
        data.workspaces
            .retain(|saved, _| canonical_project_key(Path::new(saved)) != target_key);
        let removed = data.workspaces.len() != before;
        if removed {
            self.save_workspaces(&data)?;
        }
        Ok(removed)
    }

    /// Pure-FS `@file` listing for autocomplete (spawns 0 `git` subprocesses, skips heavy metadata dirs).
    pub async fn list_files(
        &self,
        repo: &Path,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<String>, WorkspaceError> {
        if !repo.is_dir() {
            return Err(WorkspaceError::InvalidPath(
                repo.to_string_lossy().into_owned(),
            ));
        }
        let root = dunce::canonicalize(repo)?;
        let query = query.map(|q| q.trim().to_ascii_lowercase());
        let cap = limit.clamp(1, 2000);
        tokio::task::spawn_blocking(move || list_files_pure_fs(&root, query.as_deref(), cap))
            .await
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))
    }

    // -----------------------------------------------------------------------
    // Trust-gated git/worktree operations (RM-3: 0 git subprocesses if untrusted)
    // -----------------------------------------------------------------------

    pub async fn git_status(&self, repo: &Path) -> Result<GitStatusSummary, WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        let out = self
            .run_git(
                &root,
                &[
                    "status",
                    "--porcelain=v1",
                    "-b",
                    "-z",
                    "--untracked-files=all",
                ],
            )
            .await?;
        let mut branch = String::from("HEAD");
        let mut staged = Vec::new();
        let mut modified = Vec::new();
        let mut untracked = Vec::new();

        let mut entries = out.split('\0');
        while let Some(entry) = entries.next() {
            if let Some(rest) = entry.strip_prefix("## ") {
                branch = rest.split("...").next().unwrap_or(rest).to_owned();
                continue;
            }
            let bytes = entry.as_bytes();
            if bytes.len() < 4 || bytes[2] != b' ' {
                continue;
            }
            let x = bytes[0];
            let y = bytes[1];
            let file = entry[3..].to_owned();
            // In `-z` porcelain v1 format, rename/copy entries emit the original path as the
            // next NUL-delimited record right after the destination path.
            if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
                let _orig_path = entries.next();
            }
            if x == b'?' && y == b'?' {
                untracked.push(file);
            } else if x == b'!' && y == b'!' {
                continue;
            } else {
                if x != b' ' {
                    staged.push(file.clone());
                }
                if y != b' ' {
                    modified.push(file);
                }
            }
        }
        Ok(GitStatusSummary {
            branch,
            staged,
            modified,
            untracked,
        })
    }

    pub async fn git_diff(&self, repo: &Path, staged: bool) -> Result<String, WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        if staged {
            self.run_git(&root, &["-c", "core.quotepath=false", "diff", "--cached"])
                .await
        } else {
            let mut out = self
                .run_git(&root, &["-c", "core.quotepath=false", "diff"])
                .await?;
            if let Ok(untracked_z) = self
                .run_git(&root, &["ls-files", "--others", "--exclude-standard", "-z"])
                .await
                && !untracked_z.is_empty()
            {
                let root_clone = root.clone();
                let extra = tokio::task::spawn_blocking(move || {
                    synthesize_untracked_diffs(&root_clone, &untracked_z)
                })
                .await
                .unwrap_or_default();
                if !extra.is_empty() {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&extra);
                }
            }
            Ok(out)
        }
    }

    pub async fn worktree_create(
        &self,
        repo: &Path,
        worktree_path: &Path,
        branch: &str,
    ) -> Result<WorktreeInfo, WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        let wt_str = worktree_path.to_string_lossy().into_owned();
        validate_no_leading_dash("worktree_path", &wt_str)?;
        self.validate_branch_ref(&root, branch).await?;
        self.run_git(&root, &["worktree", "add", "-b", branch, "--", &wt_str])
            .await?;
        let canonical_wt =
            dunce::canonicalize(worktree_path).unwrap_or_else(|_| worktree_path.to_path_buf());
        Ok(WorktreeInfo {
            path: canonical_wt.to_string_lossy().into_owned(),
            branch: Some(branch.to_owned()),
            head: None,
            is_main: false,
        })
    }

    pub async fn worktree_list(&self, repo: &Path) -> Result<Vec<WorktreeInfo>, WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        let out = self
            .run_git(&root, &["worktree", "list", "--porcelain"])
            .await?;
        let mut results = Vec::new();
        let mut cur_path: Option<String> = None;
        let mut cur_head: Option<String> = None;
        let mut cur_branch: Option<String> = None;

        for line in out.lines().chain(std::iter::once("")) {
            if line.is_empty() {
                if let Some(p) = cur_path.take() {
                    let is_main = results.is_empty();
                    results.push(WorktreeInfo {
                        path: p,
                        branch: cur_branch.take(),
                        head: cur_head.take(),
                        is_main,
                    });
                }
            } else if let Some(p) = line.strip_prefix("worktree ") {
                cur_path = Some(p.to_owned());
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                cur_head = Some(h.to_owned());
            } else if let Some(b) = line.strip_prefix("branch ") {
                cur_branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_owned());
            }
        }
        Ok(results)
    }

    pub async fn worktree_remove(
        &self,
        repo: &Path,
        worktree_path: &Path,
        force: bool,
    ) -> Result<(), WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        let wt_str = worktree_path.to_string_lossy().into_owned();
        validate_no_leading_dash("worktree_path", &wt_str)?;
        if force {
            self.run_git(&root, &["worktree", "remove", "--force", "--", &wt_str])
                .await?;
        } else {
            self.run_git(&root, &["worktree", "remove", "--", &wt_str])
                .await?;
        }
        Ok(())
    }

    pub async fn worktree_merge(
        &self,
        repo: &Path,
        branch: &str,
    ) -> Result<String, WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        self.validate_branch_ref(&root, branch).await?;
        self.run_git(&root, &["merge", "--no-ff", "--end-of-options", branch])
            .await
    }

    pub async fn stage(&self, repo: &Path, paths: &[String]) -> Result<(), WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        let mut args: Vec<&str> = vec!["add", "--"];
        if paths.is_empty() {
            args.push(".");
        } else {
            for p in paths {
                if p.is_empty() || p.contains('\0') {
                    return Err(WorkspaceError::InvalidArgument(
                        "stage path must be non-empty and contain no NUL bytes".to_owned(),
                    ));
                }
                args.push(p.as_str());
            }
        }
        self.run_git(&root, &args).await?;
        Ok(())
    }

    pub async fn unstage(&self, repo: &Path, paths: &[String]) -> Result<(), WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        for p in paths {
            validate_strict_rel_path("unstage path", p)?;
        }
        let has_head = self
            .run_git(&root, &["rev-parse", "--verify", "-q", "HEAD"])
            .await
            .is_ok();
        let mut args: Vec<&str> = if has_head {
            vec!["reset", "-q", "HEAD", "--"]
        } else {
            vec!["rm", "--cached", "-r", "-q", "--ignore-unmatch", "--"]
        };
        if paths.is_empty() {
            args.push(".");
        } else {
            for p in paths {
                args.push(p.as_str());
            }
        }
        self.run_git(&root, &args).await?;
        Ok(())
    }

    pub async fn revert(
        &self,
        repo: &Path,
        paths: &[String],
        include_untracked: bool,
    ) -> Result<(), WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        if paths.is_empty() {
            return Err(WorkspaceError::InvalidArgument(
                "revert requires explicit path(s)".to_owned(),
            ));
        }
        for p in paths {
            validate_strict_rel_path("revert path", p)?;
        }

        let has_head = self
            .run_git(&root, &["rev-parse", "--verify", "-q", "HEAD"])
            .await
            .is_ok();
        let head_tracked: HashSet<String> = if has_head {
            let mut ls_args = vec!["ls-tree", "--name-only", "-z", "HEAD", "--"];
            for p in paths {
                ls_args.push(p.as_str());
            }
            self.run_git(&root, &ls_args)
                .await
                .unwrap_or_default()
                .split('\0')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        } else {
            HashSet::new()
        };

        let mut in_head = Vec::<&str>::new();
        let mut not_in_head = Vec::<&str>::new();
        for p in paths {
            let normalized = p.replace('\\', "/");
            if head_tracked.contains(&normalized) {
                in_head.push(p.as_str());
            } else {
                not_in_head.push(p.as_str());
            }
        }

        if !in_head.is_empty() {
            let mut args = vec!["checkout", "HEAD", "--"];
            args.extend(in_head);
            self.run_git(&root, &args).await?;
        }
        if !not_in_head.is_empty() {
            let mut rm_args = vec!["rm", "--cached", "-f", "-q", "--ignore-unmatch", "--"];
            rm_args.extend(not_in_head.iter().copied());
            self.run_git(&root, &rm_args).await?;

            if include_untracked {
                let root_clone = root.clone();
                let to_delete: Vec<String> = not_in_head.into_iter().map(str::to_owned).collect();
                tokio::task::spawn_blocking(move || {
                    remove_untracked_paths(&root_clone, &to_delete)
                })
                .await
                .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))??;
            }
        }
        Ok(())
    }

    pub async fn commit(&self, repo: &Path, message: &str) -> Result<String, WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        if message.contains('\0') {
            return Err(WorkspaceError::InvalidArgument(
                "commit message must not contain NUL bytes".to_owned(),
            ));
        }
        self.run_git(&root, &["commit", "-m", message]).await
    }

    pub async fn push(
        &self,
        repo: &Path,
        remote: Option<&str>,
        branch: Option<&str>,
    ) -> Result<String, WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        if branch.is_some() && remote.is_none() {
            return Err(WorkspaceError::InvalidArgument(
                "push branch requires an explicit remote".to_owned(),
            ));
        }
        if let Some(r) = remote {
            validate_no_leading_dash("remote", r)?;
        }
        if let Some(b) = branch {
            self.validate_push_refspec(&root, b).await?;
        }
        let mut args = vec!["push", "--end-of-options"];
        if let Some(r) = remote {
            args.push(r);
        }
        if let Some(b) = branch {
            args.push(b);
        }
        self.run_git(&root, &args).await
    }

    pub async fn create_pr(
        &self,
        repo: &Path,
        title: &str,
        body: &str,
        base: Option<&str>,
        draft: bool,
    ) -> Result<WorkspaceCreatePrResponse, WorkspaceError> {
        let root = self.require_trusted_async(repo).await?;
        let clean_title = title.trim();
        if clean_title.is_empty() || clean_title.contains('\0') {
            return Err(WorkspaceError::InvalidArgument(
                "PR title must be non-empty and contain no NUL bytes".to_owned(),
            ));
        }
        if body.contains('\0') {
            return Err(WorkspaceError::InvalidArgument(
                "PR body must not contain NUL bytes".to_owned(),
            ));
        }
        let clean_base = match base.map(str::trim).filter(|b| !b.is_empty()) {
            Some(b) => {
                validate_no_leading_dash("base", b)?;
                self.validate_branch_ref(&root, b).await?;
                Some(b.to_owned())
            }
            None => None,
        };

        let mut args: Vec<String> = vec![
            "pr".to_owned(),
            "create".to_owned(),
            "--title".to_owned(),
            clean_title.to_owned(),
            "--body".to_owned(),
            body.to_owned(),
        ];
        if let Some(b) = clean_base {
            args.push("--base".to_owned());
            args.push(b);
        }
        if draft {
            args.push("--draft".to_owned());
        }

        let mut cmd = Command::new("gh");
        cmd.args(&args)
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            cmd.creation_flags(0x0800_0000);
        }
        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Err(WorkspaceError::GitFailed(
                    "GitHub CLI ('gh') is not installed or not on PATH".to_owned(),
                ));
            }
            Err(err) => return Err(WorkspaceError::Io(err)),
        };

        let output = match tokio::time::timeout(self.git_timeout, child.wait_with_output()).await {
            Ok(res) => res?,
            Err(_) => return Err(WorkspaceError::GitTimeout(self.git_timeout)),
        };
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if !output.status.success() {
            return Err(WorkspaceError::GitFailed(if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("gh pr create exited with {}", output.status)
            }));
        }
        let url = stdout
            .lines()
            .rev()
            .find(|line| line.trim().starts_with("http"))
            .map(|line| line.trim().to_owned());
        Ok(WorkspaceCreatePrResponse {
            url,
            output: stdout,
        })
    }

    async fn validate_branch_ref(
        &self,
        trusted_root: &Path,
        branch: &str,
    ) -> Result<(), WorkspaceError> {
        validate_no_leading_dash("branch", branch)?;
        self.run_git(trusted_root, &["check-ref-format", "--branch", branch])
            .await
            .map_err(|_| {
                WorkspaceError::InvalidArgument(format!("invalid git branch name: {branch}"))
            })?;
        Ok(())
    }

    async fn validate_push_refspec(
        &self,
        trusted_root: &Path,
        refspec: &str,
    ) -> Result<(), WorkspaceError> {
        validate_no_leading_dash("branch", refspec)?;
        let stripped = refspec.strip_prefix('+').unwrap_or(refspec);
        let parts: Vec<&str> = stripped.split(':').collect();
        if parts.len() > 2 {
            return Err(WorkspaceError::InvalidArgument(format!(
                "invalid git refspec: {refspec}"
            )));
        }
        let mut validated_any = false;
        for part in parts {
            if part.is_empty() {
                continue;
            }
            validated_any = true;
            validate_no_leading_dash("ref", part)?;
            if part.starts_with("refs/") {
                self.run_git(trusted_root, &["check-ref-format", part])
                    .await
                    .map_err(|_| {
                        WorkspaceError::InvalidArgument(format!("invalid git ref: {part}"))
                    })?;
            } else {
                self.validate_branch_ref(trusted_root, part).await?;
            }
        }
        if !validated_any {
            return Err(WorkspaceError::InvalidArgument(format!(
                "invalid empty git refspec: {refspec}"
            )));
        }
        Ok(())
    }

    /// Sole `git` subprocess invocation site inside `zycode-daemon` (invoked ONLY after `require_trusted_async`).
    ///
    /// Runs asynchronously via `tokio::process::Command` with `stdin(null)`, non-interactive
    /// credential env vars, `kill_on_drop(true)`, and a bounded timeout so git never stalls the runtime.
    async fn run_git(&self, trusted_root: &Path, args: &[&str]) -> Result<String, WorkspaceError> {
        let repo_lock = self.repo_lock(trusted_root);
        let _guard = repo_lock.lock().await;
        self.git_spawn_count.fetch_add(1, Ordering::SeqCst);
        let mut cmd = Command::new("git");
        cmd.args(args)
            .current_dir(trusted_root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW (0x08000000): avoid flashing a console window for git.exe calls from desktop daemon.
            cmd.creation_flags(0x0800_0000);
        }
        let child = cmd.spawn()?;

        let output = match tokio::time::timeout(self.git_timeout, child.wait_with_output()).await {
            Ok(res) => res?,
            Err(_) => return Err(WorkspaceError::GitTimeout(self.git_timeout)),
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(WorkspaceError::GitFailed(if stderr.is_empty() {
                format!("git {:?} exited with {}", args, output.status)
            } else {
                stderr
            }));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn load_workspaces(&self) -> WorkspacesFile {
        let path = workspaces_path(&self.home);
        fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_workspaces(&self, data: &WorkspacesFile) -> Result<(), WorkspaceError> {
        let path = workspaces_path(&self.home);
        let payload = serde_json::to_vec_pretty(data)?;
        atomic_write_private(&path, &payload)
            .map_err(|e| WorkspaceError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    }
}

const UNTRACKED_DIFF_MAX_FILE_BYTES: u64 = 128 * 1024;
const UNTRACKED_DIFF_MAX_TOTAL_BYTES: usize = 1024 * 1024;

fn synthesize_untracked_diffs(root: &Path, untracked_z: &str) -> String {
    let mut out = String::new();
    let mut total_bytes = 0usize;
    for raw_rel in untracked_z.split('\0') {
        if raw_rel.is_empty() {
            continue;
        }
        if total_bytes >= UNTRACKED_DIFF_MAX_TOTAL_BYTES {
            break;
        }
        let full = root.join(raw_rel);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        if meta.len() > UNTRACKED_DIFF_MAX_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&full) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let rel_posix = raw_rel.replace('\\', "/");
        let patch = if text.is_empty() {
            format!(
                "diff --git a/{rel_posix} b/{rel_posix}\nnew file mode 100644\nindex 0000000..0000000\n"
            )
        } else {
            let udiff = similar::TextDiff::from_lines("", text)
                .unified_diff()
                .context_radius(3)
                .to_string();
            format!(
                "diff --git a/{rel_posix} b/{rel_posix}\nnew file mode 100644\nindex 0000000..0000000\n--- /dev/null\n+++ b/{rel_posix}\n{udiff}"
            )
        };
        if total_bytes + patch.len() > UNTRACKED_DIFF_MAX_TOTAL_BYTES && !out.is_empty() {
            break;
        }
        total_bytes += patch.len();
        out.push_str(&patch);
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn remove_untracked_paths(root: &Path, paths: &[String]) -> Result<(), WorkspaceError> {
    for rel in paths {
        let full = root.join(rel);
        let Some(parent) = full.parent() else {
            return Err(WorkspaceError::InvalidArgument(format!(
                "invalid revert path: {rel}"
            )));
        };
        if parent.exists() {
            let canon_parent = dunce::canonicalize(parent)?;
            if !canon_parent.starts_with(root) {
                return Err(WorkspaceError::InvalidArgument(format!(
                    "revert path escapes workspace root: {rel}"
                )));
            }
        }
        match fs::symlink_metadata(&full) {
            Ok(meta) => {
                if meta.is_dir() && !meta.file_type().is_symlink() {
                    fs::remove_dir_all(&full)?;
                } else {
                    fs::remove_file(&full)?;
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(WorkspaceError::Io(err)),
        }
    }
    Ok(())
}

const LIST_FILES_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "__pycache__",
    ".nsh",
];

fn list_files_pure_fs(root: &Path, query_lower: Option<&str>, cap: usize) -> Vec<String> {
    let mut results = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0usize;
    const MAX_VISITED: usize = 25_000;

    while let Some(dir) = stack.pop() {
        if results.len() >= cap || visited >= MAX_VISITED {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<(String, PathBuf, bool)> = Vec::new();
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_dir() && LIST_FILES_SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            children.push((name, entry.path(), ft.is_dir()));
        }
        children.sort_by(|a, b| b.0.cmp(&a.0));
        for (_name, path, is_dir) in children {
            visited += 1;
            if visited > MAX_VISITED {
                break;
            }
            if is_dir {
                stack.push(path);
            } else if let Ok(rel) = path.strip_prefix(root) {
                let rel_posix = rel.to_string_lossy().replace('\\', "/");
                let matches = match query_lower {
                    Some(q) if !q.is_empty() => rel_posix.to_ascii_lowercase().contains(q),
                    _ => true,
                };
                if matches {
                    results.push(rel_posix);
                    if results.len() >= cap {
                        break;
                    }
                }
            }
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as StdCommand;

    #[tokio::test]
    async fn unstage_revert_untracked_diff_and_pure_fs_list_files_work_cleanly() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();

        StdCommand::new("git")
            .args(["init", "-q"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        StdCommand::new("git")
            .args(["config", "user.email", "test@example.com"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        StdCommand::new("git")
            .args(["config", "user.name", "Test"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        StdCommand::new("git")
            .args(["config", "core.autocrlf", "false"])
            .current_dir(repo.path())
            .status()
            .unwrap();

        fs::write(repo.path().join("tracked.txt"), "hello\n").unwrap();
        StdCommand::new("git")
            .args(["add", "tracked.txt"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        StdCommand::new("git")
            .args(["commit", "-q", "-m", "init"])
            .current_dir(repo.path())
            .status()
            .unwrap();

        // Untrusted repo list_files still works with 0 git spawns and skips .git/node_modules
        fs::create_dir_all(repo.path().join("node_modules/pkg")).unwrap();
        fs::write(repo.path().join("node_modules/pkg/ignored.js"), "x").unwrap();
        fs::write(repo.path().join("brand_new.rs"), "fn main() {}\n").unwrap();

        let gate = TrustedRepoGate::new(home.path().to_path_buf());
        let before_spawns = gate.git_spawn_count();
        let files = gate.list_files(repo.path(), None, 100).await.unwrap();
        assert_eq!(gate.git_spawn_count(), before_spawns);
        assert!(files.contains(&"tracked.txt".to_owned()));
        assert!(files.contains(&"brand_new.rs".to_owned()));
        assert!(!files.iter().any(|f| f.contains("node_modules")));

        // Trust repo and check untracked unified diff + stage/unstage + revert
        gate.set_trusted_async(repo.path(), true).await.unwrap();
        let diff = gate.git_diff(repo.path(), false).await.unwrap();
        assert!(diff.contains("diff --git a/brand_new.rs b/brand_new.rs"));
        assert!(diff.contains("+fn main() {}"));

        gate.stage(repo.path(), &["brand_new.rs".to_owned()])
            .await
            .unwrap();
        let status_staged = gate.git_status(repo.path()).await.unwrap();
        assert!(status_staged.staged.contains(&"brand_new.rs".to_owned()));

        gate.unstage(repo.path(), &["brand_new.rs".to_owned()])
            .await
            .unwrap();
        let status_unstaged = gate.git_status(repo.path()).await.unwrap();
        assert!(
            status_unstaged
                .untracked
                .contains(&"brand_new.rs".to_owned())
        );

        // Modify tracked + test include_untracked=false vs true
        fs::write(repo.path().join("tracked.txt"), "modified\n").unwrap();
        gate.revert(
            repo.path(),
            &["tracked.txt".to_owned(), "brand_new.rs".to_owned()],
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read_to_string(repo.path().join("tracked.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "hello\n"
        );
        assert!(repo.path().join("brand_new.rs").exists());

        gate.revert(repo.path(), &["brand_new.rs".to_owned()], true)
            .await
            .unwrap();
        assert!(!repo.path().join("brand_new.rs").exists());

        // Traversal check rejects .. and untrusted PR/unstage/revert spawn 0 git calls
        assert!(matches!(
            gate.revert(repo.path(), &["../escape".to_owned()], false)
                .await,
            Err(WorkspaceError::InvalidArgument(_))
        ));
    }

    #[tokio::test]
    async fn git_status_and_diff_handle_utf8_nested_untracked_and_renames() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();

        StdCommand::new("git")
            .args(["init", "-q"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        StdCommand::new("git")
            .args(["config", "user.email", "test@example.com"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        StdCommand::new("git")
            .args(["config", "user.name", "Test"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        StdCommand::new("git")
            .args(["config", "core.autocrlf", "false"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        // Force default quoting behavior so the test guards against octal-escaped UTF-8 paths.
        StdCommand::new("git")
            .args(["config", "core.quotepath", "true"])
            .current_dir(repo.path())
            .status()
            .unwrap();

        fs::write(repo.path().join("old.txt"), "rename me\n").unwrap();
        StdCommand::new("git")
            .args(["add", "old.txt"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        StdCommand::new("git")
            .args(["commit", "-q", "-m", "init"])
            .current_dir(repo.path())
            .status()
            .unwrap();

        // 1. Staged rename: old.txt -> new.txt
        StdCommand::new("git")
            .args(["mv", "old.txt", "new.txt"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        // 2. Non-ASCII untracked file
        fs::write(repo.path().join("中文.md"), "# 标题\n").unwrap();
        // 3. Untracked file inside a brand-new directory
        fs::create_dir_all(repo.path().join("newdir")).unwrap();
        fs::write(repo.path().join("newdir/sub.txt"), "nested\n").unwrap();

        let gate = TrustedRepoGate::new(home.path().to_path_buf());
        gate.set_trusted_async(repo.path(), true).await.unwrap();

        let status = gate.git_status(repo.path()).await.unwrap();
        assert_eq!(status.staged, vec!["new.txt".to_owned()]);
        assert!(status.modified.is_empty(), "modified={:?}", status.modified);
        assert!(
            status.untracked.contains(&"中文.md".to_owned()),
            "expected unquoted UTF-8 filename in untracked, got {:?}",
            status.untracked
        );
        assert!(
            status.untracked.contains(&"newdir/sub.txt".to_owned()),
            "expected expanded nested untracked file, got {:?}",
            status.untracked
        );
        assert!(
            !status.untracked.iter().any(|p| p == "newdir/"),
            "must not collapse untracked dir to newdir/: {:?}",
            status.untracked
        );

        // Staging the UTF-8 path reported by git_status must succeed and emit an unquoted diff header.
        gate.stage(repo.path(), &["中文.md".to_owned()])
            .await
            .unwrap();
        let staged_status = gate.git_status(repo.path()).await.unwrap();
        assert!(
            staged_status.staged.contains(&"中文.md".to_owned()),
            "staged={:?}",
            staged_status.staged
        );
        let staged_diff = gate.git_diff(repo.path(), true).await.unwrap();
        assert!(
            staged_diff.contains("diff --git a/中文.md b/中文.md"),
            "expected unquoted UTF-8 header in staged diff, got:\n{staged_diff}"
        );

        // Modifying the staged UTF-8 file must also emit an unquoted unstaged diff header.
        fs::write(repo.path().join("中文.md"), "# 标题\n更新\n").unwrap();
        let unstaged_diff = gate.git_diff(repo.path(), false).await.unwrap();
        assert!(
            unstaged_diff.contains("diff --git a/中文.md b/中文.md"),
            "expected unquoted UTF-8 header in unstaged diff, got:\n{unstaged_diff}"
        );
    }
}
