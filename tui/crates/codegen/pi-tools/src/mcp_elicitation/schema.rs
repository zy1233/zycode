//! Elicitation `requestedSchema` parsing: size limits, the immutable field
//! specification model, and the schema → spec conversion. Validation of
//! submitted values lives in [`super::validate`].

pub const MAX_ELICIT_MESSAGE_CHARS: usize = 4096;
pub const MAX_ELICIT_URL_CHARS: usize = 2048;
pub const MAX_ELICIT_ID_CHARS: usize = 128;
pub const MAX_ELICIT_SCHEMA_BYTES: usize = 64 * 1024;

pub fn chars_within(s: &str, max: usize) -> bool {
    s.chars().count() <= max
}

















