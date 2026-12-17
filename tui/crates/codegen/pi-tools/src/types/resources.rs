//! Type-safe heterogeneous resource container for the new tool architecture.
//!
//! `Resources` is the typed dependency injection container. It provides a
//! single `HashMap<TypeId, Box<dyn Any>>` that tools read from and write to.
//!
//! ## Design
//!
//! - **Typed access**: `get::<T>()`, `get_mut::<T>()`, `insert::<T>(val)`.
//! - **Params vs State**: `Params<T>` and `State<T>` are wrappers with distinct
//!   `TypeId`s so a tool's config and runtime state can coexist.
//! - **Serialization**: Registered types (via `register_params` / `register_state`)
//!   are serialized by category (`"params"` / `"state"`). Ephemeral types
//!   (e.g., `Cwd`) are silently skipped.
//! - **String-keyed access**: `get_json` / `set_json` for dynamic access by
//!   category + key string — used by the gRPC `SetToolOptions` / `GetToolOptions`
//!   RPCs.
/// Implement `ResourceType` for a type with an explicit namespace and name.
///
/// ```ignore
/// register_resource!("grok_build", "ReadFile", ReadHistory);
/// ```
///
/// This generates:
/// ```ignore
/// impl ResourceType for ReadHistory {
///     const ID: &'static str = "grok_build.ReadFile";
/// }
/// ```
#[macro_export]
macro_rules! register_resource {
    ($namespace:literal, $name:literal, $ty:ty) => {};
}
register_resource!("grok_build", "WebCitation", WebCitationCounter);
#[cfg(test)]
mod tests {
    register_resource!("grok_build", "Edit", EditConfig);
    register_resource!("grok_build", "ReadFile", ReadHistory);
    register_resource!("grok_build", "Todo", TodoData);
    #[test]
    fn resolve_model_path_tilde_no_home_falls_back_to_literal() {
        let no_home = shellexpand::tilde_with_context("~/foo", || Option::<String>::None);
        assert_eq!(no_home.as_ref(), "~/foo");
    }
}
