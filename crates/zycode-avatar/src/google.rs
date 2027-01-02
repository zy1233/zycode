//! One request to the Interactions API of Google (`gemini-omni-1.2-flash`, image to video).

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::{HeaderValue, RETRY_AFTER};
use reqwest::{Client, StatusCode, redirect};
use serde::Serialize;
use serde_json::{Value, json};
use zycode_protocol::{AvatarMood, MAX_AVATAR_VIDEO_BYTES, validate_media_magic_bytes};

use crate::ClipError;

pub const PROVIDER: &str = "Google";
pub const MODEL: &str = "gemini-omni-1.2-flash";
/// The shortest clip that the model makes between a first and a last picture.
pub const CLIP_SECONDS: u32 = 3;

pub(crate) const ENDPOINT: &str = "https://generativelanguage.googleapis.com/v1beta/interactions";
/// Google answers only when the clip is ready: minutes at a busy time.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_ERROR_CHARS: usize = 300;

/// The size of the clip, with what one costs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ClipQuality {
    /// What the API calls it.
    pub id: &'static str,
    /// The list price of Google in US dollars for [`CLIP_SECONDS`], read on 2027-01-02. Google
    /// decides what it charges.
    pub usd: f64,
}

impl ClipQuality {
    /// The first one is the default. A portrait is small, so the larger sizes are not here.
    pub const ALL: [Self; 2] = [
        Self {
            id: "360p",
            usd: 0.07,
        },
        Self {
            id: "720p",
            usd: 0.21,
        },
    ];

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|quality| quality.id == id)
    }
}

/// What the character does. The text is fixed: nothing of a chat goes to the provider.
fn prompt(mood: AvatarMood) -> String {
    let action = match mood {
        AvatarMood::Idle => "It breathes calmly, blinks once and looks around a little.",
        AvatarMood::Thinking => "It tilts its head, looks up and thinks.",
        AvatarMood::Working => "It looks down at its work, focused, and nods in a quick rhythm.",
        AvatarMood::WaitingApproval => "It looks at the viewer, raises its brows and waits.",
        AvatarMood::Done => "It smiles, closes its eyes for a moment and nods with joy.",
        AvatarMood::Error => "It looks worried, lowers its head a little and shakes it slowly.",
    };
    format!(
        "A short loop of the character in the picture. {action} Keep the same character, colors, \
         drawing style and background. The character stays in the center of the frame. The camera \
         does not move. No cuts, no text, no new objects, no speech."
    )
}

fn body(picture: &[u8], mood: AvatarMood, quality: ClipQuality) -> Value {
    let frame = json!({
        "type": "image",
        "data": STANDARD.encode(picture),
        "mime_type": "image/jpeg",
    });
    json!({
        "model": MODEL,
        // The same picture is the first and the last one, so the clip has no jump when it repeats.
        "input": [frame, frame, {"type": "text", "text": prompt(mood)}],
        "response_format": {
            "type": "video",
            "duration": format!("{CLIP_SECONDS}s"),
            "resolution": quality.id,
            "aspect_ratio": "16:9",
            "delivery": "inline",
        },
        "generation_config": {"video_config": {"task": "image_to_video"}},
        "background": false,
        "stream": false,
        // Google keeps no state of the request.
        "store": false,
    })
}

/// The text of Google for a reader: short, on one line, and without the key.
fn readable(text: &str, key: &str) -> String {
    let text = text.replace(key, "[key]");
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(MAX_ERROR_CHARS).collect()
}

fn http_error(status: StatusCode, retry_after: Option<&str>, raw: &[u8], key: &str) -> ClipError {
    let error = serde_json::from_slice::<Value>(raw)
        .ok()
        .and_then(|body| body.get("error").cloned())
        .unwrap_or_default();
    let name = error.get("code").and_then(Value::as_str).unwrap_or("");
    let message = error.get("message").and_then(Value::as_str).unwrap_or("");
    let code = match (name, status.as_u16()) {
        ("safety" | "jailbreak" | "prohibited_content" | "blocklist", _) => "blocked",
        ("authentication" | "permission_denied", _) | (_, 401 | 403) => "key_rejected",
        // The older form of the answer to a wrong key.
        (_, 400) if message.to_ascii_lowercase().contains("api key") => "key_rejected",
        ("payment_required" | "failed_precondition", _) | (_, 402) => "payment",
        (_, 429) => "quota",
        (_, 504) => "timeout",
        _ => "provider",
    };
    let mut detail = format!("HTTP {}", status.as_u16());
    if !name.is_empty() {
        detail = format!("{detail} {}", readable(name, key));
    }
    if !message.is_empty() {
        detail = format!("{detail}: {}", readable(message, key));
    }
    if let Some(seconds) = retry_after.and_then(|raw| raw.parse::<u32>().ok()) {
        detail = format!("{detail} (again after {seconds} s)");
    }
    ClipError::new(code, detail)
}

fn network_error(error: reqwest::Error) -> ClipError {
    let code = if error.is_timeout() {
        "timeout"
    } else {
        "network"
    };
    ClipError::new(code, error.without_url().to_string())
}

/// The clip in the answer: the last `video` of a step `model_output`.
fn clip_of(answer: &Value, key: &str) -> Result<Vec<u8>, ClipError> {
    let steps = answer.get("steps").and_then(Value::as_array);
    let outputs = steps
        .into_iter()
        .flatten()
        .filter(|step| step["type"] == "model_output")
        .filter_map(|step| step["content"].as_array())
        .flatten();
    let (mut clip, mut text) = (None, "");
    for part in outputs {
        match part["type"].as_str() {
            Some("video") => clip = part["data"].as_str().or(clip),
            Some("text") => text = part["text"].as_str().unwrap_or(text),
            _ => {}
        }
    }
    let Some(data) = clip else {
        let status = answer["status"].as_str().unwrap_or("no status");
        let detail = format!("the answer ({status}) has no clip. {text}");
        return Err(ClipError::new("no_clip", readable(&detail, key)));
    };
    let bytes = STANDARD
        .decode(data)
        .map_err(|e| ClipError::new("no_clip", e.to_string()))?;
    validate_media_magic_bytes("video/mp4", &bytes).map_err(|e| ClipError::new("no_clip", e))?;
    Ok(bytes)
}

pub(crate) async fn request_clip(
    endpoint: &str,
    key: &str,
    picture: &[u8],
    mood: AvatarMood,
    quality: ClipQuality,
) -> Result<Vec<u8>, ClipError> {
    let mut secret = HeaderValue::from_str(key)
        .map_err(|_| ClipError::new("key_rejected", "the key has characters that no key has"))?;
    secret.set_sensitive(true);
    let client = Client::builder()
        // The key goes to this address only.
        .redirect(redirect::Policy::none())
        .connect_timeout(Duration::from_secs(20))
        .timeout(TIMEOUT)
        .build()
        .map_err(network_error)?;
    let mut response = client
        .post(endpoint)
        .header("x-goog-api-key", secret)
        .json(&body(picture, mood, quality))
        .send()
        .await
        .map_err(network_error)?;

    // Base64 makes the clip a third larger.
    let limit = usize::try_from(MAX_AVATAR_VIDEO_BYTES / 2 * 3).unwrap_or(usize::MAX);
    let mut raw = Vec::new();
    while let Some(part) = response.chunk().await.map_err(network_error)? {
        if raw.len() + part.len() > limit {
            return Err(ClipError::new("no_clip", "the answer is too large"));
        }
        raw.extend_from_slice(&part);
    }
    if !response.status().is_success() {
        let retry_after = response.headers().get(RETRY_AFTER);
        let retry_after = retry_after.and_then(|value| value.to_str().ok());
        return Err(http_error(response.status(), retry_after, &raw, key));
    }
    let answer: Value = serde_json::from_slice(&raw)
        .map_err(|e| ClipError::new("no_clip", format!("the answer is no JSON: {e}")))?;
    clip_of(&answer, key)
}
