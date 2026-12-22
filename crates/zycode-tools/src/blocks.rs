//! Result blocks of the coding tools and the web tools (ACP extension X15,
//! `crates/zycode-protocol/src/blocks.rs`): the JSON that a tool puts in `details["blocks"]`.
//! The projection copies it to `_meta["pi/blocks"]`. `pi-python` makes the same values
//! (`pi_agent_core/coding_tools/blocks.py`).

use serde_json::{Value, json};

/// The most rows of a `table` and the most paths of a `files` block.
pub const BLOCK_MAX_ROWS: usize = 50;
/// The most characters of one cell.
pub const BLOCK_MAX_CELL_CHARS: usize = 80;

/// A cell: one line of at most [`BLOCK_MAX_CELL_CHARS`] characters, cut at the end with `...`.
pub fn block_cell(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= BLOCK_MAX_CELL_CHARS {
        return text;
    }
    let kept: String = text.chars().take(BLOCK_MAX_CELL_CHARS - 3).collect();
    format!("{kept}...")
}

/// A path: at most [`BLOCK_MAX_CELL_CHARS`] characters, cut at the start with `...`, so the
/// file name stays.
pub fn block_path(path: &str) -> String {
    let count = path.chars().count();
    if count <= BLOCK_MAX_CELL_CHARS {
        return path.to_owned();
    }
    let kept: String = path
        .chars()
        .skip(count - (BLOCK_MAX_CELL_CHARS - 3))
        .collect();
    format!("...{kept}")
}

/// `1 match`, `2 matches`.
pub fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One path of a `files` block.
pub struct FileEntry {
    pub path: String,
    pub line: Option<u64>,
    pub count: Option<u64>,
}

/// A `files` block: at most [`BLOCK_MAX_ROWS`] paths, and `more` for the others.
pub fn files_block(title: &str, entries: &[FileEntry]) -> Value {
    let items: Vec<Value> = entries
        .iter()
        .take(BLOCK_MAX_ROWS)
        .map(|e| {
            let mut item = json!({"path": block_path(&e.path)});
            if let Some(line) = e.line {
                item["line"] = json!(line);
            }
            if let Some(count) = e.count {
                item["count"] = json!(count);
            }
            item
        })
        .collect();
    let mut block = json!({"kind": "files", "title": title, "items": items});
    let more = entries.len().saturating_sub(BLOCK_MAX_ROWS);
    if more > 0 {
        block["more"] = json!(more);
    }
    block
}

/// The site of an address: what comes after `://` up to the first `/`, `?` or `#`. With no
/// `://`, the whole text.
pub fn site_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    rest[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // `pi_agent_core/tests/test_result_blocks.py` checks the same values.
    #[test]
    fn cells_paths_and_sites() {
        assert_eq!(block_cell("a  b\nc"), "a b c");
        assert_eq!(
            block_cell(&"x".repeat(81)),
            format!("{}...", "x".repeat(77))
        );
        let long = format!("{}/name.rs", "d".repeat(80));
        assert_eq!(block_path(&long).chars().count(), 80);
        assert!(block_path(&long).starts_with("...") && block_path(&long).ends_with("/name.rs"));
        assert_eq!(site_of("https://example.com/a?b"), "example.com");
        assert_eq!(site_of("http://h:8080#x"), "h:8080");
        assert_eq!(site_of("7"), "7");
        assert_eq!(counted(1, "match", "matches"), "1 match");
        assert_eq!(counted(3, "file", "files"), "3 files");
    }

    #[test]
    fn a_files_block_keeps_fifty_paths() {
        let entries: Vec<FileEntry> = (0..52)
            .map(|i| FileEntry {
                path: format!("f{i}"),
                line: Some(1),
                count: None,
            })
            .collect();
        let block = files_block("52 paths", &entries);
        assert_eq!(block["items"].as_array().unwrap().len(), 50);
        assert_eq!(block["items"][0], json!({"path": "f0", "line": 1}));
        assert_eq!(block["more"], 2);
    }
}
