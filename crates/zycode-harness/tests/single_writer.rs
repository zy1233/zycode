//! One writer per session file (register item X11, Invariant 10; review finding 8).

use std::path::{Path, PathBuf};

use zycode_core::{Message, UserMessage};
use zycode_harness::{ContextMessage, Session, SessionRepo};

// The tests with another process (a `python3` that takes the lock as `file_lock.py`) run on
// Unix only.
#[cfg(unix)]
use serde_json::Value;
#[cfg(unix)]
use std::time::{Duration, Instant};
#[cfg(unix)]
use zycode_harness::SessionError;
#[cfg(unix)]
use zycode_harness::file_lock::{self, lock_path};

fn one_message_file(dir: &Path) -> PathBuf {
    let repo = SessionRepo::new(dir.to_path_buf());
    let mut session = repo
        .create("0193a7c2-6c1e-7a00-8000-000000000001", "/work", false)
        .unwrap();
    session
        .append_message(&Message::User(UserMessage::text("first")))
        .unwrap();
    session.path().to_path_buf()
}

fn texts(session: &Session) -> Vec<String> {
    session
        .build_context()
        .messages
        .iter()
        .filter_map(|m| match m {
            ContextMessage::Core(Message::User(u)) => Some(u.content.joined_text()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_write_continues_what_another_writer_appended() {
    // Before the fix both new entries had the same parent, and the other writer's message left
    // the branch (review finding 8, case 2).
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let mut mine = Session::open(&path).unwrap();
    let mut other = Session::open(&path).unwrap();
    other
        .append_message(&Message::User(UserMessage::text("other")))
        .unwrap();
    mine.append_message(&Message::User(UserMessage::text("mine")))
        .unwrap();
    assert_eq!(texts(&mine), ["first", "other", "mine"]);
    let synced = mine.take_synced();
    assert_eq!(synced.len(), 1);
    assert_eq!(synced[0]["message"]["role"], "user");
    assert!(mine.take_synced().is_empty());
    let reopened = Session::open(&path).unwrap();
    assert_eq!(texts(&reopened), ["first", "other", "mine"]);
}

#[test]
fn sync_takes_in_whole_lines_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let mut mine = Session::open(&path).unwrap();
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    file.write_all(b"{\"type\":\"message\",\"id\":\"half")
        .unwrap();
    assert!(mine.sync().unwrap().is_empty());
    file.write_all(b"\",\"parentId\":null,\"timestamp\":\"2026-12-03T00:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"x\",\"timestamp\":0}}\n")
        .unwrap();
    let new = mine.sync().unwrap();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0]["id"], "half");
}

/// A line that another writer (one that takes no lock, a tool, a hand edit) appended, then an
/// append here. The append is refused, and nothing changes in memory or on disk (review
/// finding 28; Python's `sync` checks each line with `parse_entry_line`).
fn append_after_a_foreign_line(
    line: &[u8],
) -> (String, Vec<u8>, Vec<u8>, Option<String>, Option<String>) {
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let mut mine = Session::open(&path).unwrap();
    let leaf_before = mine.leaf_id().map(str::to_string);
    let mut data = std::fs::read(&path).unwrap();
    data.extend_from_slice(line);
    data.push(b'\n');
    std::fs::write(&path, &data).unwrap();
    let error = mine
        .append_message(&Message::User(UserMessage::text("mine")))
        .unwrap_err()
        .to_string();
    let after = std::fs::read(&path).unwrap();
    (
        error,
        data,
        after,
        leaf_before,
        mine.leaf_id().map(str::to_string),
    )
}

#[test]
fn a_damaged_line_from_another_writer_refuses_the_append() {
    let parent = {
        let dir = tempfile::tempdir().unwrap();
        let path = one_message_file(dir.path());
        Session::open(&path).unwrap().leaf_id().unwrap().to_string()
    };
    let message = r#""message":{"role":"user","content":"bad","timestamp":0}"#;
    let ts = r#""timestamp":"2026-12-03T00:00:00.000Z""#;
    let cases: Vec<(String, &str)> = vec![
        (
            format!(r#"{{"type":"message","parentId":"{parent}",{ts},{message}}}"#),
            "is missing entry id",
        ),
        (
            format!(r#"{{"type":"message","id":"orphan01","parentId":"nobody00",{ts},{message}}}"#),
            "that no entry has",
        ),
        (
            format!(r#"{{"type":"message","id":"numpar01","parentId":7,{ts},{message}}}"#),
            "has invalid parentId",
        ),
        (
            format!(r#"{{"id":"notype01","parentId":"{parent}",{ts},{message}}}"#),
            "is missing entry type",
        ),
        (
            format!(r#"{{"type":"message","id":"nots0001","parentId":"{parent}",{message}}}"#),
            "is missing timestamp",
        ),
        // Review finding 41 (5): the shape of a leaf's target.
        (
            format!(r#"{{"type":"leaf","id":"numtar01","parentId":"{parent}",{ts},"targetId":7}}"#),
            "has invalid targetId",
        ),
        // Review finding 39: a leaf that moves to an id that no entry has.
        (
            format!(
                r#"{{"type":"leaf","id":"leaf0001","parentId":null,{ts},"targetId":"missing0"}}"#
            ),
            "has a targetId (missing0) that no entry has",
        ),
    ];
    for (line, expected) in cases {
        let (error, before, after, leaf_before, leaf_after) =
            append_after_a_foreign_line(line.as_bytes());
        assert!(error.contains(expected), "{line}: {error}");
        assert_eq!(before, after, "{line}: nothing is appended");
        assert_eq!(leaf_before, leaf_after, "{line}: the leaf stays");
    }
    // A whole line whose bytes are not UTF-8.
    let (error, before, after, leaf_before, leaf_after) =
        append_after_a_foreign_line(b"{\"type\":\"message\",\"id\":\"\xff\xfe\"}");
    assert!(error.contains("is not valid UTF-8"), "{error}");
    assert_eq!(before, after);
    assert_eq!(leaf_before, leaf_after);
}

#[test]
fn sync_skips_a_line_that_repeats_a_known_id() {
    // Review finding 31 (4): an id that is known already is not taken in (or replayed) again.
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let mut mine = Session::open(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let last = text.lines().last().unwrap().to_string();
    std::fs::write(&path, format!("{text}{last}\n")).unwrap();
    assert!(mine.sync().unwrap().is_empty());
    assert!(mine.take_synced().is_empty());
    assert_eq!(texts(&mine), ["first"]);
}

/// Append whole lines to `path`, as another writer would.
fn append_lines(path: &Path, lines: &[String]) {
    let mut data = std::fs::read(path).unwrap();
    for line in lines {
        data.extend_from_slice(line.as_bytes());
        data.push(b'\n');
    }
    std::fs::write(path, &data).unwrap();
}

fn message_line(id: &str, parent: &str, text: &str) -> String {
    format!(
        r#"{{"type":"message","id":"{id}","parentId":"{parent}","timestamp":"2026-12-04T00:00:00.000Z","message":{{"role":"user","content":"{text}","timestamp":0}}}}"#
    )
}

#[test]
fn sync_skips_a_line_that_repeats_an_id_of_the_same_batch() {
    // Review finding 41 (4): Python keeps the first of two new lines with one id.
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let mut mine = Session::open(&path).unwrap();
    let parent = mine.leaf_id().unwrap().to_string();
    append_lines(
        &path,
        &[
            message_line("twin0001", &parent, "one"),
            message_line("twin0001", &parent, "two"),
        ],
    );
    let new = mine.sync().unwrap();
    assert_eq!(new.len(), 1);
    assert_eq!(texts(&mine), ["first", "one"]);
}

#[test]
fn the_line_number_of_a_damaged_line_counts_the_lines_taken_in_before() {
    // Review finding 41 (1): the number is the line of the file, not of the last batch.
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let mut mine = Session::open(&path).unwrap();
    let parent = mine.leaf_id().unwrap().to_string();
    append_lines(&path, &[message_line("good0001", &parent, "one")]);
    assert_eq!(mine.sync().unwrap().len(), 1);
    append_lines(&path, &["{\"type\":\"message\"}".to_string()]);
    let lines = std::fs::read_to_string(&path).unwrap().lines().count();
    let error = mine.sync().unwrap_err().to_string();
    assert!(
        error.contains(&format!("line {lines} is missing entry id")),
        "line {lines}: {error}"
    );
}

#[test]
fn a_blank_new_chat_leaves_no_lock_file() {
    // Review finding 35 (e); Python's test of the same name. A model or level change of a chat
    // with no message stays in memory, and nothing is on disk, no lock file either.
    let dir = tempfile::tempdir().unwrap();
    let repo = SessionRepo::new(dir.path().to_path_buf());
    let mut session = repo
        .create("0193a7c2-6c1e-7a00-8000-000000000002", "/work", true)
        .unwrap();
    session.append_model_change("openai", "m").unwrap();
    session.append_thinking_level_change("high").unwrap();
    let on_disk: Vec<_> = walk(dir.path());
    assert!(on_disk.is_empty(), "{on_disk:?}");
    session
        .append_message(&Message::User(UserMessage::text("first")))
        .unwrap();
    assert!(session.path().exists());
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

const WRITER: &str = "PI_RUST_SINGLE_WRITER_TEST";

/// Not a test of its own: the body of one writer process of
/// `four_writer_processes_keep_one_chain`, which starts this binary with `WRITER` set to
/// `<file>|<name>|<count>`.
#[test]
fn writer_process() {
    let Ok(spec) = std::env::var(WRITER) else {
        return;
    };
    let mut parts = spec.split('|');
    let path = PathBuf::from(parts.next().unwrap());
    let name = parts.next().unwrap().to_string();
    let count: usize = parts.next().unwrap().parse().unwrap();
    let mut session = Session::open(&path).unwrap();
    // The lock keeps no queue: a writer that appends again at once takes it back before a
    // waiting one, which tries again each `POLL` and is refused after `WRITE_WAIT`. On a busy
    // machine the other three writers can take longer than that (CI, 2026-12-19). So a writer
    // tries a refused append again, and pauses after each append, so that the writers take
    // turns and each append takes in the lines of the others.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    for i in 0..count {
        let message = Message::User(UserMessage::text(format!("{name}-{i}")));
        loop {
            match session.append_message(&message) {
                Ok(_) => break,
                Err(zycode_harness::SessionError::Busy(_))
                    if std::time::Instant::now() < deadline => {}
                Err(e) => panic!("{name}-{i}: {e}"),
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn four_writer_processes_keep_one_chain() {
    // Review finding 31 (3): each append holds the file and first takes in the lines of the
    // others, so every entry's parent is the entry before it. The writers are this test
    // binary, so the test needs no other program and runs everywhere.
    const COUNT: usize = 500;
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let exe = std::env::current_exe().unwrap();
    let writers: Vec<_> = (0..4)
        .map(|n| {
            std::process::Command::new(&exe)
                .args([
                    "--exact",
                    "writer_process",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env(WRITER, format!("{}|w{n}|{COUNT}", path.display()))
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    // Wait for all of them before the check: the folder goes when the test ends, and a
    // writer that still runs then fails on a missing file.
    let statuses: Vec<_> = writers
        .into_iter()
        .map(|mut writer| writer.wait().unwrap())
        .collect();
    assert!(statuses.iter().all(|s| s.success()), "a writer failed");
    let session = Session::open(&path).unwrap();
    let entries = session.entries();
    assert_eq!(entries.len(), 1 + 4 * COUNT);
    for pair in entries.windows(2) {
        assert_eq!(pair[1]["parentId"], pair[0]["id"], "one chain");
    }
    assert_eq!(texts(&session).len(), 1 + 4 * COUNT);
}

/// A process that holds the lock of `session` the way Python's `file_lock` does (`fcntl.flock`
/// and the holder as JSON); it prints `held` and keeps it until its stdin closes.
#[cfg(unix)]
fn python_holder(session: &Path) -> Option<std::process::Child> {
    use std::io::BufRead as _;
    let lock = lock_path(session);
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let script = r#"
import fcntl, json, os, sys
fd = os.open(sys.argv[1], os.O_RDWR | os.O_CREAT, 0o600)
fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
os.ftruncate(fd, 0)
os.write(fd, json.dumps({"pid": os.getpid(), "since": "2026-12-03T10:00:00Z", "client": "test-holder"}).encode())
print("held", flush=True)
sys.stdin.read()
"#;
    let mut child = std::process::Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&lock)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "held");
    Some(child)
}

#[cfg(unix)]
#[test]
fn a_write_while_another_process_holds_the_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let mut session = Session::open(&path).unwrap();
    let Some(mut holder) = python_holder(&path) else {
        eprintln!("python3 is not there; skipped");
        return;
    };
    let started = Instant::now();
    let error = session
        .append_message(&Message::User(UserMessage::text("refused")))
        .unwrap_err();
    let waited = started.elapsed();
    let SessionError::Busy(busy) = &error else {
        panic!("{error}")
    };
    assert!(waited >= Duration::from_millis(1900), "waited {waited:?}");
    let holder_info = busy.holder.as_ref().unwrap();
    assert_eq!(holder_info["client"], "test-holder");
    assert!(error.to_string().contains("(test-holder, pid "), "{error}");
    // Nothing was written.
    assert_eq!(texts(&Session::open(&path).unwrap()), ["first"]);
    drop(holder.stdin.take());
    holder.wait().unwrap();
    session
        .append_message(&Message::User(UserMessage::text("after")))
        .unwrap();
    assert_eq!(texts(&Session::open(&path).unwrap()), ["first", "after"]);
}

#[cfg(unix)]
#[test]
fn another_process_cannot_take_the_lock_while_a_turn_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = one_message_file(dir.path());
    let session = Session::open(&path).unwrap();
    file_lock::set_client(Some("pi-rust-test 1.0"));
    let guard = session.hold(file_lock::RUN_WAIT).unwrap();
    // Re-entrant in this process: a write of the turn holds it again.
    let again = file_lock::try_hold(&path).unwrap();
    drop(again);
    let script = r#"
import fcntl, os, sys
fd = os.open(sys.argv[1], os.O_RDWR | os.O_CREAT, 0o600)
try:
    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    print("taken")
except BlockingIOError:
    print("busy", open(sys.argv[1]).read())
"#;
    let run = || {
        std::process::Command::new("python3")
            .arg("-c")
            .arg(script)
            .arg(lock_path(&path))
            .output()
    };
    let Ok(out) = run() else {
        eprintln!("python3 is not there; skipped");
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.starts_with("busy "), "{text}");
    let holder: Value = serde_json::from_str(text.trim_start_matches("busy ").trim()).unwrap();
    assert_eq!(holder["pid"], std::process::id());
    assert_eq!(holder["client"], "pi-rust-test 1.0");
    drop(guard);
    let text = String::from_utf8_lossy(&run().unwrap().stdout).to_string();
    assert_eq!(text.trim(), "taken");
}
