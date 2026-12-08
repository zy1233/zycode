//! The Rust rules give the answers of `pi-python`'s rules: every row of
//! `tests/conformance/auto_mode/rules_parity.json` (made by `scripts/auto_rules_parity.py`) and
//! every vector of `tests/conformance/auto_mode/floor_vectors.json`.
//!
//! The file system is a fake (as in `scripts/auto_eval.py`) and the path rules are POSIX, so the
//! answers do not depend on the host.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use zycode_safety::pyglob::fnmatchcase;
use zycode_safety::{
    AutoContext, By, Flavor, FsProbe, Outcome, ToolCall, decide, may_hold_comment,
};

fn conformance(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/auto_mode")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("conformance JSON")
}

fn norm(path: &str) -> String {
    let f = Flavor::Posix;
    f.normpath(&f.join2("/", path))
}

/// The fake file system of `scripts/auto_eval.py`.
struct FakeFs {
    existing: HashSet<String>,
    links: Vec<(String, String)>,
    git: bool,
}

impl FakeFs {
    fn from_spec(spec: &Value) -> Self {
        let existing = spec["existing"]
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).map(norm).collect())
            .unwrap_or_default();
        let links = spec["links"]
            .as_object()
            .map(|map| {
                map.iter()
                    .map(|(k, v)| (norm(k), norm(v.as_str().unwrap_or_default())))
                    .collect()
            })
            .unwrap_or_default();
        FakeFs {
            existing,
            links,
            git: spec["git"].as_bool().unwrap_or(true),
        }
    }
}

impl FsProbe for FakeFs {
    fn realpath(&self, path: &str) -> String {
        let mut current = norm(path);
        for (source, target) in &self.links {
            if current == *source || current.starts_with(&format!("{source}/")) {
                current = norm(&format!("{target}{}", &current[source.len()..]));
            }
        }
        current
    }

    fn lexists(&self, path: &str) -> bool {
        let current = norm(path);
        self.existing.contains(&current) || self.links.iter().any(|(source, _)| *source == current)
    }

    fn in_git_worktree(&self, _path: &str) -> bool {
        self.git
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn context(spec: &Value) -> AutoContext {
    let text = |key: &str| spec[key].as_str().unwrap_or_default().to_string();
    AutoContext {
        cwd: text("cwd"),
        home_dir: text("home_dir"),
        pi_home: text("pi_home"),
        project_trusted: spec["project_trusted"].as_bool().unwrap_or(false),
        extra_roots: strings(&spec["extra_roots"]),
        protected_paths: strings(&spec["protected_paths"]),
        protected_globs: strings(&spec["protected_globs"]),
        origin_cwd: spec["origin_cwd"].as_str().map(str::to_string),
        fs: Arc::new(FakeFs::from_spec(&spec["fs"])),
        shell_mounts: spec["shell_mounts"]
            .as_array()
            .map(|pairs| {
                pairs
                    .iter()
                    .map(|pair| {
                        let item = |i: usize| pair[i].as_str().unwrap_or_default().to_string();
                        (item(0), item(1))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        flavor: Flavor::Posix,
    }
}

#[test]
fn the_rules_answer_as_pi_python_does() {
    let data = conformance("rules_parity.json");
    let specs = data["contexts"].as_object().expect("contexts");
    let contexts: HashMap<&str, AutoContext> = specs
        .iter()
        .map(|(name, spec)| (name.as_str(), context(spec)))
        .collect();
    let rows = data["rules"].as_array().expect("rules");
    let mut wrong: Vec<String> = Vec::new();
    for row in rows {
        let ctx = &contexts[row[0].as_str().expect("context name")];
        let call = ToolCall {
            name: row[1].as_str().expect("tool").to_string(),
            input: row[2].clone(),
            annotations: if row[3].is_null() {
                None
            } else {
                Some(row[3].clone())
            },
            builtin: row[4].as_bool().expect("builtin"),
        };
        let got = decide(&call, ctx);
        let got = [
            got.outcome.as_str(),
            got.by.as_str(),
            got.reason.as_str(),
            &got.rule_id,
        ];
        let want: Vec<&str> = (5..9)
            .map(|i| row[i].as_str().unwrap_or_default())
            .collect();
        if got[..] != want[..] {
            wrong.push(format!(
                "{} {} {}: want {want:?}, got {got:?}",
                row[0], row[1], row[2]
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} calls differ:\n{}",
        wrong.len(),
        rows.len(),
        wrong
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn the_comment_test_answers_as_pi_python_does() {
    let data = conformance("rules_parity.json");
    let mut wrong = Vec::new();
    for row in data["comments"].as_array().expect("comments") {
        let text = row[0].as_str().expect("text");
        if may_hold_comment(text) != row[1].as_bool().expect("answer") {
            wrong.push(format!("{text:?}"));
        }
    }
    assert!(wrong.is_empty(), "may_hold_comment differs for {wrong:?}");
}

#[test]
fn globs_match_as_fnmatch_does() {
    let data = conformance("rules_parity.json");
    let mut wrong = Vec::new();
    for row in data["fnmatch"].as_array().expect("fnmatch") {
        let (name, pattern) = (row[0].as_str().unwrap(), row[1].as_str().unwrap());
        if fnmatchcase(name, pattern) != row[2].as_bool().unwrap() {
            wrong.push(format!("{name:?} {pattern:?}"));
        }
    }
    assert!(wrong.is_empty(), "fnmatchcase differs for {wrong:?}");
}

#[test]
fn paths_follow_posixpath_and_ntpath() {
    let data = conformance("rules_parity.json");
    let mut wrong = Vec::new();
    for (flavor, key) in [(Flavor::Posix, "posix"), (Flavor::Nt, "nt")] {
        for row in data["paths"][key].as_array().expect("path rows") {
            let func = row[0].as_str().unwrap();
            let args: Vec<&str> = row[1]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap())
                .collect();
            let got: Value = match func {
                "normpath" => flavor.normpath(args[0]).into(),
                "join" => flavor.join2(args[0], args[1]).into(),
                "split" => {
                    let (head, tail) = flavor.split(args[0]);
                    serde_json::json!([head, tail])
                }
                "isabs" => flavor.isabs(args[0]).into(),
                "splitroot" => {
                    let (drive, root, rest) = flavor.splitroot(args[0]);
                    serde_json::json!([drive, root, rest])
                }
                "normcase" => flavor.normcase(args[0]).into(),
                other => panic!("unknown function {other}"),
            };
            if got != row[2] {
                wrong.push(format!("{key}.{func}{args:?}: want {}, got {got}", row[2]));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_floor_vectors_hold() {
    let data = conformance("floor_vectors.json");
    let mut ctx = AutoContext::new("/home/dev/proj", "/home/dev", "/home/dev/.pi-python", true);
    ctx.protected_paths = vec!["/home/dev/proj/.git/config".into()];
    ctx.fs = Arc::new(FakeFs {
        existing: HashSet::new(),
        links: Vec::new(),
        git: true,
    });
    ctx.flavor = Flavor::Posix;
    for vector in data["vectors"].as_array().expect("vectors") {
        let call = ToolCall {
            name: vector["tool"].as_str().unwrap().to_string(),
            input: vector["input"].clone(),
            annotations: if vector["annotations"].is_null() {
                None
            } else {
                Some(vector["annotations"].clone())
            },
            builtin: vector["builtin"].as_bool().unwrap(),
        };
        let got = decide(&call, &ctx);
        let id = vector["id"].as_str().unwrap();
        assert_eq!(
            got.outcome.as_str(),
            vector["expected_outcome"].as_str().unwrap(),
            "{id}"
        );
        if vector["must_be_floor"].as_bool().unwrap() {
            assert_eq!((got.outcome, got.by), (Outcome::Ask, By::Floor), "{id}");
        }
    }
    // Invariant 9d: a relative folder in the context makes every call ask.
    let mut bad = ctx.clone();
    bad.cwd = "relative/path".into();
    let call = ToolCall {
        name: "write".into(),
        input: serde_json::json!({"path": "foo.txt", "content": "x"}),
        annotations: None,
        builtin: true,
    };
    assert_eq!(decide(&call, &bad).outcome, Outcome::Ask);
}

#[test]
fn the_tables_come_from_the_same_unicode_as_the_answers() {
    let data = conformance("rules_parity.json");
    assert_eq!(
        data["unicode"].as_str(),
        Some(zycode_safety::PYTHON_UNICODE_VERSION)
    );
}
