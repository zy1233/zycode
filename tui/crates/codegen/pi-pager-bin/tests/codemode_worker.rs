//! `zypi` is its own worker for a script of pi-rust's `codemode`: with the hidden argument it
//! starts no TUI, and it ends by itself. The version is a wrong one, so the worker says why it
//! runs nothing; `crates/zycode-codemode` tests the scripts.

use std::process::{Command, Stdio};

#[test]
fn the_hidden_argument_starts_the_worker_and_not_the_tui() {
    let output = Command::new(env!("CARGO_BIN_EXE_zypi"))
        .args(["__codemode-worker", "0.0.0"])
        .stdin(Stdio::null())
        .output()
        .expect("zypi starts");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(
        text.contains(r#""t":"failed""#) && text.contains("updated while it ran"),
        "{text}"
    );
}
