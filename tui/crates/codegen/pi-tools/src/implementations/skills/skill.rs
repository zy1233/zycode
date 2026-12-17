//! Skill tool implementation - allows the agent to invoke user-defined skills.
//!
//! Skills are user-defined prompts stored as Markdown files that can be invoked
//! by the user via slash commands (e.g., /commit) or by the model via this tool.

/// Input for the Skill tool
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct SkillInput {
    /// The name of the skill to invoke (e.g., "commit", "review-pr", or fully qualified "user:commit")
    #[schemars(description = "The name of the skill to invoke")]
    pub skill: String,

    /// Optional arguments to pass to the skill
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Optional arguments to pass to the skill")]
    pub args: Option<String>,
}

/// Output from the Skill tool
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SkillOutput {
    /// Whether the skill was successfully resolved
    pub success: bool,
    /// Brief fallback message, used as the tool result when there is no skill body.
    pub tool_result: String,
    /// The skill's display name
    pub skill_name: String,
    /// The formatted skill content, delivered to the model as the tool result.
    pub skill_message: Option<String>,
    /// Error message if the skill failed to load
    pub error: Option<String>,
}

// Old `SkillToolImpl` + `impl Tool` deleted.
// New implementation is in `grok_build/skill/`.






/// Extract a clean display string from skill XML markup.
///
/// Skill invocations are encoded on the wire as XML tags:
/// ```text
/// <command-name>NAME</command-name>
/// <command-message>/NAME</command-message>
/// <command-args>ARGS</command-args>           (optional)
/// ```
///
/// Returns `Some("/NAME ARGS")` if the text contains skill markup, `None` otherwise.
/// Falls back to `<command-name>` when `<command-message>` is absent (e.g. stored
/// session titles that were truncated to just the first XML tag).
pub fn extract_skill_display_text(text: &str) -> Option<String> {
    let name_open = "<command-name>";
    let name_close = "</command-name>";
    if !text.contains(name_open) {
        return None;
    }

    // Try <command-message> first (canonical wire format).
    let command = 'cmd: {
        let cmd_open = "<command-message>";
        let cmd_close = "</command-message>";
        let start = match text.find(cmd_open) {
            Some(s) => s + cmd_open.len(),
            None => break 'cmd None,
        };
        text[start..]
            .find(cmd_close)
            .map(|rel| &text[start..start + rel])
    };

    if let Some(cmd) = command.filter(|c| !c.is_empty()) {
        let args = extract_command_args(text);
        return Some(match args {
            Some(a) => format!("{cmd} {a}"),
            None => cmd.to_string(),
        });
    }

    // Fallback: derive "/NAME" from <command-name>NAME</command-name>.
    let inner = text.find(name_open)? + name_open.len();
    let end = inner + text[inner..].find(name_close)?;
    let name = &text[inner..end];
    if name.is_empty() {
        return None;
    }
    let args = extract_command_args(text);
    Some(match args {
        Some(a) => format!("/{name} {a}"),
        None => format!("/{name}"),
    })
}

/// Extract trimmed args from `<command-args>…</command-args>`, if present and non-empty.
/// Falls back to taking everything after `<command-args>` when the closing tag is
/// missing (truncated titles stored in `generated_title`).
fn extract_command_args(text: &str) -> Option<&str> {
    let open = "<command-args>";
    let close = "</command-args>";
    let start = text.find(open)? + open.len();
    let end = text[start..]
        .find(close)
        .map_or(text.len(), |rel| start + rel);
    let args = text[start..end].trim();
    if args.is_empty() { None } else { Some(args) }
}

/// Escape XML special characters
#[cfg(test)]
fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}







#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape_xml() {
        assert_eq!(escape_xml("hello"), "hello");
        assert_eq!(escape_xml("<script>"), "&lt;script&gt;");
        assert_eq!(escape_xml("a & b"), "a &amp; b");
        assert_eq!(escape_xml("say \"hi\""), "say &quot;hi&quot;");
    }











    // ── apply_substitutions ─────────────────────────────────────────









    // ── Compat aliases ──────────────────────────────────────────────




    // ── plugin root/data substitution ───────────────────────────────







    // ── >9 indexed arguments ────────────────────────────────────────


    // ── Mixed variables ─────────────────────────────────────────────





    // ── extract_skill_display_text ──────────────────────────────────

    #[test]
    fn extract_skill_with_args() {
        let input = "<command-name>implement</command-name>\n\
                      <command-message>/implement</command-message>\n\
                      <command-args>fix the rendering bug</command-args>";
        assert_eq!(
            extract_skill_display_text(input),
            Some("/implement fix the rendering bug".to_string()),
        );
    }

    #[test]
    fn extract_skill_without_args() {
        let input = "<command-name>deploy</command-name>\n\
                      <command-message>/deploy</command-message>";
        assert_eq!(
            extract_skill_display_text(input),
            Some("/deploy".to_string()),
        );
    }

    #[test]
    fn extract_skill_empty_args() {
        let input = "<command-name>commit</command-name>\n\
                      <command-message>/commit</command-message>\n\
                      <command-args>  </command-args>";
        assert_eq!(
            extract_skill_display_text(input),
            Some("/commit".to_string()),
        );
    }

    #[test]
    fn extract_skill_qualified_name() {
        let input = "<command-name>local:compact</command-name>\n\
                      <command-message>/local:compact</command-message>";
        assert_eq!(
            extract_skill_display_text(input),
            Some("/local:compact".to_string()),
        );
    }

    #[test]
    fn extract_skill_returns_none_for_plain_text() {
        assert_eq!(extract_skill_display_text("just a normal message"), None);
    }

    #[test]
    fn extract_skill_returns_none_for_empty_text() {
        assert_eq!(extract_skill_display_text(""), None);
    }

    #[test]
    fn extract_skill_partial_xml_no_command_message() {
        let input = "<command-name>deploy</command-name>";
        assert_eq!(extract_skill_display_text(input), Some("/deploy".into()));
    }

    #[test]
    fn extract_skill_partial_xml_unclosed_command_message() {
        let input = "<command-name>deploy</command-name>\n\
                      <command-message>/deploy";
        // <command-message> present but unclosed — falls back to <command-name>.
        assert_eq!(extract_skill_display_text(input), Some("/deploy".into()));
    }

    #[test]
    fn extract_skill_name_only_with_args() {
        let input = "<command-name>review</command-name>\n\
                      <command-args>198653</command-args>";
        assert_eq!(
            extract_skill_display_text(input),
            Some("/review 198653".into())
        );
    }

    #[test]
    fn extract_skill_truncated_args_no_close_tag() {
        // generated_title is often truncated mid-args, losing </command-args>.
        let input = "<command-name>implement</command-name> \
                      <command-message>/implement</command-message> \
                      <command-args>there are still 2 issues * the reverse";
        assert_eq!(
            extract_skill_display_text(input),
            Some("/implement there are still 2 issues * the reverse".into())
        );
    }

    #[test]
    fn extract_skill_empty_command_message_falls_back_to_name() {
        let input = "<command-name>deploy</command-name>\n\
                      <command-message></command-message>";
        assert_eq!(extract_skill_display_text(input), Some("/deploy".into()));
    }

    #[test]
    fn extract_skill_empty_command_name_returns_none() {
        let input = "<command-name></command-name>";
        assert_eq!(extract_skill_display_text(input), None);
    }

    // ── build_skill_block ───────────────────────────────────────────



    // ── build_skill_information ─────────────────────────────────────





    // ── resolve_skill_internal_links ────────────────────────────────

}
