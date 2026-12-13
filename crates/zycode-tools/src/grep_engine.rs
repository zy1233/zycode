//! The in-process search of `grep`: ripgrep's rules and search, without a ripgrep process.
//!
//! `pi-python` and `pi` run `rg --json --line-number --hidden [--ignore-case] [--fixed-strings]
//! [--glob G] -- PATTERN PATH`. This module gives the same matches in-process, with ripgrep's
//! own libraries (`grep-regex`, `grep-searcher` and the matchers of `ignore`):
//!
//! - The pattern: ripgrep's matcher settings (Unicode, `\n` ends a line, a NUL byte never
//!   matches). A pattern that can match `\n` is an error, as in ripgrep.
//! - The files: hidden files are searched. `.rgignore`, `.ignore`, `.gitignore` and
//!   `.git/info/exclude` apply, also from the parent folders of the path, and the global git
//!   excludes file applies; the git files only inside a repository. `glob` is rooted at the
//!   working folder of the process. Symbolic links are not followed. The path itself is always
//!   searched.
//! - Binary files: the search of a walked file stops at the first read buffer that holds a NUL
//!   byte (matches before it stay). A file given as the path is searched whole and its NUL bytes
//!   stay as they are (ripgrep maps such a file into memory, which does the same).
//!
//! What is not as in ripgrep (plan §6): the matches come in a fixed order (a folder's files by
//! name, then its sub-folders; names that start with `.` come last in each group), and a file or
//! an ignore file that cannot be read is skipped where ripgrep fails the whole call.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::fs::FileType;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
use ignore::Match as Rule;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::overrides::{Override, OverrideBuilder};
use tokio_util::sync::CancellationToken;

use crate::truncate::GREP_MAX_LINE_LENGTH;
use crate::walk::{Folder, Reader, ordered_walk};

/// One matching line.
#[derive(Debug, Clone)]
pub(crate) struct Match {
    pub file: PathBuf,
    pub line_number: usize,
    /// The line, or `None` when it is not UTF-8 (the formatter then reads the file again, as
    /// it does for ripgrep's `bytes` lines).
    pub line_text: Option<String>,
}

pub(crate) struct Query<'a> {
    pub pattern: &'a str,
    pub glob: Option<&'a str>,
    pub ignore_case: bool,
    pub literal: bool,
    /// At least 1.
    pub limit: usize,
}

/// Search `root`; returns the matches in order and whether the limit stopped the search.
pub(crate) fn search(
    root: &Path,
    query: &Query<'_>,
    signal: &CancellationToken,
) -> Result<(Vec<Match>, bool), String> {
    let matcher = RegexMatcherBuilder::new()
        .multi_line(true)
        .unicode(true)
        .octal(false)
        .fixed_strings(query.literal)
        .case_insensitive(query.ignore_case)
        .line_terminator(Some(b'\n'))
        .dot_matches_new_line(false)
        .ban_byte(Some(b'\0'))
        .build(query.pattern)
        .map_err(|e| e.to_string())?;
    let limit = query.limit.max(1);
    if !root.is_dir() {
        let found = search_given_file(root, &matcher, limit, signal);
        if signal.is_cancelled() {
            return Err(crate::walk::ABORTED.into());
        }
        return Ok(found);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| root.to_path_buf());
    let overrides = match query.glob {
        Some(glob) => {
            let mut builder = OverrideBuilder::new(&cwd);
            builder.add(glob).map_err(|e| e.to_string())?;
            builder.build().map_err(|e| e.to_string())?
        }
        None => Override::empty(),
    };
    let (global, _) = GitignoreBuilder::new(&cwd).build_global();
    #[expect(
        clippy::disallowed_methods,
        reason = "as `add_parents` of the ignore crate (ripgrep) does; the parent rules only \
                  match paths that are joined to this root, so both have the same form"
    )]
    let canonical_root = root.canonicalize().ok();
    let parents = canonical_root.as_deref().and_then(absolute_parents);
    let walk = Walk {
        rules: Rules {
            overrides,
            global,
            root: root.to_path_buf(),
            canonical_root,
        },
        matcher,
        limit,
        stop: AtomicBool::new(false),
        signal,
    };
    let mut matches = Vec::new();
    let mut reached = false;
    let reader = Reader {
        read: |folder: &Folder<Chain>| walk.read_folder(folder),
        weight: |found: &Vec<Match>| found.len() + 1,
        max_held: limit.saturating_add(4096),
    };
    let root = Folder {
        path: root.to_path_buf(),
        prefix: String::new(),
        ctx: parents,
    };
    ordered_walk(root, signal, reader, |found| {
        let room = limit - matches.len();
        matches.extend(found.into_iter().take(room));
        if matches.len() >= limit {
            reached = true;
            walk.stop.store(true, Ordering::Relaxed);
            return false;
        }
        true
    })?;
    if signal.is_cancelled() {
        return Err(crate::walk::ABORTED.into());
    }
    Ok((matches, reached))
}

/// The path is a file: search all of it, whatever `glob` and the ignore files say (ripgrep
/// searches a path it was given). Ripgrep searches it as one memory map, where NUL bytes stay
/// in the lines and do not stop the search; reading it with no binary detection does the same
/// without a map.
fn search_given_file(
    path: &Path,
    matcher: &RegexMatcher,
    limit: usize,
    signal: &CancellationToken,
) -> (Vec<Match>, bool) {
    // Only a regular file: a FIFO or a device could block the call.
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return (Vec::new(), false);
    }
    let Ok(file) = std::fs::File::open(path) else {
        return (Vec::new(), false);
    };
    let mut searcher = SearcherBuilder::new()
        .line_number(true)
        .binary_detection(BinaryDetection::none())
        .build();
    let mut lines = Vec::new();
    let reader = Stoppable {
        inner: file,
        stopped: || signal.is_cancelled(),
    };
    let _ = searcher.search_reader(
        matcher,
        reader,
        Lines {
            out: &mut lines,
            max: limit,
        },
    );
    let reached = lines.len() >= limit;
    let matches = lines
        .into_iter()
        .map(|(line_number, line_text)| Match {
            file: path.to_path_buf(),
            line_number,
            line_text,
        })
        .collect();
    (matches, reached)
}

/// A reader that fails once `stopped` says so: a cancelled call stops inside a large file too.
/// (The searcher reads up to 64 KiB at a time.)
struct Stoppable<R, F> {
    inner: R,
    stopped: F,
}

impl<R: io::Read, F: Fn() -> bool> io::Read for Stoppable<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if (self.stopped)() {
            // Not `Interrupted`: readers try that one again.
            return Err(io::Error::other("stopped"));
        }
        self.inner.read(buf)
    }
}

/// Collects matching lines, up to `max`.
struct Lines<'a> {
    out: &'a mut Vec<(usize, Option<String>)>,
    max: usize,
}

impl Sink for Lines<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, m: &SinkMatch<'_>) -> Result<bool, io::Error> {
        let line_number = m.line_number().unwrap_or(0) as usize;
        let text = std::str::from_utf8(m.bytes()).ok().map(clip);
        self.out.push((line_number, text));
        Ok(self.out.len() < self.max)
    }
}

/// A long line, cut so that it still shows the same: the formatter removes each `\r` and shows
/// `GREP_MAX_LINE_LENGTH` characters; one more character still marks the line as cut.
fn clip(line: &str) -> String {
    let mut kept = 0;
    for (at, c) in line.char_indices() {
        if c != '\r' {
            kept += 1;
            if kept > GREP_MAX_LINE_LENGTH + 1 {
                return line[..at].to_string();
            }
        }
    }
    line.to_string()
}

/// The ignore rules of one folder, and a link to the folder above (a port of `ignore`'s
/// `dir.rs`, with ripgrep's settings).
struct Level {
    parent: Chain,
    /// `.rgignore`, `.ignore`, `.gitignore` and `.git/info/exclude`.
    rgignore: Gitignore,
    ignore: Gitignore,
    gitignore: Gitignore,
    exclude: Gitignore,
    /// The folder has `.git` or `.jj` (it is the top of a repository).
    has_git: bool,
    /// A parent folder of the search root.
    absolute_parent: bool,
    /// This level or one above it has a repository.
    any_git: bool,
    /// This level or one above it has `.rgignore` or `.ignore` rules.
    any_plain_rules: bool,
    /// This level or one above it has `.gitignore` or exclude rules.
    any_git_rules: bool,
    /// A parent folder of the search root has rules (`has_absolute_parent_rules`).
    absolute_parent_rules: bool,
}

type Chain = Option<Arc<Level>>;

/// Which ignore files a folder's listing shows (`None`: look for each one).
#[derive(Default)]
struct Listed {
    rgignore: bool,
    ignore: bool,
    gitignore: bool,
    git: bool,
    jj: bool,
}

impl Level {
    fn new(parent: &Chain, dir: &Path, listed: Option<&Listed>, absolute_parent: bool) -> Level {
        let has = |pick: fn(&Listed) -> bool| listed.is_none_or(pick);
        let git_type = if has(|l| l.git) {
            dir.join(".git").metadata().ok().map(|m| m.file_type())
        } else {
            None
        };
        let has_jj = has(|l| l.jj) && dir.join(".jj").exists();
        let probe = listed.is_none();
        let rgignore = if has(|l| l.rgignore) {
            gitignore_from(dir, dir, ".rgignore", probe)
        } else {
            Gitignore::empty()
        };
        let ignore = if has(|l| l.ignore) {
            gitignore_from(dir, dir, ".ignore", probe)
        } else {
            Gitignore::empty()
        };
        let gitignore = if has(|l| l.gitignore) {
            gitignore_from(dir, dir, ".gitignore", probe)
        } else {
            Gitignore::empty()
        };
        let exclude = if has(|l| l.git) {
            match git_common_dir(dir, git_type) {
                Some(git_dir) => gitignore_from(dir, &git_dir, "info/exclude", true),
                None => Gitignore::empty(),
            }
        } else {
            Gitignore::empty()
        };
        let has_git = git_type.is_some() || has_jj;
        let above = parent.as_deref();
        let plain = !rgignore.is_empty() || !ignore.is_empty();
        let git = !gitignore.is_empty() || !exclude.is_empty();
        Level {
            parent: parent.clone(),
            any_git: has_git || above.is_some_and(|l| l.any_git),
            any_plain_rules: plain || above.is_some_and(|l| l.any_plain_rules),
            any_git_rules: git || above.is_some_and(|l| l.any_git_rules),
            absolute_parent_rules: (absolute_parent && (plain || git))
                || above.is_some_and(|l| l.absolute_parent_rules),
            rgignore,
            ignore,
            gitignore,
            exclude,
            has_git,
            absolute_parent,
        }
    }

    /// The level adds nothing to its parent's: no rules and no repository.
    fn adds_nothing(&self) -> bool {
        !self.has_git
            && self.rgignore.is_empty()
            && self.ignore.is_empty()
            && self.gitignore.is_empty()
            && self.exclude.is_empty()
    }
}

/// `create_gitignore`: the rules of the file `name` in `from`, for the files below `dir`.
/// A file that cannot be read, or a line that is not a glob, adds no rules.
fn gitignore_from(dir: &Path, from: &Path, name: &str, probe: bool) -> Gitignore {
    let path = from.join(name);
    let mut builder = GitignoreBuilder::new(dir);
    if !probe || cfg!(windows) || path.exists() {
        let _ = builder.add(path);
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

/// `resolve_git_commondir`: the folder that holds `info/exclude`.
fn git_common_dir(dir: &Path, git_type: Option<FileType>) -> Option<PathBuf> {
    let git = dir.join(".git");
    if !git_type.is_some_and(|t| t.is_file()) {
        return Some(git);
    }
    let first_line = |path: &Path| -> Option<String> {
        let file = std::fs::File::open(path).ok()?;
        io::BufReader::new(file).lines().next()?.ok()
    };
    let line = first_line(&git)?;
    let real = PathBuf::from(line.strip_prefix("gitdir: ")?);
    let common = first_line(&real.join("commondir"))?;
    Some(if common.starts_with('.') {
        real.join(common)
    } else {
        PathBuf::from(common)
    })
}

/// `add_parents`: the levels of the parent folders of the canonical search root, top first.
fn absolute_parents(canonical_root: &Path) -> Chain {
    let mut parents: Vec<&Path> = canonical_root.ancestors().skip(1).collect();
    parents.reverse();
    let mut chain: Chain = None;
    for parent in parents {
        chain = Some(Arc::new(Level::new(&chain, parent, None, true)));
    }
    chain
}

struct Rules {
    overrides: Override,
    global: Gitignore,
    /// The search root as given, and as `canonicalize` gives it.
    root: PathBuf,
    canonical_root: Option<PathBuf>,
}

impl Rules {
    /// Whether a rule can match below the level `chain`.
    fn active(&self, chain: &Chain) -> bool {
        !self.overrides.is_empty() || chain.as_deref().is_some_and(|l| self.level_active(l))
    }

    fn level_active(&self, level: &Level) -> bool {
        level.any_plain_rules || (level.any_git && (level.any_git_rules || !self.global.is_empty()))
    }

    /// Whether a folder entry is left out (`Ignore::matched`).
    fn ignored(&self, chain: &Chain, path: &Path, is_dir: bool) -> bool {
        if !self.overrides.is_empty() {
            match self.overrides.matched(path, is_dir) {
                Rule::Ignore(_) => return true,
                Rule::Whitelist(_) => return false,
                Rule::None => {}
            }
        }
        match chain.as_deref() {
            Some(level) if self.level_active(level) => {
                self.matched_ignore(level, path, is_dir).is_ignore()
            }
            _ => false,
        }
    }

    /// `matched_ignore`: the levels from `level` up, then the global excludes file.
    fn matched_ignore(&self, level: &Level, path: &Path, is_dir: bool) -> Rule<()> {
        let any_git = level.any_git;
        let mut found = [Rule::None, Rule::None, Rule::None, Rule::None];
        let mut saw_git = false;
        let mut check = |l: &Level, path: &Path, saw_git: &mut bool| {
            let matchers = [&l.rgignore, &l.ignore, &l.gitignore, &l.exclude];
            for (i, m) in matchers.into_iter().enumerate() {
                let git_file = i >= 2;
                if found[i].is_none() && (!git_file || (any_git && !*saw_git)) {
                    found[i] = to_unit(m.matched(path, is_dir));
                }
            }
            *saw_git |= l.has_git;
        };
        let mut current = Some(level);
        while let Some(l) = current.filter(|l| !l.absolute_parent) {
            check(l, path, &mut saw_git);
            current = l.parent.as_deref();
        }
        if level.absolute_parent_rules
            && let Some(base) = &self.canonical_root
        {
            let relative = path.strip_prefix(&self.root).unwrap_or(path);
            let path = base.join(relative);
            while let Some(l) = current {
                check(l, &path, &mut saw_git);
                current = l.parent.as_deref();
            }
        }
        let global = if any_git {
            to_unit(self.global.matched(path, is_dir))
        } else {
            Rule::None
        };
        let [rgignore, ignore, gitignore, exclude] = found;
        rgignore.or(ignore).or(gitignore).or(exclude).or(global)
    }
}

fn to_unit<T>(rule: Rule<T>) -> Rule<()> {
    match rule {
        Rule::None => Rule::None,
        Rule::Ignore(_) => Rule::Ignore(()),
        Rule::Whitelist(_) => Rule::Whitelist(()),
    }
}

/// One walk's shared state.
struct Walk<'a> {
    rules: Rules,
    matcher: RegexMatcher,
    limit: usize,
    /// The caller has its matches, or the call is cancelled: stop searching. (Checked for
    /// each file; the token itself is checked for each folder, as it takes a lock.)
    stop: AtomicBool,
    signal: &'a CancellationToken,
}

/// The searcher for walked files and a buffer for the start of a file; both are kept between
/// files.
struct FileSearch {
    searcher: Searcher,
    start: Vec<u8>,
}

/// The bytes of a file that are read before the search: the searcher's first read size.
const START: usize = 64 * 1024;

thread_local! {
    static FILE_SEARCH: RefCell<FileSearch> = RefCell::new(FileSearch {
        searcher: SearcherBuilder::new()
            .line_number(true)
            .binary_detection(BinaryDetection::quit(b'\0'))
            .build(),
        start: Vec::new(),
    });
}

/// Read up to `START` bytes into `buf`; returns their number and whether the file ended.
/// A small file takes two reads (the data, then the end); the searcher alone takes three, as
/// it first reads three bytes to look for a byte order mark.
fn read_start(file: &mut std::fs::File, buf: &mut Vec<u8>) -> io::Result<(usize, bool)> {
    use std::io::Read;
    let mut len = 0;
    while len < START {
        if len == buf.len() {
            // Grow the buffer only for a larger file: most files are small.
            buf.resize((len * 2).clamp(8 * 1024, START), 0);
        }
        match file.read(&mut buf[len..]) {
            Ok(0) => return Ok((len, true)),
            Ok(n) => len += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok((len, false))
}

/// Bytes that the reader path would not change or stop at: no NUL byte (binary detection) and
/// no UTF-8 or UTF-16 byte order mark (the reader removes or decodes it).
fn plain_text(bytes: &[u8]) -> bool {
    let bom = bytes.starts_with(b"\xEF\xBB\xBF")
        || bytes.starts_with(b"\xFF\xFE")
        || bytes.starts_with(b"\xFE\xFF");
    !bom && !bytes.contains(&0)
}

/// Names that start with `.` after the others, then by name.
fn order_key(name: &OsStr) -> (bool, &OsStr) {
    (name.as_encoded_bytes().first() == Some(&b'.'), name)
}

impl Walk<'_> {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Read one folder: its level of rules, its sub-folders, and the matches in its files.
    fn read_folder(&self, folder: &Folder<Chain>) -> (Vec<Folder<Chain>>, Vec<Match>) {
        if self.signal.is_cancelled() {
            self.stop.store(true, Ordering::Relaxed);
        }
        if self.stopped() {
            return (Vec::new(), Vec::new());
        }
        let Ok(read) = std::fs::read_dir(&folder.path) else {
            return (Vec::new(), Vec::new());
        };
        let mut files: Vec<OsString> = Vec::new();
        let mut dirs: Vec<OsString> = Vec::new();
        let mut listed = Listed::default();
        for entry in read.flatten() {
            let name = entry.file_name();
            match name.as_encoded_bytes() {
                b".rgignore" => listed.rgignore = true,
                b".ignore" => listed.ignore = true,
                b".gitignore" => listed.gitignore = true,
                b".git" => listed.git = true,
                b".jj" => listed.jj = true,
                _ => {}
            }
            // Symbolic links are not followed (`file_type` does not follow them).
            match entry.file_type() {
                Ok(t) if t.is_file() => files.push(name),
                Ok(t) if t.is_dir() => dirs.push(name),
                _ => {}
            }
        }
        let level = Level::new(&folder.ctx, &folder.path, Some(&listed), false);
        let chain = if folder.prefix.is_empty() || !level.adds_nothing() {
            Some(Arc::new(level))
        } else {
            folder.ctx.clone()
        };
        let active = self.rules.active(&chain);
        let keep = |name: &OsStr, is_dir: bool| {
            !active || !self.rules.ignored(&chain, &folder.path.join(name), is_dir)
        };
        files.sort_by(|a, b| order_key(a).cmp(&order_key(b)));
        dirs.sort_by(|a, b| order_key(a).cmp(&order_key(b)));
        let children = dirs
            .into_iter()
            .filter(|name| keep(name, true))
            .map(|name| Folder {
                path: folder.path.join(&name),
                prefix: format!("{}{}/", folder.prefix, name.to_string_lossy()),
                ctx: chain.clone(),
            })
            .collect();
        let files: Vec<OsString> = files.into_iter().filter(|n| keep(n, false)).collect();
        (children, self.search_files(&folder.path, &files))
    }

    /// Search the files of one folder, in order, up to the limit.
    fn search_files(&self, dir: &Path, names: &[OsString]) -> Vec<Match> {
        let mut found = Vec::new();
        if names.is_empty() {
            return found;
        }
        let opener = Opener::new(dir);
        let mut lines = Vec::new();
        FILE_SEARCH.with_borrow_mut(|FileSearch { searcher, start }| {
            for name in names {
                if self.stopped() || found.len() >= self.limit {
                    break;
                }
                let Some(mut file) = opener.open(dir, name) else {
                    continue;
                };
                let Ok((len, ended)) = read_start(&mut file, start) else {
                    continue;
                };
                lines.clear();
                let sink = Lines {
                    out: &mut lines,
                    max: self.limit - found.len(),
                };
                // The searcher reads the same bytes as from the file. A read error skips the
                // rest of the file; the lines found before it stay.
                let head = &start[..len];
                let _ = if ended && plain_text(head) {
                    // The whole file, no NUL byte, no byte order mark: searching the bytes
                    // directly finds the same lines, with less work.
                    searcher.search_slice(&self.matcher, head, sink)
                } else if ended {
                    searcher.search_reader(&self.matcher, head, sink)
                } else {
                    let rest = Stoppable {
                        inner: &file,
                        stopped: || self.stopped() || self.signal.is_cancelled(),
                    };
                    searcher.search_reader(&self.matcher, io::Read::chain(head, rest), sink)
                };
                if lines.is_empty() {
                    continue;
                }
                let path = dir.join(name);
                found.extend(lines.drain(..).map(|(line_number, line_text)| Match {
                    file: path.clone(),
                    line_number,
                    line_text,
                }));
            }
        });
        found
    }
}

/// Opens the files of one folder: on Unix relative to the folder (`openat`), which saves the
/// kernel the path walk for each file.
struct Opener {
    #[cfg(unix)]
    dir: Option<std::os::fd::OwnedFd>,
}

impl Opener {
    #[cfg(unix)]
    fn new(dir: &Path) -> Opener {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(dir)
            .ok()
            .map(std::os::fd::OwnedFd::from);
        Opener { dir }
    }

    #[cfg(not(unix))]
    fn new(_dir: &Path) -> Opener {
        Opener {}
    }

    #[cfg(unix)]
    fn open(&self, dir: &Path, name: &OsStr) -> Option<std::fs::File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        let Some(dir_fd) = &self.dir else {
            return std::fs::File::open(dir.join(name)).ok();
        };
        let name = std::ffi::CString::new(name.as_bytes()).ok()?;
        // O_NONBLOCK: an entry that became a FIFO after the listing does not block the open.
        let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOCTTY | libc::O_NONBLOCK;
        // SAFETY: `dir_fd` is an open folder and `name` is a NUL-terminated string.
        let fd = unsafe { libc::openat(dir_fd.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return None;
        }
        // SAFETY: `fd` is a new descriptor that nothing else owns.
        Some(unsafe { std::fs::File::from_raw_fd(fd) })
    }

    #[cfg(not(unix))]
    fn open(&self, dir: &Path, name: &OsStr) -> Option<std::fs::File> {
        std::fs::File::open(dir.join(name)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(root: &Path, pattern: &str, glob: Option<&str>, limit: usize) -> Vec<String> {
        let query = Query {
            pattern,
            glob,
            ignore_case: false,
            literal: false,
            limit,
        };
        let (matches, _) = search(root, &query, &CancellationToken::new()).unwrap();
        matches
            .iter()
            .map(|m| {
                let rel = m.file.strip_prefix(root).unwrap_or(&m.file);
                format!(
                    "{}:{}",
                    rel.to_string_lossy().replace('\\', "/"),
                    m.line_number
                )
            })
            .collect()
    }

    fn write(root: &Path, files: &[(&str, &[u8])]) {
        for (name, data) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
    }

    #[test]
    fn matches_come_in_a_fixed_order() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                ("b.txt", b"x\nneedle\n"),
                ("a.txt", b"needle\nneedle\n"),
                (".hidden", b"needle\n"),
                ("sub/c.txt", b"needle\n"),
                (".dot/d.txt", b"needle\n"),
                ("sub/deeper/e.txt", b"needle\n"),
            ],
        );
        assert_eq!(
            run(dir.path(), "needle", None, 100),
            [
                "a.txt:1",
                "a.txt:2",
                "b.txt:2",
                ".hidden:1",
                "sub/c.txt:1",
                "sub/deeper/e.txt:1",
                ".dot/d.txt:1"
            ]
        );
        assert_eq!(
            run(dir.path(), "needle", None, 3),
            ["a.txt:1", "a.txt:2", "b.txt:2"]
        );
    }

    #[test]
    fn a_walked_binary_file_stops_at_nul_and_a_given_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &[("bin.dat", b"needle\0\nneedle\n")]);
        assert!(run(dir.path(), "needle", None, 100).is_empty());
        // A NUL after the first read buffer: the matches before that buffer stay (as rg 14.1).
        let mut late = b"a\nneedle\n".to_vec();
        late.extend(std::iter::repeat_n(b'x', 70_000));
        late.extend(b"\nneedle\0\nneedle\n");
        let other = tempfile::tempdir().unwrap();
        write(other.path(), &[("late.dat", &late)]);
        assert_eq!(run(other.path(), "needle", None, 100), ["late.dat:2"]);
        let query = Query {
            pattern: "needle",
            glob: None,
            ignore_case: false,
            literal: false,
            limit: 100,
        };
        let given = other.path().join("late.dat");
        let (matches, _) = search(&given, &query, &CancellationToken::new()).unwrap();
        let lines: Vec<usize> = matches.iter().map(|m| m.line_number).collect();
        assert_eq!(lines, [2, 4, 5]);
        let file = dir.path().join("bin.dat");
        let query = Query {
            pattern: "needle",
            glob: Some("*.none"),
            ignore_case: false,
            literal: false,
            limit: 100,
        };
        let (matches, _) = search(&file, &query, &CancellationToken::new()).unwrap();
        let lines: Vec<usize> = matches.iter().map(|m| m.line_number).collect();
        assert_eq!(lines, [1, 2]);
    }

    #[test]
    fn ignore_files_apply_and_gitignore_only_in_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            &[
                (".gitignore", b"skipped_by_git.txt\n"),
                (".ignore", b"skipped_by_ignore.txt\n"),
                ("skipped_by_git.txt", b"needle\n"),
                ("skipped_by_ignore.txt", b"needle\n"),
                ("kept.txt", b"needle\n"),
            ],
        );
        // No repository: `.gitignore` does not apply, `.ignore` does.
        assert_eq!(
            run(root, "needle", None, 100),
            ["kept.txt:1", "skipped_by_git.txt:1"]
        );
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "kept.txt\n").unwrap();
        assert!(run(root, "needle", None, 100).is_empty());
        // A search below the root still uses the root's rules.
        write(
            root,
            &[
                ("sub/skipped_by_git.txt", b"needle\n"),
                ("sub/ok.txt", b"needle\n"),
            ],
        );
        assert_eq!(run(&root.join("sub"), "needle", None, 100), ["ok.txt:1"]);
    }

    #[test]
    fn glob_whitelists_files_but_not_folders() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                ("a.rs", b"needle\n"),
                ("a.txt", b"needle\n"),
                ("sub/b.rs", b"needle\n"),
            ],
        );
        assert_eq!(
            run(dir.path(), "needle", Some("*.rs"), 100),
            ["a.rs:1", "sub/b.rs:1"]
        );
        assert_eq!(run(dir.path(), "needle", Some("!*.rs"), 100), ["a.txt:1"]);
    }

    #[test]
    fn a_pattern_that_can_match_a_newline_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let query = Query {
            pattern: "a\nb",
            glob: None,
            ignore_case: false,
            literal: false,
            limit: 1,
        };
        assert!(search(dir.path(), &query, &CancellationToken::new()).is_err());
    }

    #[test]
    fn a_long_line_is_clipped_so_it_still_shows_as_cut() {
        let long = "x".repeat(GREP_MAX_LINE_LENGTH + 10);
        assert_eq!(clip(&long).chars().count(), GREP_MAX_LINE_LENGTH + 1);
        let with_cr = format!("{}\r\n", "\r".repeat(GREP_MAX_LINE_LENGTH + 10));
        assert_eq!(clip(&with_cr), with_cr);
    }

    #[test]
    fn a_cancelled_search_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[("a.txt", b"needle\n"), ("sub/b.txt", b"needle\n")],
        );
        let query = Query {
            pattern: "needle",
            glob: None,
            ignore_case: false,
            literal: false,
            limit: 100,
        };
        let signal = CancellationToken::new();
        signal.cancel();
        for path in [dir.path().to_path_buf(), dir.path().join("a.txt")] {
            let result = search(&path, &query, &signal);
            assert_eq!(result.unwrap_err(), crate::walk::ABORTED);
        }
    }

    #[test]
    fn a_stopped_reader_ends_the_search_of_a_large_file() {
        use std::cell::Cell;
        let data = b"x\n".repeat(200_000);
        let reads = Cell::new(0);
        let reader = Stoppable {
            inner: &data[..],
            stopped: || {
                reads.set(reads.get() + 1);
                reads.get() > 2
            },
        };
        let mut searcher = SearcherBuilder::new().line_number(true).build();
        let matcher = RegexMatcherBuilder::new().build("x").unwrap();
        let mut lines = Vec::new();
        let sink = Lines {
            out: &mut lines,
            max: usize::MAX,
        };
        assert!(searcher.search_reader(&matcher, reader, sink).is_err());
        assert!(!lines.is_empty() && lines.len() < 200_000);
    }

    #[test]
    fn a_jj_folder_is_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                (".jj/repo", b""),
                (".gitignore", b"skipped.txt\n"),
                ("skipped.txt", b"needle\n"),
                ("kept.txt", b"needle\n"),
            ],
        );
        assert_eq!(run(dir.path(), "needle", None, 100), ["kept.txt:1"]);
    }
}
