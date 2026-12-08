//! The system prompt (`pi_agent_cli/system_prompt.py`, `context_files.py`).
//!
//! Differences from `pi-python` (plan §6): no pi documentation lines (pi-rust ships no docs),
//! no skills, no `<git_status>` block, no custom or appended prompt files yet.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Fewer model calls for one task (`PARALLEL_TOOL_CALLS_GUIDELINE` in `system_prompt.py`): tool
/// calls that do not wait for each other go out in one response.
const PARALLEL_TOOL_CALLS_GUIDELINE: &str = "You can call more than one tool in a response. When tool calls do not depend on each other (for example, reading several files, or searches and commands that do not need each other's results), make all of them in the same response instead of one per turn";

const CONTEXT_FILENAMES: [&str; 5] = [
    "AGENTS.override.md",
    "AGENTS.md",
    "AGENTS.MD",
    "CLAUDE.md",
    "CLAUDE.MD",
];

/// One line per tool for "Available tools", and the guidelines each tool adds.
fn tool_prompt(name: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match name {
        "read" => (
            "Read file contents",
            &["Use read to examine files instead of cat or sed."],
        ),
        "bash" => ("Execute bash commands (ls, grep, find, etc.)", &[]),
        "edit" => (
            "Make precise file edits with exact text replacement, including multiple disjoint edits in one call",
            &[
                "Use edit for precise changes (edits[].oldText must match exactly)",
                "When changing multiple separate locations in one file, use one edit call with multiple entries in edits[] instead of multiple edit calls",
                "Each edits[].oldText is matched against the original file, not after earlier edits are applied. Do not emit overlapping or nested edits. Merge nearby changes into one edit.",
            ],
        ),
        "write" => (
            "Create or overwrite files",
            &["Use write only for new files or complete rewrites."],
        ),
        "grep" => (
            "Search file contents for patterns (respects .gitignore)",
            &[],
        ),
        "find" => ("Find files by glob pattern (respects .gitignore)", &[]),
        "ls" => ("List directory contents", &[]),
        _ => return None,
    })
}

pub struct ContextFile {
    pub path: PathBuf,
    pub content: String,
}

fn find_repo_root(start: &Path) -> PathBuf {
    let mut current = start.to_path_buf();
    loop {
        if current.join(".git").exists() {
            return current;
        }
        if !current.pop() {
            return start.to_path_buf();
        }
    }
}

/// What makes two names one file (Python's `_identity`): `AGENTS.md` and `AGENTS.MD` are both
/// candidates, and on a case-insensitive file system (the macOS and Windows default) they name
/// the same file, which must reach the prompt once.
fn identity(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata(path) {
            return format!("{}:{}", meta.dev(), meta.ino());
        }
    }
    // Windows: the final path of the open file (`GetFinalPathNameByHandleW`) has the case of
    // the name on disk, so both spellings give one string.
    #[cfg(not(unix))]
    {
        if let Ok(real) = std::fs::canonicalize(path) {
            return real.display().to_string();
        }
    }
    path.display().to_string()
}

/// `<home>/agent/AGENTS.md`, then the context files from `cwd` up to the repository root.
pub fn discover_context_files(cwd: &Path, home: &Path) -> Vec<ContextFile> {
    let cwd = dunce::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let root = find_repo_root(&cwd);
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut take = |path: PathBuf, files: &mut Vec<ContextFile>| {
        if !path.is_file() || !seen.insert(identity(&path)) {
            return;
        }
        if let Ok(content) = std::fs::read_to_string(&path) {
            let path = dunce::canonicalize(&path).unwrap_or(path);
            files.push(ContextFile { path, content });
        }
    };
    take(home.join("agent").join("AGENTS.md"), &mut files);
    let mut current = cwd.clone();
    loop {
        for name in CONTEXT_FILENAMES {
            take(current.join(name), &mut files);
        }
        if current == root || !current.pop() {
            break;
        }
    }
    files
}

fn xml_escape_attr(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn build_system_prompt(cwd: &Path, tools: &[&str], context_files: &[ContextFile]) -> String {
    let prompt_cwd = cwd.display().to_string().replace('\\', "/");
    let visible: Vec<(&str, &str)> = tools
        .iter()
        .filter_map(|name| tool_prompt(name).map(|(snippet, _)| (*name, snippet)))
        .collect();
    let tools_list = if visible.is_empty() {
        "(none)".to_string()
    } else {
        visible
            .iter()
            .map(|(name, snippet)| format!("- {name}: {snippet}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut guidelines: Vec<String> = Vec::new();
    let mut add = |g: &str| {
        if !guidelines.iter().any(|x| x == g) {
            guidelines.push(g.to_string());
        }
    };
    let has = |n: &str| tools.contains(&n);
    if has("bash") && !has("grep") && !has("find") && !has("ls") {
        add("Use bash for file operations like ls, rg, find");
    }
    for name in tools {
        if let Some((_, lines)) = tool_prompt(name) {
            for line in lines {
                add(line);
            }
        }
    }
    if !visible.is_empty() {
        add(PARALLEL_TOOL_CALLS_GUIDELINE);
    }
    add("Be concise in your responses");
    add("Show file paths clearly when working with files");
    let guidelines = guidelines
        .iter()
        .map(|g| format!("- {g}"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut prompt = [
        "You are an expert coding assistant operating inside pi, a coding agent harness. You help users by reading files, executing commands, editing code, and writing new files.",
        "",
        "Available tools:",
        &tools_list,
        "",
        "In addition to the tools above, you may have access to other custom tools depending on the project.",
        "",
        "Guidelines:",
        &guidelines,
    ]
    .join("\n");
    if !context_files.is_empty() {
        let mut parts = vec![
            prompt.clone(),
            String::new(),
            "<project_context>".into(),
            String::new(),
            "Project-specific instructions and guidelines:".into(),
            String::new(),
        ];
        for file in context_files {
            parts.push(format!(
                "<project_instructions path=\"{}\">",
                xml_escape_attr(&file.path.display().to_string())
            ));
            parts.push(file.content.clone());
            parts.push("</project_instructions>".into());
            parts.push(String::new());
        }
        parts.push("</project_context>".into());
        prompt = parts.join("\n");
    }
    prompt.push_str(&format!("\nCurrent working directory: {prompt_cwd}"));
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_lists_tools_guidelines_and_context() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "be nice").unwrap();
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let home = tempfile::tempdir().unwrap();
        let files = discover_context_files(&sub, home.path());
        assert_eq!(files.len(), 1);
        let prompt = build_system_prompt(&sub, &["read", "bash"], &files);
        assert!(prompt.contains("- read: Read file contents\n- bash: Execute bash commands"));
        assert!(prompt.contains("- Use bash for file operations like ls, rg, find"));
        assert!(prompt.contains("<project_instructions path="));
        assert!(prompt.contains("be nice"));
        let shown = sub.display().to_string().replace('\\', "/");
        assert!(prompt.ends_with(&format!("Current working directory: {shown}")));
    }

    #[test]
    fn prompt_asks_for_independent_tool_calls_in_one_response() {
        let cwd = Path::new("/work");
        let line = format!("- {PARALLEL_TOOL_CALLS_GUIDELINE}\n- Be concise in your responses");
        let prompt = build_system_prompt(cwd, &["read", "bash"], &[]);
        assert_eq!(prompt.matches(PARALLEL_TOOL_CALLS_GUIDELINE).count(), 1);
        assert!(prompt.contains(&line));
        let no_tools = build_system_prompt(cwd, &[], &[]);
        assert!(!no_tools.contains(PARALLEL_TOOL_CALLS_GUIDELINE));
    }

    #[test]
    fn the_guideline_is_the_one_pi_python_sends() {
        // The golden prompt of pi-python. `lines()` also takes the CRLF of a Windows checkout.
        let python = include_str!(
            "../../../packages/pi-agent-cli/tests/snapshots/default_coding_tools_prompt.txt"
        );
        let line = format!("- {PARALLEL_TOOL_CALLS_GUIDELINE}");
        assert!(python.lines().any(|l| l == line));
    }
}
