//! Per-session guest path virtualization and bind-time mount hooks.
//!
//! The model sees [`VISIBLE_ROOT`]; the guest tree is `real_root`
//! (`/workspace/<conversation_id>`). Inbound also accepts today's
//! [`ARTIFACTS_ALIAS`]. A `..` walk out of `/workspace`, the artifacts
//! alias, or the already-guest real root is clipped to `real_root`.
//! True non-workspace absolutes (`/tmp`, `/home`) are left unchanged.

// ---------------------------------------------------------------------------
// Bind-time mount hook (probe-then-mount; unbind must not unmount)
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "path_virtualization_tests.rs"]
mod tests;
