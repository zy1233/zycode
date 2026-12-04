//! Cross-language RM-7 home-directory conformance tests (Rust runner).
//!
//! Reads `tests/conformance/home-dir-vectors.json` — the same vector table executed by
//! Python (`pi_agent_core.home`) and TypeScript (`vscode/src/core/first-run.ts`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use pi_home::{ZYCODE_DIR_NAME, resolve_home_from};
use pretty_assertions::assert_eq;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct VectorFile {
    version: u32,
    vectors: Vec<HomeVector>,
}

#[derive(Debug, Deserialize)]
struct HomeVector {
    id: String,
    #[allow(dead_code)]
    description: String,
    r#override: Option<String>,
    env: BTreeMap<String, Option<String>>,
    existing_dirs: Vec<String>,
    existing_files: Vec<String>,
    expected_read: String,
    expected_write: String,
    expected_source: String,
    expected_dual_home_notice: bool,
}

fn vectors_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../tests/conformance/home-dir-vectors.json")
}

fn substitute(value: Option<&str>, abs_root: &Path) -> Option<OsString> {
    let raw = value?;
    if raw == "$ABS" {
        return Some(abs_root.as_os_str().to_os_string());
    }
    if let Some(rest) = raw.strip_prefix("$ABS/") {
        let mut p = abs_root.to_path_buf();
        for part in rest.split('/').filter(|s| !s.is_empty()) {
            p.push(part);
        }
        return Some(p.into_os_string());
    }
    Some(OsString::from(raw))
}

fn expected_path(spec: &str, user_home: &Path, abs_root: &Path) -> PathBuf {
    if spec == "$ABS" {
        return abs_root.to_path_buf();
    }
    if let Some(rest) = spec.strip_prefix("$ABS/") {
        let mut p = abs_root.to_path_buf();
        for part in rest.split('/').filter(|s| !s.is_empty()) {
            p.push(part);
        }
        return p;
    }
    if spec.is_empty() {
        return user_home.to_path_buf();
    }
    let mut p = user_home.to_path_buf();
    for part in spec.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

#[test]
fn rm7_home_dir_conformance_vectors() {
    let raw = std::fs::read_to_string(vectors_path()).expect("read home-dir-vectors.json");
    let file: VectorFile = serde_json::from_str(&raw).expect("parse home-dir-vectors.json");
    assert_eq!(file.version, 1);
    assert!(!file.vectors.is_empty());

    for vector in &file.vectors {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
        let user_home = root.join("user");
        let abs_root = root.join("abs");
        std::fs::create_dir_all(&user_home).unwrap();
        std::fs::create_dir_all(&abs_root).unwrap();

        for rel_dir in &vector.existing_dirs {
            let mut dir = user_home.clone();
            for part in rel_dir.split('/').filter(|s| !s.is_empty()) {
                dir.push(part);
            }
            std::fs::create_dir_all(&dir).unwrap();
        }
        for rel_file in &vector.existing_files {
            let mut file_path = user_home.clone();
            for part in rel_file.split('/').filter(|s| !s.is_empty()) {
                file_path.push(part);
            }
            if let Some(parent) = file_path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&file_path, "marker\n").unwrap();
        }

        let override_arg = substitute(vector.r#override.as_deref(), &abs_root);
        let zycode_env = substitute(
            vector.env.get("ZYCODE_HOME").and_then(|v| v.as_deref()),
            &abs_root,
        );
        let pi_env = substitute(
            vector.env.get("PI_HOME").and_then(|v| v.as_deref()),
            &abs_root,
        );

        let expected_read = expected_path(&vector.expected_read, &user_home, &abs_root);
        let expected_write = expected_path(&vector.expected_write, &user_home, &abs_root);
        assert_eq!(expected_read, expected_write, "vector {}", vector.id);

        let res = resolve_home_from(
            override_arg.as_deref(),
            zycode_env.as_deref(),
            pi_env.as_deref(),
            Some(&user_home),
        )
        .unwrap_or_else(|| panic!("vector {} resolved to None", vector.id));

        assert_eq!(res.read_path, expected_read, "read_path for {}", vector.id);
        assert_eq!(
            res.write_path, expected_write,
            "write_path for {}",
            vector.id
        );
        assert_eq!(
            res.source.as_str(),
            vector.expected_source,
            "source for {}",
            vector.id
        );
        assert_eq!(
            res.dual_home_notice, vector.expected_dual_home_notice,
            "dual_home_notice for {}",
            vector.id
        );

        // Sticky-fallback invariant: resolving never silently creates ~/.zycode.
        if !vector.existing_dirs.iter().any(|d| d == ZYCODE_DIR_NAME) {
            assert!(
                !user_home.join(ZYCODE_DIR_NAME).exists(),
                "vector {} unexpectedly created .zycode",
                vector.id
            );
        }
    }
}
