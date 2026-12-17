//! No `lock().unwrap()` or `lock().expect(..)` in the crates that run in `zypi`'s process.
//!
//! `zypi` runs pi-rust in its own process with `panic = "unwind"`, and the agent catches a panic
//! of one call or one turn (`zycode_core::panic_scope`). A `std::sync::Mutex` that a thread held
//! when it panicked is poisoned, and `lock().unwrap()` then panics on every later call: one caught
//! panic would fail every later call of every session until `zypi` restarts. Use
//! `zycode_core::sync::LockExt::lock_ignore_poison` (or `unwrap_or_else(PoisonError::into_inner)`
//! in a crate without `zycode-core`).

use std::path::{Path, PathBuf};

/// The crates that `zypi` links for pi-rust in its process (`zycode-pi` and what it uses).
const CRATES: &[&str] = &[
    "zycode-acp",
    "zycode-core",
    "zycode-harness",
    "zycode-llm",
    "zycode-mcp",
    "zycode-protocol",
    "zycode-safety",
    "zycode-session",
    "zycode-tools",
    "zycode-web",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_lock_of_the_agent_panics_when_it_is_poisoned() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let pattern = regex::Regex::new(r"\.lock\(\)\s*\.\s*(?:unwrap|expect)\(").unwrap();
    let mut found = Vec::new();
    for name in CRATES {
        let mut files = Vec::new();
        rust_files(&workspace.join(name).join("src"), &mut files);
        assert!(!files.is_empty(), "{name} has no source files");
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for m in pattern.find_iter(&text) {
                let line = text[..m.start()].lines().count();
                found.push(format!("{}:{line}", file.display()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "a poisoned lock panics here; use `lock_ignore_poison` (zycode_core::sync::LockExt):\n{}",
        found.join("\n")
    );
}
