//! Pre-built template renderer for tool/param name resolution and
//! host-shell branching.
//!
//! `TemplateRenderer` is built once at finalize time with the tool kind →
//! client-facing name mappings and stored in Resources. Tools and reminders
//! call `render()` at runtime to resolve `${{ tools.by_kind.read }}`,
//! `${{ params.edit.old_string }}`, etc. Host-shell flags
//! (`is_windows`, `shell_uses_semicolon`, `has_unix_utilities`) are
//! computed once at construction so templates can branch on the runtime
//! environment without per-tool plumbing.
//!
//! Skills are **not** part of this renderer — they are passed to the Skill
//! tool at construction time and rendered in its description at finalize time.
//!
//! # Usage
//!
//! ```ignore
//! let renderer = resources.get::<TemplateRenderer>().unwrap();
//!
//! // Resolve a tool name
//! let name = renderer.render("${{ tools.by_kind.read }}")?;
//!
//! // Resolve a param name
//! let param = renderer.render("${{ params.edit.old_string }}")?;
//!
//! // Branch on the host shell
//! let msg = renderer.render(
//!     "${%- if has_unix_utilities %}use grep${%- else %}grep is unavailable${%- endif %}"
//! )?;
//! ```

use std::collections::HashMap;

use crate::types::description::make_desc_env;
use crate::types::tool::ToolKind;

/// Nested map under `tools` — holds `by_kind` so templates write
/// `${{ tools.by_kind.read }}` instead of `${{ tools.read }}`.
#[derive(Debug, Clone, serde::Serialize)]
struct ToolsContext {
    /// ToolKind → client-facing tool name.
    by_kind: HashMap<ToolKind, String>,
}

/// The data MiniJinja sees at render time.
///
/// `tools.by_kind` and `params` keys are snake_case (serde serializes
/// `ToolKind::Read` → `"read"`), so templates write
/// `${{ tools.by_kind.read }}` / `${{ params.edit.old_string }}`.
///
/// Shell flags are computed once in [`TemplateRenderer::new`] from
/// [`pi_config::shell`].
#[derive(Debug, Clone, serde::Serialize)]
struct TemplateContext {
    tools: ToolsContext,
    params: HashMap<String, HashMap<String, String>>,
    /// `cfg!(not(unix))`.
    is_windows: bool,
    /// `powershell.exe` 5.1 and `cmd.exe` chain with `;`; everything else
    /// with `&&`. Used by templates that document command chaining.
    shell_uses_semicolon: bool,
    /// Whether `grep`, `head`, `tail`, `sed`, `awk`, `find` are usable
    /// from the active shell. False on Windows + PowerShell / cmd.exe;
    /// true everywhere else. Tool descriptions branch on this to swap
    /// Unix-centric guidance for PowerShell-aware guidance.
    has_unix_utilities: bool,
    /// Whether the client delivers system reminders (e.g. completion
    /// notifications for backgrounded commands/subagents) to the model.
    /// Descriptions that promise "you are notified on completion" branch
    /// on this so the promise is only made when it can be kept. Defaults
    /// to `true` (prod CLI behavior).
    system_reminders_enabled: bool,
}

/// Shared render implementation: fast-path check + MiniJinja render.
fn render_with_env(
    template: &str,
    ctx: &impl serde::Serialize,
) -> Result<String, TemplateRenderError> {
    if !template.contains("${{") && !template.contains("${%") {
        return Ok(template.to_string());
    }
    let env = make_desc_env();
    env.render_str(template, ctx)
        .map_err(|source| TemplateRenderError {
            template: template.to_string(),
            source,
        })
}

/// Error returned when a template fails to render.
///
/// Wraps the underlying MiniJinja error. Callers that want the old
/// silent-fallback behavior can use `.unwrap_or_else(|_| ...)`.
#[derive(Debug)]
pub(crate) struct TemplateRenderError {
    template: String,
    source: minijinja::Error,
}

impl TemplateRenderError {}

impl std::fmt::Display for TemplateRenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "template render failed: {} (template: {:?})",
            self.source, self.template
        )
    }
}

impl std::error::Error for TemplateRenderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Pre-built template renderer stored in Resources.
///
/// Strip unrendered template markers (`${{ … }}` and `${% … %}`) from `raw`.
///
/// Last-resort fallback for when MiniJinja rendering fails: the model must
/// never see raw template syntax, so the offending spans are dropped
/// entirely. The result may read slightly awkwardly around the removed
/// spans, but it is always plain prose.
/// Render-failure fallback: strip template markers so the model never sees
/// raw syntax. A render failure always indicates a template bug, so debug
/// builds (tests, local dev) panic loudly instead of degrading; release
/// builds log and degrade gracefully.
///
/// Not for the *intentional* pre-finalize sanitize path
/// (`sanitized_description_template`), which calls
/// [`strip_template_markers`] directly.
#[track_caller]
pub(crate) fn strip_markers_on_render_failure(raw: &str, err: &TemplateRenderError) -> String {
    debug_assert!(
        false,
        "description template failed to render — fix the template instead of \
         relying on the marker-strip fallback: {err}"
    );
    tracing::warn!("Description template render failed, stripping markers: {err}");
    strip_template_markers(raw)
}

pub(crate) fn strip_template_markers(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let close: Option<usize> = if after.starts_with('{') {
            after.find("}}").map(|i| i + 2)
        } else if after.starts_with('%') {
            after.find("%}").map(|i| i + 2)
        } else {
            None
        };
        match close {
            Some(end_in_after) => {
                out.push_str(&rest[..start]);
                rest = &rest[start + 2 + end_in_after..];
            }
            None => {
                // `${` that is not a marker (or unterminated) — keep as-is.
                out.push_str(&rest[..start + 2]);
                rest = &rest[start + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Created once at finalize time and available to all tools and reminders
/// via `resources.get::<TemplateRenderer>()`. Uses MiniJinja with custom
/// `${{}}` / `${%  %}` delimiters to avoid collisions with literal `{{}}`
/// in tool descriptions and error messages. Context is baked in at
/// construction and cannot be modified afterwards.
#[derive(Clone)]
pub struct TemplateRenderer {
    ctx: TemplateContext,
}

impl TemplateRenderer {


    /// Render a template string with the full context.
    ///
    /// Template syntax:
    /// - `${{ tools.by_kind.read }}` — resolves to the client-facing Read tool name
    /// - `${{ params.edit.old_string }}` — resolves to the client-facing param name
    /// - `${%- if tools.by_kind.search %}...${%- endif %}` — conditional sections
    ///
    /// Returns the raw template unchanged (without error) if it contains
    /// no template markers (`${{` or `${%`).
    pub(crate) fn render(&self, template: &str) -> Result<String, TemplateRenderError> {
        render_with_env(template, &self.ctx)
    }







}

impl std::fmt::Debug for TemplateRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TemplateRenderer")
            .field("tools", &self.ctx.tools.by_kind.len())
            .field("params", &self.ctx.params.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_template_markers_removes_interpolations_and_tags() {
        let raw = "Use ${{ tools.by_kind.read }} first.${%- if tools.by_kind.edit %} Then ${{ tools.by_kind.edit }}.${%- endif %}";
        assert_eq!(strip_template_markers(raw), "Use  first. Then .");
    }

    #[test]
    fn strip_template_markers_keeps_plain_text_and_literal_dollar_brace() {
        assert_eq!(strip_template_markers("no markers here"), "no markers here");
        // `${` not followed by `{`/`%` is preserved (e.g. shell `${VAR}`).
        assert_eq!(strip_template_markers("echo ${VAR}"), "echo ${VAR}");
        // Unterminated marker is preserved rather than eating the rest.
        assert_eq!(strip_template_markers("broken ${{ tail"), "broken ${{ tail");
    }
























}
