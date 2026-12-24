//! The console window of the daemon on Windows.
#![cfg(windows)]

use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_INVALID_HANDLE, GetLastError};
use windows_sys::Win32::System::Console::{AttachConsole, FreeConsole};

/// What the task scheduler does for a program with text output: it gets its own window.
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
const LIMIT: Duration = Duration::from_secs(30);
/// The process that `probe` looks at.
const PROBE: &str = "ZYCODE_TEST_CONSOLE_OF";
const HAS_CONSOLE: i32 = 100;
const NO_CONSOLE: i32 = 101;

struct Running(Child);

impl Running {
    fn start(command: &mut Command) -> Self {
        let command = command.creation_flags(CREATE_NEW_CONSOLE);
        Self(command.stdin(Stdio::null()).spawn().expect("start"))
    }

    /// Another process looks, because it must leave its own console and gets other standard
    /// handles: a message of this process would be lost.
    fn has_console(&self) -> bool {
        let mut other = Command::new(std::env::current_exe().expect("this program"));
        other.args(["--exact", "probe", "--ignored"]);
        other.env(PROBE, self.0.id().to_string());
        let output = other.output().expect("the other process");
        match output.status.code() {
            Some(HAS_CONSOLE) => true,
            Some(NO_CONSOLE) => false,
            _ => panic!("cannot look at the console: {output:?}"),
        }
    }
}

#[test]
#[ignore = "a part of the other test, in its own process"]
fn probe() {
    let Ok(process) = std::env::var(PROBE) else {
        return;
    };
    let process = process.parse().expect("a process id");
    // SAFETY: the functions take no pointer.
    let code = unsafe {
        FreeConsole();
        if AttachConsole(process) != 0 {
            HAS_CONSOLE
        } else {
            match GetLastError() {
                ERROR_INVALID_HANDLE => NO_CONSOLE,
                error => i32::try_from(error).unwrap_or(-1),
            }
        }
    };
    std::process::exit(code);
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(what: &str, is: impl Fn() -> bool) {
    let start = Instant::now();
    while !is() {
        assert!(start.elapsed() < LIMIT, "not in {LIMIT:?}: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `zycode daemon install-service` makes a task that runs the daemon at each login. A window would
/// stay open all the time, and the daemon would stop when the user closes it.
#[test]
fn the_daemon_closes_a_window_that_only_it_uses() {
    let other = Running::start(Command::new("ping").args(["-n", "120", "127.0.0.1"]));
    wait_for("the console of another program", || other.has_console());

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_zycode-daemon"));
    let daemon = Running::start(daemon.arg("--home").arg(&home).arg("--mock-engine"));
    let ready = home.join("daemon").join("daemon.json");
    wait_for("the daemon starts", || ready.is_file());

    assert!(!daemon.has_console(), "the daemon still has its window");
}
