//! Finding programs and ending process trees, as `shutil.which` and `ProcessTreeKiller`
//! (`coding_tools/bash.py`) do.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// `CREATE_NO_WINDOW`: a console program started by the agent gets no window of its own.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The extensions that `PATHEXT` names, lowercase, with the dot. Python's default when it is
/// not set.
#[cfg(windows)]
fn path_extensions() -> Vec<String> {
    let raw = zycode_core::env::var("PATHEXT")
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD;.VBS;.JS;.WS;.MSC".into());
    raw.split(';')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The names to try for `program`: on Windows, the name itself when it already ends with an
/// extension of `PATHEXT`, then the name with each extension (`bash` → `bash.exe`); elsewhere
/// the name only.
fn candidates(program: &str) -> Vec<OsString> {
    #[cfg(windows)]
    {
        let exts = path_extensions();
        let lower = program.to_lowercase();
        let mut names = Vec::new();
        if exts.iter().any(|e| lower.ends_with(e.as_str())) {
            names.push(OsString::from(program));
        }
        for ext in &exts {
            names.push(OsString::from(format!("{program}{ext}")));
        }
        names
    }
    #[cfg(not(windows))]
    {
        vec![OsString::from(program)]
    }
}

/// A file that the current user can run: on Unix an execute bit, on Windows any file (the
/// extension already says what runs).
fn is_runnable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// The program as `shutil.which` finds it: a name with a folder in it is checked as it is;
/// otherwise each folder of `PATH`, in order, with the extensions of `PATHEXT` on Windows.
///
/// One difference: Python on Windows looks in the current folder first. `pi-rust` does not,
/// because that folder is usually the project, and a `bash.exe` or `rg.exe` that the project
/// supplies must not run before the project is trusted (Invariant 9).
pub fn which(program: &str) -> Option<PathBuf> {
    let path = zycode_core::env::var_os("PATH")
        .unwrap_or_else(|| OsString::from(if cfg!(windows) { "" } else { "/bin:/usr/bin" }));
    which_in(program, &path)
}

/// [`which`] with `path` in place of `PATH`.
pub fn which_in(program: &str, path: &OsStr) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let has_folder = program.contains('/') || (cfg!(windows) && program.contains('\\'));
    if has_folder {
        return candidates(program)
            .into_iter()
            .map(PathBuf::from)
            .find(|p| is_runnable(p));
    }
    let names = candidates(program);
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|p| is_runnable(p))
}

/// Ends a whole process tree; a kill switch only, never used on success: a background child
/// (`server &`) may outlive its command, as in pi.
///
/// On Unix the child must lead its own process group (`process_group(0)`), and the kill is a
/// `killpg`. On Windows the child goes into a new Job Object right after the spawn; every
/// process it starts is in the job too, so `TerminateJobObject` ends them all. `taskkill /T`
/// is not enough there: an MSYS shell (Git Bash) runs `exec` as a new process and exits, so
/// the tree under the first process id is empty. The job has no kill-on-close limit, so
/// dropping the killer only closes the handle. When the job cannot be made, the kill falls
/// back to `taskkill /F /T /PID`.
pub struct ProcessTreeKiller {
    pid: Option<u32>,
    #[cfg(windows)]
    job: Option<windows_job::Job>,
}

impl ProcessTreeKiller {
    /// Call it right after the spawn.
    pub fn new(child: &tokio::process::Child) -> Self {
        Self {
            pid: child.id(),
            #[cfg(windows)]
            job: child
                .raw_handle()
                .and_then(|h| windows_job::Job::assign(h, false)),
        }
    }

    /// As [`ProcessTreeKiller::new`], but on Windows the job also ends every process in it when
    /// its last handle closes (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), so the tree does not
    /// outlive this process. The MCP SDK puts a stdio server in such a job. Elsewhere it is the
    /// same as `new`.
    pub fn new_kill_on_close(child: &tokio::process::Child) -> Self {
        Self {
            pid: child.id(),
            #[cfg(windows)]
            job: child
                .raw_handle()
                .and_then(|h| windows_job::Job::assign(h, true)),
        }
    }

    /// After this, closing the job (Windows) no longer ends the processes still in it, as with
    /// a killer from [`ProcessTreeKiller::new`]. Call it when the tree's first process has
    /// exited and what it started in the background may stay. Elsewhere it does nothing.
    pub fn keep_on_close(&self) {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.keep_on_close();
        }
    }

    /// Whether the tree is in a Job Object (always false off Windows).
    pub fn has_job(&self) -> bool {
        #[cfg(windows)]
        {
            self.job.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub fn kill(&self) {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.terminate();
            return;
        }
        if let Some(pid) = self.pid {
            kill_process_tree(pid);
        }
    }
}

/// Kill a process and its children without a job (pi `killProcessTree`).
#[cfg(unix)]
pub fn kill_process_tree(pid: u32) {
    let pid = pid as libc::pid_t;
    // The child leads its own group, so its process group id is its pid.
    unsafe {
        if libc::killpg(pid, libc::SIGKILL) != 0 {
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

/// Kill a process and its children without a job (pi `killProcessTree`).
#[cfg(windows)]
pub fn kill_process_tree(pid: u32) {
    use std::os::windows::process::CommandExt as _;
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(not(any(unix, windows)))]
pub fn kill_process_tree(_pid: u32) {}

#[cfg(windows)]
mod windows_job {
    use std::os::windows::io::RawHandle;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    /// An unnamed Job Object; the handle is closed on drop.
    pub struct Job(HANDLE);

    // The handle is a kernel object handle: any thread may use and close it.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        /// A new job that holds `process`, or `None` when Windows refuses (`_try_assign_job`).
        /// With `kill_on_close`, closing the last handle of the job ends its processes.
        pub fn assign(process: RawHandle, kill_on_close: bool) -> Option<Self> {
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                if kill_on_close {
                    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                    let set = SetInformationJobObject(
                        job,
                        JobObjectExtendedLimitInformation,
                        &info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const _,
                        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    );
                    if set == 0 {
                        CloseHandle(job);
                        return None;
                    }
                }
                if AssignProcessToJobObject(job, process as HANDLE) == 0 {
                    CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }

        pub fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }

        /// Clear the job's limits, so closing its last handle no longer ends its processes.
        pub fn keep_on_close(&self) {
            unsafe {
                let info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                SetInformationJobObject(
                    self.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_finds_a_program_on_path_and_not_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        // A folder with the program's name comes first in PATH; it is skipped.
        let decoy = dir.path().join("decoy");
        std::fs::create_dir_all(decoy.join(if cfg!(windows) { "tool.exe" } else { "tool" }))
            .unwrap();
        let file = bin.join(if cfg!(windows) { "tool.exe" } else { "tool" });
        std::fs::write(&file, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let joined = std::env::join_paths([decoy, bin]).unwrap();
        let found = which_in("tool", &joined);
        assert_eq!(found.as_deref(), Some(file.as_path()));
        assert_eq!(which_in("missing-tool", &joined), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_without_an_execute_bit_is_not_a_program() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tool");
        std::fs::write(&file, b"").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_runnable(&file));
        assert_eq!(which(file.to_str().unwrap()), None);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(which(file.to_str().unwrap()), Some(file));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_killer_ends_the_process_group() {
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30 & sleep 30"]).process_group(0);
        let mut child = cmd.spawn().unwrap();
        let killer = ProcessTreeKiller::new(&child);
        assert!(!killer.has_job());
        killer.kill();
        let status = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status.code(), None, "ended by a signal");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_job_ends_the_child_and_what_it_started() {
        let mut cmd = tokio::process::Command::new("cmd");
        cmd.args(["/c", "ping -n 30 127.0.0.1 > nul"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd.spawn().unwrap();
        let killer = ProcessTreeKiller::new(&child);
        assert!(killer.has_job(), "Windows refused the Job Object");
        killer.kill();
        let status = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap();
        // `TerminateJobObject(job, 1)`.
        assert_eq!(status.code(), Some(1));
    }

    #[cfg(windows)]
    fn long_child() -> tokio::process::Child {
        let mut cmd = tokio::process::Command::new("cmd");
        cmd.args(["/c", "ping -n 30 127.0.0.1 > nul"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        cmd.spawn().unwrap()
    }

    /// A kill-on-close job ends its processes when its last handle closes, as when this
    /// process ends; after `keep_on_close` it does not (W4: the `bash` tool).
    #[cfg(windows)]
    #[tokio::test]
    async fn closing_a_kill_on_close_job_ends_the_tree_unless_it_is_kept() {
        let mut child = long_child();
        let killer = ProcessTreeKiller::new_kill_on_close(&child);
        assert!(killer.has_job(), "Windows refused the Job Object");
        drop(killer);
        // The child (a 30-second `ping`) ends well before the timeout. Windows ends the
        // processes of a closed job with status 0, so the status says nothing.
        tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
            .await
            .expect("closing the job ended the child")
            .unwrap();

        let mut child = long_child();
        let killer = ProcessTreeKiller::new_kill_on_close(&child);
        killer.keep_on_close();
        drop(killer);
        let waited = tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await;
        assert!(waited.is_err(), "the kept child ended: {waited:?}");
        child.kill().await.unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn pathext_names_come_from_the_extension_list() {
        let names = candidates("bash");
        assert!(names.contains(&OsString::from("bash.exe")), "{names:?}");
        assert!(!names.contains(&OsString::from("bash")));
        let names = candidates("rg.EXE");
        assert_eq!(names[0], OsString::from("rg.EXE"));
    }
}
