//! One writer at a time for a session file, across processes (`file_lock.py`, register item X11,
//! Invariant 10).
//!
//! A process that writes a session file holds an exclusive lock on a lock file of its own,
//! `<sessions>/.locks/<file name>.lock`: for a whole turn, and around each single write outside
//! a turn. Before it writes, it takes in what another process appended (`Session::sync`), so its
//! entries continue the newest leaf. A second process that wants to write while the first holds
//! the lock waits a moment and is then refused ([`Busy`]). Reading needs no lock.
//!
//! The lock is the operating system's (`flock` on Unix, as Python's `fcntl.flock`; `LockFileEx`
//! over the whole file on Windows, which overlaps the one byte that Python locks there), so it
//! goes with its process, also one that is killed. It is advisory. The lock file holds who has
//! it (pid, since when, the client) as JSON, for the error of a second writer. A lock that
//! cannot be taken for another reason than another holder (a file system without locks, no
//! permission to write the folder) is skipped with one warning, as in Python.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

pub const LOCK_DIR: &str = ".locks";
/// How long a single write outside a turn waits for another process's write to end.
pub const WRITE_WAIT: Duration = Duration::from_secs(2);
/// How long a turn waits to start writing. A single write elsewhere ends within it.
pub const RUN_WAIT: Duration = Duration::from_secs(1);
pub const POLL: Duration = Duration::from_millis(50);
const HOLDER_LIMIT: usize = 4096;

/// Another process holds the session file for writing.
#[derive(Debug, Clone)]
pub struct Busy {
    pub path: PathBuf,
    /// What the lock file says about the holder (`pid`, `since`, `client`), if anything.
    pub holder: Option<Map<String, Value>>,
}

/// Where the lock of `session_file` lives: `.locks/` beside it, so listings skip it.
pub fn lock_path(session_file: &Path) -> PathBuf {
    let path = std::path::absolute(session_file).unwrap_or_else(|_| session_file.to_path_buf());
    let name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    let mut lock_name = name;
    lock_name.push(".lock");
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(LOCK_DIR)
        .join(lock_name)
}

static HOLDER: Mutex<Option<String>> = Mutex::new(None);
static WARNED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
#[allow(clippy::type_complexity)]
static REGISTRY: Mutex<Option<HashMap<PathBuf, Arc<Mutex<ProcessLock>>>>> = Mutex::new(None);

/// What a lock file says about this process besides its pid: the name and version of the
/// client (`clientInfo`), printable characters, 64 at most.
pub fn set_client(client: Option<&str>) {
    let shown = client
        .map(|c| {
            c.chars()
                .filter(|ch| !ch.is_control())
                .take(64)
                .collect::<String>()
        })
        .filter(|c| !c.is_empty());
    *HOLDER.lock().unwrap_or_else(|e| e.into_inner()) = shown;
}

/// Who holds the lock of `session_file`, as its lock file says; `None` if it says nothing.
pub fn read_holder(session_file: &Path) -> Option<Map<String, Value>> {
    let mut data = Vec::new();
    File::open(lock_path(session_file))
        .ok()?
        .take(HOLDER_LIMIT as u64)
        .read_to_end(&mut data)
        .ok()?;
    match serde_json::from_slice(&data) {
        Ok(Value::Object(holder)) => Some(holder),
        _ => None,
    }
}

/// ` (zycode-chat, pid 4242, since 2026-11-29T10:31:00Z)`, or `""`.
pub fn describe_holder(holder: Option<&Map<String, Value>>) -> String {
    let Some(holder) = holder else {
        return String::new();
    };
    let mut parts = Vec::new();
    if let Some(client) = holder.get("client").and_then(Value::as_str)
        && !client.is_empty()
    {
        parts.push(client.to_string());
    }
    if let Some(pid) = holder.get("pid").and_then(Value::as_i64) {
        parts.push(format!("pid {pid}"));
    }
    if let Some(since) = holder.get("since").and_then(Value::as_str) {
        parts.push(format!("since {since}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

/// A held lock; dropping it releases this holder (the lock goes when the last one drops).
#[derive(Debug)]
pub struct HoldGuard {
    lock: Arc<Mutex<ProcessLock>>,
}

impl Drop for HoldGuard {
    fn drop(&mut self) {
        self.lock
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .release();
    }
}

/// Take the lock of `session_file` now, or `Err(Busy)` when another process holds it.
/// Re-entrant inside one process: a turn holds it, and the writes of that turn hold it again.
pub fn try_hold(session_file: &Path) -> Result<HoldGuard, Busy> {
    let lock = process_lock(session_file);
    let taken = lock.lock().unwrap_or_else(|e| e.into_inner()).acquire();
    if taken {
        Ok(HoldGuard { lock })
    } else {
        Err(Busy {
            path: session_file.to_path_buf(),
            holder: read_holder(session_file),
        })
    }
}

/// Take the lock, waiting up to `wait` for another process (blocking; a single write).
pub fn hold(session_file: &Path, wait: Duration) -> Result<HoldGuard, Busy> {
    let deadline = Instant::now() + wait;
    loop {
        match try_hold(session_file) {
            Ok(guard) => return Ok(guard),
            Err(busy) if Instant::now() >= deadline => return Err(busy),
            Err(_) => std::thread::sleep(POLL),
        }
    }
}

/// Remove the lock file of a deleted session (best effort).
pub fn discard(session_file: &Path) {
    let _ = std::fs::remove_file(lock_path(session_file));
}

fn process_lock(session_file: &Path) -> Arc<Mutex<ProcessLock>> {
    let path = lock_path(session_file);
    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry
        .get_or_insert_with(HashMap::new)
        .entry(path.clone())
        .or_insert_with(|| {
            Arc::new(Mutex::new(ProcessLock {
                path,
                file: None,
                count: 0,
            }))
        })
        .clone()
}

/// The lock of one session file in this process, with a count of its holders here.
#[derive(Debug)]
struct ProcessLock {
    path: PathBuf,
    file: Option<File>,
    count: usize,
}

impl ProcessLock {
    fn acquire(&mut self) -> bool {
        if self.count > 0 {
            self.count += 1;
            return true;
        }
        let opened = self
            .path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| open_lock_file(&self.path));
        let file = match opened {
            Ok(file) => file,
            Err(e) => return self.without_lock(&e),
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return false,
            Err(TryLockError::Error(e)) => return self.without_lock(&e),
        }
        write_holder(&file);
        self.file = Some(file);
        self.count = 1;
        true
    }

    fn release(&mut self) {
        if self.count == 0 {
            return;
        }
        self.count -= 1;
        if self.count == 0
            && let Some(file) = self.file.take()
        {
            // Closing the file unlocks it too.
            let _ = file.unlock();
        }
    }

    /// The lock cannot be used: holders count, nothing is locked (one warning per folder).
    fn without_lock(&mut self, error: &std::io::Error) -> bool {
        let folder = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
        if warned
            .get_or_insert_with(HashSet::new)
            .insert(folder.clone())
        {
            tracing::warn!(
                folder = %folder.display(),
                %error,
                "session files are written without a lock: two processes can still write one session at the same time"
            );
        }
        self.count = 1;
        true
    }
}

fn open_lock_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn write_holder(mut file: &File) {
    let mut holder = Map::new();
    holder.insert("pid".into(), std::process::id().into());
    holder.insert(
        "since".into(),
        chrono::Utc::now()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
            .into(),
    );
    if let Some(client) = HOLDER.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        holder.insert("client".into(), client.into());
    }
    let mut data = serde_json::to_vec(&Value::Object(holder)).unwrap_or_default();
    data.truncate(HOLDER_LIMIT);
    let written = file
        .seek(std::io::SeekFrom::Start(0))
        .and_then(|_| file.set_len(0))
        .and_then(|()| file.write_all(&data));
    if let Err(e) = written {
        tracing::debug!(error = %e, "writing the holder of a session lock failed");
    }
}
