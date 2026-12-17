//! `hashline_edit` — anchor-based file editing.
//!
//! Supports `replace`, `insert_after`, and `write` operations. Anchors are
//! validated against the pre-edit file snapshot; edits are applied bottom-up
//! to avoid line-shift interference. Returns fresh-anchor snippets on success
//! and structured error context on validation failures.

pub(crate) mod types;







#[cfg(test)]
mod tests {









    // -- Diff detail tests (multi-edit compactness) -------------------------







    // -- Context lines tests (TUI rendering) ---------------------------------







}
