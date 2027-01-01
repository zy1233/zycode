//! The Auto permission mode in one session (`pi_agent_cli.auto_mode`).
//!
//! `zycode_safety::decide` judges one call from a context. This module is what a session needs
//! around it:
//!
//! * It builds the context for each decision (on a blocking thread: it reads files), and checks
//!   the parts of it that the rules cannot check themselves when Auto starts and when a call
//!   comes (a project folder that is not there, a `PATH` with a relative entry, a `bash` tool
//!   that does not run bash). While a check fails, every call that is not harmless asks.
//! * It keeps the calls of one assistant message in order: decide, run, decide, run. The rules
//!   judge a call on the files as they are at that moment, so a call must not be judged before
//!   the earlier call of its message has run. The agent runs calls one by one while Auto is on,
//!   and the guard in `decide` asks about a call that would be judged too early.
//! * It keeps the record of the decisions (`pi.auto_decision` entries of the session file, and
//!   the command `/auto-log`), and the limits of the `bash` calls that Auto let through.
//! * It gives a `bash` call that the rules leave open to the model step
//!   (`zycode_safety::classifier`) when `classifier = "model"`: with the user's own messages of
//!   the session, which it keeps. With `classifier = "rules"` such a call asks.
//!
//! Fail closed: an error, a timeout or an unreadable state is an ASK, never an ALLOW (invariant
//! 9b). A floor rule is never overridden by the model: the rules answer first, and only a call
//! that they leave open reaches it. Auto guards what a call writes or runs, not what it reads or
//! sends. It is not a sandbox.
//!
//! `pi-rust` has no workflow sub-agents. A call that Auto judges is a call of the session itself,
//! of a `task` sub-agent (`subagent` in the record), whose working folder is the `origin_cwd` of
//! the rules, or of a script of `codemode` (`codemode` in the record). The calls of a script are
//! judged with their real arguments, one by one and in the order of the script.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::stream::ToolSpec;
use zycode_core::tool::{ToolResult, UpdateSink};
use zycode_core::{AgentTool, ExecutionMode, ToolAnnotations};
use zycode_safety::classifier::{
    ClassifierRequest, MAX_TIMEOUT_SECONDS, ModelClassifier, ModelTarget, Timeouts, UserMessageLog,
    policy_hash,
};
use zycode_safety::{
    AutoContext, Outcome, Reason, RuleDecision, ToolCall, decide, decide_rules_only,
    default_protected_globs, is_absolute_folder, pytext,
};
use zycode_tools::BashLimits;

use crate::config::{AgentConfig, AutoClassifier};
use crate::trust::gated_project_resources;

pub const AUDIT_ENTRY_TYPE: &str = "pi.auto_decision";
pub const LOG_COMMAND: &str = "auto-log";
pub const LOG_COMMAND_DESCRIPTION: &str = "Show what Auto decided in this session";
const LOG_LINES: usize = 20;

/// A decision reads files on a blocking thread. A file system that hangs must not hold the
/// turn for ever: the call asks instead.
pub const DECISION_TIMEOUT_SECONDS: f64 = 20.0;

const MAX_LIMITS_HELD: usize = 256;

/// What Auto decided for one call: `Allow` or `Ask` (Auto never blocks).
#[derive(Clone, Debug, PartialEq)]
pub struct AutoVerdict {
    pub outcome: Outcome,
    /// `rule`, `floor`, `model` or `error`.
    pub by: String,
    pub reason: Reason,
    pub rule_id: String,
    pub ms: u64,
    /// `model` when the call went to the model step, else `rules`.
    pub classifier: &'static str,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: f64,
    pub model: String,
    /// `session/cancel` ended the decision: the call is blocked, not put to the user.
    pub cancelled: bool,
}

impl AutoVerdict {
    pub fn allows(&self) -> bool {
        self.outcome == Outcome::Allow
    }

    fn ask(reason: Reason, rule_id: &str, by: &str) -> Self {
        Self {
            outcome: Outcome::Ask,
            by: by.to_string(),
            reason,
            rule_id: rule_id.to_string(),
            ms: 0,
            classifier: "rules",
            tokens_in: 0,
            tokens_out: 0,
            cost_usd: 0.0,
            model: String::new(),
            cancelled: false,
        }
    }

    fn of(decision: &RuleDecision) -> Self {
        let error = matches!(
            decision.reason,
            Reason::InternalError | Reason::CheckerUnavailable | Reason::CheckerUnreadable
        );
        let mut verdict = Self::ask(
            decision.reason,
            &decision.rule_id,
            if error { "error" } else { decision.by.as_str() },
        );
        verdict.outcome = decision.outcome;
        verdict
    }
}

/// The limits for the `bash` calls that Auto let through, by tool call id.
///
/// The Bash tool asks for the limits of a call just before it starts it (`take`), once: an id
/// that comes again finds nothing. A call that Auto did not let through (the user said yes to a
/// question) has none: the user chose it. An entry that is never taken (the call was blocked
/// later, or cancelled) is dropped when newer ones push it out.
#[derive(Default)]
pub struct BashLimitRegistry {
    held: Mutex<VecDeque<(String, BashLimits)>>,
}

impl BashLimitRegistry {
    pub fn put(&self, tool_call_id: &str, limits: BashLimits) {
        let mut held = self.held.lock_ignore_poison();
        held.retain(|(id, _)| id != tool_call_id);
        held.push_back((tool_call_id.to_string(), limits));
        while held.len() > MAX_LIMITS_HELD {
            held.pop_front();
        }
    }

    pub fn take(&self, tool_call_id: &str) -> Option<BashLimits> {
        let mut held = self.held.lock_ignore_poison();
        let at = held.iter().position(|(id, _)| id == tool_call_id)?;
        held.remove(at).map(|(_, limits)| limits)
    }

    pub fn clear(&self) {
        self.held.lock_ignore_poison().clear();
    }
}

// ----------------------------------------------------------------------- the checks

const PATH_SEPARATOR: char = if cfg!(windows) { ';' } else { ':' };

/// Why a `PATH` is not safe for Auto. An entry that is empty or relative means the project
/// folder to the shell: a file there can answer to a command name such as `git`, and the rules
/// judge the name. An unset `PATH` is the shell's own default and is fine.
pub fn path_problems(path_value: Option<&str>) -> Vec<String> {
    let Some(path_value) = path_value else {
        return Vec::new();
    };
    if path_value.split(PATH_SEPARATOR).all(is_absolute_folder) {
        return Vec::new();
    }
    vec![
        "PATH has an entry that is empty or not absolute, so a file of the project can run when a command name is typed. Remove that entry from PATH."
            .into(),
    ]
}

/// The file name of the shell of the Bash tool, in lower case and without `.exe`; `None` when
/// no shell is found.
fn shell_name(shell: Option<&Path>) -> Option<String> {
    let shell = shell?.to_string_lossy().replace('\\', "/");
    let name = shell.rsplit('/').next().unwrap_or("").to_lowercase();
    Some(name.strip_suffix(".exe").unwrap_or(&name).to_string())
}

fn bash_shell() -> Option<PathBuf> {
    zycode_tools::bash::shell_config(None)
        .ok()
        .map(|config| config.shell)
}

/// Why the Bash tool is not running bash. The rules read bash commands only.
pub fn shell_problems(shell: Option<&Path>) -> Vec<String> {
    match shell_name(shell) {
        None => vec!["The Bash tool cannot find a shell to run.".into()],
        Some(name) if name == "bash" => Vec::new(),
        Some(name) => vec![format!(
            "The Bash tool runs {}, not bash.",
            if name.is_empty() {
                "an unnamed shell"
            } else {
                &name
            }
        )],
    }
}

/// A folder name in the path of a shell that is Git for Windows or MSYS2. Any other name does
/// not count: a shell that is not known is read as the host reads it, and that is the side that
/// asks.
static DRIVE_SHELL_FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(portable)?git([-_ ]?for[-_ ]?windows)?|msys(2|32|64)?)$").expect("regex")
});

/// The mount points of the shell of the Bash tool that lead to a folder of the host.
///
/// The model writes the project folder as the shell reads it: `cd /c/work/app` in Git Bash. On
/// Windows the rules must read it that way too. Git Bash and MSYS2 have a mount point for each
/// drive (`/c` is `C:\`). The `bash.exe` of WSL has none, and Cygwin has none, so for them a
/// path is read as the host reads it. A shell that is not known has no mount points, and
/// neither has any host that is not Windows.
pub fn shell_mounts(shell: Option<&Path>, host_is_windows: bool) -> Vec<(String, String)> {
    if !host_is_windows {
        return Vec::new();
    }
    let Some(shell) = shell else {
        return Vec::new();
    };
    let text = shell.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut folders: Vec<&str> = text.split('\\').collect();
    folders.pop();
    if !folders
        .iter()
        .any(|folder| DRIVE_SHELL_FOLDER.is_match(folder))
    {
        return Vec::new();
    }
    ('a'..='z')
        .map(|letter| {
            (
                format!("/{letter}"),
                format!("{}:\\", letter.to_ascii_uppercase()),
            )
        })
        .collect()
}

/// Why the rules cannot trust `ctx`. Every folder in it has to be absolute (a relative one is
/// read from the folder of the process, not the project), and the project folder has to be
/// there.
pub fn context_problems(ctx: &AutoContext) -> Vec<String> {
    let mut problems = Vec::new();
    if !is_absolute_folder(&ctx.cwd) {
        problems.push("The project folder is not an absolute path.".to_string());
    } else if !Path::new(&ctx.cwd).is_dir() {
        problems.push("The project folder does not exist.".to_string());
    }
    if !is_absolute_folder(&ctx.home_dir) {
        problems.push("The home folder is not known, or it is not an absolute path.".to_string());
    }
    if !is_absolute_folder(&ctx.pi_home) {
        problems.push(
            "The folder of the agent's own files (ZYCODE_HOME / PI_HOME) is not an absolute path."
                .to_string(),
        );
    }
    for root in &ctx.extra_roots {
        if !is_absolute_folder(root) {
            problems.push(format!(
                "extra_roots in [auto] has a folder that is not absolute: {}.",
                pytext::repr(root)
            ));
        }
    }
    if !ctx.protected_paths.iter().all(|p| is_absolute_folder(p)) {
        problems.push("A protected file of the project is not an absolute path.".to_string());
    }
    if !ctx.shell_mounts.iter().all(|(_, f)| is_absolute_folder(f)) {
        problems.push("A mount point of the shell leads to a folder that is not absolute.".into());
    }
    problems
}

// ---------------------------------------------------------------------- the messages

pub const ENTRY_MESSAGE: &str = "Auto mode is on. These run with no question: tools that only read, edits inside the project folder, and shell commands that only read. These ask you first: anything outside the project folder or on the protected list, deletes, network use, secrets, and workflows (a model never overrides these). Auto never refuses a call by itself: you can always say yes. Auto does not guard what tools that only read can read (read, grep, find, ls, fetch_url, web_search). A sandbox is the boundary, not Auto. /auto-log shows what Auto decided.";

const RULES_ENTRY_SENTENCE: &str = " A shell command that Auto cannot show to be safe asks you too (the model step is off: classifier = \"rules\" in [auto]).";

fn model_entry_sentence(model: &str) -> String {
    format!(
        " A shell command that Auto cannot show to be safe is judged by a model, {model}. It gets your messages of this session and the command, and answers allow or ask. If it does not allow the command, does not answer in time, or answers in a way that Auto cannot read, you are asked."
    )
}

fn unknown_model_entry_sentence(model: &str) -> String {
    format!(
        " The model that [auto] names, \"{model}\", is not the id of a model in [model] or [[models]]: no model judges, so a shell command that Auto cannot show to be safe asks you (fix the id, or set classifier = \"rules\" in [auto])."
    )
}

const FROM_CONFIG_HINT: &str = " permission = \"auto\" in agent.toml means this mode. To run with no question at all, set permission = \"always-approve\".";

const MAX_SHOWN_ID_CHARS: usize = 64;

/// A model id from the settings as one line of printable text, cut at 64 characters: it goes
/// into a notice and into a log line. Nothing else of a model entry is ever shown with it (a
/// `base_url` or the name of a key variable can hold a secret).
pub fn shown_model_id(text: &str) -> String {
    let printable: String = text
        .chars()
        .map(|c| if pytext::is_printable(c) { c } else { ' ' })
        .collect();
    let line = pytext::split(&printable).collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_SHOWN_ID_CHARS {
        return line;
    }
    let head: String = line.chars().take(MAX_SHOWN_ID_CHARS - 3).collect();
    format!("{}...", head.trim_end_matches(pytext::is_space))
}

/// The `[auto] model` id that no `[model]` or `[[models]]` entry has, while the model step is
/// on: no model judges then, and every call that needs a judge asks.
pub fn unknown_judge(config: &AgentConfig) -> Option<&str> {
    (config.auto.classifier == AutoClassifier::Model && config.auto_model_is_unknown())
        .then_some(config.auto.model.as_str())
}

/// Which model judges, as words for the user: the `[auto] model` id, else the model of the
/// session (its id when it has one).
pub fn model_description(config: &AgentConfig, session_model_id: &str) -> String {
    let wanted = &config.auto.model;
    if !wanted.is_empty() {
        return format!("{wanted} (from [auto] model)");
    }
    if session_model_id.is_empty() {
        "the model of this session".into()
    } else {
        format!("the model of this session ({session_model_id})")
    }
}

/// The text for the user when a session is in Auto. `from_config`: the mode comes from
/// `permission = "auto"` in `agent.toml`, which meant "no question" in older versions.
pub fn entry_message(
    from_config: bool,
    classifier: AutoClassifier,
    model: &str,
    unknown_model: Option<&str>,
) -> String {
    let step = match (classifier, unknown_model) {
        (AutoClassifier::Rules, _) => RULES_ENTRY_SENTENCE.to_string(),
        (AutoClassifier::Model, Some(unknown)) if !unknown.is_empty() => {
            unknown_model_entry_sentence(&shown_model_id(unknown))
        }
        (AutoClassifier::Model, _) => model_entry_sentence(model),
    };
    let hint = if from_config { FROM_CONFIG_HINT } else { "" };
    format!("{ENTRY_MESSAGE}{step}{hint}")
}

/// The text for the user when Auto cannot check the session: what is wrong, and what it means.
/// One line each, so a client shows them as a list.
pub fn problems_message(problems: &[String]) -> String {
    let mut lines = vec![
        "Auto cannot check this session safely. It asks about every call that is not read-only until this is fixed:"
            .to_string(),
    ];
    lines.extend(problems.iter().map(|p| format!("- {p}")));
    lines.join("\n")
}

/// The text for the user about the values of `[auto]` that Auto cannot work with, in a session
/// that is not in Auto (the entry message of Auto lists them for a session that is).
pub fn config_problems_message(problems: &[String]) -> String {
    let mut lines = vec![
        "Settings in agent.toml that Auto cannot work with. When Auto is on, it asks about every call that is not read-only until they are fixed:"
            .to_string(),
    ];
    lines.extend(problems.iter().map(|p| format!("- {p}")));
    lines.join("\n")
}

/// `str(value)` of Python for a value of a record.
fn py_str(value: Option<&Value>) -> String {
    match value {
        None => "?".into(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(Value::Null) => "None".into(),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if !n.is_i64() && !n.is_u64() => zycode_safety::pyjson::float_repr(f),
            _ => n.to_string(),
        },
        Some(other) => other.to_string(),
    }
}

/// `str.ljust(width)`: padded with spaces to `width` characters.
fn ljust(text: &str, width: usize) -> String {
    let len = text.chars().count();
    format!("{text}{}", " ".repeat(width.saturating_sub(len)))
}

fn number(value: Option<&Value>) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(0.0)
}

/// The answer of `/auto-log`: counts, what the model step did, and the last decisions (oldest
/// first). `classifier` is the setting of `[auto]` now.
pub fn format_log(records: &[Value], classifier: AutoClassifier) -> String {
    let valid: Vec<&Map<String, Value>> = records.iter().filter_map(Value::as_object).collect();
    if valid.is_empty() {
        return "Auto has made no decisions in this session.".into();
    }
    let field = |record: &Map<String, Value>, key: &str| record.get(key).cloned();
    let count = |key: &str, value: &str| {
        valid
            .iter()
            .filter(|r| r.get(key).and_then(Value::as_str) == Some(value))
            .count()
    };
    let mut by_counts: HashMap<String, usize> = HashMap::new();
    for record in &valid {
        *by_counts.entry(py_str(record.get("by"))).or_default() += 1;
    }
    let shown = valid.len().min(LOG_LINES);
    let mut lines = vec![
        format!(
            "Auto decisions in this session: {} (allowed {}, asked {}).",
            valid.len(),
            count("outcome", "allow"),
            count("outcome", "ask")
        ),
        format!(
            "Decided by: {}.",
            ["rule", "floor", "model", "error"]
                .iter()
                .map(|name| format!("{name} {}", by_counts.get(*name).copied().unwrap_or(0)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        model_line(&valid, classifier),
        format!("Last {shown}, oldest first:"),
    ];
    for record in &valid[valid.len() - shown..] {
        lines.push(format!(
            "  {} {} {}  [{}]  {} ms",
            ljust(&py_str(field(record, "outcome").as_ref()), 5),
            ljust(&py_str(field(record, "tool").as_ref()), 8),
            py_str(field(record, "reason").as_ref()),
            py_str(field(record, "rule_id").as_ref()),
            py_str(field(record, "ms").as_ref()),
        ));
    }
    lines.join("\n")
}

/// What the model step did in the records. A record is of the model step when its `classifier`
/// is `model`: the model answered (`by` is `model`), or the step could not (`error`) or would
/// not (`floor`: the call was too long to send).
fn model_line(records: &[&Map<String, Value>], classifier: AutoClassifier) -> String {
    let judged: Vec<&&Map<String, Value>> = records
        .iter()
        .filter(|r| r.get("classifier").and_then(Value::as_str) == Some("model"))
        .collect();
    if judged.is_empty() {
        return match classifier {
            AutoClassifier::Model => {
                "Model: not called yet (the rules decided every call).".into()
            }
            AutoClassifier::Rules => {
                "Model: off (classifier = \"rules\"). A command that the rules cannot prove asks you."
                    .into()
            }
        };
    }
    let by =
        |r: &Map<String, Value>, value: &str| r.get("by").and_then(Value::as_str) == Some(value);
    let answered: Vec<_> = judged.iter().filter(|r| by(r, "model")).collect();
    let allowed = answered
        .iter()
        .filter(|r| r.get("outcome").and_then(Value::as_str) == Some("allow"))
        .count();
    let failed = judged.iter().filter(|r| by(r, "error")).count();
    let not_sent = judged.iter().filter(|r| by(r, "floor")).count();
    let tokens_in: f64 = judged.iter().map(|r| number(r.get("tokens_in"))).sum();
    let tokens_out: f64 = judged.iter().map(|r| number(r.get("tokens_out"))).sum();
    let cost: f64 = judged.iter().map(|r| number(r.get("cost_usd"))).sum();
    let mut times: Vec<i64> = judged.iter().map(|r| number(r.get("ms")) as i64).collect();
    times.sort_unstable();
    let parts = [
        format!(
            "Model: {} calls judged, {} answered (allowed {allowed}, asked {}), {failed} failed, {not_sent} not sent",
            judged.len(),
            answered.len(),
            answered.len() - allowed
        ),
        format!("tokens in {}, out {}", tokens_in as i64, tokens_out as i64),
        if cost > 0.0 {
            format!("cost ${cost:.5}")
        } else {
            "cost not reported".into()
        },
        format!(
            "time median {} ms, slowest {} ms",
            times[times.len() / 2],
            times[times.len() - 1]
        ),
    ];
    format!("{}.", parts.join("; "))
}

/// The text of a session entry that is a message of the role `user`; `None` for any other
/// entry. Only text blocks count: no image, no tool result.
pub fn user_text_of(entry: &Map<String, Value>) -> Option<String> {
    if entry.get("type").and_then(Value::as_str) != Some("message") {
        return None;
    }
    let message = entry.get("message")?.as_object()?;
    if message.get("role").and_then(Value::as_str) != Some("user") {
        return None;
    }
    match message.get("content")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => Some(
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect(),
        ),
        _ => None,
    }
}

// ------------------------------------------------------------------------ the session

/// What a decision reads of the session as it is now.
pub struct AutoInputs {
    pub config: AgentConfig,
    /// The session's project folder, as the client gave it.
    pub cwd: String,
    pub trusted: bool,
}

/// One call to decide: the `tool_call` of the loop.
pub struct AutoCall<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub input: &'a Value,
    pub annotations: Option<Value>,
    /// Whether the tool of that name is a built-in one (by identity, not by name).
    pub builtin: bool,
    /// The working folder of a `task` sub-agent, for a call of that sub-agent
    /// (`origin.kind = "subagent"` with its `cwd`); `None` for a call of the session itself.
    /// Relative paths of the call go there, and it has to be inside the project roots
    /// (`origin_cwd` of the rules). Such a call runs while the `task` call of the session is
    /// open, so the guard against a parallel batch does not apply to it: the sub-agent runs its
    /// calls one at a time.
    pub subagent_cwd: Option<&'a str>,
    /// The id of the `codemode` call whose script makes this call.
    pub script: Option<&'a str>,
}

/// Auto for one session. It is built for every session; [`AutoSession::enter`] turns it on.
pub struct AutoSession {
    active: AtomicBool,
    /// The problems that the check at the start found (`None`: not checked yet).
    start_problems: Mutex<Option<Vec<String>>>,
    /// One check at a time.
    check_lock: tokio::sync::Mutex<()>,
    open_calls: Mutex<HashMap<String, i64>>,
    pub limits: Arc<BashLimitRegistry>,
    user_messages: Mutex<UserMessageLog>,
    pub classifier: ModelClassifier,
    /// The records that wait for the end of the turn, when the session writes them.
    pending: Mutex<Vec<Value>>,
    /// The mode came from `permission = "auto"` in `agent.toml`: the first entry message says
    /// what that means now.
    from_config: AtomicBool,
    /// The time one decision may take: `None` is [`decision_budget`]. A test sets a short one.
    budget: Option<f64>,
    /// A test makes the session code fail inside a decision, to see that the call asks.
    #[cfg(test)]
    fault: AtomicBool,
}

impl AutoSession {
    /// `notify` gets a line for the user when the circuit breaker of the model step opens.
    pub fn new(notify: Option<Box<dyn Fn(String) + Send + Sync>>) -> Self {
        Self {
            active: AtomicBool::new(false),
            start_problems: Mutex::new(None),
            check_lock: tokio::sync::Mutex::new(()),
            open_calls: Mutex::new(HashMap::new()),
            limits: Arc::new(BashLimitRegistry::default()),
            user_messages: Mutex::new(UserMessageLog::default()),
            classifier: ModelClassifier::new(notify),
            pending: Mutex::new(Vec::new()),
            from_config: AtomicBool::new(false),
            budget: None,
            #[cfg(test)]
            fault: AtomicBool::new(false),
        }
    }

    pub fn active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn set_from_config(&self, on: bool) {
        self.from_config.store(on, Ordering::SeqCst);
    }

    /// Whether the mode came from `agent.toml`; the answer is given once.
    pub fn take_from_config(&self) -> bool {
        self.from_config.swap(false, Ordering::SeqCst)
    }

    /// Turn Auto on for the session and check the session. Returns the problems (empty: all
    /// fine). While there is one, every call that is not harmless asks.
    pub async fn enter(&self, inputs: &AutoInputs) -> Vec<String> {
        self.active.store(true, Ordering::SeqCst);
        *self.start_problems.lock_ignore_poison() = None;
        self.ensure_checked(inputs).await;
        self.problems(&inputs.config)
    }

    /// Turn Auto off.
    pub fn leave(&self) {
        self.active.store(false, Ordering::SeqCst);
        self.limits.clear();
    }

    /// What is wrong now (empty: nothing). Includes the checks that read the environment.
    pub fn problems(&self, config: &AgentConfig) -> Vec<String> {
        let mut problems = self
            .start_problems
            .lock_ignore_poison()
            .clone()
            .unwrap_or_default();
        problems.extend(live_problems(config));
        problems
    }

    /// The loop's events: which calls have started and not ended.
    pub fn on_event(&self, kind: &str, tool_call_id: Option<&str>) {
        let mut open = self.open_calls.lock_ignore_poison();
        match (kind, tool_call_id) {
            ("tool_execution_start", Some(id)) => *open.entry(id.to_string()).or_default() += 1,
            ("tool_execution_end", Some(id)) => {
                let count = open.entry(id.to_string()).or_default();
                *count -= 1;
                if *count <= 0 {
                    open.remove(id);
                }
            }
            ("agent_start" | "agent_end" | "turn_start" | "turn_end", _) => open.clear(),
            _ => {}
        }
    }

    /// Whether a call other than this one has started and not ended. The id comes from the
    /// model, so two calls of one message can have the same id: the count of an id above one is
    /// another call too.
    ///
    /// The `codemode` call that a call comes from is open too, and it is not another one: it does
    /// nothing itself, and its calls are judged one by one.
    fn other_calls_open(&self, call_id: &str, script: Option<&str>) -> bool {
        self.open_calls
            .lock_ignore_poison()
            .iter()
            .any(|(key, count)| *count > i64::from(key == call_id || Some(key.as_str()) == script))
    }

    /// A call of a script starts (`codemode`): the loop has no event for it.
    pub fn script_call(self: &Arc<Self>, call_id: &str) -> ScriptCallOpen {
        self.on_event("tool_execution_start", Some(call_id));
        ScriptCallOpen {
            auto: self.clone(),
            id: call_id.to_string(),
        }
    }

    /// A prompt of the user came in: its text is kept for the model step. Only what the user
    /// typed is passed here, never text of the assistant or of a tool.
    pub fn note_user_message(&self, text: &str) {
        self.user_messages.lock_ignore_poison().add(text);
    }

    /// A session was opened again: take the user's messages from its entries (the role
    /// `user`). No history is the safe side: the model then judges the call alone.
    pub fn load_history(&self, entries: &[&Map<String, Value>]) {
        let texts: Vec<String> = entries.iter().filter_map(|e| user_text_of(e)).collect();
        self.user_messages
            .lock_ignore_poison()
            .load(texts.iter().map(String::as_str));
    }

    /// `session/cancel` (or a closed session): end a decision that waits for the model.
    pub fn cancel(&self) {
        self.classifier.cancel();
    }

    /// The records of this turn that the session has not written yet.
    pub fn take_pending(&self) -> Vec<Value> {
        std::mem::take(&mut *self.pending.lock_ignore_poison())
    }

    /// The records that wait to be written (for `/auto-log` before the end of a turn).
    pub fn pending(&self) -> Vec<Value> {
        self.pending.lock_ignore_poison().clone()
    }

    async fn ensure_checked(&self, inputs: &AutoInputs) {
        let _one = self.check_lock.lock().await;
        if self.start_problems.lock_ignore_poison().is_some() {
            return;
        }
        let context = make_context(inputs, None);
        let check = zycode_core::panic_scope::spawn_blocking(move || context_problems(&context));
        let found =
            tokio::time::timeout(Duration::from_secs_f64(DECISION_TIMEOUT_SECONDS), check).await;
        *self.start_problems.lock_ignore_poison() = Some(match found {
            Ok(Ok(found)) => found,
            _ => {
                tracing::warn!("the check of the Auto context failed");
                vec!["Auto could not read the state of the session.".into()]
            }
        });
    }

    /// The verdict for one call. It never fails: any failure is an ASK. `target` gives the model
    /// that judges, when one is to be asked; `signal` is the turn's cancel token.
    pub async fn decide(
        &self,
        call: AutoCall<'_>,
        inputs: &AutoInputs,
        target: impl FnOnce() -> Option<ModelTarget>,
        signal: &CancellationToken,
    ) -> AutoVerdict {
        let started = Instant::now();
        let budget = self
            .budget
            .unwrap_or_else(|| decision_budget(&inputs.config));
        let work = zycode_core::panic_scope::catch_future(
            self.decide_inner(&call, inputs, target, signal),
        );
        let mut verdict = match tokio::time::timeout(Duration::from_secs_f64(budget), work).await {
            Ok(Ok(verdict)) => verdict,
            Ok(Err(_)) => {
                tracing::warn!(tool = call.name, "Auto failed to decide a call");
                AutoVerdict::ask(Reason::InternalError, "session.error", "error")
            }
            Err(_) => AutoVerdict::ask(Reason::CheckerUnavailable, "session.timeout", "error"),
        };
        verdict.ms = started.elapsed().as_millis() as u64;
        if verdict.allows() && call.name == "bash" {
            self.put_limits(call.id, &inputs.config);
        }
        self.record(&call, &verdict);
        verdict
    }

    /// Give a `bash` call that runs with no question in Auto its limits (`put_limits`).
    pub fn put_limits(&self, call_id: &str, config: &AgentConfig) {
        let auto = &config.auto;
        self.limits.put(
            call_id,
            BashLimits {
                timeout_seconds: Some(auto.bash_timeout_seconds),
                // A value of `[auto]` too large for this machine is no smaller limit.
                max_output_bytes: Some(
                    usize::try_from(auto.bash_max_output_mb.saturating_mul(1 << 20))
                        .unwrap_or(usize::MAX),
                ),
            },
        );
    }

    async fn decide_inner(
        &self,
        call: &AutoCall<'_>,
        inputs: &AutoInputs,
        target: impl FnOnce() -> Option<ModelTarget>,
        signal: &CancellationToken,
    ) -> AutoVerdict {
        #[cfg(test)]
        if self.fault.load(Ordering::SeqCst) {
            panic!("a fault in the session code of Auto (test)");
        }
        self.ensure_checked(inputs).await;
        let start_failed = self
            .start_problems
            .lock_ignore_poison()
            .as_ref()
            .is_some_and(|p| !p.is_empty());
        let config = inputs.config.clone();
        let live_failed =
            zycode_core::panic_scope::spawn_blocking(move || !live_problems(&config).is_empty())
                .await
                .unwrap_or(true);
        if start_failed || live_failed {
            return AutoVerdict::ask(Reason::Unclear, "session.check_failed", "floor");
        }
        if call.subagent_cwd.is_none() && self.other_calls_open(call.id, call.script) {
            // An earlier call of this message has not finished: the batch runs in parallel
            // (Auto was switched on while it was being prepared). This call would be judged on
            // files that the earlier one may still change.
            return AutoVerdict::ask(Reason::Unclear, "session.parallel_batch", "floor");
        }
        let tool_call = ToolCall {
            name: call.name.to_string(),
            input: call.input.clone(),
            annotations: call.annotations.clone(),
            builtin: call.builtin,
        };
        let context = make_context(inputs, call.subagent_cwd);
        let model_step = inputs.config.auto.classifier == AutoClassifier::Model;
        let judged = tool_call.clone();
        let decision = zycode_core::panic_scope::spawn_blocking(move || {
            if model_step {
                decide(&judged, &context)
            } else {
                decide_rules_only(&judged, &context)
            }
        })
        .await;
        let Ok(decision) = decision else {
            return AutoVerdict::ask(Reason::InternalError, "session.error", "error");
        };
        if decision.outcome == Outcome::Judge {
            return self
                .judge(&tool_call, inputs, call.subagent_cwd, target, signal)
                .await;
        }
        AutoVerdict::of(&decision)
    }

    /// The model step for a call that the rules left open.
    async fn judge(
        &self,
        call: &ToolCall,
        inputs: &AutoInputs,
        subagent_cwd: Option<&str>,
        target: impl FnOnce() -> Option<ModelTarget>,
        signal: &CancellationToken,
    ) -> AutoVerdict {
        let request = ClassifierRequest {
            tool: call.name.clone(),
            arguments: call.input.as_object().cloned().unwrap_or_default(),
            cwd: subagent_cwd.unwrap_or(&inputs.cwd).to_string(),
            user_messages: self.user_messages.lock_ignore_poison().all(),
        };
        let answer = self
            .classifier
            .classify(
                &request,
                target,
                Timeouts {
                    plain: inputs.config.auto.timeout_seconds,
                    thinking: inputs.config.auto.thinking_timeout_seconds,
                },
                signal,
            )
            .await;
        AutoVerdict {
            outcome: answer.outcome,
            by: answer.by.to_string(),
            reason: answer.reason,
            rule_id: answer.rule_id,
            ms: 0,
            classifier: "model",
            tokens_in: answer.tokens_in,
            tokens_out: answer.tokens_out,
            cost_usd: answer.cost_usd,
            model: answer.model,
            cancelled: answer.cancelled,
        }
    }

    fn record(&self, call: &AutoCall<'_>, verdict: &AutoVerdict) {
        let mut record = json!({
            "tool_call_id": call.id,
            "tool": call.name,
            "outcome": verdict.outcome.as_str(),
            "by": verdict.by,
            "reason": verdict.reason.as_str(),
            "rule_id": verdict.rule_id,
            "classifier": verdict.classifier,
            "ms": verdict.ms,
            "tokens_in": verdict.tokens_in,
            "tokens_out": verdict.tokens_out,
            "cost_usd": verdict.cost_usd,
            "model": verdict.model,
            "policy": if verdict.classifier == "model" { policy_hash() } else { "" },
            "subagent": call.subagent_cwd.is_some(),
        });
        if let Some(script) = call.script {
            record["codemode"] = script.into();
        }
        self.pending.lock_ignore_poison().push(record);
    }
}

/// An open call of a script ([`AutoSession::script_call`]); the call ends with it.
pub struct ScriptCallOpen {
    auto: Arc<AutoSession>,
    id: String,
}

impl Drop for ScriptCallOpen {
    fn drop(&mut self) {
        self.auto.on_event("tool_execution_end", Some(&self.id));
    }
}

/// The built-in tools that the rules know by name. Every tool of a `pi-rust` session is one of
/// its own (it loads no extensions), so a tool of the turn with such a name is the built-in one.
pub const BUILTIN_TOOL_NAMES: [&str; 3] = ["bash", "write", "edit"];

/// A tool of the session that runs one call at a time while Auto is on (`_apply_sequential`).
///
/// The loop reads the execution mode of the tools for each batch of calls, so a session that
/// enters Auto while a run goes on runs the next batch one call at a time, and one that leaves
/// Auto runs them together again. Everything else is the tool itself.
pub struct AutoOrdered {
    inner: Arc<dyn AgentTool>,
    auto: Arc<AutoSession>,
}

impl AutoOrdered {
    pub fn wrap(
        tools: Vec<Arc<dyn AgentTool>>,
        auto: &Arc<AutoSession>,
    ) -> Vec<Arc<dyn AgentTool>> {
        tools
            .into_iter()
            .map(|inner| {
                Arc::new(AutoOrdered {
                    inner,
                    auto: auto.clone(),
                }) as Arc<dyn AgentTool>
            })
            .collect()
    }
}

#[async_trait]
impl AgentTool for AutoOrdered {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn label(&self) -> &str {
        self.inner.label()
    }
    fn description(&self) -> &str {
        self.inner.description()
    }
    fn parameters(&self) -> Value {
        self.inner.parameters()
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        self.inner.annotations()
    }
    fn execution_mode(&self) -> Option<ExecutionMode> {
        if self.auto.active() {
            Some(ExecutionMode::Sequential)
        } else {
            self.inner.execution_mode()
        }
    }
    fn prepare_arguments(&self, args: Value) -> Value {
        self.inner.prepare_arguments(args)
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        self.inner.validate_arguments(args)
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        self.inner
            .execute(tool_call_id, args, signal, on_update)
            .await
    }
    fn spec(&self) -> ToolSpec {
        self.inner.spec()
    }
}

/// The seconds that one decision may take. The model step has its own timeout, and it comes on
/// top of the time that the rules and the context may use.
fn decision_budget(config: &AgentConfig) -> f64 {
    if config.auto.classifier != AutoClassifier::Model {
        return DECISION_TIMEOUT_SECONDS;
    }
    let model_seconds = config
        .auto
        .timeout_seconds
        .max(config.auto.thinking_timeout_seconds);
    DECISION_TIMEOUT_SECONDS + model_seconds.min(MAX_TIMEOUT_SECONDS)
}

/// What is read again before every call. The values of `[auto]` are in it: the agent reads
/// `agent.toml` again in some cases, and the new file can hold a value that Auto cannot work
/// with.
fn live_problems(config: &AgentConfig) -> Vec<String> {
    let path = std::env::var_os("PATH").map(|p| p.to_string_lossy().into_owned());
    live_problems_of(config, path.as_deref(), bash_shell().as_deref())
}

/// [`live_problems`] for a `PATH` and the shell of the Bash tool.
fn live_problems_of(config: &AgentConfig, path: Option<&str>, shell: Option<&Path>) -> Vec<String> {
    let mut problems = config.auto.problems.clone();
    problems.extend(path_problems(path));
    problems.extend(shell_problems(shell));
    problems
}

/// Whether the Auto rules, with no model, show that a shell command only reads. Plan mode uses
/// it when the permission mode under it is not `ask`. A problem with the settings is a no.
pub async fn only_reads(call: &AutoCall<'_>, inputs: &AutoInputs) -> bool {
    let config = inputs.config.clone();
    let tool_call = ToolCall {
        name: call.name.to_string(),
        input: call.input.clone(),
        annotations: None,
        builtin: call.builtin,
    };
    let context = make_context(inputs, call.subagent_cwd);
    zycode_core::panic_scope::spawn_blocking(move || {
        if !live_problems(&config).is_empty() {
            return false;
        }
        let decision = decide_rules_only(&tool_call, &context);
        decision.outcome == Outcome::Allow && decision.rule_id == "allow.bash.read_only"
    })
    .await
    .unwrap_or(false)
}

/// The context of the rules for the session now (`build_context`): the protected set is
/// filled from what the project asks to be trusted for, so the list does not drift from the
/// trust code.
/// `origin_cwd` is the working folder of a `task` sub-agent, for its calls.
fn make_context(inputs: &AutoInputs, origin_cwd: Option<&str>) -> AutoContext {
    let config = &inputs.config;
    let home_dir = zycode_safety::expanduser("~");
    let pi_home = config.home.to_string_lossy().into_owned();
    let mut context = AutoContext::new(&inputs.cwd, &home_dir, &pi_home, inputs.trusted);
    context.extra_roots = config.auto.extra_roots.clone();
    context.protected_paths = gated_project_resources(config, Path::new(&inputs.cwd))
        .into_iter()
        .map(|resource| resource.path.to_string_lossy().into_owned())
        .collect();
    context.protected_globs = default_protected_globs();
    context
        .protected_globs
        .extend(config.auto.protected.iter().cloned());
    context.shell_mounts = shell_mounts(bash_shell().as_deref(), cfg!(windows));
    context.origin_cwd = origin_cwd.map(str::to_string);
    context
}

#[cfg(test)]
mod tests {
    use super::*;
    use zycode_core::Model;
    use zycode_core::stream::{AssistantStream, LlmContext, StreamOptions};

    /// A home with `agent.toml` (`toml`) and a trusted project, both absolute.
    fn auto_world(toml: &str) -> (tempfile::TempDir, AutoInputs) {
        let tmp = tempfile::tempdir().unwrap();
        let (home, project) = (tmp.path().join("home"), tmp.path().join("project"));
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&project).unwrap();
        std::fs::write(home.join("agent.toml"), toml).unwrap();
        let inputs = AutoInputs {
            config: crate::config::load_config(&home),
            cwd: project.to_string_lossy().into_owned(),
            trusted: true,
        };
        (tmp, inputs)
    }

    /// A model that never answers.
    struct Silent;

    #[async_trait]
    impl zycode_core::StreamFn for Silent {
        async fn stream(&self, _: &Model, _: LlmContext, _: StreamOptions) -> AssistantStream {
            Box::pin(futures::stream::pending())
        }
    }

    fn silent_judge() -> Option<ModelTarget> {
        Some(ModelTarget {
            model: Model::new("test", "judge"),
            stream_fn: Arc::new(Silent),
            api_key: None,
            label: "judge".into(),
        })
    }

    /// Invariants 9b to 9d: Auto fails closed. A decision that takes longer than its time is an
    /// ASK (`session.timeout`), a fault in the session code is an ASK (`session.error`), and a
    /// fault in the model step is an ASK (`model.error`). None of them is an ALLOW.
    #[tokio::test]
    async fn a_decision_that_hangs_or_fails_asks() {
        let (_tmp, inputs) = auto_world("[auto]\ntimeout_seconds = 60\n");
        let signal = CancellationToken::new();
        // The rules cannot prove this command: it goes to the model step.
        let command = json!({"command": "python3 run.py"});
        let bash = |id| AutoCall {
            id,
            name: "bash",
            input: &command,
            annotations: None,
            builtin: true,
            subagent_cwd: None,
            script: None,
        };
        let mut session = AutoSession::new(None);
        session.budget = Some(0.3);
        let started = Instant::now();
        let verdict = session
            .decide(bash("c1"), &inputs, silent_judge, &signal)
            .await;
        assert_eq!(
            (
                verdict.outcome,
                verdict.rule_id.as_str(),
                verdict.by.as_str()
            ),
            (Outcome::Ask, "session.timeout", "error")
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(
            session.limits.take("c1").is_none(),
            "no limits for a call that asks"
        );

        let session = AutoSession::new(None);
        session.fault.store(true, Ordering::SeqCst);
        let verdict = session
            .decide(bash("c2"), &inputs, silent_judge, &signal)
            .await;
        assert_eq!(
            (
                verdict.outcome,
                verdict.rule_id.as_str(),
                verdict.by.as_str()
            ),
            (Outcome::Ask, "session.error", "error")
        );

        // The model step: a target that fails while it is made.
        let session = AutoSession::new(None);
        let verdict = session
            .decide(
                bash("c3"),
                &inputs,
                || -> Option<ModelTarget> { panic!("no model (test)") },
                &signal,
            )
            .await;
        assert_eq!(
            (verdict.outcome, verdict.rule_id.as_str()),
            (Outcome::Ask, "model.error")
        );
    }

    /// Invariant 9d: a call that is decided while another call of its message still runs (a
    /// batch that was being prepared when Auto was turned on) asks (`session.parallel_batch`).
    /// The call's own start does not count, and the end of the other one frees it.
    #[tokio::test]
    async fn a_call_decided_while_another_runs_asks() {
        let (_tmp, inputs) = auto_world("[auto]\nclassifier = \"rules\"\n");
        let session = AutoSession::new(None);
        let signal = CancellationToken::new();
        let write = json!({"path": "ok.txt", "content": "x"});
        let call = |id| AutoCall {
            id,
            name: "write",
            input: &write,
            annotations: None,
            builtin: true,
            subagent_cwd: None,
            script: None,
        };
        assert!(
            session
                .decide(call("c0"), &inputs, || None, &signal)
                .await
                .allows()
        );
        session.on_event("tool_execution_start", Some("c1"));
        let verdict = session.decide(call("c2"), &inputs, || None, &signal).await;
        assert_eq!(
            (verdict.outcome, verdict.rule_id.as_str()),
            (Outcome::Ask, "session.parallel_batch")
        );
        session.on_event("tool_execution_start", Some("c2"));
        session.on_event("tool_execution_end", Some("c1"));
        assert!(
            session
                .decide(call("c2"), &inputs, || None, &signal)
                .await
                .allows()
        );
    }

    /// A call of a `task` sub-agent: its relative paths are in the sub-agent's folder, and the
    /// parallel-batch guard is not for it (the session's own `task` call is still running).
    #[tokio::test]
    async fn a_sub_agent_call_is_judged_in_its_own_folder() {
        let (tmp, inputs) = auto_world("[auto]\nclassifier = \"rules\"\n");
        let session = AutoSession::new(None);
        let signal = CancellationToken::new();
        let write = json!({"path": "ok.txt", "content": "x"});
        let inside = std::path::Path::new(&inputs.cwd).join("sub");
        std::fs::create_dir(&inside).unwrap();
        let outside = tmp.path().join("elsewhere");
        std::fs::create_dir(&outside).unwrap();
        let (inside, outside) = (
            inside.to_string_lossy().into_owned(),
            outside.to_string_lossy().into_owned(),
        );
        let call = |id, folder| AutoCall {
            id,
            name: "write",
            input: &write,
            annotations: None,
            builtin: true,
            subagent_cwd: Some(folder),
            script: None,
        };
        session.on_event("tool_execution_start", Some("task-call"));
        assert!(
            session
                .decide(call("s1", &inside), &inputs, || None, &signal)
                .await
                .allows()
        );
        let verdict = session
            .decide(call("s2", &outside), &inputs, || None, &signal)
            .await;
        assert_eq!(verdict.outcome, Outcome::Ask, "{verdict:?}");
        assert_ne!(verdict.rule_id, "session.parallel_batch");
    }

    /// The output limit of a `bash` call that Auto lets run: `[auto] bash_max_output_mb` in
    /// bytes; a value too large for this machine is the largest limit, not a smaller one.
    #[tokio::test]
    async fn an_allowed_bash_call_gets_the_output_limit_of_the_auto_table() {
        let signal = CancellationToken::new();
        let ls = json!({"command": "ls"});
        for (mb, bytes) in [("2", 2 << 20), ("17592186044416", usize::MAX)] {
            let (_tmp, inputs) = auto_world(&format!(
                "[auto]\nclassifier = \"rules\"\nbash_max_output_mb = {mb}\n"
            ));
            let session = AutoSession::new(None);
            let call = AutoCall {
                id: "c1",
                name: "bash",
                input: &ls,
                annotations: None,
                builtin: true,
                subagent_cwd: None,
                script: None,
            };
            assert!(
                session
                    .decide(call, &inputs, || None, &signal)
                    .await
                    .allows()
            );
            let limits = session.limits.take("c1").expect("limits for the call");
            assert_eq!(limits.max_output_bytes, Some(bytes), "{mb}");
        }
    }

    /// The checks before every call (`live_problems`): a relative `PATH` entry, a shell that
    /// is not bash, and a value of `[auto]` that Auto cannot work with each make a problem.
    #[test]
    fn the_live_checks_see_the_path_the_shell_and_the_auto_table() {
        let (_tmp, inputs) = auto_world("");
        let config = &inputs.config;
        let sep = PATH_SEPARATOR;
        let (good, bash) = if cfg!(windows) {
            (format!("C:\\bin{sep}C:\\tools"), "C:\\Git\\bin\\bash.exe")
        } else {
            (format!("/usr/bin{sep}/bin"), "/usr/bin/bash")
        };
        let bash = Some(Path::new(bash));
        assert!(live_problems_of(config, Some(&good), bash).is_empty());
        assert_eq!(
            live_problems_of(config, Some(&format!(".{sep}{good}")), bash).len(),
            1
        );
        assert_eq!(
            live_problems_of(config, Some(&good), Some(Path::new("/bin/zsh"))),
            ["The Bash tool runs zsh, not bash."]
        );
        let (_tmp, bad) = auto_world("[auto]\nprotected = \"*.pem\"\n");
        assert!(!bad.config.auto.problems.is_empty());
        assert_eq!(
            live_problems_of(&bad.config, Some(&good), bash),
            bad.config.auto.problems
        );
    }

    #[test]
    fn path_and_shell_checks_follow_pi_python() {
        assert!(path_problems(None).is_empty());
        let sep = PATH_SEPARATOR;
        let good = if cfg!(windows) {
            format!("C:\\bin{sep}C:\\tools")
        } else {
            format!("/usr/bin{sep}/bin")
        };
        assert!(path_problems(Some(&good)).is_empty());
        assert_eq!(path_problems(Some(&format!("{good}{sep}"))).len(), 1);
        assert_eq!(path_problems(Some(&format!("bin{sep}{good}"))).len(), 1);
        assert!(shell_problems(Some(Path::new("/usr/bin/bash"))).is_empty());
        assert!(shell_problems(Some(Path::new("C:\\Git\\bin\\BASH.EXE"))).is_empty());
        assert_eq!(
            shell_problems(Some(Path::new("/bin/zsh"))),
            ["The Bash tool runs zsh, not bash."]
        );
        assert_eq!(
            shell_problems(None),
            ["The Bash tool cannot find a shell to run."]
        );
    }

    #[test]
    fn only_git_bash_and_msys2_on_windows_have_drive_mounts() {
        let git = Path::new("C:\\Program Files\\Git\\bin\\bash.exe");
        assert!(shell_mounts(Some(git), false).is_empty());
        let mounts = shell_mounts(Some(git), true);
        assert_eq!(mounts.len(), 26);
        assert_eq!(mounts[2], ("/c".to_string(), "C:\\".to_string()));
        assert_eq!(
            shell_mounts(Some(Path::new("C:/msys64/usr/bin/bash.exe")), true).len(),
            26
        );
        assert!(shell_mounts(Some(Path::new("C:\\Windows\\System32\\bash.exe")), true).is_empty());
        assert!(shell_mounts(Some(Path::new("C:\\cygwin64\\bin\\bash.exe")), true).is_empty());
    }

    #[test]
    fn a_model_id_is_shown_on_one_printable_line() {
        assert_eq!(shown_model_id("  gpt\n\u{200b}x  "), "gpt x");
        let long = "m".repeat(70);
        assert_eq!(shown_model_id(&long), format!("{}...", "m".repeat(61)));
        assert_eq!(pytext::repr("a'b"), "\"a'b\"");
        assert_eq!(pytext::repr("x\ty"), "'x\\ty'");
    }

    #[test]
    fn the_limits_are_taken_once() {
        let registry = BashLimitRegistry::default();
        let limits = BashLimits {
            timeout_seconds: Some(1.0),
            max_output_bytes: Some(2),
        };
        registry.put("a", limits);
        assert_eq!(registry.take("a"), Some(limits));
        assert_eq!(registry.take("a"), None);
        for n in 0..300 {
            registry.put(&n.to_string(), limits);
        }
        assert_eq!(registry.take("0"), None);
        assert_eq!(registry.take("299"), Some(limits));
    }

    #[test]
    fn the_log_counts_and_lists_the_decisions() {
        assert_eq!(
            format_log(&[], AutoClassifier::Rules),
            "Auto has made no decisions in this session."
        );
        let records = vec![
            json!({"outcome": "allow", "tool": "write", "by": "rule", "reason": "in_project_edit",
                   "rule_id": "edit.in_project", "classifier": "rules", "ms": 3}),
            json!({"outcome": "ask", "tool": "bash", "by": "model", "reason": "network",
                   "rule_id": "model.ask.network", "classifier": "model", "ms": 120,
                   "tokens_in": 300, "tokens_out": 2, "cost_usd": 0.0001}),
        ];
        assert_eq!(
            format_log(&records, AutoClassifier::Model),
            "Auto decisions in this session: 2 (allowed 1, asked 1).\n\
             Decided by: rule 1, floor 0, model 1, error 0.\n\
             Model: 1 calls judged, 1 answered (allowed 0, asked 1), 0 failed, 0 not sent; tokens in 300, out 2; cost $0.00010; time median 120 ms, slowest 120 ms.\n\
             Last 2, oldest first:\n\
             \x20 allow write    in_project_edit  [edit.in_project]  3 ms\n\
             \x20 ask   bash     network  [model.ask.network]  120 ms"
        );
    }
}
