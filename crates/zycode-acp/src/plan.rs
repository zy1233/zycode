//! Plan mode: the model plans first, the user approves the plan, then the model writes code
//! (design: Claude Doc "Plan 模式设计", 2026-12-23; the user reversed decision D10 of
//! `docs/specs/2026-11-02-auto-mode-design.md` on that day).
//!
//! Plan mode sits on top of the permission mode of the session (its *base*: `ask`, `auto` or
//! `always-approve`). While it is on, [`decide`] answers before the base mode does, so
//! `always-approve` does not skip it. The base mode is back when the user approves the plan or
//! leaves Plan mode.
//!
//! * Plain Plan mode: `edit` and `write` are refused. The model gives the plan as text.
//! * PDD Plan mode (the PDD Kit environment is loaded): the plan is a file in `plans/`, and the
//!   model may write contracts in source files after the user said yes, once for each file.
//!
//! It is not a sandbox: a `bash` command that the user allows can still write files.
//!
//! `pi_agent_cli/plan_mode.py` is the same module in `pi-python`: the rules and the texts here
//! and there are the same (`test_plan_mode.py`, `tests/conformance/plan_mode/rules.json`).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::sync::LockExt as _;
use zycode_core::tool::{ExecutionMode, UpdateSink};
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};
use zycode_safety::{Flavor, FsProbe as _, RealFs};

use crate::config::PermissionMode;

/// The value of the `mode` option and the `modeId` of Plan mode.
pub const MODE_ID: &str = "plan";
pub const MODE_NAME: &str = "Plan";
pub const MODE_DESCRIPTION: &str = "Plan first. Write code only after you approve the plan.";
/// The `modeId` that leaves Plan mode and keeps the base mode (the pager's "Plan off").
pub const LEAVE_MODE_ID: &str = "default";

/// The custom entry that keeps Plan mode in the session file: `{"on": bool}`.
pub const ENTRY_TYPE: &str = "plan_state";

pub const COMMAND: &str = "plan";
pub const COMMAND_DESCRIPTION: &str =
    "Plan first, write code after you approve the plan: /plan <task>, or on | off";
pub const COMMAND_USAGE: &str = "Usage: /plan <task> plans that task. /plan on and /plan off turn Plan mode on and off for this session.";
pub const COMMAND_ON: &str = "Plan mode is on. The agent reads and plans; it writes no code until you approve the plan. Shell commands can still ask you, and a command that you allow can write files. /plan off leaves Plan mode.";
pub const COMMAND_OFF: &str = "Plan mode is off. No plan was approved.";

pub const ENTER_NAME: &str = "enter_plan";
pub const ENTER_SNIPPET: &str = "Turn on Plan mode: plan first, write code after the user approves";
pub const ENTER_DESCRIPTION: &str = "Turn on Plan mode for this session. In Plan mode you read, ask and plan, and you write no code until the user approves the plan that you give with `submit_plan`.";
pub const ENTER_GUIDELINE: &str = "Call `enter_plan` before you write code when the task changes several files in ways that depend on each other, when the request leaves an important choice open, or when the change is hard to undo. Do not call it for a small change, a question, or when the user told you to go ahead.";
pub const SUBMIT_NAME: &str = "submit_plan";
pub const SUBMIT_SNIPPET: &str = "Give the user the plan to approve (only in Plan mode)";
pub const SUBMIT_DESCRIPTION: &str = "Give the user the finished plan to approve. Works only in Plan mode. Pass `plan` with the whole plan as Markdown, or, for a PDD Kit plan, `path` with the plan file in `plans/`. When the user approves, Plan mode ends and you can write code.";

/// The line of the system prompt while Plan mode is on.
pub const MODE_GUIDELINE: &str = "Plan mode is on. Read, search and ask, then call `submit_plan` with a short plan: what changes, in which files, in what order, and how you will check it. Do not write code before the user approves the plan; do not write files with `bash` either.";
/// The line after it when the PDD Kit environment is loaded.
pub const MODE_GUIDELINE_PDD: &str = "PDD Kit is on. For work that `pdd-kit-manual` sends to `pdd-plan`, follow that skill: write `plans/` and `research/`, and in source files write only signatures, contracts, specs and planning stubs, no implementation. Then call `submit_plan` with the `path` of the plan file. For small work, call `submit_plan` with `plan`.";

pub const REFUSED_EDIT: &str = "Plan mode is on, so no file was changed. Finish the plan and call `submit_plan`; you can write files after the user approves it.";
pub const REFUSED_SUBAGENT_EDIT: &str =
    "Plan mode is on, so a sub-agent cannot change files. Give the text back to the main agent.";
pub const REFUSED_REMEMBER: &str =
    "Plan mode is on, so no note was saved. Call `remember` after the user approves the plan.";
pub const REFUSED_SWARM: &str =
    "Plan mode is on, and `swarm` writes code. Finish the plan and call `submit_plan` first.";
pub const NOT_ON: &str = "Plan mode is not on, so there is no plan to approve. Go on with the work, or call `enter_plan` first.";
pub const ALREADY_ON: &str = "Plan mode is on already. Go on with the plan.";
pub const USER_LEFT: &str =
    "The user turned Plan mode off in this turn. Do not turn it on again; go on without it.";
pub const ENTERED: &str = "Plan mode is on. Read, search and ask what you need; write no code. When the plan is ready, call `submit_plan`.";
pub const NOT_APPROVED: &str = "The user did not approve the plan, so write no code for it. Stop now and wait for the user's next message; it says what to change.";
pub const NOT_APPROVED_LEFT: &str = "The user did not approve the plan and turned Plan mode off. Stop now and wait for the user's next message.";

/// The notes in the title of a question that Plan mode asks.
pub const NOTE: &str = "Plan mode";
pub const NOTE_CONTRACT: &str = "Plan mode: first change of this file";
pub const NOTE_OUTSIDE: &str = "Plan mode: outside the project";

/// The option ids of the two questions. A yes counts only with an id of the question itself:
/// a client can add options of its own (`zypi` adds `enable-always-approve`).
pub const OPTION_APPROVE: &str = "approve-plan";
pub const OPTION_APPROVE_AUTO: &str = "approve-plan-auto";
pub const OPTION_KEEP_PLANNING: &str = "reject-plan";
pub const OPTION_ALLOW_FILE: &str = "allow-file-in-plan";
pub const OPTION_ALLOW_FILE_NAME: &str = "Allow this file until the plan is approved";

pub const MAX_PLAN_CHARS: usize = 200_000;
const MAX_OPEN_QUESTIONS: usize = 20;
/// The folders of a PDD Kit project that a plan writes without a question.
const PDD_FOLDERS: [&str; 3] = ["plans", "research", ".pdd-kit"];
const PLAN_FOLDER: &str = "plans";

// --------------------------------------------------------------------------- the rules

/// One tool call for the rules.
#[derive(Debug, Clone, Copy)]
pub struct PlanCall<'a> {
    pub name: &'a str,
    pub args: &'a Value,
    /// The tool declares itself harmless (Invariant 8).
    pub harmless: bool,
    pub subagent: bool,
}

/// What the rules know of the session.
#[derive(Debug, Clone, Copy)]
pub struct PlanContext<'a> {
    /// The session's folder.
    pub cwd: &'a Path,
    /// The PDD Kit environment is loaded.
    pub pdd: bool,
    pub base: PermissionMode,
    /// The files (real paths) that the user allowed until the plan is approved.
    pub allowed: &'a HashSet<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanVerdict {
    /// Run it with no question.
    Run,
    /// The base mode decides, as if Plan mode were off.
    Base,
    /// Run it when the Auto rules (not the model) show that the command only reads, else ask.
    ReadOnlyShell,
    /// Ask the user. With a file, the user can allow it until the plan is approved.
    Ask {
        note: &'static str,
        file: Option<PathBuf>,
    },
    /// Refuse it with this text for the model.
    Refuse(&'static str),
}

/// Plan mode's answer for one call. Anything that it does not know is asked about.
pub fn decide(call: &PlanCall<'_>, context: &PlanContext<'_>) -> PlanVerdict {
    match call.name {
        "edit" | "write" => return decide_edit(call, context),
        "swarm" => return PlanVerdict::Refuse(REFUSED_SWARM),
        "remember" => return PlanVerdict::Refuse(REFUSED_REMEMBER),
        _ => {}
    }
    if call.harmless {
        return PlanVerdict::Run;
    }
    let ask = PlanVerdict::Ask {
        note: NOTE,
        file: None,
    };
    match call.name {
        "bash" => {
            let command = call.args.get("command").and_then(Value::as_str);
            if context.pdd && command.is_some_and(is_pdd_check) {
                PlanVerdict::Base
            } else if context.base == PermissionMode::Ask {
                ask
            } else {
                PlanVerdict::ReadOnlyShell
            }
        }
        // Each call inside them comes back here.
        "task" | "workflow" | "codemode" | "advisor" => PlanVerdict::Base,
        _ => ask,
    }
}

fn decide_edit(call: &PlanCall<'_>, context: &PlanContext<'_>) -> PlanVerdict {
    if call.subagent {
        return PlanVerdict::Refuse(REFUSED_SUBAGENT_EDIT);
    }
    if !context.pdd {
        return PlanVerdict::Refuse(REFUSED_EDIT);
    }
    let Some(path) = call.args.get("path").and_then(Value::as_str) else {
        return PlanVerdict::Ask {
            note: NOTE,
            file: None,
        };
    };
    let Some(real) = real_target(path, context.cwd) else {
        return PlanVerdict::Ask {
            note: NOTE,
            file: None,
        };
    };
    let root = real_path(context.cwd);
    if PDD_FOLDERS.iter().any(|f| is_below(&real, &root.join(f))) {
        return PlanVerdict::Run;
    }
    if !is_below(&real, &root) {
        return PlanVerdict::Ask {
            note: NOTE_OUTSIDE,
            file: None,
        };
    }
    if context.allowed.contains(&real) {
        return PlanVerdict::Run;
    }
    PlanVerdict::Ask {
        note: NOTE_CONTRACT,
        file: Some(real),
    }
}

fn is_below(path: &Path, folder: &Path) -> bool {
    path != folder && path.starts_with(folder)
}

/// The real path (links followed, `..` gone, also for a part that does not exist yet).
pub fn real_path(path: &Path) -> PathBuf {
    let real = RealFs.realpath(&path.to_string_lossy());
    PathBuf::from(Flavor::host().normpath(&real))
}

/// The real file that `edit` or `write` changes for `path`; `None` for no usable path.
pub fn real_target(path: &str, cwd: &Path) -> Option<PathBuf> {
    if path.trim().is_empty() || path.contains('\0') {
        return None;
    }
    let path = if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        zycode_safety::expanduser(path)
    } else {
        path.to_string()
    };
    Some(real_path(&zycode_tools::paths::resolve_to_cwd(&path, cwd)))
}

/// Whether a command is one PDD Kit check with nothing else: `pdd-kit tool ...` (not an install
/// or an update), `cargo verus ...` or `cargo-verus ...`. A character that the shell gives a
/// meaning makes it something else.
pub fn is_pdd_check(command: &str) -> bool {
    if command.contains([
        ';', '|', '&', '<', '>', '`', '$', '(', ')', '{', '}', '\n', '\r', '\\', '#', '!', '"',
        '\'', '~',
    ]) {
        return false;
    }
    let words: Vec<&str> = command.split_whitespace().collect();
    match words.as_slice() {
        ["pdd-kit", "tool", rest @ ..] => {
            !rest.is_empty() && !rest.iter().any(|w| matches!(*w, "install" | "update"))
        }
        ["cargo", "verus", ..] | ["cargo-verus", ..] => true,
        _ => false,
    }
}

// --------------------------------------------------------------------------- the state

/// Plan mode of one session.
#[derive(Debug, Default)]
pub struct Plan {
    on: AtomicBool,
    /// The user left Plan mode since their last message: the model may not enter it again.
    left_by_user: AtomicBool,
    /// Plan mode was on when the session opened, so the list of changes starts there.
    restored: AtomicBool,
    allowed: Mutex<HashSet<PathBuf>>,
    /// The text of each file before its first change in Plan mode; `None`: it did not exist.
    originals: Mutex<BTreeMap<PathBuf, Option<String>>>,
}

impl Plan {
    /// Plan mode when a session opens: the last `plan_state` entry of the file. A session that
    /// was planning goes on planning: else its start mode could let code through that no user
    /// approved.
    pub fn restored(entries: &[Map<String, Value>]) -> Self {
        let on = entries
            .iter()
            .rev()
            .find(|e| {
                e.get("type").and_then(Value::as_str) == Some("custom")
                    && e.get("customType").and_then(Value::as_str) == Some(ENTRY_TYPE)
            })
            .and_then(|e| e.get("data"))
            .and_then(|d| d.get("on"))
            .and_then(Value::as_bool)
            == Some(true);
        let plan = Plan::default();
        plan.on.store(on, Ordering::SeqCst);
        plan.restored.store(on, Ordering::SeqCst);
        plan
    }

    pub fn on(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }

    /// Turn Plan mode on or off; `true` when that changed it. What it knew of the files goes.
    pub fn set(&self, on: bool) -> bool {
        if self.on.swap(on, Ordering::SeqCst) == on {
            return false;
        }
        self.restored.store(false, Ordering::SeqCst);
        self.allowed.lock_ignore_poison().clear();
        self.originals.lock_ignore_poison().clear();
        true
    }

    pub fn user_left(&self) {
        self.left_by_user.store(true, Ordering::SeqCst);
    }

    /// The user wrote a message: the model may enter Plan mode again.
    pub fn new_message(&self) {
        self.left_by_user.store(false, Ordering::SeqCst);
    }

    pub fn was_left_by_user(&self) -> bool {
        self.left_by_user.load(Ordering::SeqCst)
    }

    pub fn allowed(&self) -> HashSet<PathBuf> {
        self.allowed.lock_ignore_poison().clone()
    }

    pub fn allow_file(&self, file: PathBuf) {
        self.allowed.lock_ignore_poison().insert(file);
    }

    /// Keep the text of a file before its first change in Plan mode.
    pub fn note_change(&self, file: &Path) {
        let mut originals = self.originals.lock_ignore_poison();
        if !originals.contains_key(file) {
            originals.insert(file.to_path_buf(), read_lossy(file));
        }
    }

    /// The files that `edit` and `write` changed in Plan mode, with the lines added and removed.
    pub fn changes(&self, cwd: &Path) -> Vec<Change> {
        let root = real_path(cwd);
        self.originals
            .lock_ignore_poison()
            .iter()
            .filter_map(|(file, before)| {
                let now = read_lossy(file);
                if now == *before {
                    return None;
                }
                let (added, removed) = line_counts(
                    before.as_deref().unwrap_or(""),
                    now.as_deref().unwrap_or(""),
                );
                Some(Change {
                    path: file
                        .strip_prefix(&root)
                        .unwrap_or(file)
                        .to_string_lossy()
                        .replace('\\', "/"),
                    added,
                    removed,
                })
            })
            .collect()
    }

    /// Plan mode is on since the session opened, so the list of changes starts there.
    pub fn was_restored(&self) -> bool {
        self.restored.load(Ordering::SeqCst)
    }
}

/// The data of a `plan_state` entry.
pub fn entry_data(on: bool) -> Value {
    json!({ "on": on })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub added: usize,
    pub removed: usize,
}

fn read_lossy(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// The lines that a change adds and removes, as `difflib.unified_diff` counts them.
fn line_counts(before: &str, after: &str) -> (usize, usize) {
    use zycode_tools::difflib::{lines_keepends, unified_diff};
    let diff = unified_diff(&lines_keepends(before), &lines_keepends(after), "a", "b", 0);
    // The first two lines are the file headers.
    let lines = diff.lines().skip(2);
    let (mut added, mut removed) = (0, 0);
    for line in lines {
        match line.as_bytes().first() {
            Some(b'+') => added += 1,
            Some(b'-') => removed += 1,
            _ => {}
        }
    }
    (added, removed)
}

// --------------------------------------------------------------------------- the plan

/// How ready a plan is (`planStatus` of PDD Kit): the first line of a PDD plan says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStatus {
    /// Text with no PDD status line.
    Plain,
    Draft,
    Ready,
}

pub fn plan_status(markdown: &str) -> PlanStatus {
    let first = markdown.trim_start().lines().next().unwrap_or("");
    let Some(rest) = first
        .get(..7)
        .filter(|head| head.eq_ignore_ascii_case("status:"))
        .map(|_| &first[7..])
    else {
        return PlanStatus::Plain;
    };
    let value = rest.trim_matches([' ', '\t']);
    let value = value.strip_suffix('.').unwrap_or(value).to_lowercase();
    match value.as_str() {
        "draft" => PlanStatus::Draft,
        "ready to prove" => PlanStatus::Ready,
        _ => PlanStatus::Plain,
    }
}

/// The questions of `## Decisions` that nobody answered: each top-level item of the list with a
/// question mark and no `**Answer:**`, on one line.
pub fn open_questions(markdown: &str) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    let mut inside = false;
    let mut current: Option<String> = None;
    for line in markdown.lines() {
        if line.starts_with("# ") || line.starts_with("## ") {
            items.extend(current.take());
            inside = line.trim_end() == "## Decisions";
            continue;
        }
        if !inside {
            continue;
        }
        if let Some(text) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            items.extend(current.take());
            current = Some(text.trim().to_string());
        } else if line.starts_with([' ', '\t']) && !line.trim().is_empty() {
            if let Some(item) = current.as_mut() {
                item.push(' ');
                item.push_str(line.trim());
            }
        } else {
            items.extend(current.take());
        }
    }
    items.extend(current);
    items.retain(|i| i.contains('?') && !i.contains("**Answer:**"));
    items.truncate(MAX_OPEN_QUESTIONS);
    items
}

/// A plan that the model gave: the text the user sees is the text that was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submitted {
    pub text: String,
    /// The PDD plan file, relative to the project (`plans/<key>.md`).
    pub pdd_path: Option<String>,
    pub status: PlanStatus,
}

/// The arguments of `submit_plan`: exactly one of `plan` and `path`. The file is read from disk.
pub fn read_submission(args: &Value, cwd: &Path, pdd: bool) -> Result<Submitted, String> {
    let field = |name: &str| {
        args.get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    };
    let (text, pdd_path) = match (field("plan"), field("path")) {
        (Some(_), Some(_)) => return Err("Give `plan` or `path`, not both.".into()),
        (None, None) => {
            return Err(
                "Give `plan` with the plan as Markdown, or `path` with a PDD Kit plan file.".into(),
            );
        }
        (Some(plan), None) => (plan.to_string(), None),
        (None, Some(path)) => {
            if !pdd {
                return Err("`path` is for a PDD Kit plan, and PDD Kit is not on in this session. Give the plan as text in `plan`.".into());
            }
            let root = real_path(cwd);
            let real = real_target(path, cwd)
                .filter(|p| is_below(p, &root.join(PLAN_FOLDER)))
                .filter(|p| p.extension().is_some_and(|e| e == "md"))
                .ok_or("`path` must be a `.md` file in the `plans/` folder of the project.")?;
            let text = std::fs::read_to_string(&real)
                .map_err(|_| format!("The plan file could not be read: {path}"))?;
            if text.trim().is_empty() {
                return Err(format!("The plan file is empty: {path}"));
            }
            let relative = real
                .strip_prefix(&root)
                .unwrap_or(&real)
                .to_string_lossy()
                .replace('\\', "/");
            (text, Some(relative))
        }
    };
    if text.chars().count() > MAX_PLAN_CHARS {
        return Err(format!(
            "The plan is too long. The limit is {MAX_PLAN_CHARS} characters."
        ));
    }
    // Only a file of `plans/` can be a plan to prove: text in the call has passed no check.
    let status = match &pdd_path {
        Some(_) => match plan_status(&text) {
            PlanStatus::Plain => PlanStatus::Draft,
            status => status,
        },
        None => PlanStatus::Plain,
    };
    Ok(Submitted {
        text,
        pdd_path,
        status,
    })
}

/// Save the text of a plain plan in `<home>/plans/`; the path, or `None` when that failed.
pub fn save_plan(home: &Path, session_id: &str, text: &str) -> Option<PathBuf> {
    let folder = home.join(PLAN_FOLDER);
    std::fs::create_dir_all(&folder).ok()?;
    for n in 1..1000 {
        let path = folder.join(format!("{session_id}-{n}.md"));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        match file {
            Ok(mut file) => {
                use std::io::Write as _;
                return file.write_all(text.as_bytes()).ok().map(|()| path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

/// The question about a plan, for `session/request_permission`.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub title: String,
    pub approve: &'static str,
    /// Offer "and use Auto": only when the base mode is `ask`.
    pub offer_auto: bool,
    /// The plan, then the open questions and the changed files, as Markdown.
    pub markdown: String,
    pub raw_input: Value,
}

/// Build the question. `path` is what the user can open: the PDD plan or the saved copy.
pub fn question(
    submitted: &Submitted,
    path: Option<&str>,
    pdd: bool,
    base: PermissionMode,
    changes: &[Change],
    partial: bool,
) -> Question {
    let open = match submitted.pdd_path {
        Some(_) => open_questions(&submitted.text),
        None => Vec::new(),
    };
    let approve = match (submitted.status, pdd) {
        (PlanStatus::Ready, _) if open.is_empty() => "Prove this plan",
        (PlanStatus::Ready, _) => "Prove it with these assumptions",
        (PlanStatus::Draft, _) => "Implement it, do not prove it",
        (PlanStatus::Plain, true) => "Implement it, then check it with PDD Kit",
        (PlanStatus::Plain, false) => "Start implementing",
    };
    let title = match submitted.status {
        PlanStatus::Ready => "Plan ready to prove",
        PlanStatus::Draft => "Plan (draft: not reviewed or not checked)",
        PlanStatus::Plain => "Plan ready",
    };
    let mut markdown = submitted.text.trim_end().to_string();
    if !open.is_empty() {
        markdown.push_str("\n\n---\n\n**Open questions (the plan assumes an answer):**\n");
        for item in &open {
            markdown.push_str(&format!("\n- {item}"));
        }
    }
    if !changes.is_empty() {
        let since = if partial {
            " since this session was opened"
        } else {
            ""
        };
        markdown.push_str(&format!(
            "\n\n---\n\n**Files changed in Plan mode{since}:**\n"
        ));
        for change in changes {
            markdown.push_str(&format!(
                "\n- `{}` +{} -{}",
                change.path, change.added, change.removed
            ));
        }
    }
    let mut raw = Map::new();
    if let Some(path) = path {
        raw.insert("path".into(), path.into());
    }
    raw.insert("plan".into(), markdown.clone().into());
    Question {
        title: title.into(),
        approve,
        offer_auto: base == PermissionMode::Ask,
        markdown,
        raw_input: Value::Object(raw),
    }
}

/// The options of the question. Exactly one is `allow_once`: a client with one "Allow" button
/// takes that one, and it never changes the base mode.
pub fn question_options(question: &Question) -> Value {
    let mut options = vec![json!({
        "optionId": OPTION_APPROVE, "name": question.approve, "kind": "allow_once",
    })];
    if question.offer_auto {
        options.push(json!({
            "optionId": OPTION_APPROVE_AUTO,
            "name": format!("{}, and use Auto", question.approve),
            "kind": "allow_always",
        }));
    }
    options.push(json!({
        "optionId": OPTION_KEEP_PLANNING, "name": "Keep planning", "kind": "reject_once",
    }));
    Value::Array(options)
}

/// The result for the model when the user approved the plan.
pub fn approved_text(submitted: &Submitted, path: Option<&str>, pdd: bool) -> String {
    match (&submitted.pdd_path, submitted.status) {
        (Some(plan), PlanStatus::Ready) => format!(
            "The user asked to prove `{plan}` under its recorded assumptions. Plan mode is off. Record `approved` for this plan with `pdd-kit tool progress record`, then go on with the `pdd-prove` skill."
        ),
        (Some(plan), _) => format!(
            "The user approved implementing `{plan}`. This is not a request to prove it: its status is not `ready to prove`, so do not record `approved` and do not call anything proven. Plan mode is off. Implement the plan, run the tests and the checks, and say which guarantees are only tested."
        ),
        (None, _) => {
            let mut text =
                "The user approved the plan. Plan mode is off. Implement it now.".to_string();
            if let Some(path) = path {
                text.push_str(&format!(" The plan is saved in {path}."));
            }
            if pdd {
                text.push_str(" After that, check the code with PDD Kit: start with the `pdd-kit-manual` skill, run its tests and checks, and say what is proven and what is only tested.");
            }
            text
        }
    }
}

// --------------------------------------------------------------------------- the command

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command<'a> {
    Usage,
    On,
    Off,
    Task(&'a str),
}

pub fn parse_command(args: &str) -> Command<'_> {
    let args = args.trim();
    match args.to_lowercase().as_str() {
        "" => Command::Usage,
        "on" => Command::On,
        "off" => Command::Off,
        _ => Command::Task(args),
    }
}

/// The user's message for `/plan <task>`.
pub fn command_prompt(task: &str) -> String {
    format!("Plan this task. Do not implement it before I approve the plan.\n\n{task}")
}

// --------------------------------------------------------------------------- the tools

/// What the two tools need of the session.
#[async_trait]
pub trait PlanHost: Send + Sync {
    /// The model asks for Plan mode; the text for the model.
    async fn enter_plan(&self, reason: &str) -> Result<String, String>;
    /// Put a plan to the user.
    async fn submit_plan(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: &CancellationToken,
    ) -> Result<ToolResult, String>;
}

/// `enter_plan`: no question, because Plan mode only makes the rules stricter.
pub struct EnterPlanTool(pub Arc<dyn PlanHost>);
/// `submit_plan`: its question is the approval itself.
pub struct SubmitPlanTool(pub Arc<dyn PlanHost>);

/// They change only the agent's own state.
const OWN_STATE: ToolAnnotations = ToolAnnotations {
    read_only_hint: None,
    destructive_hint: Some(false),
    idempotent_hint: None,
    open_world_hint: Some(false),
};

#[async_trait]
impl AgentTool for EnterPlanTool {
    fn name(&self) -> &str {
        ENTER_NAME
    }
    fn label(&self) -> &str {
        "Enter Plan mode"
    }
    fn description(&self) -> &str {
        ENTER_DESCRIPTION
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "reason": {"type": "string", "maxLength": 200,
                    "description": "Why a plan comes first, in one short sentence for the user."},
            },
            "required": ["reason"],
        })
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(OWN_STATE)
    }
    /// The calls after it in the same message are judged in Plan mode.
    fn execution_mode(&self) -> Option<ExecutionMode> {
        Some(ExecutionMode::Sequential)
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        args: Value,
        _signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let reason = args.get("reason").and_then(Value::as_str).unwrap_or("");
        self.0.enter_plan(reason).await.map(ToolResult::text)
    }
}

#[async_trait]
impl AgentTool for SubmitPlanTool {
    fn name(&self) -> &str {
        SUBMIT_NAME
    }
    fn label(&self) -> &str {
        "Submit the plan"
    }
    fn description(&self) -> &str {
        SUBMIT_DESCRIPTION
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "plan": {"type": "string",
                    "description": "The whole plan as Markdown: what changes, in which files, in what order, and how you will check it."},
                "path": {"type": "string",
                    "description": "Only with PDD Kit: the plan file, for example `plans/refunds/issue_refund.md`."},
            },
        })
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(OWN_STATE)
    }
    fn execution_mode(&self) -> Option<ExecutionMode> {
        Some(ExecutionMode::Sequential)
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        self.0.submit_plan(tool_call_id, args, &signal).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/conformance/plan_mode/rules.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::create_dir(dir.path().join("plans")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "fn a() {}\n").unwrap();
        dir
    }

    fn name_of(verdict: &PlanVerdict) -> String {
        match verdict {
            PlanVerdict::Run => "run".into(),
            PlanVerdict::Base => "base".into(),
            PlanVerdict::ReadOnlyShell => "read_only_shell".into(),
            PlanVerdict::Ask { .. } => "ask".into(),
            PlanVerdict::Refuse(text) => match *text {
                REFUSED_EDIT => "refuse:edit",
                REFUSED_SUBAGENT_EDIT => "refuse:subagent_edit",
                REFUSED_SWARM => "refuse:swarm",
                REFUSED_REMEMBER => "refuse:remember",
                other => panic!("an unknown refusal: {other}"),
            }
            .into(),
        }
    }

    /// The table that `pi-python` runs too: each row of the design, in each base mode.
    #[test]
    fn the_rules_are_those_of_the_shared_table() {
        let dir = project();
        let root = real_path(dir.path());
        let table = fixture();
        let rows = table["rules"].as_array().unwrap();
        assert!(rows.len() > 200, "the table is not empty");
        for row in rows {
            let allowed: HashSet<PathBuf> = row["allowed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| root.join(p.as_str().unwrap()))
                .collect();
            let verdict = decide(
                &PlanCall {
                    name: row["name"].as_str().unwrap(),
                    args: &row["args"],
                    harmless: row["harmless"].as_bool().unwrap(),
                    subagent: row["subagent"].as_bool().unwrap(),
                },
                &PlanContext {
                    cwd: dir.path(),
                    pdd: row["pdd"].as_bool().unwrap(),
                    base: PermissionMode::parse(row["base"].as_str().unwrap()).unwrap(),
                    allowed: &allowed,
                },
            );
            assert_eq!(name_of(&verdict), row["expect"].as_str().unwrap(), "{row}");
            if let PlanVerdict::Ask { note, file } = verdict {
                assert_eq!(note, row["note"].as_str().unwrap(), "{row}");
                let expected = row.get("file").map(|f| root.join(f.as_str().unwrap()));
                assert_eq!(file, expected, "{row}");
            }
        }
    }

    #[test]
    fn pdd_checks_statuses_and_open_questions_are_those_of_the_shared_table() {
        let table = fixture();
        for (key, expected) in [("yes", true), ("no", false)] {
            for command in table["pdd_checks"][key].as_array().unwrap() {
                let command = command.as_str().unwrap();
                assert_eq!(is_pdd_check(command), expected, "{command:?}");
            }
        }
        for row in table["statuses"].as_array().unwrap() {
            let expected = match row[1].as_str().unwrap() {
                "ready" => PlanStatus::Ready,
                "draft" => PlanStatus::Draft,
                _ => PlanStatus::Plain,
            };
            assert_eq!(plan_status(row[0].as_str().unwrap()), expected, "{row}");
        }
        for row in table["open_questions"].as_array().unwrap() {
            assert_eq!(
                json!(open_questions(row[0].as_str().unwrap())),
                row[1],
                "{row}"
            );
        }
    }

    /// A link in `plans/` that leads to a source file is that source file.
    #[cfg(unix)]
    #[test]
    fn a_link_in_plans_does_not_open_the_source_files() {
        let dir = project();
        let root = real_path(dir.path());
        std::os::unix::fs::symlink(root.join("src/lib.rs"), root.join("plans/a.md")).unwrap();
        std::os::unix::fs::symlink(root.join("src/new.rs"), root.join("plans/b.md")).unwrap();
        let context = PlanContext {
            cwd: &root,
            pdd: true,
            base: PermissionMode::AlwaysApprove,
            allowed: &HashSet::new(),
        };
        for (path, target) in [("plans/a.md", "src/lib.rs"), ("plans/b.md", "src/new.rs")] {
            let args = json!({ "path": path });
            let call = PlanCall {
                name: "write",
                args: &args,
                harmless: false,
                subagent: false,
            };
            assert_eq!(
                decide(&call, &context),
                PlanVerdict::Ask {
                    note: NOTE_CONTRACT,
                    file: Some(root.join(target))
                },
                "{path}"
            );
        }
    }

    #[test]
    fn a_submission_has_one_of_plan_and_path_and_the_file_is_in_plans() {
        let dir = project();
        let cwd = dir.path();
        std::fs::write(cwd.join("plans/a.md"), "Status: ready to prove\n\n# A\n").unwrap();
        std::fs::write(cwd.join("plans/none.md"), "# No status\n").unwrap();
        std::fs::write(cwd.join("plans/empty.md"), " \n").unwrap();
        std::fs::write(cwd.join("notes.md"), "Status: ready to prove\n").unwrap();
        let read = |args: Value, pdd: bool| read_submission(&args, cwd, pdd);
        let ready = read(json!({"path": "plans/a.md"}), true).unwrap();
        assert_eq!(ready.status, PlanStatus::Ready);
        assert_eq!(ready.pdd_path.as_deref(), Some("plans/a.md"));
        assert_eq!(ready.text, "Status: ready to prove\n\n# A\n");
        // No status line in a plan file: it is not ready.
        let draft = read(json!({"path": "plans/none.md"}), true).unwrap();
        assert_eq!(draft.status, PlanStatus::Draft);
        // Text that says it is ready is not: only a file of `plans/` can be.
        let text = read(json!({"plan": "Status: ready to prove\n"}), true).unwrap();
        assert_eq!(text.status, PlanStatus::Plain);
        for (args, pdd) in [
            (json!({}), true),
            (json!({"plan": "  "}), true),
            (json!({"plan": "a", "path": "plans/a.md"}), true),
            (json!({"path": "plans/a.md"}), false),
            (json!({"path": "notes.md"}), true),
            (json!({"path": "plans/../notes.md"}), true),
            (json!({"path": "plans/missing.md"}), true),
            (json!({"path": "plans/empty.md"}), true),
            (json!({"path": "plans"}), true),
            (json!({"plan": "x".repeat(MAX_PLAN_CHARS + 1)}), false),
        ] {
            assert!(read(args.clone(), pdd).is_err(), "{args} {pdd}");
        }
        assert!(read(json!({"plan": "x".repeat(MAX_PLAN_CHARS)}), false).is_ok());
    }

    #[test]
    fn the_buttons_follow_the_state_of_the_plan() {
        let plan = |text: &str, path: Option<&str>, status| Submitted {
            text: text.into(),
            pdd_path: path.map(str::to_string),
            status,
        };
        let open = "Status: ready to prove\n## Decisions\n- Half up? Assumes yes.\n";
        let cases = [
            (
                plan("p", None, PlanStatus::Plain),
                false,
                "Start implementing",
            ),
            (
                plan("p", None, PlanStatus::Plain),
                true,
                "Implement it, then check it with PDD Kit",
            ),
            (
                plan("p", Some("plans/a.md"), PlanStatus::Ready),
                true,
                "Prove this plan",
            ),
            (
                plan(open, Some("plans/a.md"), PlanStatus::Ready),
                true,
                "Prove it with these assumptions",
            ),
            (
                plan("p", Some("plans/a.md"), PlanStatus::Draft),
                true,
                "Implement it, do not prove it",
            ),
        ];
        for (submitted, pdd, label) in &cases {
            for base in [
                PermissionMode::Ask,
                PermissionMode::Auto,
                PermissionMode::AlwaysApprove,
            ] {
                let question = question(submitted, Some("p.md"), *pdd, base, &[], false);
                let options = question_options(&question);
                let options = options.as_array().unwrap();
                assert_eq!(options[0]["name"], *label);
                assert_eq!(options[0]["kind"], "allow_once");
                let once = options.iter().filter(|o| o["kind"] == "allow_once").count();
                assert_eq!(once, 1, "a client with one Allow button has one choice");
                let auto = options.iter().any(|o| o["optionId"] == OPTION_APPROVE_AUTO);
                assert_eq!(auto, base == PermissionMode::Ask);
                assert_eq!(options.last().unwrap()["kind"], "reject_once");
            }
        }
        let shown = question(
            &cases[3].0,
            Some("plans/a.md"),
            true,
            PermissionMode::Ask,
            &[Change {
                path: "src/lib.rs".into(),
                added: 3,
                removed: 1,
            }],
            false,
        );
        assert!(shown.markdown.contains("- Half up? Assumes yes."));
        assert!(shown.markdown.ends_with("- `src/lib.rs` +3 -1"));
        assert_eq!(shown.raw_input["path"], "plans/a.md");
        assert_eq!(shown.raw_input["plan"], shown.markdown);
    }

    /// Only a plan that is ready may lead to `approved` in PDD Kit.
    #[test]
    fn only_a_ready_plan_is_a_request_to_prove() {
        let text = |path: Option<&str>, status, pdd| {
            let submitted = Submitted {
                text: "p".into(),
                pdd_path: path.map(str::to_string),
                status,
            };
            approved_text(&submitted, path.or(Some("/h/plans/s-1.md")), pdd)
        };
        let ready = text(Some("plans/a.md"), PlanStatus::Ready, true);
        assert!(ready.contains("asked to prove `plans/a.md`") && ready.contains("pdd-prove"));
        let draft = text(Some("plans/a.md"), PlanStatus::Draft, true);
        assert!(draft.contains("do not record `approved`") && !draft.contains("pdd-prove"));
        let plain = text(None, PlanStatus::Plain, false);
        assert!(plain.contains("/h/plans/s-1.md") && !plain.contains("PDD"));
        assert!(text(None, PlanStatus::Plain, true).contains("pdd-kit-manual"));
    }

    #[test]
    fn the_changes_are_the_files_that_differ_from_before_plan_mode() {
        let dir = project();
        let root = real_path(dir.path());
        let plan = Plan::default();
        plan.set(true);
        let (lib, new, same) = (
            root.join("src/lib.rs"),
            root.join("src/new.rs"),
            root.join("x"),
        );
        plan.note_change(&lib);
        plan.note_change(&new);
        plan.note_change(&same);
        std::fs::write(&lib, "fn a() {}\nfn b() {}\n").unwrap();
        // The second change does not move the starting point.
        plan.note_change(&lib);
        std::fs::write(&lib, "fn c() {}\nfn b() {}\n").unwrap();
        std::fs::write(&new, "one\ntwo\n").unwrap();
        let change = |path: &str, added, removed| Change {
            path: path.into(),
            added,
            removed,
        };
        assert_eq!(
            plan.changes(&root),
            [change("src/lib.rs", 2, 1), change("src/new.rs", 2, 0)]
        );
        plan.allow_file(lib);
        plan.set(false);
        plan.set(true);
        assert!(plan.changes(&root).is_empty() && plan.allowed().is_empty());
    }

    #[test]
    fn the_last_entry_of_the_file_says_if_plan_mode_is_on() {
        let entry = |on: Value| match json!({"type": "custom", "customType": ENTRY_TYPE, "data": on})
        {
            Value::Object(map) => map,
            _ => unreachable!(),
        };
        assert!(!Plan::restored(&[]).on());
        let on = Plan::restored(&[entry(entry_data(false)), entry(entry_data(true))]);
        assert!(on.on() && on.was_restored());
        assert!(!Plan::restored(&[entry(entry_data(true)), entry(entry_data(false))]).on());
        assert!(!Plan::restored(&[entry(json!({"on": "yes"}))]).on());
    }

    #[test]
    fn a_saved_plan_never_replaces_another() {
        let home = tempfile::tempdir().unwrap();
        let first = save_plan(home.path(), "s", "one").unwrap();
        let second = save_plan(home.path(), "s", "two").unwrap();
        assert_eq!(first, home.path().join("plans/s-1.md"));
        assert_eq!(std::fs::read_to_string(first).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(second).unwrap(), "two");
    }

    #[test]
    fn the_command_takes_a_task_on_and_off() {
        assert_eq!(parse_command("  "), Command::Usage);
        assert_eq!(parse_command(" ON "), Command::On);
        assert_eq!(parse_command("off"), Command::Off);
        assert_eq!(parse_command(" off by one "), Command::Task("off by one"));
    }
}
