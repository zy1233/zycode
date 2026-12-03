//! `find` and `grep` (`coding_tools/find.py`, `grep.py`).
//!
//! `grep` runs ripgrep when `rg` is on `PATH` (it honours `.gitignore`), and otherwise a
//! built-in walker that skips `DEFAULT_IGNORE_DIRS` and binary files, as `pi-python` does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use async_trait::async_trait;
use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};

use crate::fs_tools::finish_listing;
use crate::paths::{DEFAULT_IGNORE_DIRS, compile_glob, relative_slash, resolve_to_cwd};
use crate::truncate::{GREP_MAX_LINE_LENGTH, truncate_line};
use crate::{abort_check, opt_bool, opt_str, opt_u64, req_str};

pub const DEFAULT_FIND_LIMIT: usize = 1000;
pub const DEFAULT_GREP_LIMIT: usize = 100;

pub struct FindTool {
    pub cwd: PathBuf,
}

pub struct GrepTool {
    pub cwd: PathBuf,
    /// Never run ripgrep (tests; also what happens when `rg` is not on `PATH`).
    pub force_fallback: bool,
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

/// Called with a folder's relative prefix, its sub-folders and its files; `false` stops.
type Visit<'a> = dyn FnMut(&str, &[String], &[String]) -> bool + 'a;

/// Walk like `os.walk` (top-down, sorted, ignored folders pruned): calls `visit` with each
/// folder's relative prefix, its sub-folders and its files.
fn walk(root: &Path, signal: &CancellationToken, visit: &mut Visit<'_>) -> Result<(), String> {
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        if signal.is_cancelled() {
            return Err("Operation aborted".into());
        }
        let entries = sorted_entries(&dir);
        let dirs: Vec<String> = entries
            .iter()
            .filter(|(n, d)| *d && !ignored(n))
            .map(|(n, _)| n.clone())
            .collect();
        let files: Vec<String> = entries
            .iter()
            .filter(|(_, d)| !*d)
            .map(|(n, _)| n.clone())
            .collect();
        if !visit(&prefix, &dirs, &files) {
            return Ok(());
        }
        for name in dirs.iter().rev() {
            stack.push((dir.join(name), format!("{prefix}{name}/")));
        }
    }
    Ok(())
}

pub fn find_matches(
    root: &Path,
    pattern: &str,
    limit: usize,
    signal: &CancellationToken,
) -> Result<Vec<String>, String> {
    let (regex, by_path) = compile_glob(pattern);
    let mut results = Vec::new();
    walk(root, signal, &mut |prefix, dirs, files| {
        let mut names: Vec<&String> = dirs.iter().chain(files.iter()).collect();
        names.sort();
        for name in names {
            let relative = format!("{prefix}{name}");
            let candidate = if by_path { relative.as_str() } else { name };
            if regex.is_match(candidate) {
                results.push(relative);
                if results.len() >= limit {
                    return false;
                }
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
        let limit = opt_u64(&args, "limit")
            .map(|l| l as usize)
            .unwrap_or(DEFAULT_FIND_LIMIT);
        if !root.exists() {
            return Err(format!("Path not found: {}", root.display()));
        }
        let sig = signal.clone();
        let results =
            tokio::task::spawn_blocking(move || find_matches(&root, &pattern, limit, &sig))
                .await
                .map_err(|e| e.to_string())??;
        abort_check(&signal)?;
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
        Ok(finish_listing(results, notices, details, None))
    }
}

#[derive(Debug, Clone)]
struct Match {
    file: PathBuf,
    line_number: usize,
    line_text: Option<String>,
}

struct GrepParams {
    pattern: String,
    glob: Option<String>,
    ignore_case: bool,
    literal: bool,
}

fn build_regex(p: &GrepParams) -> Result<Regex, String> {
    let source = if p.literal {
        regex::escape(&p.pattern)
    } else {
        p.pattern.clone()
    };
    RegexBuilder::new(&source)
        .case_insensitive(p.ignore_case)
        .build()
        .map_err(|e| e.to_string())
}

fn search_fallback(
    p: &GrepParams,
    root: &Path,
    is_dir: bool,
    limit: usize,
    signal: &CancellationToken,
) -> Result<(Vec<Match>, bool), String> {
    let regex = build_regex(p)?;
    let glob = p.glob.as_deref().map(compile_glob);
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    if is_dir {
        walk(root, signal, &mut |prefix, _dirs, names| {
            for name in names {
                files.push((
                    root.join(format!("{prefix}{name}")),
                    format!("{prefix}{name}"),
                ));
            }
            true
        })?;
    } else {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        files.push((root.to_path_buf(), name));
    }
    let mut matches = Vec::new();
    for (path, relative) in files {
        if signal.is_cancelled() {
            return Err("Operation aborted".into());
        }
        if let Some((glob_re, by_path)) = &glob {
            let base = relative.rsplit('/').next().unwrap_or(&relative);
            let candidate = if is_dir && *by_path { &relative } else { base };
            if !glob_re.is_match(candidate) {
                continue;
            }
        }
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        if data[..data.len().min(8192)].contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&data)
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        for (i, line) in text.split('\n').enumerate() {
            if regex.is_match(line) {
                matches.push(Match {
                    file: path.clone(),
                    line_number: i + 1,
                    line_text: Some(line.to_string()),
                });
                if matches.len() >= limit {
                    return Ok((matches, true));
                }
            }
        }
    }
    Ok((matches, false))
}

async fn search_rg(
    rg: &Path,
    p: &GrepParams,
    root: &Path,
    limit: usize,
    signal: &CancellationToken,
) -> Result<(Vec<Match>, bool), String> {
    let mut cmd = tokio::process::Command::new(rg);
    cmd.args(["--json", "--line-number", "--color=never", "--hidden"]);
    if p.ignore_case {
        cmd.arg("--ignore-case");
    }
    if p.literal {
        cmd.arg("--fixed-strings");
    }
    if let Some(glob) = &p.glob {
        cmd.args(["--glob", glob]);
    }
    cmd.arg("--").arg(&p.pattern).arg(root);
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to run ripgrep: {e}"))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });
    let mut lines = BufReader::new(stdout).lines();
    let mut matches = Vec::new();
    let mut killed = false;
    loop {
        let line = tokio::select! {
            _ = signal.cancelled() => {
                let _ = child.kill().await;
                return Err("Operation aborted".into());
            }
            l = lines.next_line() => l.map_err(|e| e.to_string())?,
        };
        let Some(line) = line else { break };
        let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if event["type"] != "match" {
            continue;
        }
        let data = &event["data"];
        if let (Some(path), Some(n)) = (
            data.pointer("/path/text").and_then(Value::as_str),
            data["line_number"].as_u64(),
        ) {
            matches.push(Match {
                file: PathBuf::from(path),
                line_number: n as usize,
                line_text: data
                    .pointer("/lines/text")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
        if matches.len() >= limit {
            killed = true;
            let _ = child.kill().await;
            break;
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    let stderr = stderr_task.await.unwrap_or_default();
    if signal.is_cancelled() {
        return Err("Operation aborted".into());
    }
    let code = status.code();
    if !killed && !matches!(code, Some(0) | Some(1)) {
        let message = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if message.is_empty() {
            format!("ripgrep exited with code {}", code.unwrap_or(-1))
        } else {
            message
        });
    }
    Ok((matches, killed))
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
    let format_path = |file: &Path| -> String {
        if is_dir && let Ok(rel) = file.strip_prefix(root) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            if !rel.is_empty() && !rel.starts_with("..") {
                return rel;
            }
        }
        file.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| relative_slash(file, root))
    };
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

fn which(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|p| p.is_file())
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
        let limit = (opt_u64(&args, "limit").unwrap_or(DEFAULT_GREP_LIMIT as u64) as usize).max(1);
        let params = GrepParams {
            pattern: req_str(&args, "pattern")?.to_string(),
            glob: opt_str(&args, "glob").map(str::to_string),
            ignore_case: opt_bool(&args, "ignoreCase"),
            literal: opt_bool(&args, "literal"),
        };
        let rg = if self.force_fallback {
            None
        } else {
            which("rg")
        };
        let (matches, limit_reached) = match rg {
            Some(rg) => search_rg(&rg, &params, &root, limit, &signal).await?,
            None => {
                let sig = signal.clone();
                let root = root.clone();
                tokio::task::spawn_blocking(move || {
                    search_fallback(&params, &root, is_dir, limit, &sig)
                })
                .await
                .map_err(|e| e.to_string())??
            }
        };
        abort_check(&signal)?;
        if matches.is_empty() {
            return Ok(ToolResult::text("No matches found"));
        }
        let (rows, lines_truncated) = format_matches(&matches, &root, is_dir, context);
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
    async fn grep_fallback_formats_like_pi() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\ntwo needle\nthree\n").unwrap();
        std::fs::write(dir.path().join("bin.dat"), b"needle\0").unwrap();
        let tool = GrepTool {
            cwd: dir.path().to_path_buf(),
            force_fallback: true,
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
            cwd: dir.path().to_path_buf(),
            force_fallback: true,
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
}
