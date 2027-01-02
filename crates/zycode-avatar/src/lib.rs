//! Short looping clips of the companion, made by Google from a picture of the user.
//!
//! Each request costs the user money and sends their picture to a provider. So nothing here runs by
//! itself: the desktop app calls [`generate_clip`] once for each press of the user, with the key
//! that the user gave or allowed for this. There is no retry, because a request that failed late
//! can be charged too. Design: `docs/specs/2027-01-02-agent-avatar-clips.md`.

mod google;
mod key;
mod picture;

use std::path::Path;

pub use google::{CLIP_SECONDS, ClipQuality, MODEL, PROVIDER};
pub use key::{CHAT_KEY_ENV, ClipKeyState, KeyChoice, OWN_KEY_ENV, choose_key, key_state};
use zycode_protocol::{
    AvatarFaceManifest, AvatarMood, avatar_still_for_mood, load_avatar_face, replace_mood_media,
};

/// Why there is no clip. [`ClipError::code`] is what the app translates; the detail is for a reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipError {
    code: &'static str,
    detail: String,
}

impl ClipError {
    pub(crate) fn new(code: &'static str, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self { code, detail }
    }

    /// One of `no_key`, `no_picture`, `picture`, `key_rejected`, `payment`, `quota`, `blocked`,
    /// `provider`, `no_clip`, `network`, `timeout`, `save`.
    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl std::fmt::Display for ClipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for ClipError {}

/// Make one clip of `mood` and save it in the avatar. **One paid request.**
///
/// The picture of the mood stays beside the clip. Without one, the picture of `idle` is the start.
pub async fn generate_clip(
    home: &Path,
    face_id: &str,
    mood: AvatarMood,
    quality: ClipQuality,
) -> Result<AvatarFaceManifest, ClipError> {
    generate_clip_at(google::ENDPOINT, home, face_id, mood, quality).await
}

async fn generate_clip_at(
    endpoint: &str,
    home: &Path,
    face_id: &str,
    mood: AvatarMood,
    quality: ClipQuality,
) -> Result<AvatarFaceManifest, ClipError> {
    // The key store and the decoder can take a while, so they do not run on a thread of the runtime.
    let prepared = {
        let (home, face_id) = (home.to_owned(), face_id.to_owned());
        tokio::task::spawn_blocking(move || {
            let key = key::chosen_key(&home)
                .ok_or_else(|| ClipError::new("no_key", "no key is set for clips"))?;
            let (path, _) = avatar_still_for_mood(&home, &face_id, mood)
                .map_err(|e| ClipError::new("no_picture", e))?
                .ok_or_else(|| ClipError::new("no_picture", "the avatar has no still picture"))?;
            Ok::<_, ClipError>((key, picture::prepare(&path)?))
        })
        .await
        .map_err(|e| ClipError::new("picture", e.to_string()))?
    };
    let (key, picture) = prepared?;
    let clip = google::request_clip(endpoint, &key, &picture, mood, quality).await?;

    // Read again: the request took a while, and the user can have changed the avatar.
    let mut manifest = load_avatar_face(home, face_id)
        .map_err(|e| ClipError::new("save", e))?
        .ok_or_else(|| ClipError::new("save", "the avatar does not exist any more"))?;
    replace_mood_media(home, &mut manifest, mood, "video/mp4", &clip)
        .map_err(|e| ClipError::new("save", e))?;
    Ok(manifest)
}

#[cfg(test)]
mod tests;
