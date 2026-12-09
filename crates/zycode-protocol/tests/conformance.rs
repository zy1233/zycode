//! Cross-language conformance tests for `zycode-protocol`:
//! - RM-7: `tests/conformance/home-dir-vectors.json` (all 18 vectors)
//! - RM-1: `tests/conformance/daemon/event_replay_vectors.json`
//! - RM-3: `tests/conformance/daemon/workspace_trust_vectors.json`

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use zycode_protocol::{
    CommittedMessage, DEFAULT_RING_MAX_BYTES, DEFAULT_RING_MAX_EVENTS, SessionMeta,
    SessionStateSnapshot, SessionStatus, UNTRUSTED_PROJECT_REASON, ZYCODE_DIR_NAME,
    attach_needs_snapshot, resolve_home_from, workspace_method_allowed_when_untrusted,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/zycode-protocol lives two levels below repo root")
        .to_path_buf()
}

// ---------------------------------------------------------------------------
// RM-7: tests/conformance/home-dir-vectors.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct HomeVectorFile {
    version: u32,
    vectors: Vec<HomeVector>,
}

#[derive(Deserialize)]
struct HomeVector {
    id: String,
    r#override: Option<String>,
    env: BTreeMap<String, Option<String>>,
    existing_dirs: Vec<String>,
    existing_files: Vec<String>,
    expected_read: String,
    expected_write: String,
    expected_source: String,
    expected_dual_home_notice: bool,
}

fn substitute_abs(value: Option<&str>, abs_root: &Path) -> Option<OsString> {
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

fn expected_home_path(spec: &str, user_home: &Path, abs_root: &Path) -> PathBuf {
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
fn rm7_home_dir_conformance_vectors_all_pass() {
    let path = repo_root().join("tests/conformance/home-dir-vectors.json");
    let data: HomeVectorFile =
        serde_json::from_str(&fs::read_to_string(&path).expect("read home-dir-vectors.json"))
            .expect("parse home-dir-vectors.json");
    assert_eq!(data.version, 1);
    assert!(data.vectors.len() >= 18);

    for vec in &data.vectors {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
        let user_home = root.join("user");
        let abs_root = root.join("abs");
        fs::create_dir_all(&user_home).expect("create user_home");
        fs::create_dir_all(&abs_root).expect("create abs_root");

        for rel_dir in &vec.existing_dirs {
            let mut dir = user_home.clone();
            for part in rel_dir.split('/').filter(|s| !s.is_empty()) {
                dir.push(part);
            }
            fs::create_dir_all(&dir).expect("create existing_dir");
        }
        for rel_file in &vec.existing_files {
            let mut file_path = user_home.clone();
            for part in rel_file.split('/').filter(|s| !s.is_empty()) {
                file_path.push(part);
            }
            if let Some(parent) = file_path.parent() {
                fs::create_dir_all(parent).expect("create existing_file parent");
            }
            fs::write(&file_path, "marker\n").expect("write existing_file");
        }

        let override_arg = substitute_abs(vec.r#override.as_deref(), &abs_root);
        let zycode_env = substitute_abs(
            vec.env.get("ZYCODE_HOME").and_then(|v| v.as_deref()),
            &abs_root,
        );
        let pi_env = substitute_abs(vec.env.get("PI_HOME").and_then(|v| v.as_deref()), &abs_root);

        let exp_read = expected_home_path(&vec.expected_read, &user_home, &abs_root);
        let exp_write = expected_home_path(&vec.expected_write, &user_home, &abs_root);
        assert_eq!(
            exp_read, exp_write,
            "[{}] expected read/write must match",
            vec.id
        );

        let resolved = resolve_home_from(
            override_arg.as_deref(),
            zycode_env.as_deref(),
            pi_env.as_deref(),
            Some(&user_home),
        )
        .unwrap_or_else(|| panic!("[{}] resolved to None", vec.id));

        assert_eq!(
            resolved.read_path, exp_read,
            "[{}] read_path mismatch",
            vec.id
        );
        assert_eq!(
            resolved.write_path, exp_write,
            "[{}] write_path mismatch",
            vec.id
        );
        assert_eq!(
            resolved.source.as_str(),
            vec.expected_source,
            "[{}] source mismatch",
            vec.id
        );
        assert_eq!(
            resolved.dual_home_notice, vec.expected_dual_home_notice,
            "[{}] dual_home_notice mismatch",
            vec.id
        );

        if !vec.existing_dirs.iter().any(|d| d == ZYCODE_DIR_NAME) {
            assert!(
                !user_home.join(ZYCODE_DIR_NAME).exists(),
                "[{}] resolving must never silently create .zycode",
                vec.id
            );
        }
    }
}

// ---------------------------------------------------------------------------
// RM-1: tests/conformance/daemon/event_replay_vectors.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ReplayVectorFile {
    defaults: ReplayDefaults,
    snapshot_required_fields: Vec<String>,
    attach_cases: Vec<ReplayCase>,
}

#[derive(Deserialize)]
struct ReplayDefaults {
    max_events: usize,
    max_bytes: usize,
}

#[derive(Deserialize)]
struct ReplayCase {
    id: String,
    daemon_epoch: String,
    oldest_seq: u64,
    latest_seq: u64,
    request: ReplayReq,
    expected_gap: bool,
}

#[derive(Deserialize)]
struct ReplayReq {
    last_epoch: Option<String>,
    after_seq: Option<u64>,
}

#[test]
fn rm1_event_replay_conformance_vectors_all_pass() {
    let path = repo_root().join("tests/conformance/daemon/event_replay_vectors.json");
    let data: ReplayVectorFile =
        serde_json::from_str(&fs::read_to_string(&path).expect("read event_replay_vectors.json"))
            .expect("parse event_replay_vectors.json");

    assert_eq!(DEFAULT_RING_MAX_EVENTS, data.defaults.max_events);
    assert_eq!(DEFAULT_RING_MAX_BYTES, data.defaults.max_bytes);

    for case in &data.attach_cases {
        let got = attach_needs_snapshot(
            &case.daemon_epoch,
            case.oldest_seq,
            case.latest_seq,
            case.request.last_epoch.as_deref(),
            case.request.after_seq,
        );
        assert_eq!(got, case.expected_gap, "[{}] gap mismatch", case.id);
    }

    // Verify SessionStateSnapshot serializes all required RM-1 fields.
    let snap = SessionStateSnapshot {
        snapshot_seq: 42,
        daemon_epoch: "ep-1".to_owned(),
        committed_messages: vec![CommittedMessage {
            id: "m1".to_owned(),
            role: "user".to_owned(),
            text: "hi".to_owned(),
            thinking: None,
            timestamp_ms: 1,
            ..Default::default()
        }],
        has_more_history: false,
        total_messages: 1,
        history_start_index: 0,
        in_flight_assistant: None,
        running_tools: vec![],
        active_tool_calls: vec![],
        pending_approvals: vec![],
        pending_steers: vec![],
        session_meta: SessionMeta {
            session_id: "s1".to_owned(),
            cwd: "/tmp/proj".to_owned(),
            status: SessionStatus::Idle,
            engine: "python".to_owned(),
            model: None,
            thinking_level: "off".to_owned(),
            permission_mode: "ask".to_owned(),
            ..Default::default()
        },
    };
    let val = serde_json::to_value(&snap).expect("serialize snapshot");
    let obj = val.as_object().expect("snapshot json object");
    for field in &data.snapshot_required_fields {
        assert!(obj.contains_key(field), "missing snapshot field {field}");
    }
}

// ---------------------------------------------------------------------------
// RM-3: tests/conformance/daemon/workspace_trust_vectors.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct TrustVectorFile {
    untrusted_error_code: String,
    methods: Vec<TrustMethodEntry>,
}

#[derive(Deserialize)]
struct TrustMethodEntry {
    method: String,
    allowed_when_untrusted: bool,
}

#[test]
fn rm3_workspace_trust_matrix_conformance_all_pass() {
    let path = repo_root().join("tests/conformance/daemon/workspace_trust_vectors.json");
    let data: TrustVectorFile = serde_json::from_str(
        &fs::read_to_string(&path).expect("read workspace_trust_vectors.json"),
    )
    .expect("parse workspace_trust_vectors.json");

    assert_eq!(UNTRUSTED_PROJECT_REASON, data.untrusted_error_code);
    for entry in &data.methods {
        assert_eq!(
            workspace_method_allowed_when_untrusted(&entry.method),
            Some(entry.allowed_when_untrusted),
            "method {} trust policy mismatch",
            entry.method
        );
    }
}

#[cfg(unix)]
#[test]
fn unix_daemon_ipc_endpoint_avoids_sun_len_overflow() {
    use zycode_protocol::{MAX_UNIX_SOCKET_PATH_BYTES, daemon_ipc_endpoint};

    let short_home = PathBuf::from("/Users/alice/.zycode");
    assert_eq!(
        daemon_ipc_endpoint(&short_home),
        "/Users/alice/.zycode/daemon/daemon.sock"
    );

    let long_home_a = PathBuf::from(
        "/var/folders/xx/0123456789abcdef0123456789abcdef/T/zycode-nsh-ade-99999-1796009630000000000/home",
    );
    let long_home_b = PathBuf::from(
        "/var/folders/xx/0123456789abcdef0123456789abcdef/T/zycode-nsh-ade-99999-1796009630000000001/home",
    );
    let ep_a1 = daemon_ipc_endpoint(&long_home_a);
    let ep_a2 = daemon_ipc_endpoint(&long_home_a);
    let ep_b = daemon_ipc_endpoint(&long_home_b);

    assert_eq!(ep_a1, ep_a2, "fallback socket path must be deterministic");
    assert_ne!(
        ep_a1, ep_b,
        "distinct long homes must not collide in fallback /tmp socket"
    );
    assert!(
        ep_a1.ends_with(".sock") && !ep_a1.starts_with("/tmp/zycode-d-"),
        "fallback endpoint should be scoped in XDG_RUNTIME_DIR or per-UID dir, got: {ep_a1}"
    );
    assert!(
        ep_a1.len() <= MAX_UNIX_SOCKET_PATH_BYTES,
        "endpoint length {} must fit macOS SUN_LEN ceiling {}",
        ep_a1.len(),
        MAX_UNIX_SOCKET_PATH_BYTES
    );
}
