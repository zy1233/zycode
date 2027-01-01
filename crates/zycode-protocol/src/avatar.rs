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
}

impl Default for AvatarConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            name: DEFAULT_AVATAR_NAME.to_owned(),
            persona_enabled: false,
            persona: String::new(),
            active_id: DEFAULT_AVATAR_ACTIVE_ID.to_owned(),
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

/// Validate non-secret `[avatar]` config fields before persisting to `<home>/agent.toml`.
pub fn validate_avatar_config(cfg: &AvatarConfig) -> Result<(), String> {
    let name = cfg.name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_AVATAR_NAME_CHARS
        || has_control_or_newline(name)
    {
        return Err(format!(
            "avatar name must be a single-line string of 1..={MAX_AVATAR_NAME_CHARS} characters"
        ));
    }
    if cfg.persona.chars().count() > MAX_AVATAR_PERSONA_CHARS {
        return Err(format!(
            "avatar persona must be at most {MAX_AVATAR_PERSONA_CHARS} characters"
        ));
    }
    if cfg
        .persona
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err("avatar persona must not contain control characters".to_owned());
    }
    validate_active_avatar_id(&cfg.active_id)?;
    Ok(())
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
    cfg
}

/// Write `[avatar]` fields into a `toml_edit` document table while preserving unrelated comments/keys.
pub(crate) fn write_avatar_config_into_doc(doc: &mut toml_edit::DocumentMut, cfg: &AvatarConfig) {
    if !doc
        .get("avatar")
        .is_some_and(toml_edit::Item::is_table_like)
    {
        doc["avatar"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let Some(tbl) = doc["avatar"].as_table_like_mut() else {
        return;
    };
    let set_str = |t: &mut dyn toml_edit::TableLike, key: &str, val: &str| {
        if let Some(existing) = t.get_mut(key) {
            *existing = toml_edit::value(val);
        } else {
            t.insert(key, toml_edit::value(val));
        }
    };
    let set_bool = |t: &mut dyn toml_edit::TableLike, key: &str, val: bool| {
        if let Some(existing) = t.get_mut(key) {
            *existing = toml_edit::value(val);
        } else {
            t.insert(key, toml_edit::value(val));
        }
    };
    set_bool(tbl, "enabled", cfg.enabled);
    set_str(tbl, "name", cfg.name.trim());
    set_bool(tbl, "persona_enabled", cfg.persona_enabled);
    if cfg.persona.trim().is_empty() {
        tbl.remove("persona");
    } else {
        set_str(tbl, "persona", cfg.persona.trim());
    }
    set_str(tbl, "active_id", cfg.active_id.trim());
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

/// Atomically persist `[avatar]` into `<home>/agent.toml` while preserving comments and other sections.
pub fn save_avatar_config(home_dir: &Path, cfg: &AvatarConfig) -> Result<AvatarConfig, String> {
    validate_avatar_config(cfg)?;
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

    write_avatar_config_into_doc(&mut doc, cfg);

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

/// Metadata for one mood file stored inside `<home>/avatars/<face_id>/`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarMoodAsset {
    pub file_name: String,
    pub mime_type: String,
    pub media_kind: AvatarMediaKind,
    pub byte_size: u64,
}

/// Persisted manifest `<home>/avatars/<face_id>/manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarFaceManifest {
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
    /// Inline `data:<mime>;base64,...` URI for images (omitted for videos to avoid memory bloat).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_uri: Option<String>,
    /// Local `file://...` URI suitable for native `<Video>` playback or diagnostics.
    pub file_url: String,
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

/// Delete a custom avatar face directory. If it was active in `[avatar]`, resets to default preset.
pub fn delete_avatar_face(home_dir: &Path, face_id: &str) -> Result<bool, String> {
    let clean = validate_face_id(face_id)?;
    let dir = avatar_face_dir(home_dir, &clean)?;
    let existed = dir.is_dir();
    if existed {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("remove {}: {e}", dir.display()))?;
    }
    let mut cfg = inspect_avatar_config(home_dir);
    if cfg.active_id == clean {
        cfg.active_id = DEFAULT_AVATAR_ACTIVE_ID.to_owned();
        let _ = save_avatar_config(home_dir, &cfg);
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

/// Write raw image/video bytes for one mood into `<home>/avatars/<face_id>/<mood>.<ext>`,
/// replacing any stale file for that mood with another extension.
pub fn write_avatar_mood_bytes(
    home_dir: &Path,
    face_id: &str,
    mood: AvatarMood,
    mime_type: &str,
    bytes: &[u8],
) -> Result<AvatarMoodAsset, String> {
    let (ext, media_kind) = classify_avatar_mime(mime_type)
        .ok_or_else(|| format!("unsupported avatar media MIME type '{mime_type}'"))?;
    let limit = match media_kind {
        AvatarMediaKind::Image => MAX_AVATAR_IMAGE_BYTES,
        AvatarMediaKind::Video => MAX_AVATAR_VIDEO_BYTES,
    };
    if (bytes.len() as u64) > limit {
        return Err(format!(
            "avatar media exceeds {} MiB limit",
            limit / (1024 * 1024)
        ));
    }
    let canonical_mime = match ext {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => mime_type,
    };
    validate_media_magic_bytes(canonical_mime, bytes)?;

    let dir = avatar_face_dir(home_dir, face_id)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let _ = set_owner_only_dir(&avatars_dir(home_dir));
    let _ = set_owner_only_dir(&dir);

    let file_name = format!("{}.{ext}", mood.as_str());
    let dest = dir.join(&file_name);

    // Clean up any previous file for the same mood with a different extension.
    for old_ext in ["png", "jpg", "jpeg", "webp", "gif", "mp4", "mov", "webm"] {
        if old_ext != ext {
            let stale = dir.join(format!("{}.{old_ext}", mood.as_str()));
            if stale.is_file() {
                let _ = std::fs::remove_file(&stale);
            }
        }
    }

    atomic_write_file(&dest, bytes, false).map_err(|e| format!("write {}: {e}", dest.display()))?;
    Ok(AvatarMoodAsset {
        file_name,
        mime_type: canonical_mime.to_owned(),
        media_kind,
        byte_size: bytes.len() as u64,
    })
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
    let limit = match media_kind {
        AvatarMediaKind::Image => MAX_AVATAR_IMAGE_BYTES,
        AvatarMediaKind::Video => MAX_AVATAR_VIDEO_BYTES,
    };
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

    let mut manifest = load_avatar_face(home_dir, &face_id)?.unwrap_or_else(|| {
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

    let asset = write_avatar_mood_bytes(home_dir, &face_id, mood, mime_type, &bytes)?;
    manifest.moods.insert(mood.as_str().to_owned(), asset);
    save_avatar_face_manifest(home_dir, &manifest)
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
            // Ensure file_name has no path traversal components.
            let rel = Path::new(&asset.file_name);
            if rel.components().count() != 1
                || !matches!(
                    rel.components().next(),
                    Some(std::path::Component::Normal(_))
                )
            {
                continue;
            }
            let full = dir.join(rel);
            if full.is_file() {
                return Ok(Some((full, candidate, asset.clone())));
            }
        }
    }
    Ok(None)
}

/// Read an avatar mood asset into a UI-ready payload (`data:` URI for images, `file://` URL for video).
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
    let data_uri = if asset.media_kind == AvatarMediaKind::Image {
        let bytes = std::fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        Some(format!(
            "data:{};base64,{}",
            asset.mime_type,
            encode_base64(&bytes)
        ))
    } else {
        None
    };
    Ok(Some(AvatarResolvedMedia {
        face_id: face_id.to_owned(),
        requested_mood: mood,
        resolved_mood,
        media_kind: asset.media_kind,
        mime_type: asset.mime_type,
        data_uri,
        file_url,
    }))
}

/// Convert an absolute filesystem path into a properly escaped `file://` URL.
pub fn path_to_file_url(path: &Path) -> String {
    let canon = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = canon.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(raw.len() + 16);
    if raw.starts_with('/') {
        encoded.push_str("file://");
    } else {
        encoded.push_str("file:///");
    }
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => {
                encoded.push(byte as char)
            }
            other => {
                encoded.push('%');
                let hi = b"0123456789ABCDEF"[(other >> 4) as usize] as char;
                let lo = b"0123456789ABCDEF"[(other & 0x0F) as usize] as char;
                encoded.push(hi);
                encoded.push(lo);
            }
        }
    }
    encoded
}

/// Standard RFC 4648 base64 encoder (keeps `zycode-protocol` dependency-free).
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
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
        assert!(!inspect_avatar_config(dir.path()).enabled, "no agent.toml");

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
            },
        )
        .unwrap();

        assert_eq!(saved.name, "Marlo");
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
            persona: String::new(),
        };
        assert_eq!(render_avatar_persona_prompt(&preset_switch), None);

        // Saved persona text stays inactive until persona_enabled is explicitly turned on.
        let opted_out = AvatarConfig {
            enabled: true,
            name: "Mochi".to_owned(),
            active_id: "preset:mochi".to_owned(),
            persona_enabled: false,
            persona: "Speak warmly and keep updates brief.".to_owned(),
        };
        assert_eq!(render_avatar_persona_prompt(&opted_out), None);

        // Opted-in persona renders only the persona text, never the display name.
        let opted_in = AvatarConfig {
            enabled: false,
            name: "Mochi".to_owned(),
            active_id: "preset:mochi".to_owned(),
            persona_enabled: true,
            persona: "Speak warmly and keep updates brief.".to_owned(),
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
        assert!(
            resolved
                .data_uri
                .as_deref()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );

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
        assert!(working_media.data_uri.is_none());
        assert!(working_media.file_url.starts_with("file://"));

        // Activate face, then delete it and confirm active_id resets to default preset.
        save_avatar_config(
            dir.path(),
            &AvatarConfig {
                active_id: face.id.clone(),
                ..AvatarConfig::default()
            },
        )
        .unwrap();
        assert!(delete_avatar_face(dir.path(), &face.id).unwrap());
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
}
