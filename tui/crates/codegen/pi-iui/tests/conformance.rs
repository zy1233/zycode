use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use pi_iui::{
    IUI_CATALOG_JSON, IuiStatus, Runtime, format_iui_error, format_iui_locale, format_iui_number,
    format_iui_to_fixed, js_math_round, parse, replace_iui_blocks_with_snapshots,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Suite {
    cases: Vec<Case>,
    errors: Vec<ErrorCase>,
    numbers: Vec<NumberCase>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    source: String,
    warnings: Vec<String>,
    snapshot: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    action: String,
    #[serde(default)]
    value: Option<Value>,
    snapshot: String,
}

#[derive(Deserialize)]
struct ErrorCase {
    name: String,
    source: String,
    code: String,
    line: usize,
}

#[derive(Deserialize)]
struct NumberCase {
    x: f64,
    text: String,
    round: String,
    #[serde(rename = "toFixed0")]
    to_fixed_0: String,
    #[serde(rename = "toFixed2")]
    to_fixed_2: String,
    #[serde(rename = "toLocaleString")]
    to_locale_string: String,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("..")
}

fn load_suite() -> Suite {
    let path = repo_root().join("tests/conformance/iui/iui-v1.json");
    let raw = fs::read_to_string(&path).expect("read iui-v1.json");
    serde_json::from_str(&raw).expect("parse iui-v1.json")
}

#[test]
fn catalog_matches_zycode_protocol_single_source() {
    let canonical =
        fs::read_to_string(repo_root().join("crates/zycode-protocol/data/iui-catalog-v1.json"))
            .expect("read canonical catalog");
    assert_eq!(
        IUI_CATALOG_JSON, canonical,
        "tui/crates/codegen/pi-iui/data/iui-catalog-v1.json drifted from crates/zycode-protocol/data/iui-catalog-v1.json"
    );
}

#[test]
fn numbers_match_conformance_rules() {
    let suite = load_suite();
    for nc in &suite.numbers {
        assert_eq!(format_iui_number(nc.x), nc.text, "text for x={}", nc.x);
        assert_eq!(
            format_iui_number(js_math_round(nc.x)),
            nc.round,
            "round for x={}",
            nc.x
        );
        assert_eq!(
            format_iui_to_fixed(nc.x, 0).as_deref(),
            Some(nc.to_fixed_0.as_str()),
            "toFixed(0) for x={}",
            nc.x
        );
        assert_eq!(
            format_iui_to_fixed(nc.x, 2).as_deref(),
            Some(nc.to_fixed_2.as_str()),
            "toFixed(2) for x={}",
            nc.x
        );
        assert_eq!(
            format_iui_locale(nc.x).as_deref(),
            Some(nc.to_locale_string.as_str()),
            "toLocaleString for x={}",
            nc.x
        );
    }
    assert_eq!(format_iui_number(f64::NAN), "n/a");
    assert_eq!(format_iui_number(f64::INFINITY), "n/a");
    assert_eq!(format_iui_number(-0.0), "0");
    assert_eq!(format_iui_to_fixed(-0.0, 2).as_deref(), Some("0.00"));
    assert_eq!(format_iui_to_fixed(f64::NAN, 2), None);
}

#[test]
fn cases_warnings_snapshots_and_steps_match() {
    let suite = load_suite();
    for case in &suite.cases {
        let mut rt = Runtime::new();
        let view = rt.update(&case.source, true);
        assert_eq!(
            view.error, None,
            "case '{}' failed unexpectedly: {:?}",
            case.name, view.error
        );
        assert_eq!(
            view.warnings, case.warnings,
            "warnings mismatch in case '{}'",
            case.name
        );
        assert_eq!(
            rt.snapshot(),
            case.snapshot,
            "initial snapshot mismatch in case '{}'",
            case.name
        );
        for (idx, step) in case.steps.iter().enumerate() {
            let v = rt.dispatch(&step.action, step.value.clone());
            assert_eq!(
                v.error, None,
                "case '{}' step {} error: {:?}",
                case.name, idx, v.error
            );
            assert_eq!(
                rt.snapshot(),
                step.snapshot,
                "case '{}' step {} snapshot mismatch",
                case.name,
                idx
            );
        }
    }
}

#[test]
fn errors_match_exact_code_and_line() {
    let suite = load_suite();
    for err_case in &suite.errors {
        let mut rt = Runtime::new();
        let view = rt.update(&err_case.source, true);
        assert_eq!(
            view.status,
            IuiStatus::Error,
            "error case '{}' did not error",
            err_case.name
        );
        let err = view.error.expect("error payload present");
        assert_eq!(
            err.code, err_case.code,
            "error code mismatch in '{}' (got message: {})",
            err_case.name, err.message
        );
        assert_eq!(
            err.line, err_case.line,
            "error line mismatch in '{}' (got message: {})",
            err_case.name, err.message
        );
        assert!(
            format_iui_error(&err).starts_with("This view cannot be drawn: "),
            "error format prefix mismatch"
        );
    }
}

#[test]
fn streaming_invariants_p1_p2_p3_hold_on_valid_errors_and_damaged_copies() {
    let suite = load_suite();

    for case in &suite.cases {
        let chars: Vec<usize> = case
            .source
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(case.source.len()))
            .collect();
        let mut stream_rt = Runtime::new();
        let mut seen_ids: HashMap<String, String> = HashMap::new();
        for (idx, &end) in chars.iter().enumerate() {
            let prefix = &case.source[..end];
            let closed = idx == chars.len() - 1;
            let view = stream_rt.update(prefix, closed);
            assert_eq!(
                view.error, None,
                "P1 failed on case '{}' at prefix len {}: {:?}",
                case.name, end, view.error
            );
            for (id, ty) in &view.node_identities {
                if let Some(prev_ty) = seen_ids.get(id) {
                    assert_eq!(
                        prev_ty, ty,
                        "P3 failed on case '{}' for id {}: {} -> {}",
                        case.name, id, prev_ty, ty
                    );
                } else {
                    seen_ids.insert(id.clone(), ty.clone());
                }
            }
        }
        assert_eq!(
            stream_rt.snapshot(),
            case.snapshot,
            "P1 final snapshot mismatch on case '{}'",
            case.name
        );
    }

    for err_case in &suite.errors {
        let chars: Vec<usize> = err_case
            .source
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(err_case.source.len()))
            .collect();
        let mut saw_error = false;
        for (idx, &end) in chars.iter().enumerate() {
            let closed = idx == chars.len() - 1;
            let view = parse(&err_case.source[..end], closed);
            if saw_error {
                assert_eq!(
                    view.status,
                    IuiStatus::Error,
                    "P2 failed on error case '{}' at len {}",
                    err_case.name,
                    end
                );
            }
            if view.status == IuiStatus::Error {
                saw_error = true;
            }
        }
        assert!(saw_error, "error case '{}' never errored", err_case.name);
    }

    // Damaged copies of valid cases must satisfy P2 without panicking.
    for case in &suite.cases {
        let src_chars: Vec<char> = case.source.chars().collect();
        let len = src_chars.len();
        let positions: Vec<usize> = [0, 3, len / 3, len / 2, len.saturating_sub(5)]
            .into_iter()
            .filter(|&p| p < len)
            .collect();
        for pos in positions {
            for mutation in 0..4 {
                let mut damaged = String::new();
                for (i, ch) in src_chars.iter().enumerate() {
                    if i == pos {
                        match mutation {
                            0 => {}
                            1 => damaged.push('}'),
                            2 => damaged.push('<'),
                            _ => damaged.push('"'),
                        }
                    }
                    if mutation != 0 || i != pos {
                        damaged.push(*ch);
                    }
                }
                let bounds: Vec<usize> = damaged
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain(std::iter::once(damaged.len()))
                    .collect();
                let stride = (bounds.len() / 60).max(1);
                let mut saw_error = false;
                let mut i = 0;
                while i < bounds.len() {
                    let end = bounds[i];
                    let closed = end == damaged.len();
                    let v = parse(&damaged[..end], closed);
                    if saw_error {
                        assert_eq!(
                            v.status,
                            IuiStatus::Error,
                            "P2 failed on damaged '{}' pos={} mut={} end={}",
                            case.name,
                            pos,
                            mutation,
                            end
                        );
                    }
                    if v.status == IuiStatus::Error {
                        saw_error = true;
                    }
                    i += stride;
                }
                if saw_error {
                    assert_eq!(parse(&damaged, true).status, IuiStatus::Error);
                }
            }
        }
    }
}

#[test]
fn parses_prompt_example_and_replaces_fences_with_snapshots() {
    let prompt =
        fs::read_to_string(repo_root().join("crates/zycode-protocol/data/iui-prompt-v1.txt"))
            .expect("read iui-prompt-v1.txt");
    let lines: Vec<&str> = prompt.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with("const [n, setN]"))
        .expect("example start");
    let end = lines
        .iter()
        .enumerate()
        .position(|(i, l)| i > start && l.trim() == "</Card>")
        .expect("example end");
    let example = lines[start..=end].join("\n");

    let mut rt = Runtime::new();
    let view = rt.update(&example, true);
    assert_eq!(view.error, None);
    assert!(view.warnings.is_empty());
    let snap = rt.snapshot();
    assert!(snap.contains("Dough: For any batch"));
    assert!(snap.contains("854 g"));

    let md = "Intro.\n\n```iui\n<Text>hi</Text>\n```\n\nOutro.";
    let replaced = replace_iui_blocks_with_snapshots(md, |ord| (ord == 0).then(|| "hi".into()));
    assert_eq!(replaced, "Intro.\n\nhi\n\nOutro.");
}

#[test]
fn runs_the_button_of_the_prompt_that_sets_two_values() {
    let prompt =
        fs::read_to_string(repo_root().join("crates/zycode-protocol/data/iui-prompt-v1.txt"))
            .expect("read iui-prompt-v1.txt");
    let handler = prompt
        .lines()
        .find_map(|l| l.strip_prefix("- One button can set more than one value: `"))
        .and_then(|l| l.strip_suffix("`."))
        .expect("the prompt shows a button that sets two values");
    let source = format!(
        "const [n, setN] = useState(1)\nconst [days, setDays] = useState(1)\n\
         <Col><Button label=\"Reset\" {handler} /><Text>{{n}}/{{days}}</Text></Col>"
    );

    let mut rt = Runtime::new();
    assert_eq!(rt.update(&source, true).error, None);
    rt.dispatch("0.0:onClick", None);
    assert_eq!(rt.snapshot(), "7/30");
}

#[test]
fn runs_the_count_of_the_prompt_that_is_rounded_up() {
    let prompt =
        fs::read_to_string(repo_root().join("crates/zycode-protocol/data/iui-prompt-v1.txt"))
            .expect("read iui-prompt-v1.txt");
    let count = prompt
        .lines()
        .find_map(|l| l.strip_prefix("- Round up a count that must be enough: `"))
        .and_then(|l| l.split_once('`'))
        .expect("the prompt shows a count that is rounded up")
        .0;
    let source = format!("const [n, setN] = useState(13)\n{count}\n<Text>{{boxes}}</Text>");

    let mut rt = Runtime::new();
    assert_eq!(rt.update(&source, true).error, None);
    assert_eq!(rt.snapshot(), "2");
}

/// The first missing prop in the order of the catalog, as the TypeScript core. (The shared test
/// file has only the code and the line of an error.)
#[test]
fn a_missing_prop_error_names_the_first_one_of_the_catalog() {
    for (source, message) in [
        (
            "<Slider step={1} />",
            "missing required prop \"label\" on <Slider>",
        ),
        (
            "<Slider label=\"n\" />",
            "missing required prop \"value\" on <Slider>",
        ),
        ("<Metric />", "missing required prop \"label\" on <Metric>"),
    ] {
        let view = parse(source, true);
        assert_eq!(view.error.expect("an error").message, message, "{source}");
    }
}
