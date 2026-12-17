pub(crate) mod diagnostics;
pub(crate) mod documents;
pub(crate) mod pull;
mod types;

pub(crate) use types::LspToolInput;

// ── Shared types used across submodules ─────────────────────────────────

/// How long a reader will wait for diagnostics to arrive after an edit before
/// reporting what it has.
///
/// This is the budget the whole after-edit diagnostics path is sized against:
/// anything scheduled to happen later than this — a pull retry, say — answers
/// after the reader has already given up. Kept here, next to the pieces that
/// have to agree on it, rather than as a number at the call site.
pub(crate) const DIAGNOSTICS_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);




