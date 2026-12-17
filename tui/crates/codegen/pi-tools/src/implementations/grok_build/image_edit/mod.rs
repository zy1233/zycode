//! `image_edit` tool — edits or transforms images via the pi Imagine
//! `/images/edits` endpoint using one or more reference images.
//!
//! Use cases include likeness preservation, style transfer, subject lock,
//! remixing, and general image-to-image editing. The model chooses this
//! tool (instead of `image_gen`) when the user provides reference photos.
//!
//! Reference images are specified as filesystem paths or
//! `data:image/...;base64,...` URLs. The tool reads the bytes, compresses
//! them to fit API limits, and POSTs to the edit endpoint.
//!
//! Shares the same [`ImageGenClient`] and session credentials as
//! `image_gen` — no additional configuration is needed.




// ---------------------------------------------------------------------------
// Compression
// ---------------------------------------------------------------------------


// ---------------------------------------------------------------------------
// Reference resolution
// ---------------------------------------------------------------------------


// ---------------------------------------------------------------------------
// Attachment reference resolution
// ---------------------------------------------------------------------------



// ---------------------------------------------------------------------------
// Tool input / schema
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ImageEditInput {
    #[schemars(
        description = "A text description of the desired edit or transformation. Describe what the output image should look like, referencing the input image(s)."
    )]
    pub prompt: String,

    #[schemars(
        description = "Reference image(s) to condition the edit on. Each is one reference, in priority order: (1) a user attachment — its placeholder token, e.g. \"[Image #1]\" (attachments have no path you can see, so never invent one); (2) an absolute filesystem path the user gave you; (3) a `data:image/...;base64,...` URL."
    )]
    pub image: Vec<String>,

    #[serde(default = "default_aspect_ratio")]
    #[schemars(
        description = "The aspect ratio of the output image. For single-image edits this is ignored — the output matches the input image's aspect ratio. For multi-image edits, defaults to 'auto'. Supported values: 1:1, 16:9, 9:16, 4:3, 3:4, 3:2, 2:3, 2:1, 1:2, 19.5:9, 9:19.5, 20:9, 9:20, auto."
    )]
    pub aspect_ratio: String,
}

fn default_aspect_ratio() -> String {
    "auto".to_owned()
}

// ---------------------------------------------------------------------------
// Tool implementation
// ---------------------------------------------------------------------------




#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn input_deserialization() {
        let input: ImageEditInput =
            serde_json::from_str(r#"{"prompt": "anime style", "image": ["/Users/me/photo.jpg"]}"#)
                .unwrap();
        assert_eq!(input.prompt, "anime style");
        assert_eq!(input.image, vec!["/Users/me/photo.jpg"]);
        assert_eq!(input.aspect_ratio, "auto");
    }

    #[test]
    fn input_requires_image() {
        // image field is required by schema — empty array is a runtime check.
        let input: ImageEditInput =
            serde_json::from_str(r#"{"prompt": "test", "image": []}"#).unwrap();
        assert!(input.image.is_empty());
    }



    // ── compress_reference ───────────────────────────────────────────






    // ── resolve_to_data_url ──────────────────────────────────────────






    // ── parse_attachment_token ───────────────────────────────────────



    // ── resolve_attachment_reference ─────────────────────────────────





}
