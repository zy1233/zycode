//! Managed-policy preflight for one permission request.
//!
//! Evaluates the direct rule pass and both bash security gates once and keeps
//! each gate's `Ask` provenance, so the manager can tell a rule-match Ask (an
//! actual policy match — stays a prompt) from a fail-closed Ask (analysis
//! could not decompose the command to check rules). In auto mode a fail-closed
//! Ask defers to the classifier; the manager consumes this single result
//! instead of correlating parallel booleans at every decision site.

#[cfg(test)]
mod tests {}
