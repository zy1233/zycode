//! One writer at a time for a session file, across processes (`file_lock.py`, register item X11,
//! Invariant 10).
//!
//! A process that writes a session file holds an exclusive lock on a lock file of its own,
//! `<sessions>/.locks/<file name>.lock`: for a whole turn, and around each single write outside
//! a turn. Before it writes, it takes in what another process appended (`Session::sync`), so its
//! entries continue the newest leaf. A second process that wants to write while the first holds
//! the lock waits a moment and is then refused ([`Busy`]). Reading needs no lock.
//!
//! The lock is the operating system's (`flock` on Unix, as Python's `fcntl.flock`; on Windows
//! `LockFileEx` on the one byte at `1 << 30`, the byte that Python's `msvcrt.locking` locks, far
//! past the holder text, so that the text stays readable while the lock is held), so it goes
//! with its process, also one that is killed. It is advisory. The lock file holds who has
//! it (pid, since when, the client) as JSON, for the error of a second writer. A lock that
//! cannot be taken for another reason than another holder (a file system without locks, no
//! permission to write the folder) is skipped with one warning, as in Python.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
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
    let path = folded_absolute(session_file);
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
#[allow(
    clippy::type_complexity,
    reason = "one static, read in one place; a type alias would add a name for nothing"
)]
static REGISTRY: Mutex<Option<HashMap<PathBuf, Arc<Mutex<ProcessLock>>>>> = Mutex::new(None);

/// What a lock file says about this process besides its pid: the name and version of the
/// client (`clientInfo`), printable characters, 64 at most (`agent.py`: the peer names itself,
/// and the text reaches the next client's error).
pub fn set_client(client: Option<&str>) {
    let shown = client
        .map(|c| {
            c.chars()
                .filter(|&ch| printable(ch))
                .take(64)
                .collect::<String>()
        })
        .filter(|c| !c.is_empty());
    *HOLDER.lock().unwrap_or_else(|e| e.into_inner()) = shown;
}

/// Python's `str.isprintable`, close enough: no control or format character (bidi overrides,
/// zero width ones), no private use, and no separator except the plain space. Unassigned code
/// points are kept (std has no table of them).
fn printable(ch: char) -> bool {
    if ch == ' ' {
        return true;
    }
    if ch.is_control() || ch.is_whitespace() {
        return false;
    }
    let c = ch as u32;
    let format = matches!(c,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2
        | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F
        | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F);
    let private = matches!(c, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD);
    !format && !private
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

/// `session_file` made absolute, with `.` and `..` folded by text (Python's `abspath`). The
/// lock path and the registry key both come from it, so that they always agree: a key that
/// folds `..` while the lock path does not lets two files share one entry (review finding 40).
fn folded_absolute(session_file: &Path) -> PathBuf {
    use std::path::Component;
    let absolute = std::path::absolute(session_file).unwrap_or_else(|_| session_file.to_path_buf());
    let mut folded = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    folded
}

/// The key of a session file in the registry: [`folded_absolute`], and on Windows in lower
/// case (Python's `normcase(abspath(...))`), so that two spellings of one file are one lock in
/// this process.
fn registry_key(session_file: &Path) -> PathBuf {
    let key = folded_absolute(session_file);
    if cfg!(windows) {
        PathBuf::from(key.to_string_lossy().to_lowercase())
    } else {
        key
    }
}

fn process_lock(session_file: &Path) -> Arc<Mutex<ProcessLock>> {
    let path = lock_path(session_file);
    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry
        .get_or_insert_with(HashMap::new)
        .entry(registry_key(session_file))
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
        match os_lock::try_lock(&file) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => return self.without_lock(&e),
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
            os_lock::unlock(&file);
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

/// The operating system's lock: `Ok(false)` when another process holds it.
#[cfg(not(windows))]
mod os_lock {
    use std::fs::{File, TryLockError};

    pub fn try_lock(file: &File) -> std::io::Result<bool> {
        match file.try_lock() {
            Ok(()) => Ok(true),
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    pub fn unlock(file: &File) {
        let _ = file.unlock();
    }
}

/// On Windows the one byte at `1 << 30`, as `msvcrt.locking` of Python locks it (review finding
/// 30): a lock on the whole file would also keep others from reading the holder text.
#[cfg(windows)]
mod os_lock {
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx, UnlockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    const OFFSET: u32 = 1 << 30;

    fn at_offset() -> OVERLAPPED {
        // SAFETY: OVERLAPPED is plain data; all zero is a valid value.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.Anonymous.Anonymous.Offset = OFFSET;
        overlapped
    }

    pub fn try_lock(file: &File) -> std::io::Result<bool> {
        let mut overlapped = at_offset();
        // SAFETY: the handle is open for the call; `overlapped` lives through it. The file is
        // not opened for overlapped I/O, so the call ends before it returns.
        let ok = unsafe {
            LockFileEx(
                file.as_raw_handle() as _,
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &mut overlapped,
            )
        };
        if ok != 0 {
            return Ok(true);
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
            Ok(false)
        } else {
            Err(error)
        }
    }

    pub fn unlock(file: &File) {
        let mut overlapped = at_offset();
        // SAFETY: as above.
        unsafe {
            UnlockFileEx(file.as_raw_handle() as _, 0, 1, 0, &mut overlapped);
        }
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
    holder.insert("since".into(), crate::time::iso_now_seconds().into());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_name_keeps_printable_characters_only() {
        // Review finding 36: what Python's `isprintable` drops (a bidi override, a zero width
        // space, a line separator, a no-break space, a bell).
        let name = "zy\u{202E}gpj.exe \u{200B}\u{2028}x\u{00A0}y\u{7} 1.0";
        let kept: String = name.chars().filter(|&c| printable(c)).collect();
        assert_eq!(kept, "zygpj.exe xy 1.0");
        assert!("名前 é ✓".chars().all(printable));
    }

    #[test]
    fn two_spellings_of_one_file_are_one_lock_in_this_process() {
        // Review finding 38 (a): Python keys the registry by `normcase(abspath(...))`.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.jsonl");
        let name = dir.path().file_name().unwrap();
        let other = dir.path().join("..").join(name).join(".").join("x.jsonl");
        let first = try_hold(&file).unwrap();
        let second = try_hold(&other).expect("re-entrant, not refused by itself");
        drop(second);
        drop(first);
    }

    #[test]
    fn the_lock_path_and_the_key_fold_two_spellings_alike() {
        // Review finding 40: the key folded `..` and the lock path did not.
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("x.jsonl");
        let other = dir.path().join("sub").join("..").join(".").join("x.jsonl");
        assert_eq!(lock_path(&other), lock_path(&plain));
        assert_eq!(registry_key(&other), registry_key(&plain));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_reached_through_a_link_and_dots_locks_the_lock_file_of_its_key() {
        // Review finding 40: `D/link/../x.jsonl` (the OS goes to `D/real/x.jsonl`) and
        // `D/x.jsonl` are one key. The entry of that key must lock `D/.locks/x.jsonl.lock`,
        // or a second process takes `D/x.jsonl` while this one holds it.
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real").join("sub");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join("link")).unwrap();
        let through_link = dir.path().join("link").join("..").join("x.jsonl");
        let plain = dir.path().join("x.jsonl");
        let first = try_hold(&through_link).unwrap();
        let second = try_hold(&plain).unwrap();
        let locked = match File::open(lock_path(&plain)) {
            Ok(other_handle) => !os_lock::try_lock(&other_handle).unwrap(),
            Err(_) => false,
        };
        assert!(locked, "the lock file of {} is locked", plain.display());
        drop(second);
        drop(first);
    }

    #[test]
    fn the_holder_text_follows_the_client_name_and_leaves_no_old_tail() {
        // Review finding 41 (2, 3): `set_client` keeps printable characters only, and a
        // shorter holder text replaces a longer one whole.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("z.jsonl");
        set_client(Some("long\u{202E}-client-name 1.0"));
        drop(try_hold(&file).unwrap());
        let holder = read_holder(&file).expect("the holder text");
        assert_eq!(holder["client"], "long-client-name 1.0");
        set_client(Some("b"));
        drop(try_hold(&file).unwrap());
        set_client(None);
        let holder = read_holder(&file).expect("whole JSON, with no old tail");
        assert_eq!(holder["client"], "b");
    }

    #[test]
    fn the_holder_text_stays_readable_while_the_lock_is_held() {
        // Review finding 30: on Windows a lock on the whole file hid the text from a reader.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("y.jsonl");
        let held = try_hold(&file).unwrap();
        let holder = read_holder(&file).expect("the holder text can be read");
        assert_eq!(holder["pid"], std::process::id());
        drop(held);
    }
}
