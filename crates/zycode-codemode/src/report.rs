//! The text that the model gets after a run.

use crate::protocol::FailureKind;
use crate::run::{CallRecord, CallStatus, Ending, Outcome};

/// What the model gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub text: String,
    /// The script did not come to its end.
    pub failed: bool,
}

/// The most calls that a report names.
const MAX_LISTED_CALLS: usize = 40;
/// The most characters of the arguments and of the error of a call in the list.
const MAX_ARGS_CHARS: usize = 120;
const MAX_ERROR_CHARS: usize = 300;

/// What the report has to know of the run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// The time that the script had, in seconds.
    pub wall_seconds: f64,
    /// The most time that the model can ask for.
    pub max_wall_seconds: f64,
    /// The most that the model gets of what the script gave. The notes around it are short and
    /// do not count.
    pub max_output_bytes: usize,
}

/// The report of `outcome`.
pub fn report(outcome: &Outcome, options: &Options) -> Report {
    let mut parts: Vec<String> = Vec::new();
    let failed = !matches!(outcome.ending, Ending::Returned(_));
    match &outcome.ending {
        Ending::Returned(_) => {}
        Ending::Failed {
            kind,
            message,
            line,
        } => parts.push(failure(*kind, message, *line)),
        Ending::TimedOut => {
            let (had, most) = (options.wall_seconds, options.max_wall_seconds);
            let more = if had < most {
                format!(", or give a larger timeout_ms (at most {})", most * 1000.0)
            } else {
                String::new()
            };
            parts.push(format!(
                "The script was stopped: it ran for more than {had} s. Do less in one script{more}."
            ));
        }
        Ending::Cancelled => parts.push("The script was stopped by the user.".into()),
    }
    if failed {
        parts.extend(what_ran(&outcome.calls));
    }
    let output = output(outcome);
    if output.is_empty() {
        if !failed && outcome.images.is_empty() {
            parts.push(
                "The script ended and gave no output. Use `return` or text() for what you want to see."
                    .into(),
            );
        }
    } else {
        if failed {
            parts.push("The output before that:".into());
        }
        parts.push(shorten(&output, options.max_output_bytes));
    }
    if !failed {
        parts.extend(left_behind(&outcome.calls));
    }
    Report {
        text: parts.join("\n\n"),
        failed,
    }
}

fn output(outcome: &Outcome) -> String {
    let mut lines: Vec<&str> = outcome.texts.iter().map(String::as_str).collect();
    if let Ending::Returned(Some(value)) = &outcome.ending {
        lines.push(value);
    }
    let mut output = lines.join("\n");
    if !outcome.logs.is_empty() {
        if !output.is_empty() {
            output.push_str("\n\nconsole:\n");
        }
        output.push_str(&outcome.logs.join("\n"));
    }
    output
}

fn failure(kind: FailureKind, message: &str, line: Option<u32>) -> String {
    let at = line
        .map(|line| format!(" at line {line}"))
        .unwrap_or_default();
    let advice = match kind {
        FailureKind::Syntax => {
            " The code is the body of an async function, in plain JavaScript: no TypeScript types, no Python, no import."
        }
        FailureKind::Thrown => missing_global(message),
        FailureKind::Compute => " Let a tool do the work, for example a program with bash.",
        FailureKind::Memory => " Read and keep less at a time.",
        FailureKind::Stuck | FailureKind::Engine => "",
    };
    let message = message.trim_end_matches('.');
    match kind {
        FailureKind::Engine => format!("The script could not run on: {message}."),
        _ => format!("The script failed{at}: {message}.{advice}"),
    }
}

/// Advice for a script that wants the world of Node.js or of a browser.
fn missing_global(message: &str) -> &'static str {
    let name = message
        .strip_prefix("ReferenceError: ")
        .and_then(|rest| rest.strip_suffix(" is not defined"))
        .map(|name| name.trim_matches(['\'', '"']));
    match name {
        Some(
            "require" | "process" | "fs" | "path" | "Buffer" | "fetch" | "setTimeout"
            | "setInterval" | "URL" | "module" | "Deno" | "Bun" | "window" | "document",
        ) => {
            " This is not Node.js or a browser: a script has only the language and the tools. Use a tool, for example bash."
        }
        _ => "",
    }
}

/// After a failure: which calls ran, so that the next script does not do them again.
fn what_ran(calls: &[CallRecord]) -> Option<String> {
    let listed: Vec<String> = calls
        .iter()
        .filter(|record| record.status != CallStatus::NotStarted)
        .map(|record| {
            let end = match &record.status {
                CallStatus::Done => "done".into(),
                CallStatus::Failed(error) => format!("failed: {}", clip(error, MAX_ERROR_CHARS)),
                _ => "stopped, it may have done a part".to_string(),
            };
            format!(
                "{}. {} {}: {end}",
                record.call.seq,
                record.call.tool,
                clip(&record.call.args.to_string(), MAX_ARGS_CHARS)
            )
        })
        .collect();
    if listed.is_empty() {
        return Some("No tool call ran.".into());
    }
    let more = listed.len().saturating_sub(MAX_LISTED_CALLS);
    let mut text = String::from("What these calls did stays done:\n");
    // The last ones: the error is near them.
    if more > 0 {
        text.push_str(&format!("({more} earlier calls are not shown)\n"));
    }
    text.push_str(&listed[more..].join("\n"));
    Some(text)
}

/// After a good end: calls that nobody waited for.
fn left_behind(calls: &[CallRecord]) -> Option<String> {
    let names: Vec<String> = calls
        .iter()
        .filter_map(|record| {
            let what = match record.status {
                CallStatus::Stopped => "stopped",
                CallStatus::NotStarted => "not started",
                _ => return None,
            };
            Some(format!(
                "{}. {} ({what})",
                record.call.seq, record.call.tool
            ))
        })
        .take(MAX_LISTED_CALLS)
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "The script ended before these calls did. Write `await` before each call and before each of your async functions:\n{}",
            names.join("\n")
        )
    })
}

/// One line of at most `most` characters.
fn clip(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

/// `text` in at most `most` bytes: its begin and its end, and a note between them.
fn shorten(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.into();
    }
    let head = text.floor_char_boundary(most * 2 / 3);
    let tail = text.ceil_char_boundary(text.len() - (most - head));
    format!(
        "{}\n[... {} bytes left out here. Return only what you need, or write it to a file. ...]\n{}",
        &text[..head],
        tail - head,
        &text[tail..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::ToolCall;
    use proptest::prelude::*;
    use serde_json::json;

    const OPTIONS: Options = Options {
        wall_seconds: 60.0,
        max_wall_seconds: 120.0,
        max_output_bytes: 1000,
    };

    fn call(seq: u64, tool: &str, status: CallStatus) -> CallRecord {
        CallRecord {
            call: ToolCall {
                seq,
                tool: tool.into(),
                args: json!({"path": "a"}),
            },
            status,
        }
    }

    fn outcome(ending: Ending) -> Outcome {
        Outcome {
            ending,
            texts: vec![],
            images: vec![],
            logs: vec![],
            calls: vec![],
        }
    }

    #[test]
    fn a_good_run_gives_only_its_output() {
        let mut good = outcome(Ending::Returned(Some("42".into())));
        good.calls = vec![call(1, "read", CallStatus::Done)];
        assert_eq!(report(&good, &OPTIONS).text, "42");
        good.texts = vec!["a".into(), "b".into()];
        good.logs = vec!["seen".into()];
        assert_eq!(report(&good, &OPTIONS).text, "a\nb\n42\n\nconsole:\nseen");
    }

    #[test]
    fn a_run_without_output_says_how_to_give_some() {
        let report = report(&outcome(Ending::Returned(None)), &OPTIONS);
        assert!(!report.failed && report.text.contains("`return`"));
    }

    #[test]
    fn a_failure_names_the_line_the_calls_that_ran_and_the_output() {
        let mut bad = outcome(Ending::Failed {
            kind: FailureKind::Thrown,
            message: "TypeError: x is not a function".into(),
            line: Some(3),
        });
        bad.texts = vec!["first".into()];
        bad.calls = vec![
            call(1, "edit", CallStatus::Done),
            call(2, "bash", CallStatus::Failed("no\nsuch file".into())),
            call(3, "write", CallStatus::Stopped),
            call(4, "write", CallStatus::NotStarted),
        ];
        let report = report(&bad, &OPTIONS);
        assert!(report.failed);
        assert_eq!(
            report.text,
            "The script failed at line 3: TypeError: x is not a function.\n\n\
             What these calls did stays done:\n\
             1. edit {\"path\":\"a\"}: done\n\
             2. bash {\"path\":\"a\"}: failed: no such file\n\
             3. write {\"path\":\"a\"}: stopped, it may have done a part\n\n\
             The output before that:\n\nfirst"
        );
    }

    #[test]
    fn a_call_that_nobody_awaited_is_named() {
        let mut good = outcome(Ending::Returned(Some("ok".into())));
        good.calls = vec![
            call(1, "bash", CallStatus::Stopped),
            call(2, "edit", CallStatus::NotStarted),
        ];
        let report = report(&good, &OPTIONS);
        assert!(!report.failed);
        assert!(
            report
                .text
                .contains("1. bash (stopped)\n2. edit (not started)")
        );
    }

    #[test]
    fn a_script_that_took_too_long_hears_how_much_more_it_can_have() {
        let late = outcome(Ending::TimedOut);
        let text = report(&late, &OPTIONS).text;
        assert!(
            text.contains("more than 60 s") && text.contains("at most 120000"),
            "{text}"
        );
        let at_the_most = Options {
            wall_seconds: 120.0,
            ..OPTIONS
        };
        assert!(!report(&late, &at_the_most).text.contains("timeout_ms"));
    }

    #[test]
    fn a_script_for_node_gets_advice() {
        let text = failure(
            FailureKind::Thrown,
            "ReferenceError: require is not defined",
            None,
        );
        assert!(text.contains("not Node.js"), "{text}");
        assert!(
            !failure(
                FailureKind::Thrown,
                "ReferenceError: abc is not defined",
                None
            )
            .contains("Node")
        );
    }

    proptest! {
        #[test]
        fn a_short_text_stays_and_a_long_one_keeps_its_begin_and_end(text in "\\PC{0,400}", most in 8usize..200) {
            let short = shorten(&text, most);
            if text.len() <= most {
                prop_assert_eq!(short, text);
            } else {
                let (head, rest) = short.split_once("\n[... ").unwrap();
                let tail = rest.split_once("...]\n").unwrap().1;
                prop_assert!(text.starts_with(head) && text.ends_with(tail));
                prop_assert!(head.len() + tail.len() <= most);
            }
        }
    }
}
