//! A JSONL v3 session file (pi v3, `pi_agent_harness/session/`).
//!
//! The first line is the header (`type: session`, `version: 3`). Every later line is an entry
//! of a tree: `id`, `parentId`, `timestamp`, and fields of its type. The leaf is the newest
//! entry, or the `targetId` of a `leaf` entry. Entries keep every field they were read with,
//! in order, so a line that `pi-python` or pi wrote is written back unchanged.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use zycode_core::Message;

use crate::time::{iso_now, iso_to_ms};

pub type Entry = Map<String, Value>;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("Invalid JSONL session file {path}: {message}")]
    InvalidSession { path: String, message: String },
    #[error("Invalid JSONL session file {path}: line {line} {message}")]
    InvalidEntry {
        path: String,
        line: usize,
        message: String,
    },
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// Another process holds the session file for writing (X11).
    #[error("Session file {} is being written by another process{}", .0.path.display(), crate::file_lock::describe_holder(.0.holder.as_ref()))]
    Busy(crate::file_lock::Busy),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionMetadata {
    pub id: String,
    pub created_at: String,
    pub cwd: String,
    pub path: PathBuf,
    pub parent_session_path: Option<String>,
}

/// A message of the session context: a core message, or one of the harness's own roles.
// Nearly every item is `Core`, so boxing it would add an allocation per message for nothing.
#[allow(
    clippy::large_enum_variant,
    reason = "nearly every item is `Core`; see the comment above"
)]
#[derive(Debug, Clone, PartialEq)]
pub enum ContextMessage {
    Core(Message),
    CompactionSummary {
        summary: String,
        tokens_before: u64,
        timestamp: i64,
    },
    BranchSummary {
        summary: String,
        from_id: String,
        timestamp: i64,
    },
    /// A `custom_message` entry: content shown to the model as a user message.
    Custom {
        custom_type: String,
        content: Value,
        timestamp: i64,
    },
    /// A message with a role this port does not know yet (kept, not sent to the model).
    Other(Value),
}

impl ContextMessage {
    pub fn role(&self) -> String {
        match self {
            Self::Core(m) => m.role().to_string(),
            Self::CompactionSummary { .. } => "compactionSummary".into(),
            Self::BranchSummary { .. } => "branchSummary".into(),
            Self::Custom { .. } => "custom".into(),
            Self::Other(v) => v
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelRef {
    pub provider: String,
    pub model_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionContext {
    pub messages: Vec<ContextMessage>,
    pub thinking_level: String,
    pub model: Option<ModelRef>,
    pub active_tool_names: Option<Vec<String>>,
}

pub const COMPACTION_SUMMARY_PREFIX: &str =
    "The conversation history before this point was compacted into the following summary:\n\n";
pub const BRANCH_SUMMARY_PREFIX: &str =
    "The following is a summary of a branch that this conversation came back from:\n\n";

fn str_of<'a>(entry: &'a Entry, key: &str) -> Option<&'a str> {
    entry.get(key).and_then(Value::as_str)
}

fn entry_type(entry: &Entry) -> &str {
    str_of(entry, "type").unwrap_or("")
}

fn message_of(raw: &Value) -> ContextMessage {
    match serde_json::from_value::<Message>(raw.clone()) {
        Ok(message) => ContextMessage::Core(message),
        Err(_) => ContextMessage::Other(raw.clone()),
    }
}

fn append_message_from_entry(out: &mut Vec<ContextMessage>, entry: &Entry) {
    match entry_type(entry) {
        "message" => {
            if let Some(raw) = entry.get("message") {
                out.push(message_of(raw));
            }
        }
        "custom_message" => out.push(ContextMessage::Custom {
            custom_type: str_of(entry, "customType").unwrap_or("").into(),
            content: entry.get("content").cloned().unwrap_or(Value::Null),
            timestamp: str_of(entry, "timestamp").map(iso_to_ms).unwrap_or(0),
        }),
        "branch_summary" => {
            if let Some(summary) = str_of(entry, "summary").filter(|s| !s.is_empty()) {
                out.push(ContextMessage::BranchSummary {
                    summary: summary.into(),
                    from_id: str_of(entry, "fromId").unwrap_or("").into(),
                    timestamp: str_of(entry, "timestamp").map(iso_to_ms).unwrap_or(0),
                });
            }
        }
        _ => {}
    }
}

/// The context of a branch, given its entries from the root to the leaf
/// (`build_session_context`).
pub fn build_session_context(path: &[&Entry]) -> SessionContext {
    let mut thinking_level = "off".to_string();
    let mut model = None;
    let mut active_tool_names = None;
    let mut compaction: Option<usize> = None;
    for (i, entry) in path.iter().enumerate() {
        match entry_type(entry) {
            "thinking_level_change" => {
                if let Some(level) = str_of(entry, "thinkingLevel") {
                    thinking_level = level.to_string();
                }
            }
            "model_change" => {
                model = Some(ModelRef {
                    provider: str_of(entry, "provider").unwrap_or("").into(),
                    model_id: str_of(entry, "modelId").unwrap_or("").into(),
                });
            }
            "message" => {
                let message = entry.get("message");
                if message.and_then(|m| m.get("role")).and_then(Value::as_str) == Some("assistant")
                    && let (Some(provider), Some(model_id)) = (
                        message
                            .and_then(|m| m.get("provider"))
                            .and_then(Value::as_str),
                        message.and_then(|m| m.get("model")).and_then(Value::as_str),
                    )
                {
                    model = Some(ModelRef {
                        provider: provider.into(),
                        model_id: model_id.into(),
                    });
                }
            }
            "active_tools_change" => {
                active_tool_names =
                    entry
                        .get("activeToolNames")
                        .and_then(Value::as_array)
                        .map(|names| {
                            names
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        });
            }
            "compaction" => compaction = Some(i),
            _ => {}
        }
    }
    let mut messages = Vec::new();
    match compaction {
        Some(idx) => {
            let c = path[idx];
            messages.push(ContextMessage::CompactionSummary {
                summary: str_of(c, "summary").unwrap_or("").into(),
                tokens_before: c.get("tokensBefore").and_then(Value::as_u64).unwrap_or(0),
                timestamp: str_of(c, "timestamp").map(iso_to_ms).unwrap_or(0),
            });
            let first_kept = str_of(c, "firstKeptEntryId");
            let mut found = false;
            for entry in &path[..idx] {
                if str_of(entry, "id") == first_kept && first_kept.is_some() {
                    found = true;
                }
                if found {
                    append_message_from_entry(&mut messages, entry);
                }
            }
            for entry in &path[idx + 1..] {
                append_message_from_entry(&mut messages, entry);
            }
        }
        None => {
            for entry in path {
                append_message_from_entry(&mut messages, entry);
            }
        }
    }
    SessionContext {
        messages,
        thinking_level,
        model,
        active_tool_names,
    }
}

fn text_user(text: String, timestamp: i64) -> Message {
    Message::User(zycode_core::UserMessage {
        content: zycode_core::UserContent::Blocks(vec![zycode_core::ContentBlock::text(text)]),
        timestamp,
        steered: None,
        steer_id: None,
    })
}

/// The harness's own roles as ordinary messages for the model (`harness_convert_to_llm`).
pub fn convert_to_llm(messages: &[ContextMessage]) -> Vec<Message> {
    let mut out = Vec::new();
    for message in messages {
        match message {
            ContextMessage::Core(m) => out.push(m.clone()),
            ContextMessage::CompactionSummary {
                summary, timestamp, ..
            } => out.push(text_user(
                format!("{COMPACTION_SUMMARY_PREFIX}{summary}\n"),
                *timestamp,
            )),
            ContextMessage::BranchSummary {
                summary, timestamp, ..
            } => out.push(text_user(
                format!("{BRANCH_SUMMARY_PREFIX}{summary}\n"),
                *timestamp,
            )),
            ContextMessage::Custom {
                content, timestamp, ..
            } => {
                let content = match content {
                    Value::String(text) => {
                        vec![zycode_core::ContentBlock::text(text.clone())]
                    }
                    other => serde_json::from_value(other.clone()).unwrap_or_default(),
                };
                out.push(Message::User(zycode_core::UserMessage {
                    content: zycode_core::UserContent::Blocks(content),
                    timestamp: *timestamp,
                    steered: None,
                    steer_id: None,
                }));
            }
            ContextMessage::Other(_) => {}
        }
    }
    out
}

/// The header line of a new session file.
pub fn new_header(session_id: &str, cwd: &str, timestamp: &str) -> Entry {
    let Value::Object(map) = json!({
        "type": "session",
        "version": 3,
        "id": session_id,
        "timestamp": timestamp,
        "cwd": cwd,
    }) else {
        unreachable!()
    };
    map
}

fn parse_header(line: &str, path: &Path) -> Result<Entry, SessionError> {
    let invalid = |message: &str| SessionError::InvalidSession {
        path: path.display().to_string(),
        message: message.into(),
    };
    let value: Value = serde_json::from_str(line)
        .map_err(|_| invalid("first line is not a valid session header"))?;
    let Value::Object(header) = value else {
        return Err(invalid("first line is not a valid session header"));
    };
    if str_of(&header, "type") != Some("session") {
        return Err(invalid("first line is not a valid session header"));
    }
    if header.get("version").and_then(Value::as_u64) != Some(3) {
        return Err(invalid("unsupported session version"));
    }
    for (key, what) in [("id", "id"), ("timestamp", "timestamp"), ("cwd", "cwd")] {
        if str_of(&header, key).is_none_or(str::is_empty) {
            return Err(invalid(&format!("session header is missing {what}")));
        }
    }
    if header
        .get("parentSession")
        .is_some_and(|v| !v.is_null() && !v.is_string())
    {
        return Err(invalid("session header parentSession must be a string"));
    }
    Ok(header)
}

fn metadata_of(header: &Entry, path: &Path) -> SessionMetadata {
    SessionMetadata {
        id: str_of(header, "id").unwrap_or("").into(),
        created_at: str_of(header, "timestamp").unwrap_or("").into(),
        cwd: str_of(header, "cwd").unwrap_or("").into(),
        path: path.to_path_buf(),
        parent_session_path: str_of(header, "parentSession").map(str::to_string),
    }
}

/// Only the header of a session file.
pub fn read_metadata(path: &Path) -> Result<SessionMetadata, SessionError> {
    use std::io::BufRead;
    let file = std::fs::File::open(path)?;
    let mut first = String::new();
    std::io::BufReader::new(file).read_line(&mut first)?;
    let header = parse_header(first.trim_end_matches(['\n', '\r']), path)?;
    Ok(metadata_of(&header, path))
}

/// An entry as pi writes it: known fields in order, `parentId` always present.
fn entry_line(entry: &Entry) -> String {
    let mut line = serde_json::to_string(entry).expect("an entry is JSON");
    line.push('\n');
    line
}

/// One session, in memory and (once it has its first message) on disk.
#[derive(Debug)]
pub struct Session {
    path: PathBuf,
    header: Entry,
    entries: Vec<Entry>,
    by_id: HashMap<String, usize>,
    leaf_id: Option<String>,
    labels: HashMap<String, String>,
    /// No file yet: the header and the entries go to disk with the first message.
    deferred: bool,
    /// Bytes of the file taken in: the next append checks that the file still ends here.
    consumed: u64,
    /// The taken-in bytes end inside a line (a whole entry with no newline): write "\n" first.
    newline_due: bool,
    /// Entries that another process wrote, taken in by `sync` and not yet handed out.
    synced: Vec<Entry>,
    /// Lines read from the file so far (the header included), for the line number of an
    /// error of `sync`.
    lines_read: usize,
}

/// One entry line, checked as pi checks it (`JsonlSessionStorage.parse_entry_line`): a JSON
/// object with a string `type`, a non-empty string `id`, a `parentId` that is null or a string,
/// a non-empty string `timestamp`, and for a `leaf` entry a `targetId` that is null or a string.
fn parse_entry_line(text: &str, path: &Path, line: usize) -> Result<Entry, SessionError> {
    let invalid = |message: String| SessionError::InvalidEntry {
        path: path.display().to_string(),
        line,
        message,
    };
    let value: Value =
        serde_json::from_str(text).map_err(|e| invalid(format!("is not valid JSON: {e}")))?;
    let Value::Object(entry) = value else {
        return Err(invalid("is not a valid session entry".into()));
    };
    let nonempty = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|v| !v.is_empty())
    };
    let null_or_str =
        |key: &str| matches!(entry.get(key), None | Some(Value::Null | Value::String(_)));
    if !entry.get("type").is_some_and(Value::is_string) {
        return Err(invalid("is missing entry type".into()));
    }
    if !nonempty("id") {
        return Err(invalid("is missing entry id".into()));
    }
    if !null_or_str("parentId") {
        return Err(invalid("has invalid parentId".into()));
    }
    if !nonempty("timestamp") {
        return Err(invalid("is missing timestamp".into()));
    }
    if entry_type(&entry) == "leaf" && !null_or_str("targetId") {
        return Err(invalid("has invalid targetId".into()));
    }
    Ok(entry)
}

/// The whole lines of `data`, the bytes they take, and whether the last one has no newline
/// (`_whole_lines` of `jsonl_storage.py`). A last line without its newline counts only when
/// it is a whole JSON object (a file another program wrote without the final newline);
/// otherwise it may still be growing, or is what is left of a cut-off write, and is left out.
fn whole_lines(data: &[u8]) -> (Vec<&[u8]>, usize, bool) {
    let end = data.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut lines: Vec<&[u8]> = if end == 0 {
        Vec::new()
    } else {
        let mut parts: Vec<&[u8]> = data[..end].split(|&b| b == b'\n').collect();
        parts.pop();
        parts
    };
    let tail = &data[end..];
    if !tail.trim_ascii().is_empty()
        && matches!(serde_json::from_slice::<Value>(tail), Ok(Value::Object(_)))
    {
        lines.push(tail);
        return (lines, data.len(), true);
    }
    (lines, end, false)
}

impl Session {
    /// A new session. A deferred one writes no file until its first message.
    pub fn create(path: PathBuf, header: Entry, deferred: bool) -> Result<Self, SessionError> {
        let mut session = Self {
            path,
            header,
            entries: Vec::new(),
            by_id: HashMap::new(),
            leaf_id: None,
            labels: HashMap::new(),
            deferred,
            consumed: 0,
            newline_due: false,
            synced: Vec::new(),
            lines_read: 0,
        };
        if !deferred {
            session.consumed = session.write_all(None)?;
        }
        Ok(session)
    }

    pub fn open(path: &Path) -> Result<Self, SessionError> {
        let data = std::fs::read(path)?;
        let (raw_lines, used, open_end) = whole_lines(&data);
        let lines_read = raw_lines.len();
        let mut lines = Vec::new();
        for raw in raw_lines {
            let text = std::str::from_utf8(raw)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
            // Only "\n" ends a line (a "\r" before it goes too); U+2028 and friends do not.
            let text = text.strip_suffix('\r').unwrap_or(text);
            if !text.trim().is_empty() {
                lines.push(text);
            }
        }
        let mut lines = lines.into_iter();
        let header = parse_header(lines.next().unwrap_or(""), path)?;
        let mut session = Self {
            path: path.to_path_buf(),
            header,
            entries: Vec::new(),
            by_id: HashMap::new(),
            leaf_id: None,
            labels: HashMap::new(),
            deferred: false,
            consumed: used as u64,
            newline_due: open_end,
            synced: Vec::new(),
            lines_read,
        };
        for (n, line) in lines.enumerate() {
            session.take_in(parse_entry_line(line, path, n + 2)?);
        }
        Ok(session)
    }

    fn take_in(&mut self, entry: Entry) {
        if entry_type(&entry) == "label"
            && let Some(target) = str_of(&entry, "targetId")
        {
            let label = str_of(&entry, "label").map(str::trim).unwrap_or("");
            if label.is_empty() {
                self.labels.remove(target);
            } else {
                self.labels.insert(target.into(), label.into());
            }
        }
        self.leaf_id = if entry_type(&entry) == "leaf" {
            str_of(&entry, "targetId").map(str::to_string)
        } else {
            str_of(&entry, "id").map(str::to_string)
        };
        if let Some(id) = str_of(&entry, "id") {
            self.by_id.insert(id.to_string(), self.entries.len());
        }
        self.entries.push(entry);
    }

    pub fn metadata(&self) -> SessionMetadata {
        metadata_of(&self.header, &self.path)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_deferred(&self) -> bool {
        self.deferred
    }

    pub fn leaf_id(&self) -> Option<&str> {
        self.leaf_id.as_deref()
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.by_id.get(id).map(|&i| &self.entries[i])
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn label(&self, id: &str) -> Option<&str> {
        self.labels.get(id).map(String::as_str)
    }

    /// The entries from the root to the leaf.
    pub fn branch(&self) -> Vec<&Entry> {
        let mut out = Vec::new();
        let mut current = self.leaf_id.clone();
        while let Some(id) = current {
            let Some(entry) = self.entry(&id) else { break };
            out.push(entry);
            current = str_of(entry, "parentId").map(str::to_string);
        }
        out.reverse();
        out
    }

    pub fn build_context(&self) -> SessionContext {
        build_session_context(&self.branch())
    }

    fn new_entry_id(&self) -> String {
        for _ in 0..100 {
            let candidate = uuid::Uuid::now_v7().to_string();
            let short = candidate[candidate.len() - 8..].to_string();
            if !self.by_id.contains_key(&short) {
                return short;
            }
        }
        uuid::Uuid::now_v7().to_string()
    }

    /// Write the header, the entries and `extra`; returns the bytes written.
    fn write_all(&self, extra: Option<&Entry>) -> Result<u64, SessionError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut text = entry_line(&self.header);
        for entry in self.entries.iter().chain(extra) {
            text.push_str(&entry_line(entry));
        }
        std::fs::write(&self.path, &text)?;
        Ok(text.len() as u64)
    }

    /// Hold the file for writing (`file_lock`), waiting up to `wait` for another process.
    /// A turn holds it from start to end; the writes of the turn hold it again.
    pub fn hold(
        &self,
        wait: std::time::Duration,
    ) -> Result<crate::file_lock::HoldGuard, SessionError> {
        crate::file_lock::hold(&self.path, wait).map_err(SessionError::Busy)
    }

    /// Take in the whole lines that another process appended since this session last read or
    /// wrote the file (`JsonlSessionStorage.sync`); their entries back, in file order. Call it
    /// holding the file, so no writer of this version is in the middle of a line.
    pub fn sync(&mut self) -> Result<Vec<Entry>, SessionError> {
        use std::io::{Read as _, Seek as _};
        if self.deferred {
            return Ok(Vec::new());
        }
        let mut file = std::fs::File::open(&self.path)?;
        let size = file.metadata()?.len();
        if size < self.consumed {
            return self.reload();
        }
        if size == self.consumed {
            return Ok(Vec::new());
        }
        file.seek(std::io::SeekFrom::Start(self.consumed))?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        let (raw_lines, used, open_end) = whole_lines(&data);
        // Check every line before anything is taken in (`parse_entry_line`), so that a damaged
        // line from another writer leaves this session as it was and the append is refused.
        let mut parsed: Vec<Entry> = Vec::new();
        let mut batch_ids = std::collections::HashSet::new();
        for (n, raw) in raw_lines.iter().enumerate() {
            let line = self.lines_read + n + 1;
            let invalid = |message: String| SessionError::InvalidEntry {
                path: self.path.display().to_string(),
                line,
                message,
            };
            let text = std::str::from_utf8(raw)
                .map_err(|e| invalid(format!("is not valid UTF-8: {e}")))?;
            let text = text.strip_suffix('\r').unwrap_or(text);
            if text.trim().is_empty() {
                continue;
            }
            let entry = parse_entry_line(text, &self.path, line)?;
            let id = str_of(&entry, "id").unwrap_or_default().to_string();
            if self.by_id.contains_key(&id) || batch_ids.contains(&id) {
                continue;
            }
            // A parent that no entry has would cut the branch there (Python fails when it
            // builds the context).
            if let Some(parent) = str_of(&entry, "parentId")
                && !self.by_id.contains_key(parent)
                && !batch_ids.contains(parent)
            {
                return Err(invalid(format!(
                    "has a parentId ({parent}) that no entry has"
                )));
            }
            // The same for the target of a `leaf`: the leaf would move there, and the next
            // entry of this process would hang under an id that no entry has (Python's
            // `get_leaf_id` refuses it; review finding 39).
            if entry_type(&entry) == "leaf"
                && let Some(target) = str_of(&entry, "targetId")
                && !self.by_id.contains_key(target)
                && !batch_ids.contains(target)
            {
                return Err(invalid(format!(
                    "has a targetId ({target}) that no entry has"
                )));
            }
            batch_ids.insert(id);
            parsed.push(entry);
        }
        let mut new = Vec::new();
        for entry in parsed {
            self.take_in(entry.clone());
            new.push(entry);
        }
        self.lines_read += raw_lines.len();
        if used > 0 {
            self.consumed += used as u64;
            self.newline_due = open_end;
        }
        self.synced.extend(new.iter().cloned());
        Ok(new)
    }

    /// The file is shorter than what was taken in: it was replaced. Read all of it again.
    fn reload(&mut self) -> Result<Vec<Entry>, SessionError> {
        let fresh = Session::open(&self.path)?;
        let known: std::collections::HashSet<String> = self.by_id.keys().cloned().collect();
        let new: Vec<Entry> = fresh
            .entries
            .iter()
            .filter(|e| str_of(e, "id").is_none_or(|id| !known.contains(id)))
            .cloned()
            .collect();
        let synced = std::mem::take(&mut self.synced);
        *self = fresh;
        self.synced = synced;
        self.synced.extend(new.iter().cloned());
        Ok(new)
    }

    /// The entries that another process wrote and `sync` took in since the last call.
    pub fn take_synced(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.synced)
    }

    /// Refuse to append to a file that changed since it was taken in (`_ensure_current`). Under
    /// the lock and after `sync`, only a line that is not finished (a cut-off write, or a writer
    /// that takes no lock) is left: the new entry would be glued onto it.
    fn ensure_current(&self) -> Result<(), SessionError> {
        use std::io::{Read as _, Seek as _};
        let invalid = |message: String| SessionError::InvalidSession {
            path: self.path.display().to_string(),
            message,
        };
        let mut file = std::fs::File::open(&self.path)?;
        let size = file.metadata()?.len();
        if size == self.consumed {
            return Ok(());
        }
        if size > self.consumed {
            file.seek(std::io::SeekFrom::Start(self.consumed))?;
            let mut rest = Vec::new();
            file.read_to_end(&mut rest)?;
            if !rest.contains(&b'\n') {
                return Err(invalid(format!(
                    "ends with an unfinished line ({} bytes: a write that was cut off). Nothing is appended to it until that line is removed.",
                    rest.len()
                )));
            }
        }
        Err(invalid(
            "changed after this process read it (another process wrote to it); it has to be read again before anything is appended".into(),
        ))
    }

    /// Append an entry of `kind` with the given fields; returns its id.
    ///
    /// The write holds the file (`Session.writing`) and first takes in what another process
    /// appended, so the entry's parent is the newest leaf of the file. A deferred session keeps
    /// entries in memory until one of them is a message; then the header and all entries go to
    /// disk at once.
    pub fn append(&mut self, kind: &str, fields: Entry) -> Result<String, SessionError> {
        // A chat that is not on disk yet keeps a change in memory and takes no lock (Python
        // leaves no lock file for a blank chat); its first message writes all of it.
        let _held = if self.deferred && kind != "message" {
            None
        } else {
            Some(self.hold(crate::file_lock::WRITE_WAIT)?)
        };
        self.sync()?;
        let id = self.new_entry_id();
        let mut entry = Map::new();
        entry.insert("type".into(), kind.into());
        entry.insert("id".into(), id.clone().into());
        entry.insert(
            "parentId".into(),
            self.leaf_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        entry.insert("timestamp".into(), iso_now().into());
        for (key, value) in fields {
            if !value.is_null() {
                entry.insert(key, value);
            }
        }
        // The entry joins the session only once it is on disk (or the file is still deferred),
        // so a failed write leaves memory as the file is.
        if self.deferred {
            if kind == "message" {
                self.consumed = self.write_all(Some(&entry))?;
                self.newline_due = false;
                self.deferred = false;
            }
            self.take_in(entry);
            return Ok(id);
        }
        self.ensure_current()?;
        let mut line = entry_line(&entry);
        if self.newline_due {
            line.insert(0, '\n');
        }
        let mut file = std::fs::OpenOptions::new().append(true).open(&self.path)?;
        file.write_all(line.as_bytes())?;
        self.consumed = file.metadata()?.len();
        self.newline_due = false;
        self.take_in(entry);
        Ok(id)
    }

    pub fn append_message(&mut self, message: &Message) -> Result<String, SessionError> {
        let mut fields = Map::new();
        fields.insert(
            "message".into(),
            serde_json::to_value(message).expect("a message is JSON"),
        );
        self.append("message", fields)
    }

    /// `append_compaction` (a summary written by the model: no `fromHook`).
    pub fn append_compaction(
        &mut self,
        summary: &str,
        first_kept_entry_id: &str,
        tokens_before: u64,
        details: &Value,
    ) -> Result<String, SessionError> {
        let mut fields = Map::new();
        fields.insert("summary".into(), summary.into());
        fields.insert("firstKeptEntryId".into(), first_kept_entry_id.into());
        fields.insert("tokensBefore".into(), tokens_before.into());
        fields.insert("details".into(), details.clone());
        self.append("compaction", fields)
    }

    pub fn append_model_change(
        &mut self,
        provider: &str,
        model_id: &str,
    ) -> Result<String, SessionError> {
        let mut fields = Map::new();
        fields.insert("provider".into(), provider.into());
        fields.insert("modelId".into(), model_id.into());
        self.append("model_change", fields)
    }

    pub fn append_thinking_level_change(&mut self, level: &str) -> Result<String, SessionError> {
        let mut fields = Map::new();
        fields.insert("thinkingLevel".into(), level.into());
        self.append("thinking_level_change", fields)
    }
}
