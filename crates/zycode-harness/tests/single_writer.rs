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
