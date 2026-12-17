//! Per-request classification state and auto-denial limits used by the
//! permission-manager actor. Extracted so `manager/mod.rs` keeps the actor
//! loop / `PermissionHandle` surface without absorbing every supporting type.

