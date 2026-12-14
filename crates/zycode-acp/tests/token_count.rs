//! Real token counts for `pi/session/context` (ACP extension X13): `token_count.rs`.
//!
//! The same rules and cases as `packages/pi-agent-cli/tests/test_token_count.py`. Record:
//! `docs/specs/2026-12-12-context-breakdown.md`, section 7.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;
use zycode_acp::context_usage::{
    CONTEXT_PARTS, CountOptions, PartTexts, context_breakdown, context_breakdown_result,
    context_texts, count_context,
};
use zycode_acp::token_count::{
    AnthropicCounter, CountCall, Manifest, ProviderCache, TextCounter, TokenizerSpec,
    TokenizerStore, load_tokenizer_file, manifest, tokenizer_for_model,
};
use zycode_core::{
    ContentBlock, Message, StopReason, ToolCall, ToolResultMessage, UserContent, UserMessage,
};
use zycode_harness::session::ContextMessage;

const CHINESE: &str = "你好，世界。请读取这个文件，然后写出结果。";
const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
const PROJECT: &str = "\n\n<project_context>\n\nProject-specific instructions and guidelines:\n\n<project_instructions path=\"/r/AGENTS.md\">\nbe kind\n</project_instructions>\n\n<project_instructions path=\"/r/CLAUDE.md\">\nbe brief\n</project_instructions>\n\n</project_context>";

/// The numbers of the tiny tokenizer for the parity case: the table `PARITY` of
/// `test_token_count.py` has the same numbers.
const PARITY: [(&str, u64, u64); 10] = [
    ("system_prompt", 22, 0),
    ("context_files", 118, 2),
    ("skills", 0, 0),
    ("tool_definitions", 26, 1),
    ("user_messages", 1218, 1),
    ("assistant_text", 6, 0),
    ("reasoning", 8, 0),
    ("tool_calls", 8, 1),
    ("tool_results", 12, 1),
    ("summaries", 7, 1),
];

fn tiny_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/tiny_tokenizer.json")
}

fn tiny_sha() -> String {
    hex::encode(Sha256::digest(std::fs::read(tiny_path()).unwrap()))
}

fn table(sha256: Option<String>) -> Manifest {
    Manifest {
        tokenizers: vec![TokenizerSpec {
            name: "tiny".into(),
            label: "Tiny".into(),
            repo: "test/tiny".into(),
            revision: REVISION.into(),
            file: "tokenizer.json".into(),
            sha256,
        }],
        models: vec![("tiny-".into(), "tiny".into())],
    }
}

fn store(
    dir: &Path,
    sha256: Option<String>,
    env: &[(&str, &str)],
    wait: Duration,
) -> TokenizerStore {
    TokenizerStore::with(
        dir.join("cache"),
        table(sha256),
        env.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        wait,
    )
}

fn cached_store(dir: &Path) -> TokenizerStore {
    let store = store(
        dir,
        Some(tiny_sha()),
        &[("ZYCODE_TOKENIZER_DOWNLOAD", "0")],
        Duration::from_secs(5),
    );
    let path = store.path(store.table().get("tiny").unwrap());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::copy(tiny_path(), &path).unwrap();
    store
}

fn schema() -> Value {
    json!({"type": "object", "properties": {"path": {"type": "string"}}})
}

/// The case of `_parity_case` in `test_token_count.py`.
fn parity_case() -> (String, Vec<(String, String, Value)>, Vec<ContextMessage>) {
    let mut a = zycode_core::AssistantMessage::empty("api", "p", "m");
    a.content.push(ContentBlock::Thinking {
        thinking: "Read the file first.".into(),
        signature: None,
    });
    a.content.push(ContentBlock::text("I read the file."));
    a.content.push(ContentBlock::ToolCall(ToolCall {
        id: "c1".into(),
        name: "read".into(),
        arguments: json!({"path": "x"}),
        thought_signature: None,
    }));
    a.stop_reason = StopReason::ToolUse;
    let user = UserMessage {
        content: UserContent::Blocks(vec![
            ContentBlock::text(CHINESE),
            ContentBlock::Image {
                data: "AAAA".into(),
                mime_type: "image/png".into(),
            },
        ]),
        timestamp: 1,
        steered: None,
        steer_id: None,
    };
    let messages = vec![
        ContextMessage::CompactionSummary {
            summary: "be kind be brief".into(),
            tokens_before: 1,
            timestamp: 1,
        },
        ContextMessage::Core(Message::User(user)),
        ContextMessage::Core(Message::Assistant(a)),
        ContextMessage::Core(Message::ToolResult(ToolResultMessage {
            tool_call_id: "c1".into(),
            tool_name: "read".into(),
            content: vec![ContentBlock::text(
                "The tool returns the content of the file as text.",
            )],
            details: Value::Null,
            is_error: false,
            timestamp: 1,
        })),
    ];
    let system =
        format!("You are an expert coding assistant. Read a file and write the result.{PROJECT}");
    let tools = vec![("read".to_string(), "Read a file".to_string(), schema())];
    (system, tools, messages)
}

fn texts() -> Vec<(&'static str, PartTexts)> {
    let (system, tools, messages) = parity_case();
    context_texts(&system, &tools, &messages)
}

fn part(parts: &[(&'static str, u64, u64)], name: &str) -> (u64, u64) {
    let row = parts.iter().find(|r| r.0 == name).expect("a part");
    (row.1, row.2)
}

// ── The manifest ─────────────────────────────────────────────────────────────────────────────

#[test]
fn the_manifest_is_whole() {
    let table = manifest();
    assert!(!table.tokenizers.is_empty() && !table.models.is_empty());
    for spec in &table.tokenizers {
        assert_eq!(spec.revision.len(), 40);
        assert!(spec.revision.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(spec.sha256.as_ref().is_none_or(|s| s.len() == 64));
        assert!(spec.file.ends_with(".json"));
    }
    for (prefix, name) in &table.models {
        assert_eq!(prefix, &prefix.to_lowercase());
        assert!(table.get(name).is_some(), "{name}");
    }
}

#[test]
fn the_manifest_picks_the_tokenizer_from_the_model_id() {
    let cases = [
        ("gpt-4o-mini", Some("o200k")),
        ("openai/gpt-4.1", Some("o200k")),
        ("gpt-5-codex", Some("o200k")),
        ("o3-mini", Some("o200k")),
        ("gpt-4-turbo", Some("cl100k")),
        ("gpt-3.5-turbo", Some("cl100k")),
        ("deepseek-ai/DeepSeek-V3.1", Some("deepseek-v3")),
        ("deepseek-r1-distill", Some("deepseek-v3")),
        ("Qwen/Qwen3.5-9B", Some("qwen3.5")),
        ("qwen3-coder-plus", Some("qwen3")),
        ("qwen2.5-72b-instruct", Some("qwen3")),
        // No tokenizer is published, or the id does not say which version it is.
        ("claude-sonnet-4-5", None),
        ("deepseek-chat", None),
        ("qwen-max", None),
        ("mock", None),
    ];
    for (model_id, expected) in cases {
        assert_eq!(
            tokenizer_for_model(model_id, None, manifest()).as_deref(),
            expected,
            "{model_id}"
        );
    }
}

#[test]
fn the_config_overrides_the_manifest() {
    let table = manifest();
    assert_eq!(
        tokenizer_for_model("deepseek-chat", Some("deepseek-v3"), table).as_deref(),
        Some("deepseek-v3")
    );
    assert_eq!(tokenizer_for_model("gpt-4o", Some("none"), table), None);
}

/// The two copies of the manifest are the same (the repository policy test checks it too).
#[test]
fn the_manifest_of_pi_python_is_the_same() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rust = std::fs::read(root.join("data/tokenizers.json")).unwrap();
    let python =
        std::fs::read(root.join("../../packages/pi-agent-cli/pi_agent_cli/data/tokenizers.json"))
            .unwrap();
    assert_eq!(rust, python);
}

// ── The local count ──────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_tokenizer_counts_as_pi_python_does() {
    let dir = tempfile::tempdir().unwrap();
    let store = cached_store(dir.path());
    let texts = texts();
    let counter = load_tokenizer_file(&tiny_path()).unwrap();

    let counted = count_context(
        &texts,
        CountOptions {
            mode: "local",
            model_id: "tiny-model",
            store: Some(&store),
            ..CountOptions::default()
        },
    )
    .await;

    assert_eq!(
        counted.counter,
        json!({"method": "tokenizer", "tokenizer": "tiny"})
    );
    assert_eq!(counted.parts, PARITY.to_vec());
    for (n, (name, item)) in texts.iter().enumerate() {
        let expected: u64 = counter.count(&item.texts).iter().sum::<u64>() + 1200 * item.images;
        assert_eq!(counted.parts[n].1, expected, "{name}");
    }
    for (n, name) in CONTEXT_PARTS.iter().enumerate() {
        let method = if *name == "user_messages" {
            "estimate"
        } else {
            "tokenizer"
        };
        assert_eq!(counted.methods[n], method, "{name}");
    }
    let result = context_breakdown_result(
        "s1",
        &counted.parts,
        None,
        None,
        Some(&counted.methods),
        Some(&counted.counter),
    );
    assert_eq!(result["estimator"], "chars/4");
    assert_eq!(result["counter"]["tokenizer"], "tiny");
    assert_eq!(
        result["parts"][0],
        json!({"kind": "system_prompt", "tokens": 22, "method": "tokenizer"})
    );
    assert_eq!(
        result["estimatedTokens"],
        PARITY.iter().map(|r| r.1).sum::<u64>()
    );
}

#[tokio::test]
async fn without_a_tokenizer_the_estimate_stays() {
    let dir = tempfile::tempdir().unwrap();
    let store = cached_store(dir.path());
    let (system, tools, messages) = parity_case();
    let counted = count_context(
        &context_texts(&system, &tools, &messages),
        CountOptions {
            mode: "local",
            model_id: "mock",
            store: Some(&store),
            ..CountOptions::default()
        },
    )
    .await;
    assert_eq!(counted.parts, context_breakdown(&system, &tools, &messages));
    assert!(counted.methods.iter().all(|m| *m == "estimate"));
    assert_eq!(
        counted.counter,
        json!({"method": "estimate", "note": "no_tokenizer"})
    );
}

// ── The download ─────────────────────────────────────────────────────────────────────────────

/// A Hugging Face mirror on localhost that serves the tiny tokenizer. With `hold`, each answer
/// waits until `release` is notified.
struct Server {
    endpoint: String,
    paths: Arc<Mutex<Vec<String>>>,
    release: Arc<Notify>,
}

async fn server(hold: bool) -> Server {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let paths = Arc::new(Mutex::new(Vec::new()));
    let release = Arc::new(Notify::new());
    let body = std::fs::read(tiny_path()).unwrap();
    let (seen, gate) = (paths.clone(), release.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let (seen, gate, body) = (seen.clone(), gate.clone(), body.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                seen.lock().unwrap().push(path);
                if hold {
                    gate.notified().await;
                }
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            });
        }
    });
    Server {
        endpoint,
        paths,
        release,
    }
}

#[tokio::test]
async fn a_tokenizer_is_downloaded_once_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(false).await;
    let store = store(
        dir.path(),
        Some(tiny_sha()),
        &[("HF_ENDPOINT", &server.endpoint)],
        Duration::from_secs(10),
    );
    let first = store.get("tiny").await;
    let second = store.get("tiny").await;
    assert!(first.counter.is_some() && second.counter.is_some());
    assert!(Arc::ptr_eq(
        first.counter.as_ref().unwrap(),
        second.counter.as_ref().unwrap()
    ));
    assert_eq!(
        *server.paths.lock().unwrap(),
        vec![format!("/test/tiny/resolve/{REVISION}/tokenizer.json")]
    );
    let path = store.path(store.table().get("tiny").unwrap());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        std::fs::read(tiny_path()).unwrap()
    );
    assert_eq!(path.file_name().unwrap(), "tiny-0123456789ab.json");
}

#[tokio::test]
async fn a_file_with_another_sha256_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(false).await;
    let store = store(
        dir.path(),
        Some("0".repeat(64)),
        &[("HF_ENDPOINT", &server.endpoint)],
        Duration::from_secs(10),
    );
    let loaded = store.get("tiny").await;
    assert!(loaded.counter.is_none());
    assert_eq!(loaded.note, Some("download_failed"));
    assert!(loaded.detail.unwrap_or_default().contains("SHA-256"));
    let empty = std::fs::read_dir(&store.cache_dir).map_or(true, |mut d| d.next().is_none());
    assert!(empty);
}

#[tokio::test]
async fn downloads_can_be_turned_off() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(
        dir.path(),
        Some(tiny_sha()),
        &[("ZYCODE_TOKENIZER_DOWNLOAD", "0")],
        Duration::from_secs(5),
    );
    let loaded = store.get("tiny").await;
    assert!(loaded.counter.is_none());
    assert_eq!(loaded.note, Some("download_off"));
}

#[tokio::test]
async fn a_slow_download_goes_on_and_the_answer_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(true).await;
    let store = store(
        dir.path(),
        Some(tiny_sha()),
        &[("HF_ENDPOINT", &server.endpoint)],
        Duration::from_millis(50),
    );
    let counted = count_context(
        &texts(),
        CountOptions {
            mode: "local",
            model_id: "tiny-1",
            store: Some(&store),
            ..CountOptions::default()
        },
    )
    .await;
    assert_eq!(
        counted.counter,
        json!({"method": "estimate", "tokenizer": "tiny", "note": "downloading"})
    );
    let mut loaded = None;
    for _ in 0..100 {
        server.release.notify_waiters();
        let got = store.get("tiny").await;
        if got.counter.is_some() {
            loaded = Some(got);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(loaded.is_some());
    // The second request waited for the same download.
    assert_eq!(server.paths.lock().unwrap().len(), 1);
}

// ── The provider ─────────────────────────────────────────────────────────────────────────────

/// `count_tokens`: 7 for the base request, plus one token for 4 characters of system prompt,
/// plus one for 10 characters of tool definitions.
#[derive(Default)]
struct FakeProvider {
    bodies: Mutex<Vec<Value>>,
    fail: bool,
}

#[async_trait]
impl CountCall for FakeProvider {
    async fn count(&self, body: &Value) -> Result<u64, String> {
        if self.fail {
            return Err("HTTP 429 from the provider: rate limited".into());
        }
        self.bodies.lock().unwrap().push(body.clone());
        let system = body["system"].as_str().unwrap_or("").chars().count() as u64;
        let tools = body
            .get("tools")
            .map_or(0, |t| t.to_string().chars().count() as u64 / 10);
        Ok(7 + system / 4 + tools)
    }
}

fn counter(call: Arc<FakeProvider>, cache: Arc<Mutex<ProviderCache>>) -> AnthropicCounter {
    AnthropicCounter {
        model_id: "claude-x".into(),
        call,
        cache,
    }
}

#[tokio::test]
async fn the_provider_counts_each_part_by_difference() {
    let texts = texts();
    let call = Arc::new(FakeProvider::default());
    let cache = Arc::new(Mutex::new(ProviderCache::default()));
    let tools =
        vec![json!({"name": "read", "description": "Read a file", "input_schema": schema()})];
    let ask = |call: Arc<FakeProvider>| {
        count_context(
            &texts,
            CountOptions {
                mode: "provider",
                model_id: "claude-x",
                provider: Some(counter(call, cache.clone())),
                tools: tools.clone(),
                ..CountOptions::default()
            },
        )
    };

    let counted = ask(call.clone()).await;

    let text_of = |name: &str| {
        let item = &texts.iter().find(|r| r.0 == name).unwrap().1;
        item.texts.join("\n\n").chars().count() as u64
    };
    assert_eq!(counted.counter, json!({"method": "provider"}));
    assert_eq!(
        part(&counted.parts, "system_prompt").0,
        text_of("system_prompt") / 4
    );
    assert_eq!(
        part(&counted.parts, "tool_definitions"),
        (
            Value::Array(tools.clone()).to_string().chars().count() as u64 / 10,
            1
        )
    );
    assert_eq!(part(&counted.parts, "skills"), (0, 0));
    assert_eq!(
        part(&counted.parts, "user_messages").0,
        text_of("user_messages") / 4 + 1200
    );
    assert_eq!(
        counted.methods[CONTEXT_PARTS
            .iter()
            .position(|p| *p == "user_messages")
            .unwrap()],
        "estimate"
    );
    assert_eq!(
        counted.methods[CONTEXT_PARTS
            .iter()
            .position(|p| *p == "tool_results")
            .unwrap()],
        "provider"
    );
    let bodies = call.bodies.lock().unwrap().clone();
    assert!(bodies.iter().all(|b| b["model"] == "claude-x"));
    assert!(
        bodies.contains(
            &json!({"model": "claude-x", "messages": [{"role": "user", "content": "."}]})
        )
    );
    let asked = bodies.len();

    let again = ask(call.clone()).await;
    assert_eq!(again.parts, counted.parts);
    // Nothing changed, so nothing is asked again.
    assert_eq!(call.bodies.lock().unwrap().len(), asked);
}

#[tokio::test]
async fn a_failed_provider_count_falls_back_to_the_tokenizer() {
    let dir = tempfile::tempdir().unwrap();
    let store = cached_store(dir.path());
    let call = Arc::new(FakeProvider {
        fail: true,
        ..FakeProvider::default()
    });
    let counted = count_context(
        &texts(),
        CountOptions {
            mode: "provider",
            model_id: "tiny-model",
            store: Some(&store),
            provider: Some(counter(call, Arc::default())),
            ..CountOptions::default()
        },
    )
    .await;
    assert_eq!(counted.parts, PARITY.to_vec());
    assert_eq!(
        counted.counter,
        json!({
            "method": "tokenizer",
            "tokenizer": "tiny",
            "note": "provider_failed",
            "detail": "HTTP 429 from the provider: rate limited",
        })
    );
}

#[tokio::test]
async fn a_provider_with_no_count_endpoint_says_so() {
    let counted = count_context(
        &context_texts(&"p".repeat(40), &[], &[]),
        CountOptions {
            mode: "provider",
            model_id: "mock",
            ..CountOptions::default()
        },
    )
    .await;
    assert_eq!(
        counted.counter,
        json!({"method": "estimate", "note": "provider_unsupported"})
    );
}
