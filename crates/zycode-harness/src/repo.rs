//! The folder of session files (`JsonlSessionRepo`): `<home>/sessions/<time>-<id>.jsonl`.

use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::Value;

use crate::session::{Entry, Session, SessionError, SessionMetadata, new_header, read_metadata};
use crate::time::{filename_timestamp, iso_now};

pub struct SessionRepo {
    dir: PathBuf,
}

pub struct SessionPage {
    pub sessions: Vec<SessionMetadata>,
    /// The file name the next page continues below.
    pub next_after: Option<String>,
}

/// `<time>-<id>.jsonl` with the time as `filename_timestamp` writes it.
fn own_file_id(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".jsonl")?;
    let (time, id) = stem.split_once('-')?;
    let ok = time.len() > 10
        && time.ends_with('Z')
        && time.as_bytes()[8] == b'T'
        && time[..8].bytes().all(|b| b.is_ascii_digit())
        && time[9..time.len() - 1].bytes().all(|b| b.is_ascii_digit());
    ok.then_some(id)
}

impl SessionRepo {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// File names of the session files, newest first.
    fn names(&self) -> Vec<String> {
        let Ok(read) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = read
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| !t.is_dir()).unwrap_or(false))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".jsonl"))
            .collect();
        names.sort_by(|a, b| b.cmp(a));
        names
    }

    fn metadata(&self, name: &str) -> Option<SessionMetadata> {
        read_metadata(&self.dir.join(name)).ok()
    }

    /// A new session. A deferred one has no file until its first message.
    pub fn create(&self, id: &str, cwd: &str, deferred: bool) -> Result<Session, SessionError> {
        let timestamp = iso_now();
        let path = self
            .dir
            .join(format!("{}-{id}.jsonl", filename_timestamp(&timestamp)));
        Session::create(path, new_header(id, cwd, &timestamp), deferred)
    }

    pub fn open(&self, metadata: &SessionMetadata) -> Result<Session, SessionError> {
        Session::open(&metadata.path)
    }

    /// One page, newest first, reading headers only as far as the page goes.
    pub fn list_page(&self, limit: usize, after: Option<&str>, cwd: Option<&str>) -> SessionPage {
        let names: Vec<String> = self
            .names()
            .into_iter()
            .filter(|n| after.is_none_or(|a| n.as_str() < a))
            .collect();
        let mut sessions = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let Some(meta) = self.metadata(name) else {
                continue;
            };
            if cwd.is_some_and(|c| meta.cwd != c) {
                continue;
            }
            if sessions.len() == limit {
                return SessionPage {
                    sessions,
                    next_after: Some(names[index - 1].clone()),
                };
            }
            sessions.push(meta);
        }
        SessionPage {
            sessions,
            next_after: None,
        }
    }

    /// The session with this id: files named for it first, then every other file.
    pub fn find(&self, id: &str) -> Option<SessionMetadata> {
        let suffix = format!("-{id}.jsonl");
        let names = self.names();
        let (named, others): (Vec<_>, Vec<_>) = names.iter().partition(|n| n.ends_with(&suffix));
        named
            .into_iter()
            .chain(others)
            .filter_map(|n| self.metadata(n))
            .find(|m| m.id == id)
    }

    /// Delete a session file and its lock file. A missing file is no error (pi deletes with
    /// `force: true`).
    pub fn delete(&self, metadata: &SessionMetadata) -> Result<(), SessionError> {
        match std::fs::remove_file(&metadata.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        crate::file_lock::discard(&metadata.path);
        Ok(())
    }

    /// Whether a session has this id; a file named the repo's way is opened only if its name
    /// carries the id.
    pub fn has_session(&self, id: &str) -> bool {
        self.names().iter().any(|name| {
            if own_file_id(name).is_some_and(|own| own != id) {
                return false;
            }
            self.metadata(name).is_some_and(|m| m.id == id)
        })
    }
}

/// The opaque `nextCursor` of a page that carries on below file name `after`.
pub fn encode_cursor(after: &str) -> String {
    let raw = serde_json::json!({"after": after}).to_string();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

/// The file name in a cursor this agent gave out; `None` for any other string.
pub fn decode_cursor(cursor: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor.trim_end_matches('='))
        .ok()?;
    let body: Value = serde_json::from_slice(&bytes).ok()?;
    let after = body.get("after")?.as_str()?;
    let ok = after.ends_with(".jsonl") && after.len() <= 255 && !after.contains(['/', '\\', '\0']);
    ok.then(|| after.to_string())
}

pub const NO_MESSAGES_TITLE: &str = "(no messages)";
pub const TITLE_MAX_CHARS: usize = 100;
const PREVIEW_MAX_LINES: usize = 200;

fn user_text(message: &Value) -> String {
    match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .map(|b| b.get("text").and_then(Value::as_str).unwrap_or(""))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// Whitespace collapsed, at most 100 characters (`…` at the cut).
pub fn normalize_title(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= TITLE_MAX_CHARS {
        return collapsed;
    }
    let head: String = collapsed.chars().take(TITLE_MAX_CHARS - 1).collect();
    format!("{}\u{2026}", head.trim_end())
}

/// The title of a session: its first user message.
pub fn session_title(path: &Path) -> String {
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(path) else {
        return NO_MESSAGES_TITLE.into();
    };
    for (index, line) in std::io::BufReader::new(file).lines().enumerate() {
        if index >= PREVIEW_MAX_LINES {
            break;
        }
        let Ok(line) = line else { break };
        if index == 0 {
            continue;
        }
        let Ok(Value::Object(entry)) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if entry.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let Some(message) = entry.get("message") else {
            continue;
        };
        if message.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let text = user_text(message);
        // A prompt that ran a skill is titled by the line that the user typed.
        let title =
            normalize_title(&crate::skills::skill_invocation_command(&text).unwrap_or(text));
        if !title.is_empty() {
            return title;
        }
    }
    NO_MESSAGES_TITLE.into()
}

/// The time of the last change of a session file (its mtime), or `fallback`.
pub fn updated_at(path: &Path, fallback: &str) -> String {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map(|t| crate::time::iso_of(t.into()))
        .unwrap_or_else(|_| fallback.to_string())
}

/// An entry of a type this crate writes for the session's state.
pub fn entry_kind(entry: &Entry) -> &str {
    entry.get("type").and_then(Value::as_str).unwrap_or("")
}
