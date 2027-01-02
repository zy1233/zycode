//! Canonical Agent Avatar & Persona configuration (`[avatar]` in `<home>/agent.toml`)
//! and local asset storage under `<home>/avatars/<face_id>/`.
//!
//! Companion appearance (`enabled`, `active_id`) and display `name` are strictly visual and
//! never alter agent system prompts. Custom persona text is injected only when explicitly
//! opted in via `persona_enabled = true`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::home::{atomic_write_file, has_control_or_newline, set_owner_only_dir};

/// Default assistant display name when `[avatar].name` is unset.
pub const DEFAULT_AVATAR_NAME: &str = "Pipi";

/// Default built-in preset identifier (`preset:pipi`).
pub const DEFAULT_AVATAR_ACTIVE_ID: &str = "preset:pipi";

/// Built-in preset slugs shipped directly in the desktop/mobile UI.
pub const BUILTIN_AVATAR_PRESETS: &[&str] = &["pipi", "mochi", "kuro"];

/// Maximum allowed byte size for an imported image avatar (10 MiB).
pub const MAX_AVATAR_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

/// Maximum allowed byte size for an imported looping video avatar clip (30 MiB).
pub const MAX_AVATAR_VIDEO_BYTES: u64 = 30 * 1024 * 1024;

/// Maximum display name length in characters.
pub const MAX_AVATAR_NAME_CHARS: usize = 64;

/// Maximum persona prompt length in characters.
pub const MAX_AVATAR_PERSONA_CHARS: usize = 2000;

/// Canonical agent companion moods driven by live session/tool/Swarm/approval states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvatarMood {
    Idle,
    Thinking,
    Working,
    WaitingApproval,
    Done,
    Error,
}

/// Ordered list of all six canonical avatar moods.
pub const ALL_AVATAR_MOODS: [AvatarMood; 6] = [
    AvatarMood::Idle,
    AvatarMood::Thinking,
    AvatarMood::Working,
    AvatarMood::WaitingApproval,
    AvatarMood::Done,
    AvatarMood::Error,
];

impl AvatarMood {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Thinking => "thinking",
            Self::Working => "working",
            Self::WaitingApproval => "waiting_approval",
            Self::Done => "done",
            Self::Error => "error",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "idle" => Some(Self::Idle),
            "thinking" => Some(Self::Thinking),
            "working" => Some(Self::Working),
            "waiting_approval" | "waiting-approval" | "waiting" => Some(Self::WaitingApproval),
            "done" | "happy" | "milestone" => Some(Self::Done),
            "error" | "sorry" => Some(Self::Error),
            _ => None,
        }
    }
}

impl fmt::Display for AvatarMood {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

fn default_avatar_name() -> String {
    DEFAULT_AVATAR_NAME.to_owned()
}

fn default_avatar_active_id() -> String {
    DEFAULT_AVATAR_ACTIVE_ID.to_owned()
}

/// Non-secret `[avatar]` configuration persisted in `<home>/agent.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AvatarConfig {
    /// Shows the companion in the chat. Off by default: the user turns it on.
    #[serde(default)]
    pub enabled: bool,
    /// Display-only companion name shown in desktop/mobile UI (never injected into system prompt).
    #[serde(default = "default_avatar_name")]
    pub name: String,
    /// Explicit opt-in switch controlling whether `persona` is appended to the system prompt.
    #[serde(default)]
    pub persona_enabled: bool,
    /// Optional custom assistant persona instructions (active only when `persona_enabled` is true).
    #[serde(default)]
    pub persona: String,
    #[serde(default = "default_avatar_active_id")]
    pub active_id: String,
    /// The pictures of the companion move. On by default; it has no effect while the system asks
    /// for less motion.
    #[serde(default = "default_avatar_motion")]
    pub motion: bool,
    /// A small window of the desktop app that stays above the others and shows all sessions.
    #[serde(default)]
    pub window: bool,
    /// The daemon writes `<home>/daemon/companion.json` for the bar of the desktop (Omarchy).
    #[serde(default)]
    pub status_file: bool,
    /// The key that may pay for clips of a provider: `own` (typed for this), `chat` (the key of the
    /// chat model, which the user allowed for this too), or empty for none.
    #[serde(default)]
    pub clip_key: String,
}

fn default_avatar_motion() -> bool {
    true
}

impl Default for AvatarConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            name: DEFAULT_AVATAR_NAME.to_owned(),
            persona_enabled: false,
            persona: String::new(),
            active_id: DEFAULT_AVATAR_ACTIVE_ID.to_owned(),
            motion: true,
            window: false,
            status_file: false,
            clip_key: String::new(),
        }
    }
}

/// Render an optional `## Assistant Persona` prompt block for `pi-rust` and `pi-python`.
///
/// Avatar appearance (`enabled`, `active_id`) and display `name` NEVER alter the system prompt.
/// Returns `Some(...)` only when the user explicitly opts in via `persona_enabled = true` AND
/// provides non-empty `persona` text.
pub fn render_avatar_persona_prompt(cfg: &AvatarConfig) -> Option<String> {
    if !cfg.persona_enabled {
        return None;
    }
    let persona = cfg.persona.trim();
    if persona.is_empty() {
        return None;
    }
    Some(format!("## Assistant Persona\n{persona}"))
}

/// Validate a custom avatar face identifier (`[a-zA-Z0-9_-]{1,64}`, never `.` or path separators).
pub fn validate_face_id(face_id: &str) -> Result<String, String> {
    let trimmed = face_id.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("avatar face id must be 1..=64 characters".to_owned());
    }
    if trimmed.starts_with('.')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "invalid avatar face id '{trimmed}' (only ASCII letters, digits, '_' and '-' allowed)"
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validate `[avatar].active_id` (either `preset:<slug>` or a clean custom face id).
pub fn validate_active_avatar_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if let Some(slug) = trimmed.strip_prefix("preset:") {
        if BUILTIN_AVATAR_PRESETS.contains(&slug) {
            return Ok(trimmed.to_owned());
        }
        return Err(format!("unknown built-in avatar preset '{slug}'"));
    }
    validate_face_id(trimmed)
}

fn validate_avatar_name(raw: &str) -> Result<(), String> {
    let name = raw.trim();
    if name.is_empty()
        || name.chars().count() > MAX_AVATAR_NAME_CHARS
        || has_control_or_newline(name)
    {
        return Err(format!(
            "avatar name must be a single-line string of 1..={MAX_AVATAR_NAME_CHARS} characters"
        ));
    }
    Ok(())
}

fn validate_avatar_persona(persona: &str) -> Result<(), String> {
    if persona.chars().count() > MAX_AVATAR_PERSONA_CHARS {
        return Err(format!(
            "avatar persona must be at most {MAX_AVATAR_PERSONA_CHARS} characters"
        ));
    }
    if persona
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err("avatar persona must not contain control characters".to_owned());
    }
    Ok(())
}

/// Validate non-secret `[avatar]` config fields before persisting to `<home>/agent.toml`.
pub fn validate_avatar_config(cfg: &AvatarConfig) -> Result<(), String> {
    validate_avatar_patch(&AvatarConfigPatch::from(cfg))
}

/// Parse `[avatar]` from an already-parsed `agent.toml` table.
pub fn parse_avatar_config(value: Option<&toml::Value>) -> AvatarConfig {
    let mut cfg = AvatarConfig::default();
    let Some(tbl) = value.and_then(toml::Value::as_table) else {
        return cfg;
    };
    if let Some(enabled) = tbl.get("enabled").and_then(toml::Value::as_bool) {
        cfg.enabled = enabled;
    }
    if let Some(name) = tbl
        .get("name")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cfg.name = name.to_owned();
    }
    if let Some(persona_enabled) = tbl.get("persona_enabled").and_then(toml::Value::as_bool) {
        cfg.persona_enabled = persona_enabled;
    }
    if let Some(persona) = tbl.get("persona").and_then(toml::Value::as_str) {
        cfg.persona = persona.to_owned();
    }
    if let Some(active_id) = tbl
        .get("active_id")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && validate_active_avatar_id(active_id).is_ok()
    {
        cfg.active_id = active_id.to_owned();
    }
    if let Some(motion) = tbl.get("motion").and_then(toml::Value::as_bool) {
        cfg.motion = motion;
    }
    if let Some(window) = tbl.get("window").and_then(toml::Value::as_bool) {
        cfg.window = window;
    }
    if let Some(status_file) = tbl.get("status_file").and_then(toml::Value::as_bool) {
        cfg.status_file = status_file;
    }
    if let Some(name) = tbl.get("clip_key").and_then(toml::Value::as_str) {
        cfg.clip_key = name.trim().to_owned();
    }
    cfg
}

/// The fields of `[avatar]` to change. A field that is `None` keeps what the file has.
///
/// A program sends only what the user changed in it, so its older copy of the other fields cannot
/// undo an edit that the user or another program made to `agent.toml` in the meantime.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AvatarConfigPatch {
    pub enabled: Option<bool>,
    pub name: Option<String>,
    pub persona_enabled: Option<bool>,
    pub persona: Option<String>,
    pub active_id: Option<String>,
    pub motion: Option<bool>,
    pub window: Option<bool>,
    pub status_file: Option<bool>,
    pub clip_key: Option<String>,
}

impl From<&AvatarConfig> for AvatarConfigPatch {
    fn from(cfg: &AvatarConfig) -> Self {
        Self {
            enabled: Some(cfg.enabled),
            name: Some(cfg.name.clone()),
            persona_enabled: Some(cfg.persona_enabled),
            persona: Some(cfg.persona.clone()),
            active_id: Some(cfg.active_id.clone()),
            motion: Some(cfg.motion),
            window: Some(cfg.window),
            status_file: Some(cfg.status_file),
            clip_key: Some(cfg.clip_key.clone()),
        }
    }
}

/// Validate the fields that a patch changes.
pub fn validate_avatar_patch(patch: &AvatarConfigPatch) -> Result<(), String> {
    if let Some(name) = &patch.name {
        validate_avatar_name(name)?;
    }
    if let Some(persona) = &patch.persona {
        validate_avatar_persona(persona)?;
    }
    if let Some(active_id) = &patch.active_id {
        validate_active_avatar_id(active_id)?;
    }
    Ok(())
}

/// Write the fields of `patch` into the `[avatar]` table, and keep comments and other keys.
fn write_avatar_patch_into_doc(doc: &mut toml_edit::DocumentMut, patch: &AvatarConfigPatch) {
    if !doc
        .get("avatar")
        .is_some_and(toml_edit::Item::is_table_like)
    {
        doc["avatar"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let Some(tbl) = doc["avatar"].as_table_like_mut() else {
        return;
    };
    let mut set = |key: &str, item: toml_edit::Item| {
        if let Some(existing) = tbl.get_mut(key) {
            *existing = item;
        } else {
            tbl.insert(key, item);
        }
    };
    if let Some(enabled) = patch.enabled {
        set("enabled", toml_edit::value(enabled));
    }
    if let Some(name) = &patch.name {
        set("name", toml_edit::value(name.trim()));
    }
    if let Some(persona_enabled) = patch.persona_enabled {
        set("persona_enabled", toml_edit::value(persona_enabled));
    }
    if let Some(active_id) = &patch.active_id {
        set("active_id", toml_edit::value(active_id.trim()));
    }
    if let Some(motion) = patch.motion {
        set("motion", toml_edit::value(motion));
    }
    if let Some(window) = patch.window {
        set("window", toml_edit::value(window));
    }
    if let Some(status_file) = patch.status_file {
        set("status_file", toml_edit::value(status_file));
    }
    if let Some(name) = &patch.clip_key {
        set("clip_key", toml_edit::value(name.trim()));
    }
    match patch.persona.as_deref().map(str::trim) {
        Some("") => {
            tbl.remove("persona");
        }
        Some(persona) => set("persona", toml_edit::value(persona)),
        None => {}
    }
}

/// Write the whole `[avatar]` config into a `toml_edit` document table.
pub(crate) fn write_avatar_config_into_doc(doc: &mut toml_edit::DocumentMut, cfg: &AvatarConfig) {
    write_avatar_patch_into_doc(doc, &AvatarConfigPatch::from(cfg));
}

/// Inspect `[avatar]` from `<home>/agent.toml`, returning defaults when absent.
pub fn inspect_avatar_config(home_dir: &Path) -> AvatarConfig {
    let config_path = home_dir.join("agent.toml");
    let Ok(raw) = std::fs::read_to_string(&config_path) else {
        return AvatarConfig::default();
    };
    let Ok(table) = toml::from_str::<toml::Table>(&raw) else {
        return AvatarConfig::default();
    };
    parse_avatar_config(table.get("avatar"))
}

/// Atomically persist the whole `[avatar]` table into `<home>/agent.toml`.
pub fn save_avatar_config(home_dir: &Path, cfg: &AvatarConfig) -> Result<AvatarConfig, String> {
    update_avatar_config(home_dir, &AvatarConfigPatch::from(cfg))
}

/// Atomically change some fields of `[avatar]` in `<home>/agent.toml`, and keep comments, other
/// sections and the other fields as they are in the file now.
pub fn update_avatar_config(
    home_dir: &Path,
    patch: &AvatarConfigPatch,
) -> Result<AvatarConfig, String> {
    validate_avatar_patch(patch)?;
    std::fs::create_dir_all(home_dir).map_err(|e| format!("create home dir: {e}"))?;
    let _ = set_owner_only_dir(home_dir);

    let config_path = home_dir.join("agent.toml");
    let mut doc: toml_edit::DocumentMut = if config_path.is_file() {
        let raw = std::fs::read_to_string(&config_path)
            .map_err(|e| format!("read {}: {e}", config_path.display()))?;
        raw.parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("parse {}: {e}", config_path.display()))?
    } else {
        "# Written by zycode desktop settings.\n# Secrets are stored in OS Keychain or local.env.\n\n"
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("init agent.toml: {e}"))?
    };

    write_avatar_patch_into_doc(&mut doc, patch);

    let final_toml = doc.to_string();
    toml::from_str::<toml::Table>(&final_toml)
        .map_err(|e| format!("agent.toml round-trip failed: {e}"))?;
    atomic_write_file(&config_path, final_toml.as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", config_path.display()))?;
    Ok(inspect_avatar_config(home_dir))
}

/// Media category of an avatar mood asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvatarMediaKind {
    Image,
    Video,
}

impl AvatarMediaKind {
    /// The largest file of this kind that an avatar can have.
    pub fn byte_limit(self) -> u64 {
        match self {
            Self::Image => MAX_AVATAR_IMAGE_BYTES,
            Self::Video => MAX_AVATAR_VIDEO_BYTES,
        }
    }
}

/// Metadata for one mood file stored inside `<home>/avatars/<face_id>/`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarMoodAsset {
    pub file_name: String,
    pub mime_type: String,
    pub media_kind: AvatarMediaKind,
    pub byte_size: u64,
    /// The picture that this clip took the place of. It shows where the clip cannot play, and a new
    /// clip can be made from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub still: Option<AvatarStill>,
}

/// A picture beside a clip of the same mood.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarStill {
    pub file_name: String,
    pub mime_type: String,
}

/// Persisted manifest `<home>/avatars/<face_id>/manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarFaceManifest {
    /// Format of this file ([`AVATAR_MANIFEST_VERSION`]). A file without it is version 1.
    #[serde(default = "default_manifest_version")]
    pub version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub style: String,
    /// `"generated"` or `"imported"`.
    #[serde(default = "default_avatar_source")]
    pub source: String,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub moods: BTreeMap<String, AvatarMoodAsset>,
}

/// Format of `manifest.json` that this build writes.
pub const AVATAR_MANIFEST_VERSION: u32 = 1;

fn default_manifest_version() -> u32 {
    1
}

fn default_avatar_source() -> String {
    "imported".to_owned()
}

/// Resolved media payload returned to desktop UI for rendering an avatar face/mood.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarResolvedMedia {
    pub face_id: String,
    pub requested_mood: AvatarMood,
    pub resolved_mood: AvatarMood,
    pub media_kind: AvatarMediaKind,
    pub mime_type: String,
    /// Local `file://...` URL for the native `<Image>` and `<Video>`, which read and decode it off
    /// the main thread.
    pub file_url: String,
    /// The same kind of URL for the picture beside a clip: shown where the clip cannot play.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub still_url: Option<String>,
}

/// Directory containing all custom avatars (`<home>/avatars`).
pub fn avatars_dir(home_dir: &Path) -> PathBuf {
    home_dir.join("avatars")
}

/// Validated directory path for a custom avatar face (`<home>/avatars/<face_id>`).
pub fn avatar_face_dir(home_dir: &Path, face_id: &str) -> Result<PathBuf, String> {
    let clean = validate_face_id(face_id)?;
    Ok(avatars_dir(home_dir).join(clean))
}

/// Current epoch timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Generate a collision-resistant custom face id such as `custom-1735700000123`.
pub fn generate_face_id(prefix: &str) -> String {
    let safe_prefix: String = prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect();
    let head = if safe_prefix.is_empty() {
        "face".to_owned()
    } else {
        safe_prefix.to_ascii_lowercase()
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{head}-{nanos:x}")
}

/// Load one custom avatar manifest from `<home>/avatars/<face_id>/manifest.json`.
pub fn load_avatar_face(
    home_dir: &Path,
    face_id: &str,
) -> Result<Option<AvatarFaceManifest>, String> {
    let dir = avatar_face_dir(home_dir, face_id)?;
    let path = dir.join("manifest.json");
    if !path.is_file() {
        return Ok(None);
    }
    let raw =
        std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let manifest: AvatarFaceManifest =
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    Ok(Some(manifest))
}

/// List all valid custom avatar faces under `<home>/avatars/`, sorted newest first.
pub fn list_avatar_faces(home_dir: &Path) -> Vec<AvatarFaceManifest> {
    let root = avatars_dir(home_dir);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut faces = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if validate_face_id(name).is_err() {
            continue;
        }
        let manifest_path = path.join("manifest.json");
        let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<AvatarFaceManifest>(&raw) else {
            continue;
        };
        if manifest.id == name {
            faces.push(manifest);
        }
    }
    faces.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    faces
}

/// Persist a custom avatar face manifest atomically.
pub fn save_avatar_face_manifest(
    home_dir: &Path,
    manifest: &AvatarFaceManifest,
) -> Result<AvatarFaceManifest, String> {
    let dir = avatar_face_dir(home_dir, &manifest.id)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let _ = set_owner_only_dir(&avatars_dir(home_dir));
    let _ = set_owner_only_dir(&dir);

    let json =
        serde_json::to_vec_pretty(manifest).map_err(|e| format!("serialize manifest: {e}"))?;
    let path = dir.join("manifest.json");
    atomic_write_file(&path, &json, false).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(manifest.clone())
}

/// Delete a custom avatar face directory. If it was active in `[avatar]`, the default preset takes
/// its place, and a companion that had the name of the deleted avatar takes the preset's name.
pub fn delete_avatar_face(home_dir: &Path, face_id: &str) -> Result<bool, String> {
    let clean = validate_face_id(face_id)?;
    let dir = avatar_face_dir(home_dir, &clean)?;
    let existed = dir.is_dir();
    let face_name = load_avatar_face(home_dir, &clean)
        .ok()
        .flatten()
        .map(|face| face.name);
    if existed {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("remove {}: {e}", dir.display()))?;
    }
    let cfg = inspect_avatar_config(home_dir);
    if cfg.active_id == clean {
        let patch = AvatarConfigPatch {
            active_id: Some(DEFAULT_AVATAR_ACTIVE_ID.to_owned()),
            name: (face_name.as_deref().map(str::trim) == Some(cfg.name.trim()))
                .then(|| DEFAULT_AVATAR_NAME.to_owned()),
            ..AvatarConfigPatch::default()
        };
        update_avatar_config(home_dir, &patch)?;
    }
    Ok(existed)
}

/// Classify a media extension into `(mime_type, media_kind, normalized_ext)`.
pub fn classify_avatar_media_ext(
    ext: &str,
) -> Option<(&'static str, AvatarMediaKind, &'static str)> {
    match ext
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some(("image/png", AvatarMediaKind::Image, "png")),
        "jpg" | "jpeg" => Some(("image/jpeg", AvatarMediaKind::Image, "jpg")),
        "webp" => Some(("image/webp", AvatarMediaKind::Image, "webp")),
        "gif" => Some(("image/gif", AvatarMediaKind::Image, "gif")),
        "mp4" => Some(("video/mp4", AvatarMediaKind::Video, "mp4")),
        "mov" => Some(("video/quicktime", AvatarMediaKind::Video, "mov")),
        "webm" => Some(("video/webm", AvatarMediaKind::Video, "webm")),
        _ => None,
    }
}

/// Classify a MIME type into `(normalized_ext, media_kind)`.
pub fn classify_avatar_mime(mime: &str) -> Option<(&'static str, AvatarMediaKind)> {
    let base = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "image/png" => Some(("png", AvatarMediaKind::Image)),
        "image/jpeg" | "image/jpg" => Some(("jpg", AvatarMediaKind::Image)),
        "image/webp" => Some(("webp", AvatarMediaKind::Image)),
        "image/gif" => Some(("gif", AvatarMediaKind::Image)),
        "video/mp4" => Some(("mp4", AvatarMediaKind::Video)),
        "video/quicktime" => Some(("mov", AvatarMediaKind::Video)),
        "video/webm" => Some(("webm", AvatarMediaKind::Video)),
        _ => None,
    }
}

/// Verify magic bytes of supported image and video containers so bogus or truncated files fail fast.
pub fn validate_media_magic_bytes(mime: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 12 {
        return Err("media file is too small or corrupted".to_owned());
    }
    let ok = match mime {
        "image/png" => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP",
        "video/mp4" | "video/quicktime" => {
            &bytes[4..8] == b"ftyp"
                || &bytes[4..8] == b"moov"
                || &bytes[4..8] == b"mdat"
                || &bytes[4..8] == b"wide"
        }
        "video/webm" => bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]),
        _ => false,
    };
    if !ok {
        return Err(format!(
            "file content does not match expected {mime} format"
        ));
    }
    Ok(())
}

/// Write `bytes` as the picture or clip of `mood`, save the manifest, and only then remove the
/// file that it replaces. When a step fails, the old picture and the old manifest stay.
///
/// A clip that takes the place of a picture keeps it as its `still`. Any other replaced file goes.
///
/// Each write gets a file name of its own: the UI caches a picture by its URL, so the same name
/// would go on showing the old one.
pub fn replace_mood_media(
    home_dir: &Path,
    manifest: &mut AvatarFaceManifest,
    mood: AvatarMood,
    mime_type: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let (ext, media_kind) = classify_avatar_mime(mime_type)
        .ok_or_else(|| format!("unsupported avatar media MIME type '{mime_type}'"))?;
    let limit = media_kind.byte_limit();
    if (bytes.len() as u64) > limit {
        return Err(format!(
            "avatar media exceeds {} MiB limit",
            limit / (1024 * 1024)
        ));
    }
    let canonical_mime = classify_avatar_media_ext(ext).map_or(mime_type, |(mime, ..)| mime);
    validate_media_magic_bytes(canonical_mime, bytes)?;

    let dir = avatar_face_dir(home_dir, &manifest.id)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let _ = set_owner_only_dir(&avatars_dir(home_dir));
    let _ = set_owner_only_dir(&dir);

    let file_name = format!("{}.{ext}", generate_face_id(mood.as_str()));
    let dest = dir.join(&file_name);
    atomic_write_file(&dest, bytes, false).map_err(|e| format!("write {}: {e}", dest.display()))?;

    let mut next = manifest.clone();
    let replaced = next.moods.remove(mood.as_str());
    let (still, unused) = match replaced {
        Some(old) if media_kind == AvatarMediaKind::Image => {
            let still = old.still.map(|still| still.file_name);
            (None, vec![Some(old.file_name), still])
        }
        Some(old) if old.media_kind == AvatarMediaKind::Image => {
            let still = AvatarStill {
                file_name: old.file_name,
                mime_type: old.mime_type,
            };
            (Some(still), Vec::new())
        }
        Some(old) => (old.still, vec![Some(old.file_name)]),
        None => (None, Vec::new()),
    };
    next.moods.insert(
        mood.as_str().to_owned(),
        AvatarMoodAsset {
            file_name,
            mime_type: canonical_mime.to_owned(),
            media_kind,
            byte_size: bytes.len() as u64,
            still,
        },
    );
    if let Err(e) = save_avatar_face_manifest(home_dir, &next) {
        let _ = std::fs::remove_file(&dest);
        return Err(e);
    }
    for name in unused.into_iter().flatten() {
        if let Some(path) = plain_file(&dir, &name) {
            let _ = std::fs::remove_file(path);
        }
    }
    *manifest = next;
    Ok(())
}

/// Take the clip of `mood` away. The picture beside it comes back; a mood without one shows `idle`
/// again. `idle` itself needs something to show, so a clip without a picture stays there.
pub fn remove_mood_clip(
    home_dir: &Path,
    face_id: &str,
    mood: AvatarMood,
) -> Result<AvatarFaceManifest, String> {
    let Some(mut manifest) = load_avatar_face(home_dir, face_id)? else {
        return Err(format!("avatar '{face_id}' does not exist any more"));
    };
    let dir = avatar_face_dir(home_dir, face_id)?;
    let clip = match manifest.moods.get(mood.as_str()) {
        Some(asset) if asset.media_kind == AvatarMediaKind::Video => asset.clone(),
        _ => return Err(format!("the mood '{}' has no clip", mood.as_str())),
    };
    let still = clip.still.as_ref().and_then(|still| {
        let size = std::fs::metadata(plain_file(&dir, &still.file_name)?).ok()?;
        Some((still, size.len()))
    });
    match still {
        Some((still, byte_size)) => {
            let picture = AvatarMoodAsset {
                file_name: still.file_name.clone(),
                mime_type: still.mime_type.clone(),
                media_kind: AvatarMediaKind::Image,
                byte_size,
                still: None,
            };
            manifest.moods.insert(mood.as_str().to_owned(), picture);
        }
        None if mood == AvatarMood::Idle => {
            return Err("this clip is all that the avatar has to show".to_owned());
        }
        None => {
            manifest.moods.remove(mood.as_str());
        }
    }
    save_avatar_face_manifest(home_dir, &manifest)?;
    if let Some(path) = plain_file(&dir, &clip.file_name) {
        let _ = std::fs::remove_file(path);
    }
    Ok(manifest)
}

/// The file `name` in `dir`. `None` when `name` is not one plain file name.
fn plain_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(name)), None) => Some(dir.join(name)),
        _ => None,
    }
}

/// Import a user-chosen local image, GIF, or short video clip into `<home>/avatars/<face_id>/`.
///
/// When `target_face_id` is `None`, creates a new custom face and writes the imported file
/// to `mood` (typically `AvatarMood::Idle`). When `target_face_id` is `Some(id)`, updates
/// that mood slot on the existing face.
pub fn import_avatar_media_file(
    home_dir: &Path,
    source_path: &Path,
    target_face_id: Option<&str>,
    mood: AvatarMood,
    display_name: Option<&str>,
) -> Result<AvatarFaceManifest, String> {
    let ext = source_path
        .extension()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            "file has no extension (expected png, jpg, webp, gif, mp4, mov, or webm)".to_owned()
        })?;
    let (mime_type, media_kind, _norm_ext) = classify_avatar_media_ext(ext).ok_or_else(|| {
        format!(
            "unsupported avatar file extension '.{ext}' (expected png, jpg, jpeg, webp, gif, mp4, mov, or webm)"
        )
    })?;
    let meta = std::fs::metadata(source_path)
        .map_err(|e| format!("cannot stat {}: {e}", source_path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", source_path.display()));
    }
    let limit = media_kind.byte_limit();
    if meta.len() > limit {
        return Err(format!(
            "file exceeds {} MiB limit for {} avatar assets",
            limit / (1024 * 1024),
            match media_kind {
                AvatarMediaKind::Image => "image",
                AvatarMediaKind::Video => "video",
            }
        ));
    }
    let bytes = std::fs::read(source_path)
        .map_err(|e| format!("cannot read {}: {e}", source_path.display()))?;

    let face_id = match target_face_id {
        Some(existing) => validate_face_id(existing)?,
        None => generate_face_id("custom"),
    };

    let existing = load_avatar_face(home_dir, &face_id)?;
    if target_face_id.is_some() && existing.is_none() {
        return Err(format!("avatar '{face_id}' does not exist any more"));
    }
    let mut manifest = existing.unwrap_or_else(|| {
        let fallback_name = source_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Custom Avatar");
        let name = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_name)
            .chars()
            .take(MAX_AVATAR_NAME_CHARS)
            .collect();
        AvatarFaceManifest {
            version: AVATAR_MANIFEST_VERSION,
            id: face_id.clone(),
            name,
            description: String::new(),
            style: "custom".to_owned(),
            source: "imported".to_owned(),
            created_at_ms: now_ms(),
            provider: None,
            model: None,
            moods: BTreeMap::new(),
        }
    });

    if let Some(name) = display_name.map(str::trim).filter(|s| !s.is_empty()) {
        manifest.name = name.chars().take(MAX_AVATAR_NAME_CHARS).collect();
    }

    replace_mood_media(home_dir, &mut manifest, mood, mime_type, &bytes)?;
    Ok(manifest)
}

/// Resolve the on-disk asset path for `(face_id, mood)`, falling back to `idle` if that mood is missing.
pub fn resolve_avatar_asset_path(
    home_dir: &Path,
    face_id: &str,
    mood: AvatarMood,
) -> Result<Option<(PathBuf, AvatarMood, AvatarMoodAsset)>, String> {
    let Some(manifest) = load_avatar_face(home_dir, face_id)? else {
        return Ok(None);
    };
    let dir = avatar_face_dir(home_dir, face_id)?;
    let candidates = if mood == AvatarMood::Idle {
        vec![AvatarMood::Idle]
    } else {
        vec![mood, AvatarMood::Idle]
    };
    for candidate in candidates {
        if let Some(asset) = manifest.moods.get(candidate.as_str()) {
            let Some(full) = plain_file(&dir, &asset.file_name) else {
                continue;
            };
            if full.is_file() {
                return Ok(Some((full, candidate, asset.clone())));
            }
        }
    }
    Ok(None)
}

/// Where the UI finds the picture or clip of `mood` (or of `idle` when that mood has none).
pub fn read_avatar_resolved_media(
    home_dir: &Path,
    face_id: &str,
    mood: AvatarMood,
) -> Result<Option<AvatarResolvedMedia>, String> {
    let Some((path, resolved_mood, asset)) = resolve_avatar_asset_path(home_dir, face_id, mood)?
    else {
        return Ok(None);
    };
    let file_url = path_to_file_url(&path);
    let still_url = asset
        .still
        .as_ref()
        .and_then(|still| plain_file(path.parent()?, &still.file_name))
        .filter(|still| still.is_file())
        .map(|still| path_to_file_url(&still));
    Ok(Some(AvatarResolvedMedia {
        face_id: face_id.to_owned(),
        requested_mood: mood,
        resolved_mood,
        media_kind: asset.media_kind,
        mime_type: asset.mime_type,
        file_url,
        still_url,
    }))
}

/// The picture that a new clip of `mood` can start from: the picture of that mood, or the one beside
/// its clip, or the same of `idle`. `None` when the avatar has none. A GIF moves already, so it
/// does not count.
pub fn avatar_still_for_mood(
    home_dir: &Path,
    face_id: &str,
    mood: AvatarMood,
) -> Result<Option<(PathBuf, String)>, String> {
    let Some(manifest) = load_avatar_face(home_dir, face_id)? else {
        return Err(format!("avatar '{face_id}' does not exist any more"));
    };
    let dir = avatar_face_dir(home_dir, face_id)?;
    Ok([mood, AvatarMood::Idle].into_iter().find_map(|mood| {
        let asset = manifest.moods.get(mood.as_str())?;
        let (name, mime) = match asset.media_kind {
            AvatarMediaKind::Image => (&asset.file_name, &asset.mime_type),
            AvatarMediaKind::Video => {
                let still = asset.still.as_ref()?;
                (&still.file_name, &still.mime_type)
            }
        };
        let path = plain_file(&dir, name).filter(|path| path.is_file())?;
        (mime != "image/gif").then(|| (path, mime.clone()))
    }))
}

/// Convert an absolute filesystem path into a properly escaped `file://` URL.
pub fn path_to_file_url(path: &Path) -> String {
    let canon = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    file_url_of_text(&canon.to_string_lossy().replace('\\', "/"))
}

fn file_url_of_text(raw: &str) -> String {
    let mut encoded = String::with_capacity(raw.len() + 16);
    encoded.push_str(if raw.starts_with("//") {
        // A Windows share: its first part is the host.
        "file:"
    } else if raw.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => {
                encoded.push(byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal valid 1x1 PNG bytes.
    fn sample_png() -> Vec<u8> {
        vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89,
        ]
    }

    fn sample_mp4() -> Vec<u8> {
        vec![
            0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00,
            0x02, 0x00,
        ]
    }

    #[test]
    fn companion_is_off_until_the_user_turns_it_on() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = inspect_avatar_config(dir.path());
        assert!(!fresh.enabled && !fresh.window, "no agent.toml");

        // A table without `enabled`, in the file and as JSON.
        std::fs::write(
            dir.path().join("agent.toml"),
            "[avatar]\nname = \"Kuro\"\nactive_id = \"preset:kuro\"\n",
        )
        .unwrap();
        assert!(!inspect_avatar_config(dir.path()).enabled, "no `enabled`");
        let from_json: AvatarConfig = serde_json::from_str(r#"{"name":"Kuro"}"#).unwrap();
        assert!(!from_json.enabled, "JSON without `enabled`");

        let on = AvatarConfig {
            enabled: true,
            ..AvatarConfig::default()
        };
        assert!(save_avatar_config(dir.path(), &on).unwrap().enabled);
        assert!(inspect_avatar_config(dir.path()).enabled, "turned on");
    }

    #[test]
    fn avatar_config_round_trip_preserves_comments_and_unrelated_sections() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("agent.toml");
        std::fs::write(
            &cfg_path,
            "# keep my comment\npermission = \"auto\"\n\n[model]\nprovider = \"openai\"\nid = \"gpt-4.1\"\n",
        )
        .unwrap();

        let saved = save_avatar_config(
            dir.path(),
            &AvatarConfig {
                enabled: true,
                name: "Marlo".to_owned(),
                persona_enabled: true,
                persona: "Warm, concise pair programmer.".to_owned(),
                active_id: "preset:mochi".to_owned(),
                motion: false,
                status_file: false,
                clip_key: String::new(),
                window: true,
            },
        )
        .unwrap();

        assert_eq!(saved.name, "Marlo");
        assert!(saved.window && !saved.motion);
        assert_eq!(saved.active_id, "preset:mochi");
        assert!(saved.persona_enabled);
        assert_eq!(saved.persona, "Warm, concise pair programmer.");

        let raw = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(raw.contains("# keep my comment"));
        assert!(raw.contains("permission = \"auto\""));
        assert!(raw.contains("[avatar]"));
        assert!(raw.contains("persona_enabled = true"));
    }

    #[test]
    fn render_persona_prompt_ignores_display_name_and_requires_opt_in() {
        assert_eq!(render_avatar_persona_prompt(&AvatarConfig::default()), None);

        // Changing display name, switching built-in preset, or hiding avatar never injects prompt text.
        let preset_switch = AvatarConfig {
            enabled: true,
            name: "Kuro".to_owned(),
            active_id: "preset:kuro".to_owned(),
            persona_enabled: false,
            ..AvatarConfig::default()
        };
        assert_eq!(render_avatar_persona_prompt(&preset_switch), None);

        // Saved persona text stays inactive until persona_enabled is explicitly turned on.
        let opted_out = AvatarConfig {
            enabled: true,
            name: "Mochi".to_owned(),
            active_id: "preset:mochi".to_owned(),
            persona_enabled: false,
            persona: "Speak warmly and keep updates brief.".to_owned(),
            ..AvatarConfig::default()
        };
        assert_eq!(render_avatar_persona_prompt(&opted_out), None);

        // Opted-in persona renders only the persona text, never the display name.
        let opted_in = AvatarConfig {
            enabled: false,
            name: "Mochi".to_owned(),
            active_id: "preset:mochi".to_owned(),
            persona_enabled: true,
            persona: "Speak warmly and keep updates brief.".to_owned(),
            ..AvatarConfig::default()
        };
        let rendered = render_avatar_persona_prompt(&opted_in).unwrap();
        assert_eq!(
            rendered,
            "## Assistant Persona\nSpeak warmly and keep updates brief."
        );
        assert!(!rendered.contains("Mochi"));
    }

    #[test]
    fn rejects_path_traversal_and_invalid_avatar_fields() {
        assert!(validate_face_id("../etc").is_err());
        assert!(validate_face_id(".staging").is_err());
        assert!(validate_face_id("a/b").is_err());
        assert!(validate_active_avatar_id("preset:unknown").is_err());
        assert!(validate_active_avatar_id("preset:pipi").is_ok());

        let bad_name = AvatarConfig {
            name: "Line1\nLine2".to_owned(),
            ..AvatarConfig::default()
        };
        assert!(validate_avatar_config(&bad_name).is_err());
    }

    #[test]
    fn import_image_and_video_and_fallback_to_idle_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let src_png = dir.path().join("cat.png");
        std::fs::write(&src_png, sample_png()).unwrap();

        let face = import_avatar_media_file(
            dir.path(),
            &src_png,
            None,
            AvatarMood::Idle,
            Some("Orange Cat"),
        )
        .unwrap();
        assert_eq!(face.name, "Orange Cat");
        assert!(face.moods.contains_key("idle"));

        // Requesting `working` before importing a working asset falls back to `idle`.
        let resolved = read_avatar_resolved_media(dir.path(), &face.id, AvatarMood::Working)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.resolved_mood, AvatarMood::Idle);
        assert_eq!(resolved.media_kind, AvatarMediaKind::Image);
        assert!(resolved.file_url.starts_with("file://"));

        // Import an MP4 clip specifically for the `working` mood.
        let src_mp4 = dir.path().join("typing.mp4");
        std::fs::write(&src_mp4, sample_mp4()).unwrap();
        let updated = import_avatar_media_file(
            dir.path(),
            &src_mp4,
            Some(&face.id),
            AvatarMood::Working,
            None,
        )
        .unwrap();
        assert!(updated.moods.contains_key("working"));

        let working_media = read_avatar_resolved_media(dir.path(), &face.id, AvatarMood::Working)
            .unwrap()
            .unwrap();
        assert_eq!(working_media.resolved_mood, AvatarMood::Working);
        assert_eq!(working_media.media_kind, AvatarMediaKind::Video);
        assert!(working_media.file_url.starts_with("file://"));

        // Activate face, then delete it and confirm active_id resets to default preset.
        save_avatar_config(
            dir.path(),
            &AvatarConfig {
                active_id: face.id.clone(),
                name: face.name.clone(),
                ..AvatarConfig::default()
            },
        )
        .unwrap();
        assert!(delete_avatar_face(dir.path(), &face.id).unwrap());
        assert_eq!(
            inspect_avatar_config(dir.path()).name,
            DEFAULT_AVATAR_NAME,
            "the name of the deleted avatar goes with it"
        );
        assert_eq!(
            inspect_avatar_config(dir.path()).active_id,
            DEFAULT_AVATAR_ACTIVE_ID
        );
        assert!(list_avatar_faces(dir.path()).is_empty());
    }

    #[test]
    fn rejects_spoofed_png_magic_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("not_a_png.png");
        std::fs::write(&fake, b"this is plain text not png").unwrap();
        let err =
            import_avatar_media_file(dir.path(), &fake, None, AvatarMood::Idle, None).unwrap_err();
        assert!(err.contains("image/png"), "unexpected error: {err}");
    }

    /// Bytes that `atomic_write_file` cannot put at a path where a directory stands.
    fn block_writes_of(dir: &Path, name_start: &str) {
        std::fs::create_dir_all(dir.join(format!("{name_start}.png"))).unwrap();
    }

    #[test]
    fn a_change_of_one_field_keeps_what_another_program_wrote_to_the_others() {
        let dir = tempfile::tempdir().unwrap();
        save_avatar_config(dir.path(), &AvatarConfig::default()).unwrap();
        // The user edits the file by hand while the app is open.
        let path = dir.path().join("agent.toml");
        let raw = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            raw.replace("persona_enabled = false", "persona_enabled = true")
                + "persona = \"Written by hand.\"\n",
        )
        .unwrap();

        let patch = AvatarConfigPatch {
            enabled: Some(true),
            ..AvatarConfigPatch::default()
        };
        let after = update_avatar_config(dir.path(), &patch).unwrap();
        assert!(after.enabled);
        assert!(after.persona_enabled, "set by hand");
        assert_eq!(after.persona, "Written by hand.");
    }

    #[test]
    fn a_value_out_of_limits_in_the_file_does_not_block_the_change_of_another_field() {
        let dir = tempfile::tempdir().unwrap();
        let long = "x".repeat(MAX_AVATAR_NAME_CHARS + 1);
        std::fs::write(
            dir.path().join("agent.toml"),
            format!("[avatar]\nname = \"{long}\"\n"),
        )
        .unwrap();
        let on = AvatarConfigPatch {
            enabled: Some(true),
            ..AvatarConfigPatch::default()
        };
        assert!(update_avatar_config(dir.path(), &on).unwrap().enabled);

        // The field itself is still checked.
        let bad = AvatarConfigPatch {
            name: Some(long),
            ..AvatarConfigPatch::default()
        };
        assert!(update_avatar_config(dir.path(), &bad).is_err());
    }

    #[test]
    fn a_failed_import_keeps_the_old_picture_of_the_mood() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("cat.png");
        std::fs::write(&png, sample_png()).unwrap();
        let face =
            import_avatar_media_file(dir.path(), &png, None, AvatarMood::Idle, None).unwrap();
        let before = read_avatar_resolved_media(dir.path(), &face.id, AvatarMood::Idle)
            .unwrap()
            .unwrap();

        // The manifest cannot be replaced: a directory stands at its place.
        let face_dir = avatar_face_dir(dir.path(), &face.id).unwrap();
        let manifest = face_dir.join("manifest.json");
        let saved = std::fs::read(&manifest).unwrap();
        std::fs::remove_file(&manifest).unwrap();
        block_writes_of(&manifest, "busy");
        let mp4 = dir.path().join("clip.mp4");
        std::fs::write(&mp4, sample_mp4()).unwrap();
        let mut broken = face.clone();
        assert!(
            replace_mood_media(
                dir.path(),
                &mut broken,
                AvatarMood::Idle,
                "video/mp4",
                &sample_mp4()
            )
            .is_err()
        );

        std::fs::remove_dir_all(&manifest).unwrap();
        std::fs::write(&manifest, saved).unwrap();
        let after = read_avatar_resolved_media(dir.path(), &face.id, AvatarMood::Idle)
            .unwrap()
            .expect("the old picture is still there");
        assert_eq!(after, before);
        let files = std::fs::read_dir(&face_dir).unwrap().count();
        assert_eq!(files, 2, "no left-over file of the failed import");
    }

    #[test]
    fn a_new_picture_of_a_mood_gets_a_new_url_and_the_old_file_goes() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("cat.png");
        std::fs::write(&png, sample_png()).unwrap();
        let face =
            import_avatar_media_file(dir.path(), &png, None, AvatarMood::Idle, None).unwrap();
        let first = read_avatar_resolved_media(dir.path(), &face.id, AvatarMood::Idle)
            .unwrap()
            .unwrap();
        import_avatar_media_file(dir.path(), &png, Some(&face.id), AvatarMood::Idle, None).unwrap();
        let second = read_avatar_resolved_media(dir.path(), &face.id, AvatarMood::Idle)
            .unwrap()
            .unwrap();
        // The UI caches a picture by its URL.
        assert_ne!(first.file_url, second.file_url);
        let face_dir = avatar_face_dir(dir.path(), &face.id).unwrap();
        assert_eq!(std::fs::read_dir(&face_dir).unwrap().count(), 2);
    }

    #[test]
    fn a_clip_keeps_the_picture_beside_it_and_gives_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let png = home.join("cat.png");
        std::fs::write(&png, sample_png()).unwrap();
        let mut face = import_avatar_media_file(home, &png, None, AvatarMood::Idle, None).unwrap();
        let picture = face.moods["idle"].file_name.clone();
        let files = || {
            let dir = avatar_face_dir(home, &face.id).unwrap();
            std::fs::read_dir(dir).unwrap().count()
        };
        let source = |mood| {
            avatar_still_for_mood(home, &face.id, mood)
                .unwrap()
                .unwrap()
                .0
        };

        // A mood without a picture starts from the one of `idle`.
        assert!(source(AvatarMood::Done).ends_with(&picture));
        let mut next = face.clone();
        // The second clip takes the place of the first one, and the picture stays.
        for _ in 0..2 {
            replace_mood_media(
                home,
                &mut next,
                AvatarMood::Idle,
                "video/mp4",
                &sample_mp4(),
            )
            .unwrap();
            assert_eq!(files(), 3, "manifest, picture and clip");
        }
        assert!(source(AvatarMood::Idle).ends_with(&picture));
        let shown = read_avatar_resolved_media(home, &face.id, AvatarMood::Idle)
            .unwrap()
            .unwrap();
        assert_eq!(shown.media_kind, AvatarMediaKind::Video);
        assert!(shown.still_url.unwrap().ends_with(&picture));

        let back = remove_mood_clip(home, &face.id, AvatarMood::Idle).unwrap();
        assert_eq!(back.moods["idle"], face.moods["idle"]);
        assert_eq!(files(), 2);
        assert!(remove_mood_clip(home, &face.id, AvatarMood::Idle).is_err());

        // The clip of a mood that had no picture goes, and the mood shows `idle` again.
        face = back;
        replace_mood_media(
            home,
            &mut face,
            AvatarMood::Done,
            "video/mp4",
            &sample_mp4(),
        )
        .unwrap();
        let back = remove_mood_clip(home, &face.id, AvatarMood::Done).unwrap();
        assert!(!back.moods.contains_key("done"));
    }

    #[test]
    fn the_only_clip_of_an_avatar_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("cat.mp4");
        std::fs::write(&mp4, sample_mp4()).unwrap();
        let face =
            import_avatar_media_file(dir.path(), &mp4, None, AvatarMood::Idle, None).unwrap();
        assert!(
            avatar_still_for_mood(dir.path(), &face.id, AvatarMood::Idle)
                .unwrap()
                .is_none()
        );
        assert!(remove_mood_clip(dir.path(), &face.id, AvatarMood::Idle).is_err());
        assert_eq!(list_avatar_faces(dir.path()), [face]);
    }

    #[test]
    fn an_import_into_an_avatar_that_is_gone_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("cat.png");
        std::fs::write(&png, sample_png()).unwrap();
        let err = import_avatar_media_file(
            dir.path(),
            &png,
            Some("custom-gone"),
            AvatarMood::Done,
            None,
        )
        .unwrap_err();
        assert!(err.contains("custom-gone"), "{err}");
        assert!(list_avatar_faces(dir.path()).is_empty());
    }

    #[test]
    fn a_manifest_says_its_version_and_one_without_it_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("cat.png");
        std::fs::write(&png, sample_png()).unwrap();
        let face =
            import_avatar_media_file(dir.path(), &png, None, AvatarMood::Idle, None).unwrap();
        let path = avatar_face_dir(dir.path(), &face.id)
            .unwrap()
            .join("manifest.json");
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["version"], 1);
        json.as_object_mut().unwrap().remove("version");
        std::fs::write(&path, json.to_string()).unwrap();
        assert_eq!(list_avatar_faces(dir.path())[0].version, 1);
    }

    #[test]
    fn a_path_on_a_windows_share_becomes_a_url_with_its_host() {
        assert_eq!(
            file_url_of_text("//nas/home/a b.png"),
            "file://nas/home/a%20b.png"
        );
        assert_eq!(file_url_of_text("C:/me/a.png"), "file:///C:/me/a.png");
        assert_eq!(file_url_of_text("/home/me/a.png"), "file:///home/me/a.png");
    }
}
