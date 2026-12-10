//! `edit` (`coding_tools/edit.py`, pi `edit.ts`): exact-text replacements, with pi's fuzzy
//! fallback (NFKC, trailing spaces, smart quotes, dashes and spaces) and its error wording.

use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use unicode_normalization::UnicodeNormalization;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolResult};

use crate::difflib;
use crate::mutation::with_file_lock;
use crate::paths::resolve_to_cwd;
use crate::{abort_check, req_str};

/// Above this many characters (before or after) the live event carries no full texts.
pub const MAX_DIFF_TEXT_CHARS: usize = 256 * 1024;

pub struct EditTool {
    pub cwd: PathBuf,
}

/// `"\r\n"` when the first newline is CRLF, else `"\n"`.
pub fn detect_line_ending(content: &str) -> &'static str {
    match (content.find("\r\n"), content.find('\n')) {
        (Some(crlf), Some(lf)) if crlf < lf => "\r\n",
        _ => "\n",
    }
}

pub fn normalize_to_lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn restore_line_endings(text: &str, ending: &str) -> String {
    if ending == "\r\n" {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    }
}

fn fold_char(c: char) -> char {
    match c {
        '\u{2018}'..='\u{201b}' => '\'',
        '\u{201c}'..='\u{201f}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{00a0}' | '\u{2002}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => ' ',
        other => other,
    }
}

/// NFKC, then trailing whitespace off each line, then quotes, dashes and spaces to ASCII.
pub fn normalize_for_fuzzy_match(text: &str) -> String {
    let nfkc: String = text.nfkc().collect();
    nfkc.split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .map(fold_char)
        .collect()
}

struct FuzzyMatch {
    index: usize,
    length: usize,
    fuzzy: bool,
}

fn fuzzy_find(content: &str, old: &str) -> Option<FuzzyMatch> {
    if let Some(index) = content.find(old) {
        return Some(FuzzyMatch {
            index,
            length: old.len(),
            fuzzy: false,
        });
    }
    let content = normalize_for_fuzzy_match(content);
    let old = normalize_for_fuzzy_match(old);
    content.find(&old).map(|index| FuzzyMatch {
        index,
        length: old.len(),
        fuzzy: true,
    })
}

/// Occurrences in fuzzy space (pi counts fuzzily even for exact matches).
fn count_occurrences(content: &str, old: &str) -> usize {
    let content = normalize_for_fuzzy_match(content);
    let old = normalize_for_fuzzy_match(old);
    if old.is_empty() {
        return content.chars().count().saturating_sub(1);
    }
    content.matches(&old).count()
}

#[derive(Clone)]
struct Matched {
    edit_index: usize,
    index: usize,
    length: usize,
    new_text: String,
}

/// Lines with their endings (`[^\n]*\n|[^\n]+`).
fn lines_with_endings(content: &str) -> Vec<&str> {
    content.split_inclusive('\n').collect()
}

fn line_spans(content: &str) -> Vec<(usize, usize)> {
    let mut offset = 0;
    lines_with_endings(content)
        .into_iter()
        .map(|line| {
            let span = (offset, offset + line.len());
            offset += line.len();
            span
        })
        .collect()
}

fn replacement_line_range(spans: &[(usize, usize)], r: &Matched) -> Result<(usize, usize), String> {
    let start = r.index;
    let end = r.index + r.length;
    let outside = || "Replacement range is outside the base content.".to_string();
    let start_line = spans
        .iter()
        .position(|&(s, e)| s <= start && start < e)
        .ok_or_else(outside)?;
    let mut end_line = start_line;
    while end_line < spans.len() && spans[end_line].1 < end {
        end_line += 1;
    }
    if end_line >= spans.len() {
        return Err(outside());
    }
    Ok((start_line, end_line + 1))
}

fn apply_replacements(content: &str, replacements: &[Matched], offset: usize) -> String {
    let mut result = content.to_string();
    for r in replacements.iter().rev() {
        let index = r.index - offset;
        result.replace_range(index..index + r.length, &r.new_text);
    }
    result
}

fn apply_preserving_unchanged_lines(
    original: &str,
    base: &str,
    replacements: &[Matched],
) -> Result<String, String> {
    let original_lines = lines_with_endings(original);
    let spans = line_spans(base);
    if original_lines.len() != spans.len() {
        return Err(
            "Cannot preserve unchanged lines because the base content has a different line count."
                .into(),
        );
    }
    let mut sorted = replacements.to_vec();
    sorted.sort_by_key(|r| r.index);
    let mut groups: Vec<(usize, usize, Vec<Matched>)> = Vec::new();
    for r in sorted {
        let (start, end) = replacement_line_range(&spans, &r)?;
        match groups.last_mut() {
            Some(last) if start < last.1 => {
                last.1 = last.1.max(end);
                last.2.push(r);
            }
            _ => groups.push((start, end, vec![r])),
        }
    }
    let mut out = String::new();
    let mut line = 0;
    for (start, end, group) in groups {
        out.push_str(&original_lines[line..start].concat());
        let group_start = spans[start].0;
        let group_end = spans[end - 1].1;
        out.push_str(&apply_replacements(
            &base[group_start..group_end],
            &group,
            group_start,
        ));
        line = end;
    }
    out.push_str(&original_lines[line..].concat());
    Ok(out)
}

fn empty_old_text_error(path: &str, i: usize, total: usize) -> String {
    if total == 1 {
        format!("oldText must not be empty in {path}.")
    } else {
        format!("edits[{i}].oldText must not be empty in {path}.")
    }
}

fn not_found_error(path: &str, i: usize, total: usize) -> String {
    if total == 1 {
        format!(
            "Could not find the exact text in {path}. The old text must match exactly including all whitespace and newlines."
        )
    } else {
        format!(
            "Could not find edits[{i}] in {path}. The oldText must match exactly including all whitespace and newlines."
        )
    }
}

fn duplicate_error(path: &str, i: usize, total: usize, n: usize) -> String {
    if total == 1 {
        format!(
            "Found {n} occurrences of the text in {path}. The text must be unique. Please provide more context to make it unique."
        )
    } else {
        format!(
            "Found {n} occurrences of edits[{i}] in {path}. Each oldText must be unique. Please provide more context to make it unique."
        )
    }
}

fn no_change_error(path: &str, total: usize) -> String {
    if total == 1 {
        format!(
            "No changes made to {path}. The replacement produced identical content. This might indicate an issue with special characters or the text not existing as expected."
        )
    } else {
        format!("No changes made to {path}. The replacements produced identical content.")
    }
}

/// Apply replacements to LF content. Returns `(base_content, new_content)`.
pub fn apply_edits(
    normalized: &str,
    edits: &[(String, String)],
    path: &str,
) -> Result<(String, String), String> {
    let edits: Vec<(String, String)> = edits
        .iter()
        .map(|(o, n)| (normalize_to_lf(o), normalize_to_lf(n)))
        .collect();
    let total = edits.len();
    for (i, (old, _)) in edits.iter().enumerate() {
        if old.is_empty() {
            return Err(empty_old_text_error(path, i, total));
        }
    }
    let used_fuzzy = edits
        .iter()
        .any(|(old, _)| fuzzy_find(normalized, old).is_some_and(|m| m.fuzzy));
    let base = if used_fuzzy {
        normalize_for_fuzzy_match(normalized)
    } else {
        normalized.to_string()
    };
    let mut matched = Vec::new();
    for (i, (old, new)) in edits.iter().enumerate() {
        let m = fuzzy_find(&base, old).ok_or_else(|| not_found_error(path, i, total))?;
        let n = count_occurrences(&base, old);
        if n > 1 {
            return Err(duplicate_error(path, i, total, n));
        }
        matched.push(Matched {
            edit_index: i,
            index: m.index,
            length: m.length,
            new_text: new.clone(),
        });
    }
    matched.sort_by_key(|m| m.index);
    for pair in matched.windows(2) {
        if pair[0].index + pair[0].length > pair[1].index {
            return Err(format!(
                "edits[{}] and edits[{}] overlap in {path}. Merge them into one edit or target disjoint regions.",
                pair[0].edit_index, pair[1].edit_index
            ));
        }
    }
    let new_content = if used_fuzzy {
        apply_preserving_unchanged_lines(normalized, &base, &matched)?
    } else {
        apply_replacements(&base, &matched, 0)
    };
    if normalized == new_content {
        return Err(no_change_error(path, total));
    }
    Ok((normalized.to_string(), new_content))
}

/// A unified diff as `difflib.unified_diff` writes it (`context` lines around each change).
pub fn unified_patch(path: &str, old: &str, new: &str, context: usize) -> String {
    let a = difflib::lines_keepends(old);
    let b = difflib::lines_keepends(new);
    difflib::unified_diff(&a, &b, path, path, context)
}

/// 1-based line of the first change in the new file.
pub fn first_changed_line(old: &str, new: &str) -> Option<usize> {
    let a = difflib::lines_keepends(old);
    let b = difflib::lines_keepends(new);
    difflib::SequenceMatcher::new(&a, &b, false)
        .opcodes()
        .into_iter()
        .find(|op| op.0 != difflib::Tag::Equal)
        .map(|op| op.3 + 1)
}

/// pi's tolerance for argument shapes: `edits` as a JSON string, and top-level
/// `oldText`/`newText`.
pub fn prepare_edit_arguments(args: Value) -> Value {
    let Value::Object(mut map) = args else {
        return args;
    };
    if let Some(Value::String(raw)) = map.get("edits")
        && let Ok(Value::Array(parsed)) = serde_json::from_str::<Value>(raw)
    {
        map.insert("edits".into(), Value::Array(parsed));
    }
    let (Some(Value::String(old)), Some(Value::String(new))) =
        (map.get("oldText").cloned(), map.get("newText").cloned())
    else {
        return Value::Object(map);
    };
    let mut edits = match map.get("edits") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    edits.push(json!({"oldText": old, "newText": new}));
    map.remove("oldText");
    map.remove("newText");
    map.insert("edits".into(), Value::Array(edits));
    Value::Object(map)
}

#[async_trait]
impl AgentTool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }
    fn description(&self) -> &str {
        "Edit a single file using exact text replacement. Every edits[].oldText must match a unique, non-overlapping region of the original file. If two changes affect the same block or nearby lines, merge them into one edit instead of emitting overlapping edits. Do not include large unchanged regions just to connect distant changes."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the file to edit (relative or absolute)"},
                "edits": {
                    "type": "array",
                    "description": "One or more targeted replacements. Each edit is matched against the original file, not incrementally. Do not include overlapping or nested edits. If two changes touch the same block or nearby lines, merge them into one edit instead.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "oldText": {"type": "string", "description": "Exact text for one targeted replacement. It must be unique in the original file and must not overlap with any other edits[].oldText in the same call."},
                            "newText": {"type": "string", "description": "Replacement text for this targeted edit."}
                        },
                        "required": ["oldText", "newText"]
                    }
                }
            },
            "required": ["path", "edits"]
        })
    }
    fn prepare_arguments(&self, args: Value) -> Value {
        prepare_edit_arguments(args)
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        crate::params::EDIT.validate(&args)
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let path = req_str(&args, "path")?.to_string();
        let mut edits = Vec::new();
        for item in args["edits"].as_array().cloned().unwrap_or_default() {
            let old = item.get("oldText").and_then(Value::as_str);
            let new = item.get("newText").and_then(Value::as_str);
            match (old, new) {
                (Some(o), Some(n)) => edits.push((o.to_string(), n.to_string())),
                _ => {
                    return Err(
                        "Edit tool input is invalid. Each edit needs oldText and newText.".into(),
                    );
                }
            }
        }
        if edits.is_empty() {
            return Err(
                "Edit tool input is invalid. edits must contain at least one replacement.".into(),
            );
        }
        let absolute = resolve_to_cwd(&path, &self.cwd);
        with_file_lock(&absolute, async {
            abort_check(&signal)?;
            let data = match tokio::fs::read(&absolute).await {
                Ok(data) => data,
                Err(e) => {
                    abort_check(&signal)?;
                    let code = match e.kind() {
                        std::io::ErrorKind::NotFound => "Error code: ENOENT".to_string(),
                        std::io::ErrorKind::PermissionDenied => "Error code: EACCES".to_string(),
                        _ => e.to_string(),
                    };
                    return Err(format!("Could not edit file: {path}. {code}."));
                }
            };
            abort_check(&signal)?;
            let decoded = String::from_utf8_lossy(&data);
            let (bom, content) = match decoded.strip_prefix('\u{feff}') {
                Some(rest) => ("\u{feff}", rest),
                None => ("", decoded.as_ref()),
            };
            let ending = detect_line_ending(content);
            let normalized = normalize_to_lf(content);
            let (base, new_content) = apply_edits(&normalized, &edits, &path)?;
            abort_check(&signal)?;
            let final_content = format!("{bom}{}", restore_line_endings(&new_content, ending));
            tokio::fs::write(&absolute, final_content.as_bytes())
                .await
                .map_err(|e| crate::io_message(&e, &absolute))?;
            abort_check(&signal)?;

            let patch = unified_patch(&path, &base, &new_content, 4);
            let mut details = Map::new();
            details.insert("diff".into(), patch.clone().into());
            details.insert("patch".into(), patch.into());
            if let Some(line) = first_changed_line(&base, &new_content) {
                details.insert("firstChangedLine".into(), line.into());
            }
            let event_details = (base.chars().count() <= MAX_DIFF_TEXT_CHARS
                && new_content.chars().count() <= MAX_DIFF_TEXT_CHARS)
                .then(|| json!({"old_text": base, "new_text": new_content}));
            let mut result = ToolResult::text(format!(
                "Successfully replaced {} block(s) in {path}.",
                edits.len()
            ))
            .with_details(Value::Object(details));
            result.event_details = event_details;
            Ok(result)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(content: &str, old: &str, new: &str) -> Result<String, String> {
        apply_edits(content, &[(old.into(), new.into())], "f").map(|(_, n)| n)
    }

    #[test]
    fn exact_ambiguous_and_missing() {
        assert_eq!(edit("a\nb\nc\n", "b", "B").unwrap(), "a\nB\nc\n");
        assert!(
            edit("dup\ndup\n", "dup", "x")
                .unwrap_err()
                .starts_with("Found 2 occurrences")
        );
        assert!(
            edit("a", "z", "x")
                .unwrap_err()
                .starts_with("Could not find the exact text")
        );
        assert!(
            edit("a", "a", "a")
                .unwrap_err()
                .starts_with("No changes made to f.")
        );
    }

    #[test]
    fn fuzzy_match_keeps_other_lines_byte_for_byte() {
        // Smart quotes in the file, ASCII in the edit; the trailing space of line 1 stays.
        let content = "keep  \nsay \u{201c}hi\u{201d}\n";
        let out = edit(content, "say \"hi\"", "say \"bye\"").unwrap();
        assert_eq!(out, "keep  \nsay \"bye\"\n");
    }

    #[test]
    fn overlapping_edits_are_refused() {
        let err = apply_edits(
            "abcdef",
            &[("abcd".into(), "x".into()), ("cdef".into(), "y".into())],
            "f",
        )
        .unwrap_err();
        assert_eq!(
            err,
            "edits[0] and edits[1] overlap in f. Merge them into one edit or target disjoint regions."
        );
    }

    #[test]
    fn crlf_round_trip() {
        let content = "alpha\r\nbeta\r\ngamma\r\n";
        let ending = detect_line_ending(content);
        let (_, new) = apply_edits(
            &normalize_to_lf(content),
            &[("beta".into(), "BETA".into())],
            "f",
        )
        .unwrap();
        assert_eq!(
            restore_line_endings(&new, ending),
            "alpha\r\nBETA\r\ngamma\r\n"
        );
    }

    #[test]
    fn patch_matches_difflib() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let new = "1\n2\n3\n4\n5\nsix\n7\n8\n9\n10\n";
        assert_eq!(
            unified_patch("f.txt", old, new, 4),
            "--- f.txt\n+++ f.txt\n@@ -2,9 +2,9 @@\n 2\n 3\n 4\n 5\n-6\n+six\n 7\n 8\n 9\n 10\n"
        );
        assert_eq!(first_changed_line(old, new), Some(6));
        // A one-line file: difflib writes a range of length 1 without the length.
        assert_eq!(
            unified_patch("f", "a", "b", 4),
            "--- f\n+++ f\n@@ -1 +1 @@\n-a\n+b\n"
        );
    }

    #[test]
    fn prepares_legacy_arguments() {
        let args = prepare_edit_arguments(json!({"path": "p", "oldText": "a", "newText": "b"}));
        assert_eq!(
            args,
            json!({"path": "p", "edits": [{"oldText": "a", "newText": "b"}]})
        );
        let args = prepare_edit_arguments(
            json!({"path": "p", "edits": "[{\"oldText\":\"a\",\"newText\":\"b\"}]"}),
        );
        assert_eq!(args["edits"][0]["oldText"], "a");
    }
}
