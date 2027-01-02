//! `find` and `grep` (`coding_tools/find.py`, `grep.py`).
//!
//! Both read folders on worker threads (`walk.rs`) and give their results in a fixed order.
//! `grep` searches in-process with ripgrep's libraries and rules (`grep_engine.rs`), where
//! `pi-python` runs `rg`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};

use crate::fs_tools::{SCRIPT_RESULT_LIMIT, finish_listing, listing_for_script};
use crate::grep_engine::{Match, Query};
use crate::paths::{DEFAULT_IGNORE_DIRS, compile_glob, relative_slash, resolve_to_cwd};
use crate::truncate::{GREP_MAX_LINE_LENGTH, truncate_line};
use crate::walk::{Folder, Reader, ordered_walk};
use crate::{abort_check, opt_bool, opt_str, opt_u64, req_str};

pub const DEFAULT_FIND_LIMIT: usize = 1000;
pub const DEFAULT_GREP_LIMIT: usize = 100;

pub struct FindTool {
    pub cwd: PathBuf,
    /// For a program, not for the model ([`crate::script_tools`]).
    pub script: bool,
}

pub struct GrepTool {
    pub cwd: PathBuf,
    /// For a program, not for the model ([`crate::script_tools`]).
    pub script: bool,
}

fn ignored(name: &str) -> bool {
    DEFAULT_IGNORE_DIRS.contains(&name)
}

/// Sorted entries of a folder: `(name, is_dir)`; unreadable entries are left out.
fn sorted_entries(dir: &Path) -> Vec<(String, bool)> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<(String, bool)> = read
        .filter_map(|e| e.ok())
        .map(|e| {
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            (e.file_name().to_string_lossy().into_owned(), is_dir)
        })
        .collect();
    entries.sort();
    entries
}

pub fn find_matches(
    root: &Path,
    pattern: &str,
    limit: usize,
    signal: &CancellationToken,
) -> Result<Vec<String>, String> {
    let (regex, by_path) = compile_glob(pattern);
    // One folder: its entries sorted by name, ignored folders left out (as `os.walk` with
    // sorted, pruned `dirnames`); the matching paths, and the sub-folders to walk.
    let read = |folder: &Folder<()>| {
        let mut found = Vec::new();
        let mut children = Vec::new();
        for (name, is_dir) in sorted_entries(&folder.path) {
            if is_dir && ignored(&name) {
                continue;
            }
            let relative = format!("{}{name}", folder.prefix);
            let candidate = if by_path { relative.as_str() } else { &name };
            if regex.is_match(candidate) {
                found.push(relative.clone());
            }
            if is_dir {
                children.push(Folder {
                    path: folder.path.join(&name),
                    prefix: relative + "/",
                    ctx: (),
                });
            }
        }
        (children, found)
    };
    let reader = Reader {
        read,
        weight: |found: &Vec<String>| found.len() + 1,
        max_held: limit.saturating_add(4096),
    };
    let root = Folder {
        path: root.to_path_buf(),
        prefix: String::new(),
        ctx: (),
    };
    let mut results = Vec::new();
    ordered_walk(root, signal, reader, |found| {
        for relative in found {
            results.push(relative);
            if results.len() >= limit {
                return false;
            }
        }
        true
    })?;
    Ok(results)
}

#[async_trait]
impl AgentTool for FindTool {
    fn name(&self) -> &str {
        "find"
    }
    fn description(&self) -> &str {
        "Search for files by glob pattern. Returns matching file paths relative to the search directory. Skips common ignored directories (.git, node_modules, etc.). Output is truncated to 1000 results or 50KB (whichever is hit first)."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string", "description": "Glob pattern to match files, e.g. '*.ts', '**/*.json', or 'src/**/*.spec.ts'"},
                "path": {"type": "string", "description": "Directory to search in (default: current directory)"},
                "limit": {"type": "integer", "description": "Maximum number of results (default: 1000)"}
            },
            "required": ["pattern"]
        })
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(ToolAnnotations::READ_ONLY)
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        crate::params::FIND.validate(&args)
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        abort_check(&signal)?;
        let pattern = req_str(&args, "pattern")?.to_string();
        let root = resolve_to_cwd(opt_str(&args, "path").unwrap_or("."), &self.cwd);
        let given = opt_u64(&args, "limit").map(|l| l as usize);
        // For a script, one more than the limit: then "more than the limit" is a fact.
        let limit = given.unwrap_or(if self.script {
            SCRIPT_RESULT_LIMIT + 1
        } else {
            DEFAULT_FIND_LIMIT
        });
        if !root.exists() {
            return Err(format!("Path not found: {}", root.display()));
        }
        let sig = signal.clone();
        let results = zycode_core::panic_scope::spawn_blocking(move || {
            find_matches(&root, &pattern, limit, &sig)
        })
        .await
        .map_err(|e| e.to_string())??;
        abort_check(&signal)?;
        if self.script {
            let cut = results.len() >= limit && given.is_none();
            return listing_for_script(&results, cut.then_some(SCRIPT_RESULT_LIMIT));
        }
        if results.is_empty() {
            return Ok(ToolResult::text("No files found matching pattern"));
        }
        let mut notices = Vec::new();
        let mut details = Map::new();
        if results.len() >= limit {
            notices.push(format!(
                "{limit} results limit reached. Use limit={} for more, or refine pattern",
                limit * 2
            ));
            details.insert("resultLimitReached".into(), limit.into());
        }
        // X15: the paths as a `files` block.
        let entries: Vec<crate::blocks::FileEntry> = results
            .iter()
            .map(|path| crate::blocks::FileEntry {
                path: path.clone(),
                line: None,
                count: None,
            })
            .collect();
        let title = crate::blocks::counted(results.len(), "path", "paths");
        details.insert(
            "blocks".into(),
            json!([crate::blocks::files_block(&title, &entries)]),
        );
        Ok(finish_listing(results, notices, details, None))
    }
}

/// The `files` block of a `grep` (X15): each file in the order of its first match, with that
/// line and its number of matches. Paths as in the text rows.
fn grep_files_block(matches: &[Match], root: &Path, is_dir: bool) -> Value {
    let mut entries: Vec<crate::blocks::FileEntry> = Vec::new();
    let mut index: HashMap<PathBuf, usize> = HashMap::new();
    for m in matches {
        if let Some(&i) = index.get(&m.file) {
            if let Some(count) = entries[i].count.as_mut() {
                *count += 1;
            }
            continue;
        }
        index.insert(m.file.clone(), entries.len());
        entries.push(crate::blocks::FileEntry {
            path: grep_path(&m.file, root, is_dir),
            line: Some(m.line_number as u64),
            count: Some(1),
        });
    }
    let title = format!(
        "{} in {}",
        crate::blocks::counted(matches.len(), "match", "matches"),
        crate::blocks::counted(entries.len(), "file", "files")
    );
    crate::blocks::files_block(&title, &entries)
}

/// The path of a match as `grep` shows it: relative to a searched folder, else the file name.
fn grep_path(file: &Path, root: &Path, is_dir: bool) -> String {
    if is_dir && let Ok(rel) = file.strip_prefix(root) {
        let rel = rel.to_string_lossy().replace('\\', "/");
        if !rel.is_empty() && !rel.starts_with("..") {
            return rel;
        }
    }
    file.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| relative_slash(file, root))
}

fn format_matches(
    matches: &[Match],
    root: &Path,
    is_dir: bool,
    context: usize,
) -> (Vec<String>, bool) {
    let mut truncated_any = false;
    let mut out = Vec::new();
    let mut cache: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let format_path = |file: &Path| grep_path(file, root, is_dir);
    for m in matches {
        let rel = format_path(&m.file);
        if context == 0
            && let Some(text) = &m.line_text
        {
            let clean = text.replace("\r\n", "\n").replace('\r', "");
            let clean = clean.strip_suffix('\n').unwrap_or(&clean);
            let (t, cut) = truncate_line(clean, GREP_MAX_LINE_LENGTH);
            truncated_any |= cut;
            out.push(format!("{rel}:{}: {t}", m.line_number));
            continue;
        }
        let lines = cache.entry(m.file.clone()).or_insert_with(|| {
            std::fs::read(&m.file)
                .map(|d| {
                    String::from_utf8_lossy(&d)
                        .replace("\r\n", "\n")
                        .replace('\r', "\n")
                        .split('\n')
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        });
        if lines.is_empty() {
            out.push(format!("{rel}:{}: (unable to read file)", m.line_number));
            continue;
        }
        let (start, end) = if context > 0 {
            (
                m.line_number.saturating_sub(context).max(1),
                m.line_number.saturating_add(context).min(lines.len()),
            )
        } else {
            (m.line_number, m.line_number)
        };
        for current in start..=end {
            let text = lines.get(current - 1).map(String::as_str).unwrap_or("");
            let (t, cut) = truncate_line(&text.replace('\r', ""), GREP_MAX_LINE_LENGTH);
            truncated_any |= cut;
            if current == m.line_number {
                out.push(format!("{rel}:{current}: {t}"));
            } else {
                out.push(format!("{rel}-{current}- {t}"));
            }
        }
    }
    (out, truncated_any)
}

#[async_trait]
impl AgentTool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }
    fn description(&self) -> &str {
        "Search file contents for a pattern. Returns matching lines with file paths and line numbers. Respects .gitignore. Output is truncated to 100 matches or 50KB (whichever is hit first). Long lines are truncated to 500 chars."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string", "description": "Search pattern (regex or literal string)"},
                "path": {"type": "string", "description": "Directory or file to search (default: current directory)"},
                "glob": {"type": "string", "description": "Filter files by glob pattern, e.g. '*.ts' or '**/*.spec.ts'"},
                "ignoreCase": {"type": "boolean", "description": "Case-insensitive search (default: false)"},
                "literal": {"type": "boolean", "description": "Treat pattern as literal string instead of regex (default: false)"},
                "context": {"type": "integer", "description": "Number of lines to show before and after each match (default: 0)"},
                "limit": {"type": "integer", "description": "Maximum number of matches to return (default: 100)"}
            },
            "required": ["pattern"]
        })
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(ToolAnnotations::READ_ONLY)
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        crate::params::GREP.validate(&args)
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        abort_check(&signal)?;
        let root = resolve_to_cwd(opt_str(&args, "path").unwrap_or("."), &self.cwd);
        if !root.exists() {
            return Err(format!("Path not found: {}", root.display()));
        }
        let is_dir = root.is_dir();
        let context = usize::try_from(opt_u64(&args, "context").unwrap_or(0)).unwrap_or(usize::MAX);
        let given = opt_u64(&args, "limit").map(|l| (l as usize).max(1));
        // As in `find`: one more than the limit for a script.
        let limit = given.unwrap_or(if self.script {
            SCRIPT_RESULT_LIMIT + 1
        } else {
            DEFAULT_GREP_LIMIT
        });
        let pattern = req_str(&args, "pattern")?.to_string();
        let glob = opt_str(&args, "glob").map(str::to_string);
        let ignore_case = opt_bool(&args, "ignoreCase");
        let literal = opt_bool(&args, "literal");
        let sig = signal.clone();
        let search_root = root.clone();
        let (matches, limit_reached) = zycode_core::panic_scope::spawn_blocking(move || {
            let query = Query {
                pattern: &pattern,
                glob: glob.as_deref(),
                ignore_case,
                literal,
                limit,
            };
            crate::grep_engine::search(&search_root, &query, &sig)
        })
        .await
        .map_err(|e| e.to_string())??;
        abort_check(&signal)?;
        if matches.is_empty() {
            let text = if self.script { "" } else { "No matches found" };
            return Ok(ToolResult::text(text));
        }
        let (rows, lines_truncated) = format_matches(&matches, &root, is_dir, context);
        if self.script {
            let cut = limit_reached && given.is_none();
            return listing_for_script(&rows, cut.then_some(SCRIPT_RESULT_LIMIT));
        }
        let mut notices = Vec::new();
        let mut details = Map::new();
        if limit_reached {
            notices.push(format!(
                "{limit} matches limit reached. Use limit={} for more, or refine pattern",
                limit * 2
            ));
            details.insert("matchLimitReached".into(), limit.into());
        }
        let last = lines_truncated.then(|| {
            (
                format!(
                    "Some lines truncated to {GREP_MAX_LINE_LENGTH} chars. Use read tool to see full lines"
                ),
                "linesTruncated",
            )
        });
        details.insert(
            "blocks".into(),
            json!([grep_files_block(&matches, &root, is_dir)]),
        );
        let result = finish_listing(rows, notices, details, last);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_walks_sorted_and_prunes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/sub")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        for f in ["src/a.rs", "src/sub/b.rs", "node_modules/x/c.rs", "top.rs"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        let found = find_matches(root, "*.rs", 10, &CancellationToken::new()).unwrap();
        assert_eq!(found, ["top.rs", "src/a.rs", "src/sub/b.rs"]);
        let found = find_matches(root, "src/*.rs", 10, &CancellationToken::new()).unwrap();
        assert_eq!(found, ["src/a.rs"]);
    }

    #[tokio::test]
    async fn grep_formats_like_pi() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\ntwo needle\nthree\n").unwrap();
        std::fs::write(dir.path().join("bin.dat"), b"needle\0").unwrap();
        let tool = GrepTool {
            script: false,
            cwd: dir.path().to_path_buf(),
        };
        let noop: UpdateSink = std::sync::Arc::new(|_| {});
        let r = tool
            .execute(
                "x",
                json!({"pattern": "needle"}),
                CancellationToken::new(),
                noop.clone(),
            )
            .await
            .unwrap();
        assert_eq!(r.content[0].as_text(), Some("a.txt:2: two needle"));
        let r = tool
            .execute(
                "x",
                json!({"pattern": "needle", "context": 1}),
                CancellationToken::new(),
                noop,
            )
            .await
            .unwrap();
        assert_eq!(
            r.content[0].as_text(),
            Some("a.txt-1- one\na.txt:2: two needle\na.txt-3- three")
        );
    }

    #[tokio::test]
    async fn a_huge_context_shows_the_whole_file() {
        // The model chooses `context`; `line + context` overflowed.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\ntwo needle\nthree\n").unwrap();
        let tool = GrepTool {
            script: false,
            cwd: dir.path().to_path_buf(),
        };
        let noop: UpdateSink = std::sync::Arc::new(|_| {});
        let r = tool
            .execute(
                "x",
                json!({"pattern": "needle", "context": u64::MAX}),
                CancellationToken::new(),
                noop,
            )
            .await
            .unwrap();
        // The trailing newline gives an empty line 4, as in the Python tool.
        assert_eq!(
            r.content[0].as_text(),
            Some("a.txt-1- one\na.txt:2: two needle\na.txt-3- three\na.txt-4- ")
        );
    }

    /// X15: `grep` and `find` put a `files` block in `details`, as `pi-python`
    /// (`test_grep_fallback_basic_output_format`, `test_find_basename_pattern_matches_any_depth`).
    #[tokio::test]
    async fn grep_and_find_send_a_files_block() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(
            dir.path().join("a.txt"),
            "needle
x
needle
",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("sub/b.txt"),
            "y needle
",
        )
        .unwrap();
        let noop: UpdateSink = std::sync::Arc::new(|_| {});
        let grep = GrepTool {
            script: false,
            cwd: dir.path().to_path_buf(),
        };
        let r = grep
            .execute(
                "x",
                json!({"pattern": "needle"}),
                CancellationToken::new(),
                noop.clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.details["blocks"],
            json!([{"kind": "files", "title": "3 matches in 2 files", "items": [
                {"path": "a.txt", "line": 1, "count": 2},
                {"path": "sub/b.txt", "line": 1, "count": 1}
            ]}])
        );
        let find = FindTool {
            script: false,
            cwd: dir.path().to_path_buf(),
        };
        let r = find
            .execute(
                "x",
                json!({"pattern": "*.txt"}),
                CancellationToken::new(),
                noop,
            )
            .await
            .unwrap();
        assert_eq!(
            r.details["blocks"],
            json!([{"kind": "files", "title": "2 paths",
                "items": [{"path": "a.txt"}, {"path": "sub/b.txt"}]}])
        );
    }
}
