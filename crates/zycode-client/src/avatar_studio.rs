//! BYOK Avatar Studio image generation and reference-image pose editing.
//!
//! Resolves image provider credentials exclusively in Rust via `zycode_protocol::keychain`
//! (OS Keychain -> `<home>/local.env` -> process env) so raw API keys never cross into
//! `agent.toml` or JS/TSX.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::JoinSet;
use zycode_protocol::{
    AvatarConfig, AvatarFaceManifest, AvatarMood, DEFAULT_AVATAR_NAME, MAX_AVATAR_IMAGE_BYTES,
    MAX_AVATAR_NAME_CHARS, avatars_staging_dir, classify_avatar_mime, default_image_api_key_env,
    default_image_model_for_provider, encode_base64, generate_face_id,
    inspect_agent_config_document, inspect_avatar_config, keychain, load_avatar_face, now_ms,
    resolve_avatar_asset_path, save_avatar_config, save_avatar_face_manifest, validate_face_id,
    validate_media_magic_bytes, write_avatar_mood_bytes,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
const STAGING_MAX_AGE_SECS: u64 = 24 * 60 * 60;

const VARIATION_HINTS: [(&str, &str); 4] = [
    (
        "Classic",
        "classic studio color palette, warm balanced lighting",
    ),
    ("Soft", "lighter pastel tones, airy soft daylight"),
    (
        "Playful",
        "richer contrast with a charming small signature accessory",
    ),
    (
        "Cozy",
        "cozy warm studio colorway, gentle plush tactile feel",
    ),
];

/// Optional provider overrides passed from an unsaved Avatar Studio form or tests.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImageProviderOverride {
    #[serde(default)]
    pub image_provider: Option<String>,
    #[serde(default)]
    pub image_model: Option<String>,
    #[serde(default)]
    pub image_base_url: Option<String>,
    #[serde(default)]
    pub image_api_key_env: Option<String>,
}

/// Non-secret summary of which image provider Avatar Studio will use.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolvedImageProvider {
    pub configured: bool,
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub api_key_env: String,
    pub key_configured: bool,
    pub inferred_from_chat_model: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
struct EffectiveProvider {
    summary: ResolvedImageProvider,
    api_key: Option<String>,
}

/// Request to generate up to 4 candidate portraits for a new or dressed-up avatar.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GenerateCandidatesRequest {
    pub description: String,
    #[serde(default)]
    pub style: Option<String>,
    #[serde(default)]
    pub count: Option<u8>,
    #[serde(default)]
    pub reference_image_path: Option<String>,
    #[serde(default)]
    pub reference_face_id: Option<String>,
    #[serde(default)]
    pub edit_mode: bool,
    #[serde(default)]
    pub provider_override: Option<ImageProviderOverride>,
}

/// One staged candidate image ready for user selection in Avatar Studio.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarCandidate {
    pub index: usize,
    pub variation_label: String,
    pub mime_type: String,
    pub file_name: String,
    pub data_uri: String,
}

/// Result of a candidate generation batch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CandidateBatchResult {
    pub batch_id: String,
    pub provider: String,
    pub model: String,
    pub description: String,
    pub style: String,
    pub candidates: Vec<AvatarCandidate>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Request to adopt a staged candidate into `<home>/avatars/<face_id>/idle.<ext>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdoptCandidateRequest {
    pub batch_id: String,
    pub candidate_index: usize,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub activate: Option<bool>,
}

/// Request to synthesize reference-edited mood poses for an existing custom avatar face.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GenerateMoodPosesRequest {
    pub face_id: String,
    #[serde(default)]
    pub moods: Option<Vec<AvatarMood>>,
    #[serde(default)]
    pub provider_override: Option<ImageProviderOverride>,
}

/// One mood pose that failed to generate (non-fatal; UI falls back to `idle`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FailedMoodPose {
    pub mood: AvatarMood,
    pub error: String,
}

/// Result of generating mood poses for an existing custom avatar face.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MoodPoseGenerationResult {
    pub manifest: AvatarFaceManifest,
    pub generated_moods: Vec<AvatarMood>,
    #[serde(default)]
    pub failed_moods: Vec<FailedMoodPose>,
}

fn default_base_url(provider: &str) -> &'static str {
    match provider {
        "gemini" => "https://generativelanguage.googleapis.com",
        "dashscope" => "https://dashscope.aliyuncs.com",
        _ => "https://api.openai.com/v1",
    }
}

fn normalize_provider_id(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "openai" => Some("openai"),
        "openai-compatible" | "openai_compatible" => Some("openai-compatible"),
        "gemini" | "google" | "google_genai" => Some("gemini"),
        "dashscope" | "bailian" | "qwen" => Some("dashscope"),
        _ => None,
    }
}

fn resolve_secret_value(home_dir: &Path, env_name: &str) -> Option<String> {
    let trimmed = env_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let map = keychain::load_secrets_for_env_names(home_dir, &[trimmed.to_owned()]);
    if let Some(val) = map.get(trimmed).filter(|v| !v.trim().is_empty()) {
        return Some(val.clone());
    }
    std::env::var(trimmed).ok().filter(|v| !v.trim().is_empty())
}

fn resolve_effective_provider(
    home_dir: &Path,
    cfg: &AvatarConfig,
    override_cfg: Option<&ImageProviderOverride>,
) -> EffectiveProvider {
    let raw_provider = override_cfg
        .and_then(|o| o.image_provider.as_deref())
        .or(cfg.image_provider.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let explicit_model = override_cfg
        .and_then(|o| o.image_model.as_deref())
        .or(cfg.image_model.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let explicit_base = override_cfg
        .and_then(|o| o.image_base_url.as_deref())
        .or(cfg.image_base_url.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let explicit_env = override_cfg
        .and_then(|o| o.image_api_key_env.as_deref())
        .or(cfg.image_api_key_env.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if let Some(raw_p) = raw_provider {
        if let Some(provider) = normalize_provider_id(raw_p) {
            let model = explicit_model
                .or_else(|| default_image_model_for_provider(provider).map(str::to_owned))
                .unwrap_or_else(|| "gpt-image-1".to_owned());
            let base_url = explicit_base.unwrap_or_else(|| default_base_url(provider).to_owned());
            let api_key_env = explicit_env
                .or_else(|| default_image_api_key_env(Some(provider)).map(str::to_owned))
                .unwrap_or_else(|| "OPENAI_API_KEY".to_owned());
            let api_key = resolve_secret_value(home_dir, &api_key_env);
            let key_configured = api_key.is_some();
            return EffectiveProvider {
                summary: ResolvedImageProvider {
                    configured: key_configured,
                    provider: provider.to_owned(),
                    model,
                    base_url,
                    api_key_env: api_key_env.clone(),
                    key_configured,
                    inferred_from_chat_model: false,
                    reason: if key_configured {
                        None
                    } else {
                        Some(format!(
                            "API key {api_key_env} is not set. Add it in Settings → API Keys."
                        ))
                    },
                },
                api_key,
            };
        }
        return EffectiveProvider {
            summary: ResolvedImageProvider {
                configured: false,
                provider: raw_p.to_owned(),
                model: explicit_model.unwrap_or_default(),
                base_url: explicit_base.unwrap_or_default(),
                api_key_env: explicit_env.unwrap_or_default(),
                key_configured: false,
                inferred_from_chat_model: false,
                reason: Some(format!("Unsupported image provider '{raw_p}'.")),
            },
            api_key: None,
        };
    }

    // Automatic inference from configured chat models in `<home>/agent.toml`.
    let doc = inspect_agent_config_document(home_dir);
    let mut chat_candidates = Vec::new();
    if let Some(primary) = doc.primary_model {
        chat_candidates.push(primary);
    }
    chat_candidates.extend(doc.models);

    for entry in &chat_candidates {
        let inferred_provider = if entry
            .base_url
            .as_deref()
            .is_some_and(|u| u.to_ascii_lowercase().contains("dashscope"))
        {
            Some("dashscope")
        } else {
            entry
                .provider
                .as_deref()
                .and_then(normalize_provider_id)
                .filter(|p| matches!(*p, "openai" | "gemini" | "dashscope"))
        };
        let Some(provider) = inferred_provider else {
            continue;
        };
        let api_key_env = explicit_env
            .clone()
            .or_else(|| {
                entry
                    .api_key_env
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .or_else(|| default_image_api_key_env(Some(provider)).map(str::to_owned))
            .unwrap_or_else(|| "OPENAI_API_KEY".to_owned());
        if let Some(api_key) = resolve_secret_value(home_dir, &api_key_env) {
            let model = explicit_model
                .clone()
                .or_else(|| default_image_model_for_provider(provider).map(str::to_owned))
                .unwrap_or_else(|| "gpt-image-1".to_owned());
            let base_url = explicit_base
                .clone()
                .or_else(|| {
                    if provider == "openai" {
                        entry
                            .base_url
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| default_base_url(provider).to_owned());
            return EffectiveProvider {
                summary: ResolvedImageProvider {
                    configured: true,
                    provider: provider.to_owned(),
                    model,
                    base_url,
                    api_key_env,
                    key_configured: true,
                    inferred_from_chat_model: true,
                    reason: None,
                },
                api_key: Some(api_key),
            };
        }
    }

    // Fallback: inspect standard image provider environment variables in Keychain / local.env / env.
    for (provider, env_name) in [
        ("openai", "OPENAI_API_KEY"),
        ("gemini", "GEMINI_API_KEY"),
        ("dashscope", "DASHSCOPE_API_KEY"),
    ] {
        if let Some(api_key) = resolve_secret_value(home_dir, env_name) {
            let model = explicit_model
                .clone()
                .or_else(|| default_image_model_for_provider(provider).map(str::to_owned))
                .unwrap_or_else(|| "gpt-image-1".to_owned());
            let base_url = explicit_base
                .clone()
                .unwrap_or_else(|| default_base_url(provider).to_owned());
            return EffectiveProvider {
                summary: ResolvedImageProvider {
                    configured: true,
                    provider: provider.to_owned(),
                    model,
                    base_url,
                    api_key_env: env_name.to_owned(),
                    key_configured: true,
                    inferred_from_chat_model: true,
                    reason: None,
                },
                api_key: Some(api_key),
            };
        }
    }

    EffectiveProvider {
        summary: ResolvedImageProvider {
            configured: false,
            provider: String::new(),
            model: String::new(),
            base_url: String::new(),
            api_key_env: explicit_env.unwrap_or_else(|| "OPENAI_API_KEY".to_owned()),
            key_configured: false,
            inferred_from_chat_model: false,
            reason: Some(
                "No image provider key detected. Configure OpenAI, Gemini, or DashScope below, or import a local image/clip."
                    .to_owned(),
            ),
        },
        api_key: None,
    }
}

/// Inspect which BYOK image provider Avatar Studio will use without exposing secret values.
pub fn resolve_image_provider(
    home_dir: &Path,
    override_cfg: Option<&ImageProviderOverride>,
) -> ResolvedImageProvider {
    let cfg = inspect_avatar_config(home_dir);
    resolve_effective_provider(home_dir, &cfg, override_cfg).summary
}

fn style_descriptor(style: &str) -> &'static str {
    match style.trim().to_ascii_lowercase().as_str() {
        "studio-anime" | "anime" => {
            "clean Japanese anime cel-shaded illustration, expressive eyes, crisp linework, soft rim lighting"
        }
        "pixel-craft" | "pixel" => {
            "crisp high-craft 32-bit pixel art mascot portrait, warm palette, clean silhouette"
        }
        "watercolor" => {
            "warm storybook watercolor and ink illustration on cream paper, gentle brush textures"
        }
        "minimal-flat" | "flat" => {
            "modern editorial flat vector mascot illustration, bold geometric shapes, warm tactile palette"
        }
        "photoreal" | "photo" => {
            "studio portrait photography, natural softbox lighting, clean uncluttered backdrop"
        }
        _ => {
            "adorable 3D plush clay figurine mascot, tactile soft matte material, studio softbox lighting, centered portrait on a clean warm cream backdrop"
        }
    }
}

fn build_candidate_prompt(
    description: &str,
    style: &str,
    variation_hint: &str,
    edit_mode: bool,
) -> String {
    let style_text = style_descriptor(style);
    if edit_mode {
        format!(
            "Keep the exact same character identity, face, proportions, and art style from the reference image. Apply this outfit or styling change: {description}. Variation cue: {variation_hint}. Style guidance: {style_text}. Centered square portrait, single character, clean uncluttered background, no text or watermarks."
        )
    } else {
        format!(
            "Create a charming personal AI companion avatar of: {description}. Style: {style_text}. Variation cue: {variation_hint}. Centered square portrait, single expressive character facing forward, clean uncluttered background, no text, letters, or watermarks."
        )
    }
}

fn mood_pose_prompt(mood: AvatarMood, description: &str, style: &str) -> String {
    let style_text = style_descriptor(style);
    let subject = if description.trim().is_empty() {
        "the character in the reference image"
    } else {
        description.trim()
    };
    let pose_cue = match mood {
        AvatarMood::Idle => "relaxed friendly smile, calm resting posture looking forward",
        AvatarMood::Thinking => {
            "thoughtful curious expression, hand or paw resting near chin, glancing slightly upward with subtle floating thought sparkles"
        }
        AvatarMood::Working => {
            "focused happy expression wearing cozy studio headphones, typing energetically on a tiny glowing laptop"
        }
        AvatarMood::WaitingApproval => {
            "attentive polite expression looking directly at the viewer, one hand or paw raised holding a small glowing amber approval shield card"
        }
        AvatarMood::Done => {
            "joyful celebrating expression with happy smiling eyes, holding up a small glowing golden star with tiny festive sparkles"
        }
        AvatarMood::Error => {
            "apologetic slightly flustered expression with a tiny cartoon sweat drop and holding a small tilted wrench"
        }
    };
    format!(
        "Edit the reference image of {subject} while strictly preserving the exact same character face, colors, and proportions. New pose and mood: {pose_cue}. Keep the same visual style ({style_text}), centered square portrait, clean matching background, no text or watermarks."
    )
}

fn scrub_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_owned();
    }
    text.replace(secret, "[REDACTED]")
}

fn openai_endpoint(base_url: &str, leaf: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1") || trimmed.contains("/v1/") {
        format!("{trimmed}/{leaf}")
    } else {
        format!("{trimmed}/v1/{leaf}")
    }
}

fn detect_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"RIFF") && bytes.len() >= 12 && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else {
        "image/png"
    }
}

fn decode_data_uri(uri: &str) -> Result<(String, Vec<u8>), String> {
    let rest = uri
        .strip_prefix("data:")
        .ok_or_else(|| "not a data URI".to_owned())?;
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| "malformed data URI".to_owned())?;
    let mime = meta
        .split(';')
        .next()
        .unwrap_or("image/png")
        .trim()
        .to_owned();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|e| format!("invalid base64 image payload: {e}"))?;
    Ok((mime, bytes))
}

async fn download_image_url(
    client: &reqwest::Client,
    url: &str,
) -> Result<(String, Vec<u8>), String> {
    if url.starts_with("data:") {
        return decode_data_uri(url);
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("image result URL must use http:// or https://".to_owned());
    }
    let resp = client
        .get(url)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("download generated image: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "download generated image failed with HTTP {}",
            resp.status().as_u16()
        ));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("read generated image bytes: {e}"))?;
    if (bytes.len() as u64) > MAX_AVATAR_IMAGE_BYTES {
        return Err("generated image exceeds 10 MiB limit".to_owned());
    }
    let raw = bytes.to_vec();
    let detected = detect_image_mime(&raw);
    let mime = content_type
        .as_deref()
        .and_then(|ct| classify_avatar_mime(ct).map(|_| ct.split(';').next().unwrap_or(detected)))
        .unwrap_or(detected)
        .to_owned();
    Ok((mime, raw))
}

fn build_multipart_image_edit(
    boundary: &str,
    model: &str,
    prompt: &str,
    ref_mime: &str,
    ref_bytes: &[u8],
) -> Vec<u8> {
    let ext = classify_avatar_mime(ref_mime)
        .map(|(e, _)| e)
        .unwrap_or("png");
    let mut body = Vec::with_capacity(ref_bytes.len() + prompt.len() + 512);
    let fields = [
        ("model", model),
        ("prompt", prompt),
        ("n", "1"),
        ("size", "1024x1024"),
    ];
    for (k, v) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"image\"; filename=\"reference.{ext}\"\r\nContent-Type: {ref_mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(ref_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

async fn call_openai_image(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    reference: Option<(&str, &[u8])>,
) -> Result<(String, Vec<u8>), String> {
    let resp = if let Some((ref_mime, ref_bytes)) = reference {
        let url = openai_endpoint(base_url, "images/edits");
        let boundary = format!("zycode-avatar-{}", now_ms());
        let body = build_multipart_image_edit(&boundary, model, prompt, ref_mime, ref_bytes);
        client
            .post(&url)
            .bearer_auth(api_key)
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .timeout(REQUEST_TIMEOUT)
            .body(body)
            .send()
            .await
            .map_err(|e| scrub_secret(&format!("OpenAI image edit request failed: {e}"), api_key))?
    } else {
        let url = openai_endpoint(base_url, "images/generations");
        let include_response_format = model.to_ascii_lowercase().starts_with("dall-e");
        let mut payload = json!({
            "model": model,
            "prompt": prompt,
            "n": 1,
            "size": "1024x1024",
        });
        if include_response_format {
            payload["response_format"] = json!("b64_json");
        }
        client
            .post(&url)
            .bearer_auth(api_key)
            .timeout(REQUEST_TIMEOUT)
            .json(&payload)
            .send()
            .await
            .map_err(|e| scrub_secret(&format!("OpenAI image request failed: {e}"), api_key))?
    };

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| scrub_secret(&format!("read OpenAI image response: {e}"), api_key))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(320).collect();
        return Err(scrub_secret(
            &format!("image API returned HTTP {}: {snippet}", status.as_u16()),
            api_key,
        ));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| format!("parse OpenAI image response JSON: {e}"))?;
    let first = parsed
        .get("data")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .ok_or_else(|| "OpenAI image response contained no data items".to_owned())?;

    if let Some(b64) = first.get("b64_json").and_then(Value::as_str) {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| format!("decode OpenAI b64_json: {e}"))?;
        let mime = detect_image_mime(&bytes).to_owned();
        return Ok((mime, bytes));
    }
    if let Some(image_url) = first.get("url").and_then(Value::as_str) {
        return download_image_url(client, image_url).await;
    }
    Err("OpenAI image response contained neither b64_json nor url".to_owned())
}

async fn call_gemini_image(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    reference: Option<(&str, &[u8])>,
) -> Result<(String, Vec<u8>), String> {
    let base = base_url.trim().trim_end_matches('/');
    let clean_model = model.trim().trim_start_matches("models/");
    let url = if base.ends_with("/v1beta") {
        format!("{base}/models/{clean_model}:generateContent")
    } else {
        format!("{base}/v1beta/models/{clean_model}:generateContent")
    };

    let mut parts = Vec::new();
    if let Some((ref_mime, ref_bytes)) = reference {
        parts.push(json!({
            "inlineData": {
                "mimeType": ref_mime,
                "data": encode_base64(ref_bytes),
            }
        }));
    }
    parts.push(json!({ "text": prompt }));

    let payload = json!({
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": {
            "responseModalities": ["TEXT", "IMAGE"],
        }
    });

    let resp = client
        .post(&url)
        .header("x-goog-api-key", api_key)
        .timeout(REQUEST_TIMEOUT)
        .json(&payload)
        .send()
        .await
        .map_err(|e| scrub_secret(&format!("Gemini image request failed: {e}"), api_key))?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| scrub_secret(&format!("read Gemini image response: {e}"), api_key))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(320).collect();
        return Err(scrub_secret(
            &format!(
                "Gemini image API returned HTTP {}: {snippet}",
                status.as_u16()
            ),
            api_key,
        ));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| format!("parse Gemini image response JSON: {e}"))?;
    let parts = parsed
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .ok_or_else(|| "Gemini response contained no candidate parts".to_owned())?;

    for part in parts {
        let inline = part.get("inlineData").or_else(|| part.get("inline_data"));
        if let Some(inline_obj) = inline
            && let Some(data) = inline_obj.get("data").and_then(Value::as_str)
        {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data.trim())
                .map_err(|e| format!("decode Gemini inlineData: {e}"))?;
            let mime = inline_obj
                .get("mimeType")
                .or_else(|| inline_obj.get("mime_type"))
                .and_then(Value::as_str)
                .filter(|m| classify_avatar_mime(m).is_some())
                .unwrap_or_else(|| detect_image_mime(&bytes))
                .to_owned();
            return Ok((mime, bytes));
        }
    }
    Err("Gemini response did not return an image part".to_owned())
}

async fn call_dashscope_image(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    reference: Option<(&str, &[u8])>,
) -> Result<(String, Vec<u8>), String> {
    let base = base_url.trim().trim_end_matches('/');
    let url = if base.ends_with("/multimodal-generation/generation") {
        base.to_owned()
    } else {
        format!("{base}/api/v1/services/aigc/multimodal-generation/generation")
    };

    let mut content = Vec::new();
    if let Some((ref_mime, ref_bytes)) = reference {
        content.push(json!({
            "image": format!("data:{ref_mime};base64,{}", encode_base64(ref_bytes)),
        }));
    }
    content.push(json!({ "text": prompt }));

    let payload = json!({
        "model": model,
        "input": {
            "messages": [{
                "role": "user",
                "content": content,
            }]
        },
        "parameters": {
            "n": 1,
            "size": "1024*1024",
            "watermark": false,
        }
    });

    let resp = client
        .post(&url)
        .bearer_auth(api_key)
        .timeout(REQUEST_TIMEOUT)
        .json(&payload)
        .send()
        .await
        .map_err(|e| scrub_secret(&format!("DashScope image request failed: {e}"), api_key))?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| scrub_secret(&format!("read DashScope image response: {e}"), api_key))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(320).collect();
        return Err(scrub_secret(
            &format!("DashScope API returned HTTP {}: {snippet}", status.as_u16()),
            api_key,
        ));
    }
    let parsed: Value =
        serde_json::from_str(&text).map_err(|e| format!("parse DashScope response JSON: {e}"))?;
    let items = parsed
        .pointer("/output/choices/0/message/content")
        .and_then(Value::as_array)
        .ok_or_else(|| "DashScope response contained no content items".to_owned())?;

    for item in items {
        if let Some(image_val) = item.get("image").and_then(Value::as_str) {
            return download_image_url(client, image_val).await;
        }
    }
    Err("DashScope response contained no image URL or data".to_owned())
}

async fn call_provider_image(
    client: &reqwest::Client,
    provider: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    reference: Option<(&str, &[u8])>,
) -> Result<(String, Vec<u8>), String> {
    let (mime, bytes) = match provider {
        "gemini" => call_gemini_image(client, base_url, api_key, model, prompt, reference).await?,
        "dashscope" => {
            call_dashscope_image(client, base_url, api_key, model, prompt, reference).await?
        }
        _ => call_openai_image(client, base_url, api_key, model, prompt, reference).await?,
    };
    validate_media_magic_bytes(&mime, &bytes)?;
    Ok((mime, bytes))
}

fn load_reference_image(
    home_dir: &Path,
    reference_image_path: Option<&str>,
    reference_face_id: Option<&str>,
) -> Result<Option<(String, Vec<u8>)>, String> {
    if let Some(raw_path) = reference_image_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let p = PathBuf::from(raw_path);
        let meta =
            std::fs::metadata(&p).map_err(|e| format!("cannot stat reference image: {e}"))?;
        if meta.len() > MAX_AVATAR_IMAGE_BYTES {
            return Err("reference image exceeds 10 MiB limit".to_owned());
        }
        let bytes = std::fs::read(&p).map_err(|e| format!("cannot read reference image: {e}"))?;
        let mime = detect_image_mime(&bytes).to_owned();
        validate_media_magic_bytes(&mime, &bytes)?;
        return Ok(Some((mime, bytes)));
    }
    if let Some(face_id) = reference_face_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some((path, _, asset)) =
            resolve_avatar_asset_path(home_dir, face_id, AvatarMood::Idle)?
        && asset.media_kind == zycode_protocol::AvatarMediaKind::Image
    {
        let bytes =
            std::fs::read(&path).map_err(|e| format!("cannot read avatar idle image: {e}"))?;
        return Ok(Some((asset.mime_type, bytes)));
    }
    Ok(None)
}

fn cleanup_stale_staging(home_dir: &Path) {
    let root = avatars_staging_dir(home_dir);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata()
            && let Ok(modified) = meta.modified()
            && let Ok(age) = now.duration_since(modified)
            && age.as_secs() > STAGING_MAX_AGE_SECS
        {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Generate up to 4 candidate portraits via the user's BYOK image provider and stage them locally.
pub async fn generate_avatar_candidates(
    home_dir: &Path,
    req: GenerateCandidatesRequest,
) -> Result<CandidateBatchResult, String> {
    let description = req.description.trim().to_owned();
    if description.is_empty() {
        return Err("avatar description cannot be empty".to_owned());
    }
    let style = req
        .style
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("plush-3d")
        .to_owned();
    let count = req.count.unwrap_or(4).clamp(1, 4) as usize;

    let cfg = inspect_avatar_config(home_dir);
    let resolved = resolve_effective_provider(home_dir, &cfg, req.provider_override.as_ref());
    let Some(api_key) = resolved.api_key else {
        return Err(resolved
            .summary
            .reason
            .unwrap_or_else(|| "Image provider API key is not configured.".to_owned()));
    };

    let reference = load_reference_image(
        home_dir,
        req.reference_image_path.as_deref(),
        req.reference_face_id.as_deref(),
    )?;

    cleanup_stale_staging(home_dir);
    let batch_id = generate_face_id("batch");
    let stage_dir = avatars_staging_dir(home_dir).join(&batch_id);
    std::fs::create_dir_all(&stage_dir).map_err(|e| format!("create staging directory: {e}"))?;

    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| format!("build HTTP client: {e}"))?;

    type GeneratedImageResult = Result<(String, Vec<u8>), String>;
    type CandidateTaskOutcome = (usize, &'static str, GeneratedImageResult);

    let mut set: JoinSet<CandidateTaskOutcome> = JoinSet::new();
    for (idx, (label, hint)) in VARIATION_HINTS.iter().take(count).enumerate() {
        let client_c = client.clone();
        let provider = resolved.summary.provider.clone();
        let base_url = resolved.summary.base_url.clone();
        let model = resolved.summary.model.clone();
        let key = api_key.clone();
        let prompt = build_candidate_prompt(&description, &style, hint, req.edit_mode);
        let ref_clone = reference.clone();
        set.spawn(async move {
            let ref_arg = ref_clone.as_ref().map(|(m, b)| (m.as_str(), b.as_slice()));
            let out = call_provider_image(
                &client_c, &provider, &base_url, &key, &model, &prompt, ref_arg,
            )
            .await;
            (idx, *label, out)
        });
    }

    let mut raw_results: Vec<CandidateTaskOutcome> = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(item) => raw_results.push(item),
            Err(e) => raw_results.push((99, "Error", Err(format!("worker panicked: {e}")))),
        }
    }
    raw_results.sort_by_key(|(idx, _, _)| *idx);

    let mut candidates = Vec::new();
    let mut warnings = Vec::new();
    for (idx, label, res) in raw_results {
        match res {
            Ok((mime, bytes)) => {
                let ext = classify_avatar_mime(&mime).map(|(e, _)| e).unwrap_or("png");
                let file_name = format!("cand-{idx}.{ext}");
                let dest = stage_dir.join(&file_name);
                if let Err(e) = std::fs::write(&dest, &bytes) {
                    warnings.push(format!("Candidate {}: write failed ({e})", idx + 1));
                    continue;
                }
                let data_uri = format!("data:{mime};base64,{}", encode_base64(&bytes));
                candidates.push(AvatarCandidate {
                    index: idx,
                    variation_label: label.to_owned(),
                    mime_type: mime,
                    file_name,
                    data_uri,
                });
            }
            Err(err) => {
                warnings.push(format!("Candidate {} ({label}): {err}", idx + 1));
            }
        }
    }

    if candidates.is_empty() {
        let _ = std::fs::remove_dir_all(&stage_dir);
        let detail = warnings
            .first()
            .cloned()
            .unwrap_or_else(|| "no candidates returned".to_owned());
        return Err(detail);
    }

    Ok(CandidateBatchResult {
        batch_id,
        provider: resolved.summary.provider,
        model: resolved.summary.model,
        description,
        style,
        candidates,
        warnings,
    })
}

/// Adopt one staged candidate into a persisted custom face (`<home>/avatars/<face_id>/idle.<ext>`).
pub fn adopt_avatar_candidate(
    home_dir: &Path,
    req: AdoptCandidateRequest,
) -> Result<AvatarFaceManifest, String> {
    let batch_id = validate_face_id(&req.batch_id)?;
    let stage_dir = avatars_staging_dir(home_dir).join(&batch_id);
    if !stage_dir.is_dir() {
        return Err("candidate batch has expired or does not exist".to_owned());
    }

    let mut found: Option<(PathBuf, &'static str)> = None;
    for (ext, mime) in [
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("webp", "image/webp"),
        ("gif", "image/gif"),
    ] {
        let candidate = stage_dir.join(format!("cand-{}.{ext}", req.candidate_index));
        if candidate.is_file() {
            found = Some((candidate, mime));
            break;
        }
    }
    let Some((src_path, mime)) = found else {
        return Err(format!(
            "candidate index {} not found in batch",
            req.candidate_index
        ));
    };

    let bytes = std::fs::read(&src_path).map_err(|e| format!("read staged candidate: {e}"))?;
    let face_id = generate_face_id("face");
    let asset = write_avatar_mood_bytes(home_dir, &face_id, AvatarMood::Idle, mime, &bytes)?;

    let cfg = inspect_avatar_config(home_dir);
    let fallback_name = if cfg.name.trim().is_empty() {
        DEFAULT_AVATAR_NAME.to_owned()
    } else {
        cfg.name.clone()
    };
    let name: String = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&fallback_name)
        .chars()
        .take(MAX_AVATAR_NAME_CHARS)
        .collect();

    let mut moods = BTreeMap::new();
    moods.insert(AvatarMood::Idle.as_str().to_owned(), asset);

    let manifest = AvatarFaceManifest {
        id: face_id.clone(),
        name,
        description: req.description.trim().to_owned(),
        style: if req.style.trim().is_empty() {
            "plush-3d".to_owned()
        } else {
            req.style.trim().to_owned()
        },
        source: "generated".to_owned(),
        created_at_ms: now_ms(),
        provider: req.provider.filter(|s| !s.trim().is_empty()),
        model: req.model.filter(|s| !s.trim().is_empty()),
        moods,
    };
    let saved = save_avatar_face_manifest(home_dir, &manifest)?;

    if req.activate.unwrap_or(true) {
        let mut next_cfg = cfg;
        next_cfg.active_id = face_id;
        save_avatar_config(home_dir, &next_cfg)?;
    }

    let _ = std::fs::remove_dir_all(&stage_dir);
    Ok(saved)
}

/// Generate reference-edited mood poses (`thinking`, `working`, `waiting_approval`, `done`, `error`)
/// from an existing custom face's `idle` image.
pub async fn generate_avatar_mood_poses(
    home_dir: &Path,
    req: GenerateMoodPosesRequest,
) -> Result<MoodPoseGenerationResult, String> {
    let face_id = validate_face_id(&req.face_id)?;
    let mut manifest = load_avatar_face(home_dir, &face_id)?
        .ok_or_else(|| format!("avatar face '{face_id}' not found"))?;

    let (idle_path, _, idle_asset) =
        resolve_avatar_asset_path(home_dir, &face_id, AvatarMood::Idle)?
            .ok_or_else(|| format!("avatar face '{face_id}' has no idle image to edit from"))?;
    if idle_asset.media_kind != zycode_protocol::AvatarMediaKind::Image {
        return Err("mood pose synthesis requires a static idle image as reference".to_owned());
    }
    let ref_bytes =
        std::fs::read(&idle_path).map_err(|e| format!("read idle reference image: {e}"))?;
    let ref_mime = idle_asset.mime_type.clone();

    let cfg = inspect_avatar_config(home_dir);
    let resolved = resolve_effective_provider(home_dir, &cfg, req.provider_override.as_ref());
    let Some(api_key) = resolved.api_key else {
        return Err(resolved
            .summary
            .reason
            .unwrap_or_else(|| "Image provider API key is not configured.".to_owned()));
    };

    let target_moods: Vec<AvatarMood> = req.moods.unwrap_or_else(|| {
        vec![
            AvatarMood::Thinking,
            AvatarMood::Working,
            AvatarMood::WaitingApproval,
            AvatarMood::Done,
            AvatarMood::Error,
        ]
    });

    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| format!("build HTTP client: {e}"))?;

    type MoodPoseTaskOutcome = (AvatarMood, Result<(String, Vec<u8>), String>);
    let mut set: JoinSet<MoodPoseTaskOutcome> = JoinSet::new();
    for mood in target_moods {
        let client_c = client.clone();
        let provider = resolved.summary.provider.clone();
        let base_url = resolved.summary.base_url.clone();
        let model = resolved.summary.model.clone();
        let key = api_key.clone();
        let prompt = mood_pose_prompt(mood, &manifest.description, &manifest.style);
        let bytes_c = ref_bytes.clone();
        let mime_c = ref_mime.clone();
        set.spawn(async move {
            let out = call_provider_image(
                &client_c,
                &provider,
                &base_url,
                &key,
                &model,
                &prompt,
                Some((mime_c.as_str(), bytes_c.as_slice())),
            )
            .await;
            (mood, out)
        });
    }

    let mut generated_moods = Vec::new();
    let mut failed_moods = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((mood, Ok((mime, bytes)))) => {
                match write_avatar_mood_bytes(home_dir, &face_id, mood, &mime, &bytes) {
                    Ok(asset) => {
                        manifest.moods.insert(mood.as_str().to_owned(), asset);
                        generated_moods.push(mood);
                    }
                    Err(e) => failed_moods.push(FailedMoodPose { mood, error: e }),
                }
            }
            Ok((mood, Err(err))) => failed_moods.push(FailedMoodPose { mood, error: err }),
            Err(e) => failed_moods.push(FailedMoodPose {
                mood: AvatarMood::Working,
                error: format!("worker panicked: {e}"),
            }),
        }
    }

    generated_moods.sort();
    failed_moods.sort_by_key(|f| f.mood);
    let saved = save_avatar_face_manifest(home_dir, &manifest)?;
    Ok(MoodPoseGenerationResult {
        manifest: saved,
        generated_moods,
        failed_moods,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sample_png() -> Vec<u8> {
        vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89,
        ]
    }

    /// Spawn a real local HTTP server that answers `expected_requests` requests with a scripted handler.
    async fn spawn_mock_http<F>(expected_requests: usize, handler: F) -> String
    where
        F: Fn(String) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = std::sync::Arc::new(handler);
        tokio::spawn(async move {
            for _ in 0..expected_requests {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let handler_c = handler.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    while let Ok(n) = stream.read(&mut tmp).await {
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            for line in head.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.trim().eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let req_text = String::from_utf8_lossy(&buf).into_owned();
                    let (status, body) = handler_c(req_text);
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn openai_generate_adopt_and_pose_edit_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        zycode_protocol::set_local_env_key(home, "TEST_OPENAI_IMG_KEY", "sk-test-secret-999")
            .unwrap();

        let png_b64 = encode_base64(&sample_png());
        let png_b64_c = png_b64.clone();
        // 4 generation requests + 2 pose edit requests = 6 requests total.
        let base_url = spawn_mock_http(6, move |raw_req| {
            let first_line = raw_req.lines().next().unwrap_or("");
            assert!(
                raw_req.contains("Authorization: Bearer sk-test-secret-999")
                    || raw_req.contains("authorization: Bearer sk-test-secret-999"),
                "expected bearer auth header in:\n{raw_req}"
            );
            if first_line.starts_with("POST /v1/images/generations ") {
                (
                    200,
                    json!({ "data": [{ "b64_json": png_b64_c }] }).to_string(),
                )
            } else if first_line.starts_with("POST /v1/images/edits ") {
                assert!(raw_req.contains("multipart/form-data; boundary="));
                assert!(raw_req.contains("name=\"image\""));
                (
                    200,
                    json!({ "data": [{ "b64_json": png_b64_c }] }).to_string(),
                )
            } else {
                (404, format!(r#"{{"error":"unexpected {first_line}"}}"#))
            }
        })
        .await;

        save_avatar_config(
            home,
            &AvatarConfig {
                image_provider: Some("openai".to_owned()),
                image_model: Some("gpt-image-1".to_owned()),
                image_base_url: Some(base_url),
                image_api_key_env: Some("TEST_OPENAI_IMG_KEY".to_owned()),
                ..AvatarConfig::default()
            },
        )
        .unwrap();

        let resolved = resolve_image_provider(home, None);
        assert!(resolved.configured);
        assert_eq!(resolved.provider, "openai");

        let batch = generate_avatar_candidates(
            home,
            GenerateCandidatesRequest {
                description: "orange cat wearing round glasses".to_owned(),
                style: Some("plush-3d".to_owned()),
                count: Some(4),
                ..Default::default()
            },
        )
        .await
        .expect("generate 4 candidates");
        assert_eq!(batch.candidates.len(), 4);
        assert!(
            batch.candidates[0]
                .data_uri
                .starts_with("data:image/png;base64,")
        );

        let adopted = adopt_avatar_candidate(
            home,
            AdoptCandidateRequest {
                batch_id: batch.batch_id,
                candidate_index: 1,
                name: Some("Mikan".to_owned()),
                description: batch.description,
                style: batch.style,
                provider: Some(batch.provider),
                model: Some(batch.model),
                activate: Some(true),
            },
        )
        .expect("adopt candidate 1");
        assert_eq!(adopted.name, "Mikan");
        assert!(adopted.moods.contains_key("idle"));
        assert_eq!(inspect_avatar_config(home).active_id, adopted.id);

        let poses = generate_avatar_mood_poses(
            home,
            GenerateMoodPosesRequest {
                face_id: adopted.id.clone(),
                moods: Some(vec![AvatarMood::Working, AvatarMood::WaitingApproval]),
                provider_override: None,
            },
        )
        .await
        .expect("generate mood poses");
        assert_eq!(
            poses.generated_moods,
            vec![AvatarMood::Working, AvatarMood::WaitingApproval]
        );
        assert!(poses.failed_moods.is_empty());
        assert!(poses.manifest.moods.contains_key("working"));
        assert!(poses.manifest.moods.contains_key("waiting_approval"));
    }

    #[tokio::test]
    async fn gemini_and_dashscope_wire_formats_and_secret_redaction() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        zycode_protocol::set_local_env_key(home, "TEST_GEM_KEY", "gem-secret-xyz").unwrap();
        zycode_protocol::set_local_env_key(home, "TEST_DS_KEY", "ds-secret-abc").unwrap();

        let png_b64 = encode_base64(&sample_png());
        let gem_png = png_b64.clone();
        let gem_url = spawn_mock_http(1, move |raw_req| {
            assert!(
                raw_req.contains("x-goog-api-key: gem-secret-xyz"),
                "missing Gemini header"
            );
            assert!(raw_req.contains("/v1beta/models/gemini-2.5-flash-image:generateContent"));
            (
                200,
                json!({
                    "candidates": [{
                        "content": {
                            "parts": [{
                                "inlineData": {
                                    "mimeType": "image/png",
                                    "data": gem_png
                                }
                            }]
                        }
                    }]
                })
                .to_string(),
            )
        })
        .await;

        let gem_batch = generate_avatar_candidates(
            home,
            GenerateCandidatesRequest {
                description: "mint botanical sprout".to_owned(),
                count: Some(1),
                provider_override: Some(ImageProviderOverride {
                    image_provider: Some("gemini".to_owned()),
                    image_model: Some("gemini-2.5-flash-image".to_owned()),
                    image_base_url: Some(gem_url),
                    image_api_key_env: Some("TEST_GEM_KEY".to_owned()),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("gemini generate");
        assert_eq!(gem_batch.candidates.len(), 1);

        let ds_data_uri = format!("data:image/png;base64,{png_b64}");
        let ds_url = spawn_mock_http(2, move |raw_req| {
            if raw_req.contains("trigger-error") {
                return (401, r#"{"message":"bad key ds-secret-abc"}"#.to_owned());
            }
            assert!(raw_req.contains("/api/v1/services/aigc/multimodal-generation/generation"));
            (
                200,
                json!({
                    "output": {
                        "choices": [{
                            "message": {
                                "content": [{ "image": ds_data_uri }]
                            }
                        }]
                    }
                })
                .to_string(),
            )
        })
        .await;

        let ds_batch = generate_avatar_candidates(
            home,
            GenerateCandidatesRequest {
                description: "studio dragon".to_owned(),
                count: Some(1),
                provider_override: Some(ImageProviderOverride {
                    image_provider: Some("dashscope".to_owned()),
                    image_model: Some("qwen-image-plus".to_owned()),
                    image_base_url: Some(ds_url.clone()),
                    image_api_key_env: Some("TEST_DS_KEY".to_owned()),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("dashscope generate");
        assert_eq!(ds_batch.candidates.len(), 1);

        // Verify error message scrubs raw secret token.
        let err = generate_avatar_candidates(
            home,
            GenerateCandidatesRequest {
                description: "trigger-error".to_owned(),
                count: Some(1),
                provider_override: Some(ImageProviderOverride {
                    image_provider: Some("dashscope".to_owned()),
                    image_model: Some("qwen-image-plus".to_owned()),
                    image_base_url: Some(ds_url),
                    image_api_key_env: Some("TEST_DS_KEY".to_owned()),
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(
            !err.contains("ds-secret-abc"),
            "secret leaked in error: {err}"
        );
        assert!(
            err.contains("[REDACTED]"),
            "expected redaction marker: {err}"
        );
    }
}
