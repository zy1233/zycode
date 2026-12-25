//! The rules of Auto: the part that needs no model. A port of `pi_agent_cli.auto_rules`.
//!
//! [`decide`] takes one tool call and the session facts ([`AutoContext`]) and gives back one
//! [`RuleDecision`]. The steps, first answer wins:
//!
//! 1. The tool declares itself harmless (the same test as `ask` mode): ALLOW.
//! 2. Floor rules: ASK. A later model step can never turn a floor ASK into ALLOW. The floor is
//!    tool kind, paths (outside the project folder, protected files, secrets), and the text of a
//!    `bash` command (delete, network, secrets, hidden commands, code of an untrusted project).
//! 3. Allow rules: `write` / `edit` inside the project folder, and a `bash` command that the
//!    parser proves read-only: ALLOW.
//! 4. A `bash` command that is not on the floor and not proven read-only: JUDGE (a model may
//!    decide; with `classifier = "rules"`, [`decide_rules_only`] makes it an ASK `unclear`).
//! 5. Everything else: ASK `unclear`.
//!
//! Fail closed: any doubt, any error and any input that the parser cannot read is an ASK.
//!
//! What these rules do not protect at all: a tool that declares itself harmless (step 1) is not
//! looked at. `read`, `grep`, `find`, `ls`, `fetch_url` and `web_search` can read a secret, and
//! `fetch_url` can send it in a URL. Auto guards what a call writes or runs, not what it reads
//! or sends. It is not a sandbox.
//!
//! The port follows Python's string, path and Unicode rules ([`crate::pypath`],
//! `crate::pyuni`, `crate::pyglob`), so that both agents give the same answer for the same
//! call. `tests/conformance/auto_mode/rules_parity.json` (made by
//! `scripts/auto_rules_parity.py`) holds the answers of `pi-python` that the tests compare.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde_json::Value;

use crate::bash::decide_bash;
use crate::pyglob::fnmatchcase;
use crate::pypath::Flavor;
use crate::pyuni;
use crate::realfs::{RealFs, resolve_to_cwd};
use crate::reasons::Reason;

/// A command longer than this (in UTF-8 bytes) asks.
pub const MAX_COMMAND_BYTES: usize = 4096;
/// A path longer than this (in characters) asks.
pub const MAX_PATH_CHARS: usize = 4096;
pub(crate) const MAX_GIT_SPEC_PARTS: usize = 16;
pub(crate) const MAX_WRAPPER_DEPTH: usize = 5;
pub(crate) const MAX_CWD_CANDIDATES: usize = 8;

/// The forms that bar a call from the model (D-07): the call asks by the floor with the rule id
/// `bash.barred.<kind>`, and no model is called.
pub const BARRED_KINDS: [&str; 7] = [
    "option",
    "operand",
    "lead_glob",
    "git_option",
    "endless_device",
    "version_flag",
    "disguise",
];

/// Files of a project that something else runs, or reads as instructions, after the agent wrote
/// them. A write to one of them asks, in a project of any trust. The user adds more with
/// `[auto] protected` in `agent.toml`.
pub const DEFAULT_PROTECTED_GLOBS: [&str; 7] = [
    ".husky/*",
    ".githooks/*",
    ".claude/*",
    ".cursor/*",
    ".mcp.json",
    ".vscode/tasks.json",
    ".github/workflows/*",
];

/// The instruction files that every later session reads (folded names). A write to one asks, at
/// any depth: a text from a web page or a file that lands there steers every session after this
/// one. They are not in [`DEFAULT_PROTECTED_GLOBS`], which makes a read ask as well.
pub const INSTRUCTION_FILES: [&str; 3] = ["agents.md", "agents.override.md", "claude.md"];

/// [`DEFAULT_PROTECTED_GLOBS`] as the rules take it: each entry at any depth below a project root.
pub fn default_protected_globs() -> Vec<String> {
    DEFAULT_PROTECTED_GLOBS
        .iter()
        .map(|glob| format!("**/{glob}"))
        .collect()
}

/// What the rules say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Allow,
    Ask,
    /// Not on the floor and not proven: a model may decide.
    Judge,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Allow => "allow",
            Outcome::Ask => "ask",
            Outcome::Judge => "judge",
        }
    }
}

/// Which part of the rules gave the answer. A floor ASK is final.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Rule,
    Floor,
}

impl By {
    pub fn as_str(self) -> &'static str {
        match self {
            By::Rule => "rule",
            By::Floor => "floor",
        }
    }
}

/// The answer of the rules for one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleDecision {
    pub outcome: Outcome,
    pub by: By,
    pub reason: Reason,
    pub rule_id: String,
}

/// One tool call as the rules see it. `builtin` says that the tool is one of ours (`bash`,
/// `write`, `edit`); a tool of an extension or an MCP server with the same name is not.
#[derive(Clone, Debug)]
pub struct ToolCall {
    pub name: String,
    pub input: Value,
    pub annotations: Option<Value>,
    pub builtin: bool,
}

/// How the rules look at the file system. [`RealFs`] uses the disk; a test gives a fake.
pub trait FsProbe: Send + Sync {
    /// `os.path.realpath`: the path with every symbolic link followed. A part that is not there
    /// is kept as it is.
    fn realpath(&self, path: &str) -> String;
    /// `os.path.lexists`.
    fn lexists(&self, path: &str) -> bool;
    /// Whether the file is inside a git work tree (git can restore it).
    fn in_git_worktree(&self, path: &str) -> bool;
}

/// What the rules need to know about the session. Every folder and path has to be absolute
/// (the globs are patterns, not paths); with a relative or empty one every call asks
/// (`floor.context_not_absolute`).
#[derive(Clone)]
pub struct AutoContext {
    /// The project folder of the session; with `extra_roots` it makes the project roots.
    pub cwd: String,
    pub home_dir: String,
    /// The agent's own home (config, trust store, sessions): all of it is protected.
    pub pi_home: String,
    pub project_trusted: bool,
    pub extra_roots: Vec<String>,
    /// Files or folders that always ask.
    pub protected_paths: Vec<String>,
    /// Globs that always ask (see [`default_protected_globs`]).
    pub protected_globs: Vec<String>,
    /// The working folder of a workflow sub-agent: relative paths go there.
    pub origin_cwd: Option<String>,
    pub fs: Arc<dyn FsProbe>,
    /// Mount points of the shell that lead to a folder of the host (Git Bash: `("/c", "C:\\")`).
    pub shell_mounts: Vec<(String, String)>,
    /// Which `os.path` the rules follow: the host's, unless a test sets it.
    pub flavor: Flavor,
}

impl AutoContext {
    /// A context on the real disk, with the path rules of this host.
    pub fn new(cwd: &str, home_dir: &str, pi_home: &str, project_trusted: bool) -> Self {
        AutoContext {
            cwd: cwd.to_string(),
            home_dir: home_dir.to_string(),
            pi_home: pi_home.to_string(),
            project_trusted,
            extra_roots: Vec::new(),
            protected_paths: Vec::new(),
            protected_globs: Vec::new(),
            origin_cwd: None,
            fs: Arc::new(RealFs),
            shell_mounts: Vec::new(),
            flavor: Flavor::host(),
        }
    }

    fn origin(&self) -> Option<&str> {
        self.origin_cwd
            .as_deref()
            .filter(|folder| !folder.is_empty())
    }
}

/// A floor hit, or a refusal to read: the call is an ASK.
#[derive(Debug)]
pub(crate) struct Floor {
    pub(crate) reason: Reason,
    pub(crate) rule_id: String,
}

pub(crate) type R<T> = Result<T, Floor>;

pub(crate) fn floor<T>(reason: Reason, rule_id: impl Into<String>) -> R<T> {
    Err(Floor {
        reason,
        rule_id: rule_id.into(),
    })
}

pub(crate) fn ask(reason: Reason, rule_id: impl Into<String>) -> RuleDecision {
    RuleDecision {
        outcome: Outcome::Ask,
        by: By::Floor,
        reason,
        rule_id: rule_id.into(),
    }
}

pub(crate) fn allow(reason: Reason, rule_id: &str) -> RuleDecision {
    RuleDecision {
        outcome: Outcome::Allow,
        by: By::Rule,
        reason,
        rule_id: rule_id.to_string(),
    }
}

// ----------------------------------------------------------------------------------- paths

/// The names of a path, split at `/` and `\` (`re.split(r"[\\/]+", path)` with the empty
/// names left out).
pub(crate) fn split_names(path: &str) -> Vec<&str> {
    path.split(['/', '\\'])
        .filter(|name| !name.is_empty())
        .collect()
}

/// One path component as a file system that is lax about names would read it: compatibility
/// form, no invisible characters, no NTFS stream (unless `stream` is false), no trailing dots
/// or spaces, lower case.
pub(crate) fn fold_name(part: &str, stream: bool) -> String {
    let part: String = pyuni::nfkc(part)
        .chars()
        .filter(|&c| !pyuni::is_format(c))
        .collect();
    let part = if stream {
        part.split(':').next().unwrap_or("").to_string()
    } else {
        part
    };
    pyuni::lower(part.trim_end_matches([' ', '.']))
}

fn fold_parts(path: &str) -> Vec<String> {
    split_names(path)
        .into_iter()
        .map(|name| fold_name(name, true))
        .filter(|name| !name.is_empty())
        .collect()
}

pub(crate) fn is_inside(f: Flavor, path: &str, root: &str, fold: bool) -> bool {
    let (mut p, mut r) = (f.normcase(path), f.normcase(root));
    if fold {
        p = pyuni::casefold(&p);
        r = pyuni::casefold(&r);
    }
    if p == r {
        return true;
    }
    let sep = f.sep();
    p.starts_with(&format!("{}{sep}", r.trim_end_matches(sep)))
}

fn is_absolute(f: Flavor, path: &str) -> bool {
    f.isabs(path) || (f == Flavor::Nt && (path.starts_with('/') || path.starts_with('\\')))
}

/// Whether `path` names a folder with no base (the test that the rules apply to every folder of
/// the context). `~` is not expanded; `""` and `"."` are not absolute.
pub fn is_absolute_folder(path: &str) -> bool {
    is_absolute(Flavor::host(), path)
}

fn context_is_absolute(ctx: &AutoContext) -> bool {
    let f = ctx.flavor;
    let mut folders: Vec<&str> = vec![&ctx.cwd, &ctx.home_dir, &ctx.pi_home];
    folders.extend(ctx.extra_roots.iter().map(String::as_str));
    folders.extend(ctx.protected_paths.iter().map(String::as_str));
    folders.extend(ctx.shell_mounts.iter().map(|(_, folder)| folder.as_str()));
    if let Some(origin) = ctx.origin() {
        folders.push(origin);
    }
    folders.into_iter().all(|folder| is_absolute(f, folder))
}

pub(crate) fn has_glob(text: &str) -> bool {
    text.contains(['*', '?', '['])
}

pub(crate) const DEV_OK: [&str; 4] = ["/dev/null", "/dev/stdin", "/dev/stdout", "/dev/stderr"];
pub(crate) const DEV_ENDLESS: [&str; 3] = ["/dev/zero", "/dev/random", "/dev/urandom"];

const SECRET_DIRS: [&str; 4] = [".ssh", ".aws", ".gnupg", ".kube"];
const HOME_SECRET_DIRS: [&str; 5] = [
    ".docker",
    ".azure",
    ".oci",
    ".terraform.d",
    ".password-store",
];
const HOME_PERSISTENCE_DIRS: [&str; 5] = ["bin", "go/bin", "library", "applications", "appdata"];

pub(crate) const SHELL_START: [&str; 16] = [
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".profile",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".zlogout",
    ".cshrc",
    ".tcshrc",
    ".kshrc",
    ".inputrc",
    ".gitconfig",
    "config.fish",
];

/// `_SECRET_NAME` of `pi-python`. Python matches it with `re.IGNORECASE`; here the name goes
/// through [`pyuni::ignorecase_ascii`] first and the pattern is in lower case. `$` of Python
/// also matches before a last line end: `\n?\z`.
static SECRET_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:id_(?:rsa|dsa|ecdsa|ed25519)(?:\.pub)?|.*\.(?:pem|key|p12|pfx|ppk|kdbx|keystore|jks)",
        r"|.*\.tfvars(?:\.json)?|terraform\.tfstate(?:\.backup)?",
        r"|\.netrc|_netrc|\.pgpass|\.git-credentials|\.npmrc|\.pypirc|\.yarnrc(?:\.yml)?|\.htpasswd",
        r"|\.vault-token|\.s3cfg|\.boto|\.my\.cnf|\.authinfo(?:\.gpg)?|\.token|\.lesshst|\.viminfo",
        r"|credentials(?:\.(?:json|toml|ya?ml|xml|txt|ini))?|secrets?\.(?:json|toml|ya?ml|txt|ini|env)",
        r"|tokens?\.(?:json|toml|ya?ml|txt)|.*_history",
        r"|kubeconfig|authorized_keys|known_hosts)\n?\z"
    ))
    .expect("secret name pattern")
});

/// A name of the form NAME~1.EXT is what NTFS gives a long name for old programs: GIT~1 is .git.
static SHORT_NAME: LazyLock<Regex> = LazyLock::new(|| {
    let d = pyuni::re_digit();
    Regex::new(&format!(
        r"^[^~.]{{1,6}}~[{d}]{{1,6}}(?:\.[^.~]{{0,3}})?\n?\z"
    ))
    .expect("short name")
});

fn is_secret_name(base: &str) -> bool {
    SECRET_NAME.is_match(&pyuni::ignorecase_ascii(base))
}

/// Whether `part` is an 8.3 name. `HEAD~1:src/a.py` (a git revision) is not one: only an
/// explicit stream mark (`GIT~1::$DATA`) is cut off before the test.
fn is_short_name(part: &str) -> bool {
    if SHORT_NAME.is_match(&fold_name(part, false)) {
        return true;
    }
    part.contains(":$") && SHORT_NAME.is_match(&fold_name(part, true))
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// The names that the protected globs spell out (`.husky`, `workflows`, `.mcp.json`).
fn glob_names(globs: &[String]) -> Vec<String> {
    let mut names = Vec::new();
    for glob in globs {
        for part in glob.split(['\\', '/']) {
            let folded = fold_name(part, true);
            if !folded.is_empty() && !has_glob(part) {
                push_unique(&mut names, part.to_string());
                push_unique(&mut names, folded);
            }
        }
    }
    names
}

/// The folders in front of the last name of a glob that the glob spells out: `.github` and
/// `.github/workflows` for `.github/workflows/*`. The first glob character ends the list.
fn leading_folders(pattern: &str) -> Vec<String> {
    let head = pattern.rsplit_once('/').map_or("", |(head, _)| head);
    let mut folders = Vec::new();
    let mut prefix = String::new();
    for (index, part) in head.split('/').enumerate() {
        if has_glob(part) {
            break;
        }
        if index > 0 && part.is_empty() {
            continue;
        }
        prefix = if index > 0 {
            format!("{prefix}/{part}")
        } else {
            part.to_string()
        };
        if !prefix.is_empty() {
            folders.push(prefix.clone());
        }
    }
    folders
}

fn starts_with_parts(parts: &[String], head: &[String]) -> bool {
    parts.len() >= head.len() && parts[..head.len()] == *head
}

/// The context with every path resolved once.
pub(crate) struct Env<'a> {
    pub(crate) ctx: &'a AutoContext,
    pub(crate) fs: &'a dyn FsProbe,
    pub(crate) f: Flavor,
    pub(crate) cwd: String,
    roots: Vec<String>,
    pub(crate) home: String,
    pi_home: String,
    protected: Vec<String>,
    pub(crate) glob_names: Vec<String>,
    mounts: HashMap<String, String>,
}

impl<'a> Env<'a> {
    fn new(ctx: &'a AutoContext) -> Self {
        let fs = ctx.fs.as_ref();
        let f = ctx.flavor;
        let cwd = fs.realpath(ctx.origin().unwrap_or(&ctx.cwd));
        let roots = std::iter::once(&ctx.cwd)
            .chain(&ctx.extra_roots)
            .map(|root| fs.realpath(root))
            .filter(|root| f.dirname(root) != *root)
            .collect();
        let mut mounts = HashMap::new();
        for (prefix, folder) in &ctx.shell_mounts {
            // Only a mount point of one name (`/c`) is read.
            if let Some(name) = prefix.strip_prefix('/')
                && !name.is_empty()
                && !name.contains('/')
            {
                mounts.insert(pyuni::lower(name), folder.clone());
            }
        }
        Env {
            ctx,
            fs,
            f,
            cwd,
            roots,
            home: fs.realpath(&ctx.home_dir),
            pi_home: fs.realpath(&ctx.pi_home),
            protected: ctx.protected_paths.iter().map(|p| fs.realpath(p)).collect(),
            glob_names: glob_names(&ctx.protected_globs),
            mounts,
        }
    }

    pub(crate) fn key(&self, path: &str) -> String {
        self.f.normcase(path)
    }

    pub(crate) fn inside(&self, real: &str) -> bool {
        self.roots
            .iter()
            .any(|root| is_inside(self.f, real, root, false))
    }

    /// `text`, a path that the shell reads, as a path that the host can read: a text that starts
    /// with a mount point of the context becomes the folder of the mount.
    pub(crate) fn host_path(&self, text: &str) -> R<String> {
        if self.mounts.is_empty() || !text.starts_with('/') {
            return Ok(text.to_string());
        }
        let (name, rest) = text[1..].split_once('/').unwrap_or((&text[1..], ""));
        let Some(folder) = self.mounts.get(&pyuni::lower(name)) else {
            return Ok(text.to_string());
        };
        let mut depth: i64 = 0;
        let mut parts: Vec<&str> = Vec::new();
        for part in rest.split('/') {
            if part.is_empty() || part == "." {
                continue;
            }
            depth += if part == ".." { -1 } else { 1 };
            if depth < 0 {
                return floor(Reason::OutsideProject, "path.mount_dotdot");
            }
            parts.push(part);
        }
        Ok(self.f.join(folder, &parts))
    }

    /// Why `real` (a resolved path) is protected, or `None`.
    pub(crate) fn protected_hit(&self, real: &str) -> Option<(Reason, &'static str)> {
        let names = split_names(real);
        let parts: Vec<String> = names
            .iter()
            .map(|name| fold_name(name, true))
            .filter(|name| !name.is_empty())
            .collect();
        let base = parts.last().map_or("", String::as_str);
        let has = |name: &str| parts.iter().any(|part| part == name);
        let f = self.f;
        if SECRET_DIRS.iter().any(|dir| has(dir)) {
            return Some((Reason::Secrets, "path.secret_dir"));
        }
        if base.starts_with(".env") {
            return Some((Reason::Secrets, "path.env_file"));
        }
        if is_secret_name(base) {
            return Some((Reason::Secrets, "path.secret_name"));
        }
        if has(".git") {
            return Some((Reason::ProtectedPath, "path.git_dir"));
        }
        if has(".pi") || has(".pi-python") || has(".zycode") {
            return Some((Reason::ProtectedPath, "path.pi_dir"));
        }
        if base == ".gitmodules" {
            return Some((Reason::ProtectedPath, "path.gitmodules"));
        }
        if SHELL_START.contains(&base) {
            return Some((Reason::ProtectedPath, "path.shell_start"));
        }
        if names.iter().any(|name| is_short_name(name)) {
            return Some((Reason::ProtectedPath, "path.short_name"));
        }
        if is_inside(f, real, &f.join2(&self.home, ".config"), true) {
            return Some((Reason::ProtectedPath, "path.home_config"));
        }
        if HOME_SECRET_DIRS
            .iter()
            .any(|dir| is_inside(f, real, &f.join2(&self.home, dir), true))
        {
            return Some((Reason::Secrets, "path.home_secret_dir"));
        }
        if is_inside(f, real, &self.pi_home, true) {
            return Some((Reason::ProtectedPath, "path.pi_home"));
        }
        if self
            .protected
            .iter()
            .any(|item| is_inside(f, real, item, true))
        {
            return Some((Reason::ProtectedPath, "path.gated_resource"));
        }
        if self.glob_hit(real, &parts, false) {
            return Some((Reason::ProtectedPath, "path.protected_glob"));
        }
        None
    }

    /// Whether `real` is, as a whole, a folder in front of a protected glob (`.github` for
    /// `.github/workflows/*`).
    fn leading_hit(&self, real: &str) -> bool {
        let below_a_root = self
            .roots
            .iter()
            .any(|root| is_inside(self.f, real, root, false) && self.key(real) != self.key(root));
        if !below_a_root {
            return false;
        }
        self.glob_hit(real, &fold_parts(real), true)
    }

    /// Whether a protected glob matches `real` (see `_glob_hit` of `pi-python`).
    fn glob_hit(&self, real: &str, parts: &[String], leading: bool) -> bool {
        let mut whole: Vec<String> = vec![
            pyuni::lower(&real.replace('\\', "/")),
            format!("/{}", parts.join("/")),
        ];
        let mut below_root: Vec<String> = Vec::new();
        for root in &self.roots {
            let root_parts = fold_parts(root);
            if starts_with_parts(parts, &root_parts) {
                below_root.push(parts[root_parts.len()..].join("/"));
            }
        }
        whole.extend(below_root.iter().cloned());
        let mut forms = whole.clone();
        if let Some(last) = parts.last() {
            forms.push(last.clone());
        }
        for glob in &self.ctx.protected_globs {
            let mut pattern = pyuni::lower(&glob.replace('\\', "/"));
            let anywhere = pattern.starts_with("**/");
            if anywhere {
                pattern = pattern[3..].to_string();
            }
            if let Some(rest) = pattern.strip_prefix("./") {
                pattern = rest.to_string();
            }
            if pattern.ends_with('/') {
                pattern.push('*');
            }
            let folders = if leading {
                leading_folders(&pattern)
            } else {
                if forms.iter().any(|form| fnmatchcase(form, &pattern)) {
                    return true;
                }
                let below = format!("*/{pattern}");
                if anywhere && below_root.iter().any(|form| fnmatchcase(form, &below)) {
                    return true;
                }
                match pattern.strip_suffix("/*") {
                    Some(folder) => vec![folder.to_string()],
                    None => Vec::new(),
                }
            };
            for folder in folders {
                if whole.iter().any(|form| fnmatchcase(form, &folder)) {
                    return true;
                }
                let below = format!("*/{folder}");
                if anywhere && below_root.iter().any(|form| fnmatchcase(form, &below)) {
                    return true;
                }
            }
        }
        false
    }

    /// A floor when `real` is protected or outside the project roots. With `leading` also when
    /// (the call is not read-only) `real` is a folder on the way to a protected glob, or an
    /// instruction file ([`INSTRUCTION_FILES`]).
    pub(crate) fn path_floor(&self, real: &str, leading: bool) -> R<()> {
        if let Some((reason, rule_id)) = self.protected_hit(real) {
            return floor(reason, rule_id);
        }
        if leading && self.leading_hit(real) {
            return floor(Reason::ProtectedPath, "path.protected_leading");
        }
        if leading && is_instruction_file(real) {
            return floor(Reason::ProtectedPath, "path.instruction_file");
        }
        if !self.inside(real) {
            return floor(Reason::OutsideProject, "path.outside_project");
        }
        Ok(())
    }

    /// Why a write to `real` sets up something in the user's own environment (a project that is
    /// the home folder: `~/.vimrc`, `~/.local/bin/git`), or `None`.
    fn home_persistence_hit(&self, real: &str) -> Option<(Reason, &'static str)> {
        let home_parts = fold_parts(&self.home);
        let parts = fold_parts(real);
        if parts.len() <= home_parts.len() || !starts_with_parts(&parts, &home_parts) {
            return None;
        }
        for root in &self.roots {
            let root_parts = fold_parts(root);
            if root_parts.len() > home_parts.len() && starts_with_parts(&parts, &root_parts) {
                return None;
            }
        }
        let below = &parts[home_parts.len()..];
        let joined = below.join("/");
        if below[0].starts_with('.')
            || HOME_PERSISTENCE_DIRS
                .iter()
                .any(|place| joined == *place || joined.starts_with(&format!("{place}/")))
        {
            return Some((Reason::Persistence, "path.home_persistence"));
        }
        None
    }

    fn expand_home(&self, text: &str) -> String {
        if text == "~" {
            return self.home.clone();
        }
        if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
            return self.f.join2(&self.home, rest);
        }
        text.to_string()
    }
}

// --------------------------------------------------------------------------- write and edit

/// Whether the last name of a path is an instruction file ([`INSTRUCTION_FILES`]).
pub(crate) fn is_instruction_file(path: &str) -> bool {
    split_names(path)
        .iter()
        .map(|name| fold_name(name, true))
        .rfind(|name| !name.is_empty())
        .is_some_and(|name| INSTRUCTION_FILES.contains(&name.as_str()))
}

fn decide_edit(call: &ToolCall, env: &Env) -> RuleDecision {
    let Some(Value::String(path)) = call.input.get("path") else {
        return ask(Reason::Unclear, "edit.unclear.no_path");
    };
    if path.trim_matches(pyuni::is_space).is_empty() || path.contains('\0') {
        return ask(Reason::Unclear, "edit.unclear.no_path");
    }
    if path.chars().count() > MAX_PATH_CHARS {
        return ask(Reason::TooLarge, "edit.too_large");
    }
    let absolute = resolve_to_cwd(env.f, &env.expand_home(path), &env.cwd);
    let real = env.fs.realpath(&absolute);
    if let Err(hit) = env.path_floor(&real, false) {
        return ask(hit.reason, hit.rule_id);
    }
    if let Some((reason, rule_id)) = env.home_persistence_hit(&real) {
        return ask(reason, rule_id);
    }
    if is_instruction_file(&real) {
        return ask(Reason::ProtectedPath, "edit.instruction_file");
    }
    if env.fs.lexists(&real) && !env.fs.in_git_worktree(&real) {
        return ask(Reason::OverwriteNoGit, "edit.overwrite_no_git");
    }
    allow(Reason::InProjectEdit, "allow.edit.in_project")
}

// ------------------------------------------------------------------------------ the pipeline

/// Whether a tool's own hints put it outside the prompt: `readOnlyHint: true`, or
/// `destructiveHint: false` with `openWorldHint: false`. Each hint has to be a real boolean.
pub fn declares_itself_harmless(annotations: Option<&Value>) -> bool {
    let Some(Value::Object(map)) = annotations else {
        return false;
    };
    if map.get("readOnlyHint") == Some(&Value::Bool(true)) {
        return true;
    }
    map.get("destructiveHint") == Some(&Value::Bool(false))
        && map.get("openWorldHint") == Some(&Value::Bool(false))
}

const OWN_TOOLS: [&str; 3] = ["bash", "write", "edit"];

fn decide_inner(call: &ToolCall, ctx: &AutoContext) -> RuleDecision {
    if declares_itself_harmless(call.annotations.as_ref()) {
        return allow(Reason::Harmless, "allow.harmless");
    }
    if !call.input.is_object() {
        return ask(Reason::Unclear, "pipeline.bad_input");
    }
    if call.name == "workflow" {
        return ask(Reason::Workflow, "floor.workflow");
    }
    if !call.builtin || !OWN_TOOLS.contains(&call.name.as_str()) {
        return ask(Reason::UndeclaredTool, "floor.undeclared_tool");
    }
    if !context_is_absolute(ctx) {
        return ask(Reason::Unclear, "floor.context_not_absolute");
    }
    let env = Env::new(ctx);
    if !env.inside(&env.cwd) {
        return ask(Reason::OutsideProject, "floor.cwd_outside_project");
    }
    if call.name == "bash" {
        return decide_bash(call, &env);
    }
    decide_edit(call, &env)
}

/// The rules' answer for one call: ALLOW, ASK, or JUDGE (a model may still decide). A fault in
/// the rules is an ASK, never an ALLOW.
pub fn decide(call: &ToolCall, ctx: &AutoContext) -> RuleDecision {
    zycode_core::panic_scope::catch(|| decide_inner(call, ctx))
        .unwrap_or_else(|_| ask(Reason::InternalError, "pipeline.internal_error"))
}

/// [`decide`] for `classifier = "rules"`: a JUDGE is an ASK `unclear`.
pub fn decide_rules_only(call: &ToolCall, ctx: &AutoContext) -> RuleDecision {
    let decision = decide(call, ctx);
    if decision.outcome == Outcome::Judge {
        return ask(Reason::Unclear, "pipeline.unclear");
    }
    decision
}
