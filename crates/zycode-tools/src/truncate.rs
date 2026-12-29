//! Output truncation (`coding_tools/truncate.py`, pi `truncate.ts`).

use serde_json::{Value, json};

pub const DEFAULT_MAX_LINES: usize = 2000;
pub const DEFAULT_MAX_BYTES: usize = 50 * 1024;
pub const GREP_MAX_LINE_LENGTH: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TruncatedBy {
    Lines,
    Bytes,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TruncationResult {
    pub content: String,
    pub truncated: bool,
    pub truncated_by: Option<TruncatedBy>,
    pub total_lines: usize,
    pub total_bytes: usize,
    pub output_lines: usize,
    pub output_bytes: usize,
    pub last_line_partial: bool,
    pub first_line_exceeds_limit: bool,
    pub max_lines: usize,
    pub max_bytes: usize,
}

impl TruncationResult {
    /// pi's camelCase shape for tool-result `details`.
    pub fn to_json(&self) -> Value {
        json!({
            "content": self.content,
            "truncated": self.truncated,
            "truncatedBy": self.truncated_by.map(|b| match b {
                TruncatedBy::Lines => "lines",
                TruncatedBy::Bytes => "bytes",
            }),
            "totalLines": self.total_lines,
            "totalBytes": self.total_bytes,
            "outputLines": self.output_lines,
            "outputBytes": self.output_bytes,
            "lastLinePartial": self.last_line_partial,
            "firstLineExceedsLimit": self.first_line_exceeds_limit,
            "maxLines": self.max_lines,
            "maxBytes": self.max_bytes,
        })
    }
}

/// `512B`, `50.0KB`, `1.2MB`.
pub fn format_size(n_bytes: usize) -> String {
    if n_bytes < 1024 {
        format!("{n_bytes}B")
    } else if n_bytes < 1024 * 1024 {
        format!("{:.1}KB", n_bytes as f64 / 1024.0)
    } else {
        format!("{:.1}MB", n_bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Cap one line at `max_chars` characters, with a `... [truncated]` suffix.
pub fn truncate_line(line: &str, max_chars: usize) -> (String, bool) {
    if line.chars().count() <= max_chars {
        return (line.to_string(), false);
    }
    let head: String = line.chars().take(max_chars).collect();
    (format!("{head}... [truncated]"), true)
}

/// Lines for counting: a trailing newline does not start a new line.
fn split_lines_for_counting(content: &str) -> Vec<&str> {
    if content.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = content.split('\n').collect();
    if content.ends_with('\n') {
        lines.pop();
    }
    lines
}

fn untruncated(
    content: &str,
    lines: usize,
    bytes: usize,
    max_lines: usize,
    max_bytes: usize,
) -> TruncationResult {
    TruncationResult {
        content: content.to_string(),
        truncated: false,
        truncated_by: None,
        total_lines: lines,
        total_bytes: bytes,
        output_lines: lines,
        output_bytes: bytes,
        last_line_partial: false,
        first_line_exceeds_limit: false,
        max_lines,
        max_bytes,
    }
}

/// The limit that a cut names when no line passed the byte limit. With all lines kept, only the
/// last newline is over a limit, and that is the byte limit (pi `packages/durable`).
fn limit_passed(total_lines: usize, max_lines: usize) -> TruncatedBy {
    if total_lines > max_lines {
        TruncatedBy::Lines
    } else {
        TruncatedBy::Bytes
    }
}

/// Keep the first lines and bytes. Never returns a partial line.
pub fn truncate_head(content: &str, max_lines: usize, max_bytes: usize) -> TruncationResult {
    let total_bytes = content.len();
    let lines = split_lines_for_counting(content);
    let total_lines = lines.len();
    if total_lines <= max_lines && total_bytes <= max_bytes {
        return untruncated(content, total_lines, total_bytes, max_lines, max_bytes);
    }
    if lines[0].len() > max_bytes {
        return TruncationResult {
            content: String::new(),
            truncated: true,
            truncated_by: Some(TruncatedBy::Bytes),
            total_lines,
            total_bytes,
            output_lines: 0,
            output_bytes: 0,
            last_line_partial: false,
            first_line_exceeds_limit: true,
            max_lines,
            max_bytes,
        };
    }
    let mut out = Vec::new();
    let mut out_bytes = 0;
    let mut truncated_by = limit_passed(total_lines, max_lines);
    for (i, line) in lines.iter().take(max_lines).enumerate() {
        let line_bytes = line.len() + usize::from(i > 0);
        if out_bytes + line_bytes > max_bytes {
            truncated_by = TruncatedBy::Bytes;
            break;
        }
        out.push(*line);
        out_bytes += line_bytes;
    }
    let out_content = out.join("\n");
    TruncationResult {
        output_bytes: out_content.len(),
        output_lines: out.len(),
        content: out_content,
        truncated: true,
        truncated_by: Some(truncated_by),
        total_lines,
        total_bytes,
        last_line_partial: false,
        first_line_exceeds_limit: false,
        max_lines,
        max_bytes,
    }
}

/// The trailing `max_bytes` of `text`, starting on a character boundary.
fn tail_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Keep the last lines and bytes (bash output: errors are at the end).
pub fn truncate_tail(content: &str, max_lines: usize, max_bytes: usize) -> TruncationResult {
    let total_bytes = content.len();
    let lines = split_lines_for_counting(content);
    let total_lines = lines.len();
    if total_lines <= max_lines && total_bytes <= max_bytes {
        return untruncated(content, total_lines, total_bytes, max_lines, max_bytes);
    }
    let mut out: Vec<&str> = Vec::new();
    let mut out_bytes = 0;
    let mut truncated_by = limit_passed(total_lines, max_lines);
    let mut last_line_partial = false;
    for line in lines.iter().rev() {
        if out.len() >= max_lines {
            break;
        }
        let line_bytes = line.len() + usize::from(!out.is_empty());
        if out_bytes + line_bytes > max_bytes {
            truncated_by = TruncatedBy::Bytes;
            if out.is_empty() {
                let partial = tail_bytes(line, max_bytes);
                out.push(partial);
                last_line_partial = true;
            }
            break;
        }
        out.push(line);
        out_bytes += line_bytes;
    }
    out.reverse();
    let out_content = out.join("\n");
    TruncationResult {
        output_bytes: out_content.len(),
        output_lines: out.len(),
        content: out_content,
        truncated: true,
        truncated_by: Some(truncated_by),
        total_lines,
        total_bytes,
        last_line_partial,
        first_line_exceeds_limit: false,
        max_lines,
        max_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_keeps_whole_lines() {
        let r = truncate_head("a\nb\nc\n", 2, 100);
        assert_eq!(r.content, "a\nb");
        assert_eq!(r.truncated_by, Some(TruncatedBy::Lines));
        assert_eq!(r.total_lines, 3);
        let r = truncate_head("aaaa\nbb", 10, 6);
        assert_eq!(
            (r.content.as_str(), r.truncated_by),
            ("aaaa", Some(TruncatedBy::Bytes))
        );
        assert!(truncate_head("toolong", 10, 3).first_line_exceeds_limit);
    }

    #[test]
    fn tail_keeps_the_end() {
        let r = truncate_tail("1\n2\n3\n4", 2, 100);
        assert_eq!(r.content, "3\n4");
        let r = truncate_tail("x\nabcdef", 10, 3);
        assert_eq!(r.content, "def");
        assert!(r.last_line_partial);
    }

    /// The first case is from pi: `packages/durable/test/env-truncate.test.ts`.
    #[test]
    fn a_last_newline_over_the_byte_limit_is_the_byte_limit() {
        for truncate in [truncate_head, truncate_tail] {
            for (content, max_lines, max_bytes, by) in [
                ("hello\nworld\n", 2, 11, TruncatedBy::Bytes),
                ("a\n", 10, 1, TruncatedBy::Bytes),
                ("a\n", 1, 1, TruncatedBy::Bytes),
                ("a\nb\n", 2, 3, TruncatedBy::Bytes),
                ("a\nb\n", 1, 100, TruncatedBy::Lines),
                ("a\nb\n", 1, 1, TruncatedBy::Lines),
            ] {
                let r = truncate(content, max_lines, max_bytes);
                assert_eq!(
                    r.truncated_by,
                    Some(by),
                    "{content:?} {max_lines} {max_bytes}"
                );
            }
        }
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(512), "512B");
        assert_eq!(format_size(50 * 1024), "50.0KB");
        assert_eq!(
            truncate_line("abcdef", 3),
            ("abc... [truncated]".into(), true)
        );
    }
}
