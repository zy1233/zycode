//! The system prompt (`pi_agent_cli/system_prompt.py`, `context_files.py`,
//! `prompt_options.py`, and the skills of `factory.load_session_resources`).
//!
//! Differences from `pi-python` (plan §6 item 2): no pi documentation lines (pi-rust ships no
//! docs), no built-in skills.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use zycode_harness::skills::{Skill, format_skills_for_system_prompt, load_skills, posix_path};

use crate::config::AgentConfig;
use crate::trust::{
    APPEND_SYSTEM_PROMPT_FILE, SYSTEM_PROMPT_FILE, expand_config_path, expand_user,
    is_project_relative_path, realpath,
};

/// Fewer model calls for one task (`PARALLEL_TOOL_CALLS_GUIDELINE` in `system_prompt.py`): tool
/// calls that do not wait for each other go out in one response.
const PARALLEL_TOOL_CALLS_GUIDELINE: &str = "You can call more than one tool in a response. When tool calls do not depend on each other (for example, reading several files, or searches and commands that do not need each other's results), make all of them in the same response instead of one per turn";

/// Zycode rule U4, not in `pi` (`VERIFIED_CLAIMS_GUIDELINE` in `system_prompt.py`): a report
/// says "verified" only for what was really run.
const VERIFIED_CLAIMS_GUIDELINE: &str = "When you report your work, say that something is verified, tested or passing only if you ran the command that shows it in this session, and name what you did not verify";

/// Keep file discovery inside the workspace (`WORKSPACE_SCOPE_GUIDELINE` in `system_prompt.py`)
/// so shell `find`/`grep` do not scan `$HOME` or cloud-synced OneDrive folders unprompted.
const WORKSPACE_SCOPE_GUIDELINE: &str = "Stay within the current working directory when searching files; do not scan outside it (such as ~, $HOME, user profile folders, OneDrive or other cloud-synced folders, /tmp, or ~/.zycode) unless the user explicitly asks, or a tool result or a skill names a path there. Prefer built-in find, grep, ls, and read tools over shell find or grep";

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
                "Keep edits[].oldText as small as possible while still being unique in the file. Do not pad with large unchanged regions.",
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
        // The tools of `pi-goal-x` and `pi-web-access`, built in.
        crate::goal::UPDATE_NAME => (crate::goal::UPDATE_SNIPPET, &crate::goal::GUIDELINES),
        crate::goal::COMPLETE_NAME => (crate::goal::COMPLETE_SNIPPET, &[]),
        zycode_web::search::NAME => (
            zycode_web::search::PROMPT_SNIPPET,
            &zycode_web::search::PROMPT_GUIDELINES,
        ),
        zycode_web::fetch::NAME => (
            zycode_web::fetch::PROMPT_SNIPPET,
            &zycode_web::fetch::PROMPT_GUIDELINES,
        ),
        // The multi-agent tools (`task_tool.py`, `advisor.py`).
        crate::task::NAME => (crate::task::SNIPPET, &[crate::task::GUIDELINE]),
        crate::advisor::NAME => (crate::advisor::SNIPPET, &[crate::advisor::GUIDELINE]),
        crate::swarm::NAME => (crate::swarm::SNIPPET, &[crate::swarm::GUIDELINE]),
        crate::codemode::NAME => (crate::codemode::SNIPPET, &[crate::codemode::GUIDELINE]),
        crate::ask::NAME => (crate::ask::SNIPPET, &[crate::ask::GUIDELINE]),
        crate::memory::NAME => (crate::memory::SNIPPET, &[crate::memory::GUIDELINE]),
        crate::session_search::SEARCH_NAME => (
            crate::session_search::SEARCH_SNIPPET,
            &[crate::session_search::SEARCH_GUIDELINE],
        ),
        crate::session_search::READ_NAME => (crate::session_search::READ_SNIPPET, &[]),
        crate::plan::ENTER_NAME => (crate::plan::ENTER_SNIPPET, &[crate::plan::ENTER_GUIDELINE]),
        crate::plan::SUBMIT_NAME => (crate::plan::SUBMIT_SNIPPET, &[]),
        _ => return None,
    })
}

#[derive(Debug, Clone)]
pub struct ContextFile {
    pub path: PathBuf,
    pub content: String,
}

/// The closest folder with a `.git`, else `start`.
pub(crate) fn find_repo_root(start: &Path) -> PathBuf {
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
#[cfg_attr(
    not(unix),
    expect(
        clippy::disallowed_methods,
        reason = "a key that is compared and never shown, so the verbatim form is fine"
    )
)]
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
        if let Ok(content) = read_text(&path) {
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

/// `Path.read_text(encoding="utf-8")`: UTF-8, with `\r\n` and `\r` read as `\n`.
fn read_text(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// What the prompt is built from besides the tools (`BuildSystemPromptOptions`).
#[derive(Debug, Clone, Default)]
pub struct PromptOptions {
    pub custom_prompt: Option<String>,
    pub append_system_prompt: Option<String>,
    pub context_files: Vec<ContextFile>,
    pub skills: Vec<Skill>,
    pub git_status: Option<String>,
    /// The list of sub-agent definitions, the second guideline of `task` (built from the
    /// definitions of the session, so it is not in the static table).
    pub agents_guideline: Option<String>,
    /// The tools that only the scripts of `codemode` can call (`/codemode only`): the model does
    /// not see them, but what it does with them has the same rules.
    pub script_only_tools: Vec<String>,
    /// Swarm mode is on (`/swarm`): the second guideline of `swarm` (`MODE_GUIDELINE`).
    pub swarm_mode: bool,
    /// Plan mode is on (`MODE_GUIDELINE` of [`crate::plan`]); `Some(true)`: with PDD Kit.
    pub plan_mode: Option<bool>,
    /// Optional custom assistant persona from `[avatar]` in `<home>/agent.toml`,
    /// present only when explicitly opted in via `persona_enabled = true`.
    pub avatar_persona: Option<String>,
    /// The PDD Kit bridge loaded this session's environment ([`crate::pdd_kit::prompt_block`]):
    /// its text, after `append_system_prompt`.
    pub pdd_kit: Option<String>,
    /// Rendered Intelligent UI guidance (`zycode_protocol::render_intelligent_ui_prompt`, X18),
    /// present only when `[intelligent_ui] enabled`, negotiated via X18, and interactive.
    pub intelligent_ui: Option<String>,
}

/// `_load_prompt_file`: the project's file (only when `include_project`), else the one in
/// `<home>/agent/`. A file that is there and cannot be read is an error, as in Python.
fn load_prompt_file(
    project_relative: &str,
    global_name: &str,
    cwd: &Path,
    home: &Path,
    include_project: bool,
) -> Result<Option<String>, String> {
    let mut candidates = Vec::new();
    if include_project {
        candidates.push(realpath(cwd).join(project_relative));
    }
    candidates.push(home.join("agent").join(global_name));
    for path in candidates {
        if path.is_file() {
            return read_text(&path)
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display()));
        }
    }
    Ok(None)
}

/// A setting's text, else the file a setting names (`~` expanded), else the prompt file.
fn prompt_setting(
    text: &Option<String>,
    file: &Option<String>,
    fallback: impl FnOnce() -> Result<Option<String>, String>,
) -> Result<Option<String>, String> {
    if let Some(text) = text {
        return Ok(Some(text.clone()));
    }
    if let Some(file) = file {
        let path = expand_user(file);
        return read_text(&path)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display()));
    }
    fallback()
}

/// `load_system_prompt_options` without the `<git_status>` block, and the skills of
/// `load_session_resources`. `trusted`: whether the
/// project's own prompt files and project-relative skill folders may be used (Invariant 9;
/// `AGENTS.md` and `CLAUDE.md` count whatever the trust, as upstream). It reads files: run it
/// off the async threads. An error names a prompt file that is there and cannot be read.
pub fn load_prompt_options(
    cwd: &Path,
    config: &AgentConfig,
    trusted: bool,
) -> Result<PromptOptions, String> {
    let mut options = load_prompt_files(cwd, config, trusted)?;
    options.skills = load_session_skills(cwd, config, trusted);
    Ok(options)
}

/// [`load_prompt_options`] without the skills (a session keeps its own).
pub fn load_prompt_files(
    cwd: &Path,
    config: &AgentConfig,
    trusted: bool,
) -> Result<PromptOptions, String> {
    let home = &config.home;
    let custom_prompt = prompt_setting(
        &config.custom_system_prompt,
        &config.custom_system_prompt_file,
        || load_prompt_file(SYSTEM_PROMPT_FILE, "SYSTEM.md", cwd, home, trusted),
    )?;
    let append_system_prompt = prompt_setting(
        &config.append_system_prompt,
        &config.append_system_prompt_file,
        || {
            load_prompt_file(
                APPEND_SYSTEM_PROMPT_FILE,
                "APPEND_SYSTEM.md",
                cwd,
                home,
                trusted,
            )
        },
    )?;
    let context_files = if config.no_context_files {
        Vec::new()
    } else {
        discover_context_files(cwd, home)
    };
    Ok(PromptOptions {
        custom_prompt,
        append_system_prompt,
        context_files,
        skills: Vec::new(),
        git_status: None,
        agents_guideline: None,
        script_only_tools: Vec::new(),
        swarm_mode: false,
        plan_mode: None,
        pdd_kit: None,
        intelligent_ui: None,
        avatar_persona: None,
    })
}

/// The built-in skills of pi-rust: the folder name and the `SKILL.md` text. Each is a copy
/// of the skill of pi-python (`packages/pi-agent-cli/pi_agent_cli/builtin_skills/`), and a
/// test keeps the two the same. `skill-creator` is not here: it tells how to install skills
/// for pi-python.
pub const BUILTIN_SKILLS: &[(&str, &str)] = &[(
    "correction-to-check",
    include_str!("../builtin_skills/correction-to-check/SKILL.md"),
)];

/// The folders of the built-in skills, under `<home>/builtin-skills/` (the model reads a
/// skill with the `read` tool, so each needs a file). A file is written again only when its
/// text is not the one of this build. A skill whose file cannot be written is left out.
fn builtin_skill_paths(home: &Path) -> Vec<String> {
    if home.as_os_str().is_empty() {
        return Vec::new();
    }
    let root = home.join("builtin-skills");
    BUILTIN_SKILLS
        .iter()
        .filter_map(|(name, text)| {
            let dir = root.join(name);
            let file = dir.join("SKILL.md");
            let current = std::fs::read(&file).is_ok_and(|bytes| bytes == text.as_bytes());
            if !current {
                let written = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, text));
                if let Err(error) = written {
                    tracing::warn!(%error, path = %file.display(), "a built-in skill could not be written");
                    return None;
                }
            }
            Some(posix_path(&dir))
        })
        .collect()
}

/// The skills of `load_session_resources`: the built-in skills (when `[skills]
/// include_builtin` is on), then the `[skills]` folders (one relative to the project only
/// when it is trusted), one skill per name (the last found wins, so a configured skill
/// replaces a built-in one), by name.
pub fn load_session_skills(cwd: &Path, config: &AgentConfig, trusted: bool) -> Vec<Skill> {
    let cwd = realpath(cwd);
    let mut paths: Vec<String> = if config.include_builtin_skills {
        builtin_skill_paths(&config.home)
    } else {
        Vec::new()
    };
    paths.extend(
        config
            .skills_dirs
            .iter()
            .filter(|item| trusted || !is_project_relative_path(item))
            .map(|item| posix_path(&expand_config_path(item, &cwd))),
    );
    if paths.is_empty() {
        return Vec::new();
    }
    let mut by_name = BTreeMap::new();
    for skill in load_skills(&paths).skills {
        by_name.insert(skill.name.clone(), skill);
    }
    // `[skills] disabled` drops a skill after the merge, as `factory.py` does.
    for name in &config.disabled_skills {
        by_name.remove(name);
    }
    by_name.into_values().collect()
}

/// `build_system_prompt`, then the harness's `build_harness_system_prompt` (the text is
/// stripped; skills are added when no `<available_skills>` block is there yet).
pub fn build_system_prompt(cwd: &Path, tools: &[&str], options: &PromptOptions) -> String {
    let prompt = build_coding_prompt(cwd, tools, options);
    let prompt = if prompt.is_empty() {
        "You are a helpful assistant.".to_string()
    } else {
        prompt.trim().to_string()
    };
    if prompt.contains("<available_skills>") || options.skills.is_empty() {
        return prompt;
    }
    let skills = format_skills_for_system_prompt(&options.skills);
    format!("{prompt}{skills}")
}

fn append_project_context(prompt: String, context_files: &[ContextFile]) -> String {
    if context_files.is_empty() {
        return prompt;
    }
    let mut parts = vec![
        prompt,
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
    parts.join("\n")
}

fn append_git_status(prompt: String, git_status: Option<&str>) -> String {
    match git_status {
        Some(status) if !status.is_empty() => format!("{prompt}\n\n{status}"),
        _ => prompt,
    }
}

fn build_coding_prompt(cwd: &Path, tools: &[&str], options: &PromptOptions) -> String {
    let prompt_cwd = cwd.display().to_string().replace('\\', "/");
    let append_section: String = [
        options.append_system_prompt.as_deref(),
        options.avatar_persona.as_deref(),
        options.pdd_kit.as_deref(),
        options.intelligent_ui.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|a| !a.is_empty())
    .map(|a| format!("\n\n{a}"))
    .collect();
    let has = |n: &str| tools.contains(&n);

    if let Some(custom) = options.custom_prompt.as_deref().filter(|c| !c.is_empty()) {
        let mut prompt = format!("{custom}{append_section}");
        prompt = append_project_context(prompt, &options.context_files);
        prompt = append_git_status(prompt, options.git_status.as_deref());
        if has("read") && !options.skills.is_empty() {
            prompt.push_str(&format_skills_for_system_prompt(&options.skills));
        }
        prompt.push_str(&format!("\nCurrent working directory: {prompt_cwd}\n"));
        return prompt;
    }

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
    if has("bash") && !has("grep") && !has("find") && !has("ls") {
        add("Use bash for file operations like ls, rg, find");
    }
    for name in tools {
        if let Some((_, lines)) = tool_prompt(name) {
            for line in lines {
                add(line);
            }
            if *name == crate::task::NAME
                && let Some(agents) = options.agents_guideline.as_deref()
            {
                add(agents);
            }
            if *name == zycode_web::fetch::NAME && has(zycode_web::search::NAME) {
                add(zycode_web::fetch::WITH_SEARCH_GUIDELINE);
            }
            if *name == crate::swarm::NAME && options.swarm_mode {
                add(crate::swarm::MODE_GUIDELINE);
            }
            if *name == crate::plan::SUBMIT_NAME
                && let Some(pdd) = options.plan_mode
            {
                add(crate::plan::MODE_GUIDELINE);
                if pdd {
                    add(crate::plan::MODE_GUIDELINE_PDD);
                }
            }
        }
    }
    if !visible.is_empty() {
        add(PARALLEL_TOOL_CALLS_GUIDELINE);
    }
    add("Be concise in your responses");
    let script_only = |n: &str| options.script_only_tools.iter().any(|tool| tool == n);
    if ["bash", "find", "grep", "ls"]
        .iter()
        .any(|n| has(n) || script_only(n))
    {
        add(WORKSPACE_SCOPE_GUIDELINE);
    }
    add("Show file paths clearly when working with files");
    add(VERIFIED_CLAIMS_GUIDELINE);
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
    prompt.push_str(&append_section);
    prompt = append_project_context(prompt, &options.context_files);
    prompt = append_git_status(prompt, options.git_status.as_deref());
    if has("read") && !options.skills.is_empty() {
        prompt.push_str(&format_skills_for_system_prompt(&options.skills));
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
        let options = PromptOptions {
            context_files: files,
            ..Default::default()
        };
        let prompt = build_system_prompt(&sub, &["read", "bash"], &options);
        assert!(prompt.contains("- read: Read file contents\n- bash: Execute bash commands"));
        assert!(prompt.contains("- Use bash for file operations like ls, rg, find"));
        assert!(prompt.contains("<project_instructions path="));
        assert!(prompt.contains("be nice"));
        let shown = sub.display().to_string().replace('\\', "/");
        assert!(prompt.ends_with(&format!("Current working directory: {shown}")));
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The tree of the cross-check with `pi-python`: with it, `load_system_prompt_options`
    /// and `build_coding_agent_harness_system_prompt` gave this prompt, apart from the
    /// built-in skill that pi-rust does not have.
    #[test]
    fn a_trusted_project_prompt_is_the_one_pi_python_builds() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = realpath(project.path());
        write(
            &root,
            ".pi/SYSTEM.md",
            "Project system prompt.\r\nSecond line.\n",
        );
        write(&root, ".pi/APPEND_SYSTEM.md", "Project append.\n");
        write(&root, "AGENTS.md", "Be <careful> & kind.\n");
        write(
            &root,
            "skills/demo/SKILL.md",
            "---\nname: demo\ndescription: A demo skill\n---\nDo the demo.\n",
        );
        let home_root = realpath(home.path());
        write(&home_root, "agent/APPEND_SYSTEM.md", "Global append.\n");
        write(&home_root, "agent/AGENTS.md", "Global agents file.\n");
        write(
            &home_root,
            "myskills/tidy/SKILL.md",
            "---\nname: tidy\ndescription: Keep 'things' tidy\n---\nTidy.\n",
        );
        let mine = posix_path(&home_root.join("myskills"));
        write(
            &home_root,
            "agent.toml",
            &format!(
                "[skills]\npaths = [\"skills\", \"{mine}\"]\ninclude_builtin = false\n[git]\nenabled = false\n"
            ),
        );
        let config = crate::config::load_config(&home_root);
        let tools = ["read", "bash", "edit", "write", "grep", "find", "ls"];

        let options = load_prompt_options(&root, &config, true).unwrap();
        let prompt = build_system_prompt(&root, &tools, &options);
        let cwd = posix_path(&root);
        // A context file is named as Python's `str(path.resolve())` writes it (backslashes on
        // Windows); the skills and the working directory have forward slashes.
        let global_agents = home_root.join("agent").join("AGENTS.md");
        let project_agents = root.join("AGENTS.md");
        let expected = format!(
            "Project system prompt.\nSecond line.\n\n\nProject append.\n\n\n<project_context>\n\n\
             Project-specific instructions and guidelines:\n\n\
             <project_instructions path=\"{global_agents}\">\nGlobal agents file.\n\n</project_instructions>\n\n\
             <project_instructions path=\"{project_agents}\">\nBe <careful> & kind.\n\n</project_instructions>\n\n\
             </project_context>\n\n\
             The following skills provide specialized instructions for specific tasks.\n\
             Use the read tool to load a skill's file when the task matches its description.\n\
             When a skill file references a relative path, resolve it against the skill directory (parent of SKILL.md / dirname of the path) and use that absolute path in tool commands.\n\n\
             <available_skills>\n  <skill>\n    <name>demo</name>\n    <description>A demo skill</description>\n    \
             <location>{cwd}/skills/demo/SKILL.md</location>\n  </skill>\n  <skill>\n    <name>tidy</name>\n    \
             <description>Keep &apos;things&apos; tidy</description>\n    <location>{mine}/tidy/SKILL.md</location>\n  \
             </skill>\n</available_skills>\nCurrent working directory: {cwd}",
            global_agents = global_agents.display(),
            project_agents = project_agents.display(),
        );
        assert_eq!(prompt, expected);

        // Untrusted: no project prompt file, no project-relative skills; the global append
        // file and the user's own skills stay.
        let options = load_prompt_options(&root, &config, false).unwrap();
        let prompt = build_system_prompt(&root, &tools, &options);
        assert!(
            prompt.starts_with("You are an expert coding assistant"),
            "{prompt}"
        );
        assert!(!prompt.contains("Project system prompt") && !prompt.contains("Project append"));
        assert!(
            prompt.contains("\n\nGlobal append.\n\n\n<project_context>"),
            "{prompt}"
        );
        assert!(!prompt.contains("<name>demo</name>") && prompt.contains("<name>tidy</name>"));
        assert!(prompt.contains("- Keep edits[].oldText as small as possible while still being unique in the file. Do not pad with large unchanged regions.\n"));
    }

    /// The lines `pi-python` writes for the tools of `pi-web-access` (its `prompt_snippet`
    /// and `prompt_guidelines`), after those of the built-in tools.
    #[test]
    fn the_web_tools_are_listed_and_guided_as_in_pi_python() {
        let tools = [
            "read",
            "bash",
            "edit",
            "write",
            "grep",
            "find",
            "ls",
            "web_search",
            "fetch_url",
        ];
        let prompt = build_system_prompt(Path::new("/w"), &tools, &PromptOptions::default());
        assert!(
            prompt.contains(
                "- ls: List directory contents\n\
             - web_search: Search the web for real-time information\n\
             - fetch_url: Fetch and read the contents of a URL\n\n"
            ),
            "{prompt}"
        );
        // As in pi-python: the guidelines of the extension tools, then the parallel calls line.
        let expected = format!(
            "- Use write only for new files or complete rewrites.\n\
             - Use web_search when the user asks about current events, recent news, or information that may not be in your training data.\n\
             - Prefer web_search over guessing when you are unsure about facts.\n\
             - Use fetch_url to read the full content of a web page when you have a specific URL.\n\
             - Combine with web_search: search first, then fetch relevant URLs for details.\n\
             - {PARALLEL_TOOL_CALLS_GUIDELINE}\n\
             - Be concise in your responses\n"
        );
        assert!(prompt.contains(&expected), "{prompt}");
    }

    /// Without a search provider a session has only `fetch_url`: no line then names a tool that
    /// the model does not have.
    #[test]
    fn without_web_search_no_line_names_it() {
        let tools = ["read", "bash", "fetch_url"];
        let prompt = build_system_prompt(Path::new("/w"), &tools, &PromptOptions::default());
        assert!(
            prompt.contains("- Use fetch_url to read the full content of a web page"),
            "{prompt}"
        );
        assert!(!prompt.contains("web_search"), "{prompt}");
    }

    /// `pi-rust` has no `workflow` (plan section 5, RM-4), so what it says about `task` in each
    /// request does not name one.
    #[test]
    fn the_task_tool_does_not_name_a_workflow() {
        let tools = ["read", "bash", crate::task::NAME];
        let prompt = build_system_prompt(Path::new("/w"), &tools, &PromptOptions::default());
        assert!(
            prompt.contains("Do not use it for one read or one search; do those yourself.\n"),
            "{prompt}"
        );
        assert!(!prompt.contains("workflow"), "{prompt}");
    }

    /// The lines of `pi-goal-x` (its snippets and `GOAL_SYSTEM_GUIDELINES`), as `pi-python`
    /// writes them for the tools in the order of a turn of `pi-rust`.
    #[test]
    fn the_goal_tools_are_listed_and_guided_as_in_pi_python() {
        let tools = [
            "read",
            "bash",
            "edit",
            "write",
            "grep",
            "find",
            "ls",
            "goal_update",
            "goal_complete",
            "web_search",
            "fetch_url",
        ];
        let prompt = build_system_prompt(Path::new("/w"), &tools, &PromptOptions::default());
        assert!(
            prompt.contains(
                "- ls: List directory contents\n\
             - goal_update: Report progress on a goal step (mark as pending/in_progress/done/blocked)\n\
             - goal_complete: Mark the current goal as completed and provide a summary\n\
             - web_search: Search the web for real-time information\n"
            ),
            "{prompt}"
        );
        assert!(
            prompt.contains(
                "- Use write only for new files or complete rewrites.\n\
             - Goal mode starts only when the user runs /goal <description>. Call goal_update and goal_complete only while a goal is active.\n\
             - While a goal is active, break it into discrete, actionable steps and call goal_update after each step (status='blocked' with details when you hit a blocker).\n\
             - When every step of an active goal is done, call goal_complete with a summary of what was accomplished.\n\
             - Use web_search when the user asks about current events"
            ),
            "{prompt}"
        );
    }

    #[test]
    fn settings_come_before_files_and_a_missing_file_is_an_error() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        write(project.path(), ".pi/SYSTEM.md", "from the project");
        write(project.path(), "AGENTS.md", "context");
        write(
            home.path(),
            "agent.toml",
            "[prompt]\ncustom_system_prompt = \"from the setting\"\nappend_system_prompt_file = \"~/no/such/file.md\"\nno_context_files = true\n",
        );
        let config = crate::config::load_config(home.path());
        let error = load_prompt_options(project.path(), &config, true).unwrap_err();
        assert!(error.contains("file.md"), "{error}");

        write(home.path(), "append.md", "appended");
        let file = posix_path(&home.path().join("append.md"));
        write(
            home.path(),
            "agent.toml",
            &format!(
                "[prompt]\ncustom_system_prompt = \"from the setting\"\nappend_system_prompt_file = \"{file}\"\nno_context_files = true\n[skills]\ninclude_builtin = false\n"
            ),
        );
        let config = crate::config::load_config(home.path());
        let options = load_prompt_options(project.path(), &config, true).unwrap();
        assert!(options.context_files.is_empty());
        let prompt = build_system_prompt(project.path(), &["read"], &options);
        let cwd = posix_path(project.path());
        // A custom prompt ends with a new line that the harness strips.
        assert_eq!(
            prompt,
            format!("from the setting\n\nappended\nCurrent working directory: {cwd}")
        );
    }

    #[test]
    fn the_built_in_skill_is_the_one_pi_python_ships() {
        let python = include_str!(
            "../../../packages/pi-agent-cli/pi_agent_cli/builtin_skills/correction-to-check/SKILL.md"
        );
        let names: Vec<&str> = BUILTIN_SKILLS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["correction-to-check"]);
        // `lines()` also takes the CRLF of a Windows checkout.
        assert!(BUILTIN_SKILLS[0].1.lines().eq(python.lines()));
    }

    #[test]
    fn built_in_skills_load_first_and_a_configured_skill_replaces_them() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let config = crate::config::load_config(home.path());
        assert!(config.include_builtin_skills);

        let skills = load_session_skills(project.path(), &config, false);
        let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["correction-to-check"]);
        let file = home
            .path()
            .join("builtin-skills")
            .join("correction-to-check")
            .join("SKILL.md");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), BUILTIN_SKILLS[0].1);
        assert!(
            skills[0]
                .file_path
                .ends_with("/correction-to-check/SKILL.md")
        );
        assert!(skills[0].content.contains("Should I add this check?"));
        let prompt = build_system_prompt(
            project.path(),
            &["read"],
            &PromptOptions {
                skills: skills.clone(),
                ..PromptOptions::default()
            },
        );
        assert!(prompt.contains("<name>correction-to-check</name>"));

        // A changed file is written again with the text of this build.
        std::fs::write(&file, "old text").unwrap();
        load_session_skills(project.path(), &config, false);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), BUILTIN_SKILLS[0].1);

        // A configured skill with the same name replaces the built-in one.
        write(
            home.path(),
            "mine/correction-to-check/SKILL.md",
            "---\nname: correction-to-check\ndescription: Mine\n---\nMy body\n",
        );
        let mine = posix_path(&home.path().join("mine"));
        write(
            home.path(),
            "agent.toml",
            &format!("[skills]\npaths = [\"{mine}\"]\n"),
        );
        let config = crate::config::load_config(home.path());
        let skills = load_session_skills(project.path(), &config, false);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].description, "Mine");

        // `include_builtin = false` leaves them out.
        write(
            home.path(),
            "agent.toml",
            "[skills]\ninclude_builtin = false\n",
        );
        let config = crate::config::load_config(home.path());
        assert!(load_session_skills(project.path(), &config, false).is_empty());
    }

    #[test]
    fn disabled_skills_are_left_out_whatever_folder_they_come_from() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        for name in ["keep", "drop"] {
            write(
                home.path(),
                &format!("mine/{name}/SKILL.md"),
                &format!("---\nname: {name}\ndescription: {name}\n---\nBody\n"),
            );
        }
        let mine = posix_path(&home.path().join("mine"));
        let names = |toml: &str| {
            write(home.path(), "agent.toml", toml);
            let config = crate::config::load_config(home.path());
            let skills = load_session_skills(project.path(), &config, false);
            (
                skills.into_iter().map(|s| s.name).collect::<Vec<_>>(),
                config.notes.clone(),
            )
        };

        // A configured skill and a built-in one; names are trimmed; an unknown name is no error.
        let (got, notes) = names(&format!(
            "[skills]\npaths = [\"{mine}\"]\ndisabled = [\" drop \", \"correction-to-check\", \"none\"]\n"
        ));
        assert_eq!(got, ["keep"]);
        assert!(notes.iter().all(|n| !n.contains("disabled in [skills]")));

        // An empty list, or a false value, leaves every skill in, with no note.
        for value in ["[]", "false", "\"\""] {
            let (got, notes) = names(&format!(
                "[skills]\npaths = [\"{mine}\"]\ndisabled = {value}\n"
            ));
            assert_eq!(got, ["correction-to-check", "drop", "keep"], "{value}");
            assert!(
                notes.iter().all(|n| !n.contains("disabled in [skills]")),
                "{value}"
            );
        }

        // Any other value is ignored with a note (`config.py`).
        let (got, notes) = names(&format!(
            "[skills]\npaths = [\"{mine}\"]\ndisabled = \"drop\"\n"
        ));
        assert_eq!(got, ["correction-to-check", "drop", "keep"]);
        assert!(
            notes
                .iter()
                .any(|n| n
                    == "disabled in [skills] must be a list of skill names, and it is ignored.")
        );
    }

    #[test]
    fn prompt_asks_for_independent_tool_calls_in_one_response() {
        let cwd = Path::new("/work");
        let line = format!("- {PARALLEL_TOOL_CALLS_GUIDELINE}\n- Be concise in your responses");
        let prompt = build_system_prompt(cwd, &["read", "bash"], &PromptOptions::default());
        assert_eq!(prompt.matches(PARALLEL_TOOL_CALLS_GUIDELINE).count(), 1);
        assert!(prompt.contains(&line));
        let no_tools = build_system_prompt(cwd, &[], &PromptOptions::default());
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
        let line = format!("- {VERIFIED_CLAIMS_GUIDELINE}");
        assert!(python.lines().any(|l| l == line));
        let line = format!("- {WORKSPACE_SCOPE_GUIDELINE}");
        assert!(python.lines().any(|l| l == line));
    }

    #[test]
    fn prompt_constrains_search_to_workspace() {
        let cwd = Path::new("/work");
        let prompt = build_system_prompt(cwd, &["read", "bash"], &PromptOptions::default());
        assert_eq!(prompt.matches(WORKSPACE_SCOPE_GUIDELINE).count(), 1);
        assert!(prompt.contains("or a tool result or a skill names a path there"));
        let no_tools = build_system_prompt(cwd, &[], &PromptOptions::default());
        assert!(!no_tools.contains(WORKSPACE_SCOPE_GUIDELINE));
    }

    /// Rule U4: the line comes last, with or without tools.
    #[test]
    fn prompt_asks_to_claim_verified_only_for_commands_that_ran() {
        let cwd = Path::new("/work");
        let line = format!(
            "- Show file paths clearly when working with files\n- {VERIFIED_CLAIMS_GUIDELINE}\n"
        );
        for tools in [&["read", "bash"][..], &[][..]] {
            let prompt = build_system_prompt(cwd, tools, &PromptOptions::default());
            assert_eq!(prompt.matches(VERIFIED_CLAIMS_GUIDELINE).count(), 1);
            assert!(prompt.contains(&line), "{prompt}");
        }
    }

    #[test]
    fn intelligent_ui_prompt_is_included_only_when_negotiated() {
        let cwd = Path::new("/work");
        let block = zycode_protocol::render_intelligent_ui_prompt(
            &[
                "Card".into(),
                "Row".into(),
                "Metric".into(),
                "Slider".into(),
                "Button".into(),
                "Text".into(),
            ],
            false,
        )
        .expect("base catalog should render");
        let without = build_system_prompt(cwd, &["read"], &PromptOptions::default());
        assert!(!without.contains(&block));

        let with = build_system_prompt(
            cwd,
            &["read"],
            &PromptOptions {
                intelligent_ui: Some(block.clone()),
                ..PromptOptions::default()
            },
        );
        assert!(with.contains(&block));
    }

    #[test]
    fn switching_builtin_avatars_leaves_system_prompt_byte_identical() {
        let cwd = Path::new("/work");
        let home = tempfile::tempdir().unwrap();
        let baseline = build_system_prompt(cwd, &["read", "bash"], &PromptOptions::default());

        // Switching across every built-in preset, changing display names, hiding the avatar,
        // or storing draft persona text while persona_enabled=false must NOT change a single byte.
        let cases = [
            zycode_protocol::AvatarConfig {
                enabled: true,
                name: "Pipi".to_owned(),
                active_id: "preset:pipi".to_owned(),
                persona_enabled: false,
                persona: String::new(),
                ..zycode_protocol::AvatarConfig::default()
            },
            zycode_protocol::AvatarConfig {
                enabled: true,
                name: "Mochi".to_owned(),
                active_id: "preset:mochi".to_owned(),
                persona_enabled: false,
                persona: String::new(),
                ..zycode_protocol::AvatarConfig::default()
            },
            zycode_protocol::AvatarConfig {
                enabled: true,
                name: "Kuro".to_owned(),
                active_id: "preset:kuro".to_owned(),
                persona_enabled: false,
                persona: String::new(),
                ..zycode_protocol::AvatarConfig::default()
            },
            zycode_protocol::AvatarConfig {
                enabled: false,
                name: "Custom Display Name".to_owned(),
                active_id: "preset:kuro".to_owned(),
                persona_enabled: false,
                persona: "Draft persona not opted in.".to_owned(),
                ..zycode_protocol::AvatarConfig::default()
            },
        ];

        for cfg in &cases {
            zycode_protocol::save_avatar_config(home.path(), cfg).unwrap();
            let loaded = zycode_protocol::inspect_avatar_config(home.path());
            let opts = PromptOptions {
                avatar_persona: zycode_protocol::render_avatar_persona_prompt(&loaded),
                ..PromptOptions::default()
            };
            let prompt = build_system_prompt(cwd, &["read", "bash"], &opts);
            assert_eq!(
                prompt.as_bytes(),
                baseline.as_bytes(),
                "system prompt must stay byte-identical for avatar config {cfg:?}"
            );
        }
    }

    #[test]
    fn avatar_persona_is_included_only_when_opted_in_without_display_name() {
        let cwd = Path::new("/work");
        let home = tempfile::tempdir().unwrap();
        let baseline = build_system_prompt(cwd, &["read"], &PromptOptions::default());
        assert!(!baseline.contains("## Assistant Persona"));
        assert!(!baseline.contains("## Assistant Identity"));

        let cfg = zycode_protocol::AvatarConfig {
            enabled: false,
            name: "Marlo".to_owned(),
            active_id: "preset:mochi".to_owned(),
            persona_enabled: true,
            persona: "Calm and direct coding partner.".to_owned(),
            ..zycode_protocol::AvatarConfig::default()
        };
        zycode_protocol::save_avatar_config(home.path(), &cfg).unwrap();
        let loaded = zycode_protocol::inspect_avatar_config(home.path());
        let block = zycode_protocol::render_avatar_persona_prompt(&loaded)
            .expect("opted-in persona should render");
        assert_eq!(
            block,
            "## Assistant Persona\nCalm and direct coding partner."
        );
        assert!(!block.contains("Marlo"));

        let with_persona = build_system_prompt(
            cwd,
            &["read"],
            &PromptOptions {
                avatar_persona: Some(block.clone()),
                ..PromptOptions::default()
            },
        );
        assert!(with_persona.contains(&block));
        assert!(!with_persona.contains("Marlo"));
    }
}
