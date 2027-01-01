//! `read`, `write` and `ls` (`coding_tools/read.py`, `write.py`, `ls.py`).

use std::path::PathBuf;

use async_trait::async_trait;
use base64::Engine;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ContentBlock, ToolAnnotations, ToolResult};

use crate::mutation::with_file_lock;
use crate::paths::{detect_image_mime, resolve_to_cwd};
use crate::truncate::{DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, format_size, truncate_head};
use crate::{abort_check, opt_str, opt_u64, req_str};

pub struct ReadTool {
    pub cwd: PathBuf,
    /// For a program, not for the model ([`crate::script_tools`]).
    pub script: bool,
}

pub struct WriteTool {
    pub cwd: PathBuf,
}

pub struct LsTool {
    pub cwd: PathBuf,
    /// For a program, not for the model ([`crate::script_tools`]).
    pub script: bool,
}

pub const DEFAULT_LS_LIMIT: usize = 500;

/// The text of a file for `read`: offset and limit, truncation, and pi's notices.
pub fn read_text_output(
    text: &str,
    path: &str,
    offset: Option<u64>,
    limit: Option<u64>,
) -> Result<(String, Value), String> {
    // A raw split: a trailing newline counts one more line (pi parity).
    let all_lines: Vec<&str> = text.split('\n').collect();
    let total = all_lines.len();
    let start = offset.map(|o| o.saturating_sub(1) as usize).unwrap_or(0);
    let start_display = start + 1;
    if start >= total {
        return Err(format!(
            "Offset {} is beyond end of file ({total} lines total)",
            offset.unwrap_or(0)
        ));
    }
    let (selected, user_limited) = match limit {
        Some(limit) => {
            let end = start
                .saturating_add(usize::try_from(limit).unwrap_or(usize::MAX))
                .min(total);
            (all_lines[start..end].join("\n"), Some(end - start))
        }
        None => (all_lines[start..].join("\n"), None),
    };
    let t = truncate_head(&selected, DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES);
    if t.first_line_exceeds_limit {
        let size = format_size(all_lines[start].len());
        return Ok((
            format!(
                "[Line {start_display} is {size}, exceeds {} limit. Use bash: sed -n '{start_display}p' {path} | head -c {DEFAULT_MAX_BYTES}]",
                format_size(DEFAULT_MAX_BYTES)
            ),
            json!({"truncation": t.to_json()}),
        ));
    }
    if t.truncated {
        let end_display = start_display + t.output_lines - 1;
        let next = end_display + 1;
        let notice = if t.truncated_by == Some(crate::truncate::TruncatedBy::Lines) {
            format!(
                "[Showing lines {start_display}-{end_display} of {total}. Use offset={next} to continue.]"
            )
        } else {
            format!(
                "[Showing lines {start_display}-{end_display} of {total} ({} limit). Use offset={next} to continue.]",
                format_size(DEFAULT_MAX_BYTES)
            )
        };
        return Ok((
            format!("{}\n\n{notice}", t.content),
            json!({"truncation": t.to_json()}),
        ));
    }
    if let Some(n) = user_limited
        && start + n < total
    {
        let remaining = total - (start + n);
        let next = start + n + 1;
        return Ok((
            format!(
                "{}\n\n[{remaining} more lines in file. Use offset={next} to continue.]",
                t.content
            ),
            Value::Null,
        ));
    }
    Ok((t.content, Value::Null))
}

/// The same lines for a program: nothing is cut and nothing is added.
fn read_text_for_script(
    text: &str,
    path: &str,
    offset: Option<u64>,
    limit: Option<u64>,
) -> Result<String, String> {
    let start = offset.map_or(0, |o| o.saturating_sub(1) as usize);
    let selected = if start == 0 && limit.is_none() {
        text.to_string()
    } else {
        let lines: Vec<&str> = text.split('\n').collect();
        if start >= lines.len() {
            return Err(format!(
                "Offset {} is beyond end of file ({} lines total)",
                start + 1,
                lines.len()
            ));
        }
        let count = limit.map_or(usize::MAX, |l| usize::try_from(l).unwrap_or(usize::MAX));
        let end = start.saturating_add(count).min(lines.len());
        lines[start..end].join("\n")
    };
    script_text(
        selected,
        &format!("Read a part of {path} with offset and limit, or use bash."),
    )
}

/// The most that one call gives to a program.
pub const SCRIPT_MAX_BYTES: usize = 1 << 20;

/// `text` for a program, or an error when it is too long: a program must not work on a part of a
/// text and take it for the whole.
pub(crate) fn script_text(text: String, advice: &str) -> Result<String, String> {
    if text.len() > SCRIPT_MAX_BYTES {
        return Err(format!(
            "The result has {}, and {} is the most for one call. {advice}",
            format_size(text.len()),
            format_size(SCRIPT_MAX_BYTES)
        ));
    }
    Ok(text)
}

/// The rows of a listing for a program. `reached` is the default limit, when it cut the rows.
pub(crate) fn listing_for_script(
    rows: &[String],
    reached: Option<usize>,
) -> Result<ToolResult, String> {
    if let Some(limit) = reached {
        return Err(format!(
            "There are more than {limit} results. Search for less, or give a larger limit."
        ));
    }
    script_text(rows.join("\n"), "Search for less.").map(ToolResult::text)
}

/// The limit of `ls`, `find` and `grep` for a program that gives none.
pub(crate) const SCRIPT_RESULT_LIMIT: usize = 10_000;

#[async_trait]
impl AgentTool for ReadTool {
    fn name(&self) -> &str {
        "read"
    }
    fn description(&self) -> &str {
        "Read the contents of a file. Supports text files and images (jpg, png, gif, webp, bmp). Images are sent as attachments. For text files, output is truncated to 2000 lines or 50KB (whichever is hit first). Use offset/limit for large files. When you need the full file, continue with offset until complete."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the file to read (relative or absolute)"},
                "offset": {"type": "integer", "description": "Line number to start reading from (1-indexed)"},
                "limit": {"type": "integer", "description": "Maximum number of lines to read"}
            },
            "required": ["path"]
        })
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(ToolAnnotations::READ_ONLY)
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        crate::params::READ.validate(&args)
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        abort_check(&signal)?;
        let path = req_str(&args, "path")?;
        let absolute = resolve_to_cwd(path, &self.cwd);
        let data = tokio::fs::read(&absolute)
            .await
            .map_err(|e| crate::io_message(&e, &absolute))?;
        abort_check(&signal)?;
        if let Some(mime) = detect_image_mime(&data) {
            return Ok(ToolResult {
                content: vec![
                    ContentBlock::text(format!("Read image file [{mime}]")),
                    ContentBlock::Image {
                        data: base64::engine::general_purpose::STANDARD.encode(&data),
                        mime_type: mime.into(),
                    },
                ],
                details: Value::Null,
                terminate: None,
                event_details: None,
            });
        }
        let text = String::from_utf8_lossy(&data);
        if self.script {
            let (offset, limit) = (opt_u64(&args, "offset"), opt_u64(&args, "limit"));
            return read_text_for_script(&text, path, offset, limit).map(ToolResult::text);
        }
        let (output, details) = read_text_output(
            &text,
            path,
            opt_u64(&args, "offset"),
            opt_u64(&args, "limit"),
        )?;
        Ok(ToolResult::text(output).with_details(details))
    }
}

#[async_trait]
impl AgentTool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }
    fn description(&self) -> &str {
        "Write content to a file. Creates the file if it doesn't exist, overwrites if it does. Automatically creates parent directories."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the file to write (relative or absolute)"},
                "content": {"type": "string", "description": "Content to write to the file"}
            },
            "required": ["path", "content"]
        })
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        crate::params::WRITE.validate(&args)
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let path = req_str(&args, "path")?.to_string();
        let content = req_str(&args, "content")?.to_string();
        let absolute = resolve_to_cwd(&path, &self.cwd);
        with_file_lock(&absolute, async {
            abort_check(&signal)?;
            if let Some(parent) = absolute.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| crate::io_message(&e, parent))?;
            }
            abort_check(&signal)?;
            tokio::fs::write(&absolute, content.as_bytes())
                .await
                .map_err(|e| crate::io_message(&e, &absolute))?;
            abort_check(&signal)?;
            Ok(ToolResult::text(format!(
                "Successfully wrote {} bytes to {path}",
                content.len()
            )))
        })
        .await
    }
}

#[async_trait]
impl AgentTool for LsTool {
    fn name(&self) -> &str {
        "ls"
    }
    fn description(&self) -> &str {
        "List directory contents. Returns entries sorted alphabetically, with '/' suffix for directories. Includes dotfiles. Output is truncated to 500 entries or 50KB (whichever is hit first)."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Directory to list (default: current directory)"},
                "limit": {"type": "integer", "description": "Maximum number of entries to return (default: 500)"}
            }
        })
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(ToolAnnotations::READ_ONLY)
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        crate::params::LS.validate(&args)
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        abort_check(&signal)?;
        let dir = resolve_to_cwd(opt_str(&args, "path").unwrap_or("."), &self.cwd);
        let given = opt_u64(&args, "limit").map(|l| l as usize);
        let limit = given.unwrap_or(if self.script {
            SCRIPT_RESULT_LIMIT
        } else {
            DEFAULT_LS_LIMIT
        });
        if !dir.exists() {
            return Err(format!("Path not found: {}", dir.display()));
        }
        if !dir.is_dir() {
            return Err(format!("Not a directory: {}", dir.display()));
        }
        let scan_dir = dir.clone();
        let (results, limit_reached) = zycode_core::panic_scope::spawn_blocking(move || {
            let mut names: Vec<String> = std::fs::read_dir(&scan_dir)
                .map_err(|e| format!("Cannot read directory: {e}"))?
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort_by_key(|n| n.to_lowercase());
            let mut results = Vec::new();
            let mut reached = false;
            for name in names {
                if results.len() >= limit {
                    reached = true;
                    break;
                }
                let Ok(meta) = std::fs::metadata(scan_dir.join(&name)) else {
                    continue;
                };
                results.push(if meta.is_dir() {
                    format!("{name}/")
                } else {
                    name
                });
            }
            Ok::<_, String>((results, reached))
        })
        .await
        .map_err(|e| e.to_string())??;
        abort_check(&signal)?;
        if self.script {
            let cut = limit_reached && given.is_none();
            return listing_for_script(&results, cut.then_some(limit));
        }
        if results.is_empty() {
            return Ok(ToolResult::text("(empty directory)"));
        }
        let mut details = Map::new();
        let mut notices = Vec::new();
        if limit_reached {
            notices.push(format!(
                "{limit} entries limit reached. Use limit={} for more",
                limit * 2
            ));
            details.insert("entryLimitReached".into(), limit.into());
        }
        Ok(finish_listing(results, notices, details, None))
    }
}

/// Join rows, cap the bytes, and add the notices (shared by `ls`, `find` and `grep`). The
/// last notice comes after the byte notice and sets its `details` key to `true`.
pub(crate) fn finish_listing(
    rows: Vec<String>,
    mut notices: Vec<String>,
    mut details: Map<String, Value>,
    last_notice: Option<(String, &str)>,
) -> ToolResult {
    let raw = rows.join("\n");
    let t = truncate_head(&raw, usize::MAX, DEFAULT_MAX_BYTES);
    let mut output = t.content.clone();
    if t.truncated {
        notices.push(format!("{} limit reached", format_size(DEFAULT_MAX_BYTES)));
        details.insert("truncation".into(), t.to_json());
    }
    if let Some((notice, key)) = last_notice {
        notices.push(notice);
        details.insert(key.into(), true.into());
    }
    if !notices.is_empty() {
        output.push_str(&format!("\n\n[{}]", notices.join(". ")));
    }
    let details = if details.is_empty() {
        Value::Null
    } else {
        Value::Object(details)
    };
    ToolResult::text(output).with_details(details)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_offset_and_limit_match_the_conformance_vector() {
        let (out, _) =
            read_text_output("line1\nline2\nline3\nline4\nline5", "f", Some(2), Some(2)).unwrap();
        assert_eq!(
            out,
            "line2\nline3\n\n[2 more lines in file. Use offset=4 to continue.]"
        );
        assert!(
            read_text_output("a", "f", Some(5), None)
                .unwrap_err()
                .contains("beyond end of file")
        );
    }

    #[test]
    fn a_huge_limit_reads_to_the_end() {
        // The model chooses `limit`; `start + limit` overflowed (a panic in a debug build).
        let (out, _) = read_text_output("a\nb\nc", "f", Some(2), Some(u64::MAX)).unwrap();
        assert_eq!(out, "b\nc");
    }
}
