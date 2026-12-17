//! Typed, harness-owned security findings for the Auto-mode classifier.
//!
//! A finding is a fixed enum token naming a static-analysis risk the built-in
//! Bash gate detected, plus a fixed harness-owned description. Findings are
//! trusted harness facts, not untrusted data: token and description are static
//! constants that never carry a command, path, or argument (those stay in the
//! untrusted proposed action). An attacker therefore cannot steer the classifier
//! by smuggling text through a finding. Nonempty
//! findings force the model path — the heuristic pre-pass may not auto-Allow — so
//! the classifier always sees them before it can approve the action.
//!
//! [`BashSecurityAssessment`] is the single canonical finding set for one
//! request: it is built once at the detector sites, owns the ordered/deduplicated
//! invariant (a `BTreeSet`), and is the sole source for both broad-grant/sandbox
//! bypass prevention (`constrains_broad_grant`) and the classifier evidence.

#[cfg(test)]
#[path = "security_findings_tests.rs"]
mod tests;
