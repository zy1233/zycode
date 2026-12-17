//! Video generation module. Hosts the shared [`VideoGenClient`] and the
//! `image_to_video` and `reference_to_video` tools, which generate videos via
//! the pi Video Generation API and save them to the local filesystem so the
//! model can reference them in code (e.g. `<video src="videos/hero.mp4">`).
//!
//! Architecture follows the same pattern as `image_gen`:
//!
//! - [`VideoGenConfig`] is built from session credentials by the host and
//!   injected into the tool registry.
//! - When `Enabled`, a [`VideoGenClient`] is constructed once and injected
//!   into `Resources`. The tools read it at runtime via `resources.require()`.
//! - When `Disabled`, the tools are not registered so the model never sees them.
//!
//! The generated video is written to `<session_folder>/videos/<n>.mp4`
//! where `<n>` is a session-scoped counter (1, 2, 3, ... — 1 token each).
//! The tools return the absolute path so the model can copy or move the
//! video into the project working directory when it needs a persistent asset.
//!
//! Video generation is asynchronous:
//! 1. POST to `/v1/videos/generations` → receive a `request_id`
//! 2. Poll GET `/v1/videos/{request_id}` until status is `"done"`
//! 3. Download video bytes from the API URL, or an optional presigned GET URL
use serde::Deserialize;

const DEFAULT_ZDR_VIDEO_PRESIGN_EXPIRES_SECS: u64 = 900;
const DEFAULT_ZDR_VIDEO_KEY_PREFIX: &str = "grok-videos/";
const DEFAULT_RESOLUTION: &str = "480p";


#[derive(Clone, Deserialize, PartialEq, Eq)]
pub struct S3AccessCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl S3AccessCredentials {}

impl std::fmt::Debug for S3AccessCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3AccessCredentials")
            .field("access_key_id", &"[redacted]")
            .field("secret_access_key", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub struct ZdrVideoOutputS3Config {
    pub bucket: String,
    pub endpoint: String,
    pub region: String,
    #[serde(default = "default_zdr_video_key_prefix")]
    pub key_prefix: String,
    #[serde(default = "default_zdr_video_presign_expires_secs")]
    pub expires_secs: u64,
    pub read_write: S3AccessCredentials,
    #[serde(default)]
    pub read_only: Option<S3AccessCredentials>,
}

fn default_zdr_video_key_prefix() -> String {
    DEFAULT_ZDR_VIDEO_KEY_PREFIX.to_owned()
}

fn default_zdr_video_presign_expires_secs() -> u64 {
    DEFAULT_ZDR_VIDEO_PRESIGN_EXPIRES_SECS
}

impl ZdrVideoOutputS3Config {}

impl std::fmt::Debug for ZdrVideoOutputS3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZdrVideoOutputS3Config")
            .field("bucket", &self.bucket)
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("key_prefix", &self.key_prefix)
            .field("expires_secs", &self.expires_secs)
            .field("read_write", &self.read_write)
            .field("read_only", &self.read_only.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}














fn default_resolution_name() -> String {
    DEFAULT_RESOLUTION.to_owned()
}














fn duration_from_json<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Input {
        Int(u32),
        Str(String),
    }

    match <Option<Input> as serde::Deserialize>::deserialize(deserializer)? {
        Some(Input::Int(value)) => Ok(Some(value)),
        Some(Input::Str(value)) => value
            .trim()
            .parse::<u32>()
            .map(Some)
            .map_err(|_| serde::de::Error::custom("duration must be a whole number of seconds")),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ImageToVideoInput {
    #[serde(default)]
    #[schemars(
        description = "Optional prompt to guide the video generation model. If omitted, a natural animation applies automatically."
    )]
    pub prompt: Option<String>,

    #[schemars(
        description = "Source image to animate. Provide an absolute filesystem path, HTTPS URL, or `data:image/...;base64,...` URL."
    )]
    pub image: String,

    #[serde(
        default,
        deserialize_with = "duration_from_json",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(
        description = "Duration of the video generation, either 6 or 10 seconds. Default to 6 unless the user requests longer."
    )]
    pub duration: Option<u32>,

    #[serde(default = "default_resolution_name")]
    #[schemars(
        description = "Resolution name of the video generation, only specify it when user asks for a specific resolution, either 480p or 720p. Defaults to 480p unless the user specifically requests for higher quality."
    )]
    pub resolution_name: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ReferenceToVideoInput {
    #[schemars(
        description = "Prompt to guide the video generation model. Describe the desired video."
    )]
    pub prompt: String,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(
        description = "Reference images, up to 7 entries; the images are used as style/content references for the generated video (people, objects, clothing, settings). Each entry may be an absolute filesystem path, HTTPS URL, or `data:image/...;base64,...` URL. Reference them in the prompt as `<IMAGE_0>`, `<IMAGE_1>`, ... May be empty when `voices` is provided."
    )]
    pub images: Vec<String>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(
        description = "Optional preset voices the subject(s) speak in, up to 3 entries, each a voice identifier from the built-in roster (e.g. \"ara\", \"eve\", \"leo\", \"rex\"; same voices as the pi text-to-speech API; an unknown identifier fails with the list of available voices). Reference them in the prompt as `<AUDIO_0>`, `<AUDIO_1>`, `<AUDIO_2>`. Usable alongside `images` or on their own."
    )]
    pub voices: Vec<String>,

    #[schemars(
        description = "Aspect ratio of the generated video, decide it based on the user's request. 1:1 for square (icons, profiles), 16:9 for wide (landscapes, cinematic), 9:16 for tall (phone wallpapers, stories), 4:3 or 3:2 for horizontal photos, 3:4 or 2:3 for vertical (portraits, posters)."
    )]
    pub aspect_ratio: String,

    #[serde(
        default,
        deserialize_with = "duration_from_json",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(description = "Duration of the video in seconds, between 1 and 15. Defaults to 6.")]
    pub duration: Option<u32>,

    #[serde(default = "default_resolution_name")]
    #[schemars(
        description = "Resolution name of the video generation, only specify it when user asks for a specific resolution, either 480p or 720p. Defaults to 480p."
    )]
    pub resolution_name: String,
}










#[cfg(test)]
mod tests {

    use super::*;



    #[test]
    fn image_to_video_defaults_match_toolbox() {
        let input: ImageToVideoInput =
            serde_json::from_str(r#"{"image":"/tmp/source.jpg"}"#).unwrap();
        assert_eq!(input.prompt, None);
        assert_eq!(input.duration, None);
        assert_eq!(input.resolution_name, DEFAULT_RESOLUTION);
    }

    #[test]
    fn reference_to_video_input_deserializes() {
        let input: ReferenceToVideoInput = serde_json::from_str(
            r#"{"prompt":"blend these","images":["/tmp/a.jpg","/tmp/b.jpg"],"aspect_ratio":"16:9","duration":"10"}"#,
        )
        .unwrap();
        assert_eq!(input.prompt, "blend these");
        assert_eq!(input.images.len(), 2);
        assert!(input.voices.is_empty());
        assert_eq!(input.aspect_ratio, "16:9");
        assert_eq!(input.duration, Some(10));
        assert_eq!(input.resolution_name, DEFAULT_RESOLUTION);
    }

    #[test]
    fn reference_to_video_input_deserializes_voices() {
        let input: ReferenceToVideoInput = serde_json::from_str(
            r#"{"prompt":"the subject speaks","voices":["ara","eve"],"aspect_ratio":"16:9"}"#,
        )
        .unwrap();
        assert!(input.images.is_empty());
        assert_eq!(input.voices, vec!["ara", "eve"]);
    }
















    #[test]
    fn non_numeric_duration_parse_error_is_range_agnostic() {
        let err =
            serde_json::from_str::<ImageToVideoInput>(r#"{"image":"/tmp/a.jpg","duration":"abc"}"#)
                .expect_err("expected parse error");
        assert!(err.to_string().contains("whole number of seconds"));

        let err = serde_json::from_str::<ReferenceToVideoInput>(
            r#"{"prompt":"x","voices":["ara"],"aspect_ratio":"16:9","duration":"abc"}"#,
        )
        .expect_err("expected parse error");
        assert!(err.to_string().contains("whole number of seconds"));
    }




}
