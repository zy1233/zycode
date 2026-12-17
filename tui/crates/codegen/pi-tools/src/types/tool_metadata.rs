//! `ToolMetadata` — grok-tools-specific metadata for tools.
//!
//! Each tool implements two traits:
//! 1. `pi_tool_runtime::Tool` — typed Args/Output, `run()` with actual logic
//! 2. `ToolMetadata` — kind, namespace, description template, and optional
//!    overrides for fingerprinting, reminders, etc.
//!
//! Only three methods are required (`kind`, `tool_namespace`,
//! `description_template`); all others have sensible defaults derived
//! from `kind()`.
//!
//! ## Context helpers
//!
//! Tools access session state through `pi_tool_runtime::ToolCallContext`
//! extensions. This module provides helper functions to extract
//! `SharedResources`, resolve the working directory, and read the
//! behavior version.

use crate::types::definition::ToolDefinition;
use crate::types::requirements::{Expr, ToolRequirement};
use crate::types::template_renderer::TemplateRenderer;
use crate::types::tool::{ToolKind, ToolNamespace};

/// Grok-tools-specific metadata trait.
///
/// Each tool struct implements this alongside `pi_tool_runtime::Tool`.
/// Only `kind()`, `namespace()`, and `description_template()` are required;
/// all other methods have defaults.
///
/// The `ToolRegistry` stores a type-erased handle to each tool's
/// `ToolMetadata` impl so it can call `versioned_definition()`, etc.
/// after dispatch.
pub trait ToolMetadata: Send + Sync {
    /// High-level category (Read, Edit, Search, Execute, ...).
    /// Drives template rendering (`${{ tools.by_kind.search }}`) and the
    /// default `is_read_only()` derivation.
    fn kind(&self) -> ToolKind;

    /// Namespace grouping (GrokBuild, Cursor, OpenCode, ...).
    /// Used to build the fully-qualified tool ID at registration time
    /// (e.g., `"GrokBuild:grep"`).
    fn tool_namespace(&self) -> ToolNamespace;

    /// Raw MiniJinja description template with `${{ tools.by_kind.X }}` and
    /// `${{ params.tool.param }}` placeholders. Resolved at finalize time by
    /// the `TemplateRenderer`.
    fn description_template(&self) -> &str;

    // -----------------------------------------------------------------------
    // Defaults — override only when needed
    // -----------------------------------------------------------------------

    /// Whether the tool is read-only (no filesystem / external side-effects).
    /// Default: derived from `kind()`.
    fn is_read_only(&self) -> bool {
        self.kind().is_read_only()
    }

    /// Notification variant tags this tool may emit during execution.
    /// Default: none. Tags match `ToolNotification`'s serde `type` discriminator
    /// (the keys of [`notification_schema_catalog`](crate::notification::notification_schema_catalog)).
    fn emitted_notifications(&self) -> &'static [&'static str] {
        &[]
    }

    /// Requirements expression evaluated at finalize time.
    /// Default: `Expr::True` (no requirements).
    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }

    /// Model-safe fallback description for `pi_tool_runtime::Tool::description()`
    /// implementations: the raw template with all `${{ … }}` / `${% … %}`
    /// markers stripped.
    ///
    /// The registry path (`versioned_definition`) renders templates properly
    /// with the finalized toolset context; this is only for consumers that
    /// bypass the registry, which must never see raw template syntax.
    fn sanitized_description_template(&self) -> String {
        crate::types::template_renderer::strip_template_markers(self.description_template())
    }

    /// Build the tool definition for a given contract version.
    ///
    /// Default: renders `description_template()` via the `TemplateRenderer`
    /// and remaps schema parameter names. Override for tools that need
    /// params-aware descriptions or schemas (e.g., BashTool removes
    /// `is_background` when disabled).
    fn versioned_definition(
        &self,
        _contract_version: Option<&str>,
        client_name: &str,
        description_override: Option<&str>,
        renderer: &TemplateRenderer,
        param_map: &std::collections::HashMap<String, String>,
        input_schema: &serde_json::Value,
        _effective_params: &serde_json::Value,
    ) -> ToolDefinition {
        let raw_desc = description_override.unwrap_or_else(|| self.description_template());
        let description = renderer.render(raw_desc).unwrap_or_else(|e| {
            crate::types::template_renderer::strip_markers_on_render_failure(raw_desc, &e)
        });
        let remapped_schema = if param_map.is_empty() {
            input_schema.clone()
        } else {
            crate::util::remap::remap_schema_properties(input_schema, param_map)
        };
        ToolDefinition::function(client_name, Some(&description), remapped_schema)
    }
}






