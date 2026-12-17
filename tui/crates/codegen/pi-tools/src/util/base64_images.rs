//! Extract base64-encoded images from tool result text so they can be
//! sent as multimodal vision tokens instead of raw text.

/// Image payload captured before text truncation for session harvest
/// (multimodal vision follow-ups).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ExtractedImage {
    pub data: String,
    pub mime_type: String,
}


















#[cfg(test)]
mod tests {









































    // ─── try_extract_base64_images tests ──────────────────────────────






}
