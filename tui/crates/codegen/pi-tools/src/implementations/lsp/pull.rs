//! Pull-model diagnostics (`textDocument/diagnostic`).
//!
//! Most servers push diagnostics at us. Some — Roslyn among them — never
//! publish anything and only answer when asked, so without pulling we would see
//! no C# diagnostics at all.
//!
//! The split here is deliberate: [`PullDiagnostics::request`] performs exactly
//! one round trip and reports what came back as a [`PullOutcome`], while
//! [`PullDiagnostics::resolve`] decides what to do about it. Keeping the two
//! apart is what lets the transport be tested without a server, and what keeps
//! the one judgement call, [`CONFIRM_DELAY`], in one readable place.


/// Delay before asking a second time, when an empty answer is not yet worth
/// believing.
///
/// This deliberately runs past [`super::DIAGNOSTICS_DRAIN_TIMEOUT`], and only
/// ever does so on the path where the answer would erase. Being a turn late to
/// say "it's fixed now" costs the reader nothing — the previous, still-accurate
/// errors stay on screen in the meantime. The path that has nothing to lose
/// does not wait at all, so a first answer, and any answer that reports
/// problems, still lands inside the drain's budget.
const CONFIRM_DELAY: std::time::Duration = std::time::Duration::from_millis(600);

// Not an accident, and not a number to "fix" by shrinking: a server needs
// longer than the drain budget to re-analyze, so confirming that a broken file
// is now clean cannot happen within it. Stated here so that shrinking it below
// the budget — which would look like an optimisation — fails the build instead.
const _: () = assert!(CONFIRM_DELAY.as_millis() > super::DIAGNOSTICS_DRAIN_TIMEOUT.as_millis());









#[cfg(test)]
mod tests {}
