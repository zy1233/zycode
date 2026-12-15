//! RM-5 IO measurements of `pi-rust`, in process: JSONL v3 write and compaction slicing.
//!
//! `scripts/rm5_io_bench.py` makes the input (one session file) and runs this program and its
//! Python twin (`rm5_io_bench.py python-run`) 5 times each; it takes the medians. Both measure
//! the same steps of the same input:
//!
//! - `write_each_ms`: append the messages of the input, one by one, to a new session file with
//!   `Session::append_message` (each append holds the file, takes in what another process
//!   wrote, checks the file and appends one line).
//! - `write_turn_ms`: the same, inside one hold of the file, as a turn of the agent does.
//! - `slice_ms`: `branch()` and `prepare_compaction` (default settings) on the input, opened
//!   before the clock starts.
//! - `prompt_ms`: `build_compaction_prompt` of that preparation (reference only).
//!
//! Each step runs once untimed first. The output is one JSON object on stdout.
//!
//! ```text
//! cargo run --release -p zycode-pi-harness --example rm5_io -- <input.jsonl> <work folder>
//! ```

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zycode_core::Message;
use zycode_harness::Session;
use zycode_harness::compaction::{CompactionSettings, build_compaction_prompt, prepare_compaction};
use zycode_harness::session::new_header;
use zycode_harness::time::iso_now;

fn ms(elapsed: Duration) -> f64 {
    elapsed.as_secs_f64() * 1000.0
}

fn messages_of(input: &Path) -> Vec<Message> {
    let text = std::fs::read_to_string(input).expect("the input file");
    text.lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let entry: Value = serde_json::from_str(line).expect("a JSON line");
            (entry["type"] == "message").then(|| {
                serde_json::from_value(entry["message"].clone()).expect("a message of the input")
            })
        })
        .collect()
}

fn new_session(work: &Path, name: &str) -> Session {
    let id = uuid::Uuid::now_v7().to_string();
    let path: PathBuf = work.join(format!("{name}_{id}.jsonl"));
    let header = new_header(&id, &work.display().to_string(), &iso_now());
    Session::create(path, header, false).expect("a new session file")
}

/// Append every message; with `turn`, inside one hold of the file.
fn write(work: &Path, name: &str, messages: &[Message], turn: bool) -> f64 {
    let mut session = new_session(work, name);
    let start = Instant::now();
    let _held = turn.then(|| session.hold(Duration::from_secs(2)).expect("the file lock"));
    for message in messages {
        session.append_message(message).expect("an append");
    }
    ms(start.elapsed())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, work] = args.as_slice() else {
        eprintln!("usage: rm5_io <input.jsonl> <work folder>");
        std::process::exit(2);
    };
    let input = Path::new(input);
    let work = Path::new(work);
    std::fs::create_dir_all(work).expect("the work folder");
    let messages = messages_of(input);

    write(work, "warm-each", &messages, false);
    let write_each_ms = write(work, "each", &messages, false);
    write(work, "warm-turn", &messages, true);
    let write_turn_ms = write(work, "turn", &messages, true);

    let session = Session::open(input).expect("the input session");
    let settings = CompactionSettings::default();
    let slice = || {
        let branch = session.branch();
        prepare_compaction(&branch, &settings).expect("something to compact")
    };
    slice();
    let start = Instant::now();
    let preparation = slice();
    let slice_ms = ms(start.elapsed());

    build_compaction_prompt(&preparation, None);
    let start = Instant::now();
    let prompt = build_compaction_prompt(&preparation, None);
    let prompt_ms = ms(start.elapsed());

    let out = json!({
        "messages": messages.len(),
        "write_each_ms": write_each_ms,
        "write_turn_ms": write_turn_ms,
        "slice_ms": slice_ms,
        "prompt_ms": prompt_ms,
        "first_kept_entry_id": preparation.first_kept_entry_id,
        "summarized_messages": preparation.messages.len(),
        "kept_messages": preparation.kept_messages.len(),
        "tokens_before": preparation.tokens_before,
        "prompt_chars": prompt.chars().count(),
    });
    println!("{out}");
}
