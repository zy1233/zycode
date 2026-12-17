//! Session-scoped skill lifecycle manager.
//!
//! `SkillManager` owns the full skill lifecycle: startup baseline, dynamic
//! discoveries, combined projections, pending updates, and announcement
//! dedup. The session actor never stores skill state; it triggers state
//! transitions via the `ToolBridge` and executes the resulting
//! `SkillUpdateEffects`.














#[cfg(test)]
mod tests {
























    // ── Architecture invariant tests ──────────────────────────────









    // ── Display-path rewriting tests ─────────────────────────────



    // ── /clear + startup visibility tests ─────────────────────────



    // ── Budget-cap tests ────────────────────────────────────────




    // ── XML format mode tests ───────────────────────────────────




    // ── Session resume (restore_announced_names) tests ───────────





    // ── listing_snapshot ─────────────────────────────────────────


}
