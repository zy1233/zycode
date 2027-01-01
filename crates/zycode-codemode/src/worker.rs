//! The process that holds the JavaScript world.
//!
//! The program starts itself again with a hidden argument ([`run_if_worker`] in its `main`), so
//! there is no second file to ship. The two processes talk in JSON lines ([`crate::protocol`])
//! over stdin and stdout.
//!
//! Each script has a process of its own, for three reasons: the end of a process stops a script
//! also in a long native call of QuickJS, a crash of QuickJS does not end the agent, and nothing
//! stays from one script to the next.
//!
//! The process gets no environment (so no API keys), cannot start programs, and can write no
//! file. It can still do what its rights allow if somebody breaks out of QuickJS: these limits
//! are for errors, not for attackers.

use std::io::{BufRead as _, Write as _};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use futures::StreamExt as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_util::codec::{FramedRead, LinesCodec};
use zycode_core::panic_scope;

use crate::protocol::{FailureKind, FromVm, ToVm};
use crate::vm;

/// The hidden argument. The version follows it: a program that was updated on disk while the
/// agent ran must not speak another protocol.
const WORKER_ARG: &str = "__codemode-worker";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// More than the JavaScript stack ([`crate::protocol::VmLimits::stack_bytes`]), because the
/// engine's own C code and the Rust functions need some as well.
const THREAD_STACK_BYTES: usize = 8 << 20;
/// The longest line that the agent reads from a worker: a picture, or the text of a large file.
const MAX_LINE_BYTES: usize = 64 << 20;
/// How much of the worker's stderr goes into an error.
const MAX_STDERR_BYTES: u64 = 4 << 10;
/// How long a worker that closed its stdout may take to end.
const EXIT_WAIT: Duration = Duration::from_secs(2);

// --- the side of the worker -----------------------------------------------------------------

/// Call it first in `main` of a program that runs scripts. In a worker it does not return.
pub fn run_if_worker() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != WORKER_ARG) {
        return;
    }
    if args.next().is_none_or(|version| version != VERSION) {
        write_message(&FromVm::Failed {
            kind: FailureKind::Engine,
            message: "the program was updated while it ran: start it again".into(),
            line: None,
        });
        std::process::exit(0);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (inbox, from_agent) = std::sync::mpsc::channel();
    let world = std::thread::Builder::new()
        .name("codemode".into())
        .stack_size(THREAD_STACK_BYTES)
        .spawn(move || {
            vm::serve(&from_agent, &stop, |message| write_message(&message));
            std::process::exit(0);
        });
    if let Err(error) = world {
        eprintln!("no thread for the script: {error}");
        std::process::exit(1);
    }
    // After the thread: on Linux the limit of the processes counts threads too.
    confine();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match serde_json::from_str::<ToVm>(&line) {
            Ok(message) => {
                if inbox.send(message).is_err() {
                    break;
                }
            }
            Err(error) => {
                eprintln!("a message that is not valid: {error}");
                std::process::exit(1);
            }
        }
    }
    // The agent is gone. The script may be in a native call, so this does not ask it to end.
    std::process::exit(0);
}

/// One line on stdout. When the agent is gone, the process ends.
fn write_message(message: &FromVm) {
    let mut line = match serde_json::to_vec(message) {
        Ok(line) => line,
        Err(error) => {
            eprintln!("a message cannot be written: {error}");
            std::process::exit(1);
        }
    };
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    if out.write_all(&line).and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

/// Take from this process what a script never needs. A limit that the system refuses is no
/// error: the script runs without it.
#[cfg(unix)]
fn confine() {
    let limit = |what, most: libc::rlim_t| {
        let limit = libc::rlimit {
            rlim_cur: most,
            rlim_max: most,
        };
        // SAFETY: `limit` lives during the call, and the call only reads it.
        unsafe { libc::setrlimit(what, &limit) };
    };
    // No core file, no written file (pipes are not files), no new process.
    limit(libc::RLIMIT_CORE, 0);
    limit(libc::RLIMIT_FSIZE, 0);
    limit(libc::RLIMIT_NPROC, 0);
    #[cfg(target_os = "linux")]
    // SAFETY: a call with plain numbers.
    unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
    }
}

/// On Windows the agent puts the worker in a Job Object ([`job`]).
#[cfg(not(unix))]
fn confine() {}

// --- the side of the agent ------------------------------------------------------------------

/// How to start a worker.
#[derive(Debug, Clone)]
pub struct Worker {
    program: PathBuf,
}

/// A running world. Its drop ends the process.
pub(crate) struct World {
    pub inbox: UnboundedSender<ToVm>,
    /// Ends after [`FromVm::Done`] or [`FromVm::Failed`]. There is always one of them.
    pub outbox: UnboundedReceiver<FromVm>,
    _talk: AbortOnDrop,
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        // Drops the `Child`, which kills the process (`kill_on_drop`).
        self.0.abort();
    }
}

impl Worker {
    /// The program that runs now. Its `main` must call [`run_if_worker`].
    pub fn this_program() -> std::io::Result<Self> {
        // On Linux this is the running program also after an update replaced its file.
        #[cfg(target_os = "linux")]
        let program = PathBuf::from("/proc/self/exe");
        #[cfg(not(target_os = "linux"))]
        let program = std::env::current_exe()?;
        Ok(Self { program })
    }

    /// Another program whose `main` calls [`run_if_worker`].
    pub fn program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    pub(crate) fn start(&self) -> std::io::Result<World> {
        let mut command = Command::new(&self.program);
        command
            .arg(WORKER_ARG)
            .arg(VERSION)
            .env_clear()
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            /// `CREATE_NO_WINDOW`
            const NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(NO_WINDOW);
            // Some DLLs of Windows do not load without it.
            if let Some(root) = zycode_core::env::var_os("SystemRoot") {
                command.env("SystemRoot", root);
            }
        }
        let child = command.spawn()?;
        #[cfg(windows)]
        let job = child.raw_handle().and_then(job::Job::assign);
        let (inbox, to_send) = unbounded_channel();
        let (received, outbox) = unbounded_channel();
        let talk = panic_scope::spawn(async move {
            #[cfg(windows)]
            let _job = job;
            talk(child, to_send, received).await;
        });
        Ok(World {
            inbox,
            outbox,
            _talk: AbortOnDrop(talk),
        })
    }
}

/// Carry the messages until the script ends. The last message is always an end.
async fn talk(
    mut child: Child,
    mut to_send: UnboundedReceiver<ToVm>,
    received: UnboundedSender<FromVm>,
) {
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return;
    };
    let write = async {
        while let Some(message) = to_send.recv().await {
            let Ok(mut line) = serde_json::to_vec(&message) else {
                continue;
            };
            line.push(b'\n');
            // A worker that ended says so on the other side.
            if stdin.write_all(&line).await.is_err() {
                break;
            }
        }
        std::future::pending::<()>().await;
    };
    let read = async {
        let mut lines = FramedRead::new(stdout, LinesCodec::new_with_max_length(MAX_LINE_BYTES));
        while let Some(line) = lines.next().await {
            let message = line
                .map_err(|error| error.to_string())
                .and_then(|line| serde_json::from_str(&line).map_err(|error| error.to_string()));
            match message {
                Ok(message) => {
                    let end = matches!(message, FromVm::Done { .. } | FromVm::Failed { .. });
                    let _ = received.send(message);
                    if end {
                        return None;
                    }
                }
                Err(error) => return Some(format!("the worker sent no valid message: {error}")),
            }
        }
        Some(String::new())
    };
    // A task of its own, so that it can end after the process did. It ends with the pipe.
    let errors = panic_scope::spawn(async move {
        let mut stderr = stderr;
        let mut first = Vec::new();
        let _ = (&mut stderr)
            .take(MAX_STDERR_BYTES)
            .read_to_end(&mut first)
            .await;
        // Read on, so that the worker never waits for a full pipe.
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        String::from_utf8_lossy(&first).trim().to_string()
    });
    let broken = tokio::select! {
        broken = read => broken,
        () = write => None,
    };
    let Some(mut reason) = broken else { return };
    if reason.is_empty() {
        reason = match tokio::time::timeout(EXIT_WAIT, child.wait()).await {
            Ok(Ok(status)) => format!("the process of the script ended ({status})"),
            _ => "the process of the script closed its output".into(),
        };
    }
    let _ = child.start_kill();
    if let Ok(Ok(errors)) = tokio::time::timeout(EXIT_WAIT, errors).await
        && !errors.is_empty()
    {
        reason = format!("{reason}: {errors}");
    }
    let _ = received.send(FromVm::Failed {
        kind: FailureKind::Engine,
        message: reason,
        line: None,
    });
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::RawHandle;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    /// A Job Object for one worker: it can start no process, and it ends with this handle, so
    /// also when the agent ends.
    pub struct Job(HANDLE);

    // SAFETY: the handle is one of a kernel object; any thread may use and close it.
    unsafe impl Send for Job {}

    impl Job {
        /// `None` when Windows refuses: then `kill_on_drop` and the closed stdin end the worker.
        pub fn assign(process: RawHandle) -> Option<Self> {
            // SAFETY: the handle of the process is open, because the caller has the `Child`;
            // `info` lives during the call that reads it.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let job = Self(job);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags =
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
                info.BasicLimitInformation.ActiveProcessLimit = 1;
                let set = SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                (set != 0 && AssignProcessToJobObject(job.0, process as HANDLE) != 0).then_some(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is open and nothing uses it after this.
            unsafe { CloseHandle(self.0) };
        }
    }
}
