//! The key that pays for a clip. It goes from the key store into the request and to no other place.

use std::path::Path;

use serde::Serialize;
use zycode_protocol::keychain::{
    delete_secret, load_secrets_for_env_names, secret_status, set_secret,
};
use zycode_protocol::{AvatarConfigPatch, inspect_avatar_config, update_avatar_config};

/// The name of a key that the user typed for clips only.
pub const OWN_KEY_ENV: &str = "ZYCODE_AVATAR_GEMINI_API_KEY";
/// The name of the key of the chat model. It pays for clips only when the user allowed that.
pub const CHAT_KEY_ENV: &str = "GEMINI_API_KEY";

/// What the user chose, as `clip_key` in `[avatar]` has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyChoice {
    Own,
    Chat,
}

impl KeyChoice {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "own" => Some(Self::Own),
            "chat" => Some(Self::Chat),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Chat => "chat",
        }
    }

    fn env_name(self) -> &'static str {
        match self {
            Self::Own => OWN_KEY_ENV,
            Self::Chat => CHAT_KEY_ENV,
        }
    }
}

/// What the app shows of the keys: never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClipKeyState {
    /// The key that pays for clips: `own`, `chat`, or empty while there is none.
    pub chosen: &'static str,
    /// There is a key of the chat model that the user could allow.
    pub chat_available: bool,
}

pub fn key_state(home: &Path) -> ClipKeyState {
    let configured = |choice: KeyChoice| secret_status(home, choice.env_name()).configured;
    let chosen = KeyChoice::parse(&inspect_avatar_config(home).clip_key)
        .filter(|choice| configured(*choice))
        .map_or("", KeyChoice::as_str);
    ClipKeyState {
        chosen,
        chat_available: configured(KeyChoice::Chat),
    }
}

/// Save what the user chose. `Own` comes with the key that they typed. `None` takes the typed key
/// away and leaves the one of the chat model alone.
pub fn choose_key(
    home: &Path,
    choice: Option<KeyChoice>,
    typed: Option<&str>,
) -> Result<ClipKeyState, String> {
    match choice {
        Some(KeyChoice::Own) => {
            set_secret(home, OWN_KEY_ENV, typed.unwrap_or_default())?;
        }
        Some(KeyChoice::Chat) => {
            if !secret_status(home, CHAT_KEY_ENV).configured {
                return Err(format!("{CHAT_KEY_ENV} is not set"));
            }
        }
        None => delete_secret(home, OWN_KEY_ENV)?,
    }
    let patch = AvatarConfigPatch {
        clip_key: Some(choice.map_or("", KeyChoice::as_str).to_owned()),
        ..AvatarConfigPatch::default()
    };
    update_avatar_config(home, &patch)?;
    Ok(key_state(home))
}

pub(crate) fn chosen_key(home: &Path) -> Option<String> {
    let name = KeyChoice::parse(&inspect_avatar_config(home).clip_key)?.env_name();
    load_secrets_for_env_names(home, &[name.to_owned()])
        .remove(name)
        .or_else(|| std::env::var(name).ok())
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty())
}
