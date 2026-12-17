//! MiniJinja-based description template rendering for tool descriptions.
//!
//! Tool descriptions often reference other tool names (e.g., "Use `read_file`
//! before editing"). When tool names are randomized for the model, these
//! references must be updated to use the model-facing names.
//!
//! This module provides:
//! - `make_desc_env()` — MiniJinja environment with custom `${{}}`/`${%  %}`
//!   delimiters to avoid collisions with literal `{{}}` in descriptions.
//! - `DescriptionContext` — maps tool/param names for template resolution.
//! - `resolve_description()` — renders a template with tool/param names,
//!   handling disabled tools via conditional sections.


/// Create a MiniJinja environment with custom delimiters.
///
/// Delimiters:
/// - Variables: `${{}}` (e.g., `${{ tools.read_file }}`)
/// - Blocks: `${%  %}` (e.g., `${%- if tools.grep %}...${%- endif %}`)
/// - Comments: `${#  #}` (e.g., `${# explanation #}`)
///
/// This avoids collisions with literal `{{}}` that appear frequently in
/// tool descriptions (e.g., JSON examples, Rust generics).
pub(crate) fn make_desc_env() -> minijinja::Environment<'static> {
    use minijinja::syntax::SyntaxConfig;

    let syntax = SyntaxConfig::builder()
        .block_delimiters("${%", "%}")
        .variable_delimiters("${{", "}}")
        .comment_delimiters("${#", "#}")
        .build()
        .expect("custom syntax config is valid");

    let mut env = minijinja::Environment::new();
    env.set_syntax(syntax);
    env
}



#[cfg(test)]
mod tests {}
