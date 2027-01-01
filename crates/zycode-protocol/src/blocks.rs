//! ACP extension X15: structured result blocks of a tool call, in `_meta["pi/blocks"]` of a
//! `tool_call_update` (design `docs/specs/2026-12-21-structured-result-blocks.md`).
//!
//! The value is a list of blocks, each with a `kind`. This version has four kinds: `facts`
//! (label/value pairs; the final result of `task`), `table` (columns and rows; the final board
//! of `swarm`, the results of `web_search`), `files` (paths with a line and a count; `grep`,
//! `find`, and the files that a `codemode` script changed) and `checklist` (items with a status;
//! the steps of a goal, the calls of a `codemode` script). The progress card of X14 keeps its own
//! key, `_meta["pi/progress"]`.
//! A block is data: a client draws it with its own controls and never runs it. The `content`
//! text of the update stays as before, so a client that does not know the key loses nothing.
//! A client ignores a block of a kind that it does not know.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The `_meta` key of a `tool_call_update` that holds a list of [`ResultBlock`].
pub const ACP_BLOCKS_META: &str = "pi/blocks";

/// The most items of a `facts` block.
pub const BLOCK_MAX_FACTS: usize = 12;
/// The most rows of a `table` block. `more` counts the others.
pub const BLOCK_MAX_ROWS: usize = 50;
/// The most characters of one cell, label or value. A longer text ends with `...` (a path
/// starts with `...` and keeps its end).
pub const BLOCK_MAX_CELL_CHARS: usize = 80;
/// The most items of a `checklist` block.
pub const BLOCK_MAX_CHECKLIST: usize = 30;
/// The kinds that this version knows, as the capability lists them.
pub const BLOCK_KINDS: [&str; 4] = ["facts", "table", "files", "checklist"];

/// One label/value pair of a `facts` block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

/// One column of a `table` block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// `left` (the default) or `right` (numbers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
}

impl Column {
    fn right(&self) -> bool {
        self.align.as_deref() == Some("right")
    }
}

/// One path of a `files` block: the first matching line and the number of matches, when the
/// tool counts them (`grep`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileItem {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

/// One item of a `checklist` block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckItem {
    pub text: String,
    /// `todo`, `doing`, `done`, `blocked` or `failed`; a client shows another as `todo`.
    #[serde(default)]
    pub status: String,
}

/// A structured result block. An unknown `kind` does not parse: a client skips it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResultBlock {
    /// Label/value pairs, at most [`BLOCK_MAX_FACTS`].
    Facts {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        #[serde(default)]
        items: Vec<Fact>,
    },
    /// Columns and rows of short cells, at most [`BLOCK_MAX_ROWS`] rows.
    Table {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        #[serde(default)]
        columns: Vec<Column>,
        #[serde(default)]
        rows: Vec<Vec<String>>,
        /// The number of rows that `rows` leaves out.
        #[serde(default, skip_serializing_if = "is_zero")]
        more: u64,
    },
    /// Paths, at most [`BLOCK_MAX_ROWS`].
    Files {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        #[serde(default)]
        items: Vec<FileItem>,
        /// The number of paths that `items` leaves out.
        #[serde(default, skip_serializing_if = "is_zero")]
        more: u64,
    },
    /// Items with a status, at most [`BLOCK_MAX_CHECKLIST`].
    Checklist {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        #[serde(default)]
        items: Vec<CheckItem>,
    },
}

/// The mark of a checklist item in text.
pub fn checklist_mark(status: &str) -> &'static str {
    match status {
        "done" => "✓",
        "doing" => "▸",
        "blocked" => "!",
        "failed" => "✗",
        _ => "·",
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The blocks in the `_meta` of an ACP update: the blocks of a known kind, in order. No key,
/// or a value that is not a list, gives an empty list.
pub fn blocks_from_meta(meta: Option<&Value>) -> Vec<ResultBlock> {
    meta.and_then(|m| m.get(ACP_BLOCKS_META))
        .map(blocks_from_value)
        .unwrap_or_default()
}

/// The blocks in the value of the `_meta["pi/blocks"]` key (see [`blocks_from_meta`]).
pub fn blocks_from_value(value: &Value) -> Vec<ResultBlock> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Deserialize a list of blocks and skip those of an unknown kind (see [`blocks_from_value`]):
/// one new kind must not make a whole event or snapshot of a newer daemon unreadable.
pub(crate) fn known_blocks<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ResultBlock>, D::Error> {
    Value::deserialize(d).map(|value| blocks_from_value(&value))
}

/// The number of terminal columns of `text`: two for a wide character (CJK, Hangul, full-width
/// forms, most emoji), none for a combining mark or a zero-width character, one for the rest.
/// A small table, so the crate needs no width library; it covers the characters that task
/// names and paths hold, not every rule of Unicode East Asian Width.
fn columns_of(text: &str) -> usize {
    text.chars().map(char_columns).sum()
}

fn char_columns(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x200B..=0x200F | 0x20D0..=0x20FF | 0xFE00..=0xFE0F => 0,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x2FFFD
        | 0x30000..=0x3FFFD => 2,
        _ => 1,
    }
}

fn pad(text: &str, width: usize, right: bool) -> String {
    let fill = " ".repeat(width.saturating_sub(columns_of(text)));
    if right {
        format!("{fill}{text}")
    } else {
        format!("{text}{fill}")
    }
}

impl ResultBlock {
    /// The block's title, when it has one.
    pub fn title(&self) -> Option<&str> {
        let title = match self {
            Self::Facts { title, .. }
            | Self::Table { title, .. }
            | Self::Files { title, .. }
            | Self::Checklist { title, .. } => title,
        };
        (!title.is_empty()).then_some(title.as_str())
    }

    /// The block as text lines, for a client that draws text (the pager, the Agents window):
    /// the title, then one `label: value` line for each fact, or a table with its columns
    /// aligned (two spaces between them) and `+N more rows` for the rows left out, or one
    /// `path:line  (count)` line for each path and `+N more files`, or one `mark text` line
    /// for each checklist item.
    pub fn text_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        match self {
            ResultBlock::Facts { title, items } => {
                if !title.is_empty() {
                    lines.push(title.clone());
                }
                for fact in items {
                    lines.push(format!("{}: {}", fact.label, fact.value));
                }
            }
            ResultBlock::Table {
                title,
                columns,
                rows,
                more,
            } => {
                if !title.is_empty() {
                    lines.push(title.clone());
                }
                let mut widths: Vec<usize> = columns.iter().map(|c| columns_of(&c.name)).collect();
                for row in rows {
                    for (i, cell) in row.iter().enumerate().take(widths.len()) {
                        widths[i] = widths[i].max(columns_of(cell));
                    }
                }
                let line = |cells: Vec<&str>| {
                    let parts: Vec<String> = columns
                        .iter()
                        .enumerate()
                        .map(|(i, column)| {
                            pad(
                                cells.get(i).copied().unwrap_or(""),
                                widths[i],
                                column.right(),
                            )
                        })
                        .collect();
                    parts.join("  ").trim_end().to_string()
                };
                lines.push(line(columns.iter().map(|c| c.name.as_str()).collect()));
                for row in rows {
                    lines.push(line(row.iter().map(String::as_str).collect()));
                }
                if *more > 0 {
                    lines.push(format!("+{more} more rows"));
                }
            }
            ResultBlock::Files { title, items, more } => {
                if !title.is_empty() {
                    lines.push(title.clone());
                }
                for item in items {
                    let mut line = item.path.clone();
                    if let Some(n) = item.line {
                        line.push_str(&format!(":{n}"));
                    }
                    if let Some(count) = item.count {
                        line.push_str(&format!("  ({count})"));
                    }
                    lines.push(line);
                }
                if *more > 0 {
                    lines.push(format!("+{more} more files"));
                }
            }
            ResultBlock::Checklist { title, items } => {
                if !title.is_empty() {
                    lines.push(title.clone());
                }
                for item in items {
                    lines.push(format!("{} {}", checklist_mark(&item.status), item.text));
                }
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meta() -> Value {
        json!({"pi/blocks": [
            {"kind": "facts", "title": "Sub-agent", "items": [
                {"label": "Agent", "value": "general"},
                {"label": "Tool calls", "value": "3"}
            ]},
            {"kind": "chart", "points": [1, 2]},
            {"kind": "table", "title": "Board",
             "columns": [{"name": "Task"}, {"name": "Status"}, {"name": "Tokens", "align": "right"}],
             "rows": [["t1 write the note", "done", "27"], ["t2 check", "failed", "1500"]],
             "more": 3},
            {"kind": "files", "title": "4 matches in 2 files", "items": [
                {"path": "src/a.rs", "line": 3, "count": 3},
                {"path": "b.rs", "line": 9, "count": 1}
            ], "more": 1},
            {"kind": "checklist", "title": "Ship it", "items": [
                {"text": "write", "status": "done"},
                {"text": "test", "status": "doing"},
                {"text": "deploy", "status": "blocked"},
                {"text": "tell", "status": "new"}
            ]}
        ]})
    }

    #[test]
    fn known_blocks_parse_in_order_and_an_unknown_kind_is_skipped() {
        let blocks = blocks_from_meta(Some(&meta()));
        assert_eq!(blocks.len(), 4);
        assert!(matches!(blocks[0], ResultBlock::Facts { .. }));
        assert!(matches!(blocks[1], ResultBlock::Table { more: 3, .. }));
        assert!(matches!(blocks[2], ResultBlock::Files { more: 1, .. }));
        assert!(matches!(blocks[3], ResultBlock::Checklist { .. }));
        assert!(blocks_from_meta(None).is_empty());
        assert!(blocks_from_meta(Some(&json!({"pi/blocks": "facts"}))).is_empty());
    }

    #[test]
    fn facts_and_a_table_as_text_lines() {
        let blocks = blocks_from_meta(Some(&meta()));
        assert_eq!(
            blocks[0].text_lines(),
            ["Sub-agent", "Agent: general", "Tool calls: 3"]
        );
        assert_eq!(
            blocks[1].text_lines(),
            [
                "Board",
                "Task               Status  Tokens",
                "t1 write the note  done        27",
                "t2 check           failed    1500",
                "+3 more rows",
            ]
        );
        assert_eq!(
            blocks[2].text_lines(),
            [
                "4 matches in 2 files",
                "src/a.rs:3  (3)",
                "b.rs:9  (1)",
                "+1 more files"
            ]
        );
        assert_eq!(
            blocks[3].text_lines(),
            ["Ship it", "✓ write", "▸ test", "! deploy", "· tell"]
        );
    }

    #[test]
    fn a_table_with_wide_characters_keeps_its_columns() {
        // A CJK character takes two terminal columns: the pad counts columns, not characters.
        let block: ResultBlock = serde_json::from_value(serde_json::json!({
            "kind": "table",
            "columns": [{ "name": "Task" }, { "name": "Status" }],
            "rows": [["t1 读取与解析", "done"], ["t2 check", "doing"]]
        }))
        .unwrap();
        assert_eq!(
            block.text_lines(),
            [
                "Task           Status",
                "t1 读取与解析  done",
                "t2 check       doing"
            ]
        );
        assert_eq!(columns_of("e\u{301}"), 1);
        assert_eq!(columns_of("ｗ"), 2);
    }
}
