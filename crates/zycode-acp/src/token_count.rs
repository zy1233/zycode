//! Real token counts for the context breakdown (`pi/session/context`, ACP extension X13):
//! `token_count.py` of `pi-python`. Keep the two the same.
//!
//! The breakdown estimates each part with 4 characters for 1 token. This module counts the same
//! texts in two better ways:
//!
//! * **The tokenizer of the model.** Many models publish their tokenizer as a Hugging Face
//!   `tokenizer.json` file. `data/tokenizers.json` (the manifest) says which file to use for
//!   which model ids, at a pinned revision. The file is downloaded on first use into
//!   `<home>/cache/tokenizers` and read with the `tokenizers` crate, the library of the Python
//!   wheel that `pi-python` uses, so the two engines count the same.
//! * **The count of the provider.** Anthropic does not publish its tokenizer. Its
//!   `/v1/messages/count_tokens` endpoint counts a request for free. The agent asks it only when
//!   the client asks (`count: "provider"`), never on each turn.
//!
//! Record: `docs/specs/2026-12-12-context-breakdown.md`, section 7.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The `count` values of the request.
pub const COUNT_LOCAL: &str = "local";
pub const COUNT_PROVIDER: &str = "provider";

/// How a part was counted (the `method` of a part, and of `counter`).
pub const METHOD_ESTIMATE: &str = "estimate";
pub const METHOD_TOKENIZER: &str = "tokenizer";
pub const METHOD_PROVIDER: &str = "provider";

/// Why a count is less than the client asked for (`counter.note`).
pub const NOTE_NO_TOKENIZER: &str = "no_tokenizer";
pub const NOTE_DOWNLOADING: &str = "downloading";
pub const NOTE_DOWNLOAD_OFF: &str = "download_off";
pub const NOTE_DOWNLOAD_FAILED: &str = "download_failed";
pub const NOTE_PROVIDER_UNSUPPORTED: &str = "provider_unsupported";
pub const NOTE_PROVIDER_FAILED: &str = "provider_failed";

/// The config value that turns the tokenizer of a model off.
pub const TOKENIZER_NONE: &str = "none";

/// How long one request waits for a download. A longer download goes on in the background, and
/// the answer is the estimate with the note `downloading`.
pub const DOWNLOAD_WAIT: Duration = Duration::from_secs(15);
/// The largest tokenizer file that is accepted.
pub const MAX_TOKENIZER_BYTES: usize = 64 * 1024 * 1024;
/// The environment variable that turns the downloads off (`0`).
pub const DOWNLOAD_ENV: &str = "ZYCODE_TOKENIZER_DOWNLOAD";
/// The Hugging Face mirror to download from (the variable of the Hugging Face tools).
pub const ENDPOINT_ENV: &str = "HF_ENDPOINT";
pub const DEFAULT_ENDPOINT: &str = "https://huggingface.co";

/// How long one `count_tokens` call may take.
pub const PROVIDER_TIMEOUT: Duration = Duration::from_secs(20);
/// The counts of the provider that the agent keeps.
pub const PROVIDER_CACHE_SIZE: usize = 256;

/// The manifest that ships with the agent. The same file is
/// `packages/pi-agent-cli/pi_agent_cli/data/tokenizers.json` (`test_repo_policy.py`).
const MANIFEST_JSON: &str = include_str!("../data/tokenizers.json");

/// One tokenizer of the manifest: the file `file` of the Hugging Face repo `repo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenizerSpec {
    pub name: String,
    pub label: String,
    pub repo: String,
    pub revision: String,
    pub file: String,
    pub sha256: Option<String>,
}

impl TokenizerSpec {
    /// The name of the file in the cache: the name and the start of the revision.
    pub fn cache_name(&self) -> String {
        let short: String = self.revision.chars().take(12).collect();
        format!("{}-{short}.json", self.name)
    }

    pub fn url(&self, endpoint: &str) -> String {
        format!(
            "{}/{}/resolve/{}/{}",
            endpoint.trim_end_matches('/'),
            self.repo,
            self.revision,
            self.file
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// In the order of the file.
    pub tokenizers: Vec<TokenizerSpec>,
    /// `(prefix, tokenizer name)`, in order: the first prefix that matches wins.
    pub models: Vec<(String, String)>,
}

impl Manifest {
    pub fn get(&self, name: &str) -> Option<&TokenizerSpec> {
        self.tokenizers.iter().find(|t| t.name == name)
    }
}

/// Reads a manifest. `None` for one that is not whole.
pub fn parse_manifest(data: &Value) -> Option<Manifest> {
    let str_of = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
    let mut tokenizers = Vec::new();
    for (name, item) in data.get("tokenizers")?.as_object()? {
        tokenizers.push(TokenizerSpec {
            name: name.clone(),
            label: str_of(item, "label")?,
            repo: str_of(item, "repo")?,
            revision: str_of(item, "revision")?,
            file: str_of(item, "file")?,
            sha256: str_of(item, "sha256"),
        });
    }
    let mut models = Vec::new();
    for rule in data.get("models")?.as_array()? {
        models.push((str_of(rule, "prefix")?, str_of(rule, "tokenizer")?));
    }
    Some(Manifest { tokenizers, models })
}

/// The manifest that ships with the agent (`data/tokenizers.json`).
pub fn manifest() -> &'static Manifest {
    static MANIFEST: OnceLock<Manifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        let data: Value = serde_json::from_str(MANIFEST_JSON).expect("data/tokenizers.json");
        parse_manifest(&data).expect("data/tokenizers.json is whole")
    })
}

/// The tokenizer of a model, or `None` when there is none. `tokenizer` is the name that the
/// user wrote for the model (or `none`); without one, the manifest decides from the model id:
/// the last part after a `/`, in lower case, against the prefixes in order.
pub fn tokenizer_for_model(
    model_id: &str,
    tokenizer: Option<&str>,
    table: &Manifest,
) -> Option<String> {
    if let Some(name) = tokenizer {
        if name == TOKENIZER_NONE {
            return None;
        }
        return table.get(name).map(|t| t.name.clone());
    }
    let name = model_id
        .rsplit('/')
        .next()
        .unwrap_or(model_id)
        .trim()
        .to_lowercase();
    table
        .models
        .iter()
        .find(|(prefix, _)| name.starts_with(prefix.as_str()))
        .map(|(_, tokenizer)| tokenizer.clone())
}

/// Counts the tokens of some texts (one number for each text).
pub trait TextCounter: Send + Sync {
    fn count(&self, texts: &[String]) -> Vec<u64>;
}

/// A Hugging Face tokenizer: the count of a text is the length of its encoding, with no special
/// tokens (the provider adds its own for roles and format).
pub struct HfTokenizerCounter(tokenizers::Tokenizer);

impl TextCounter for HfTokenizerCounter {
    fn count(&self, texts: &[String]) -> Vec<u64> {
        if texts.is_empty() {
            return Vec::new();
        }
        let inputs: Vec<&str> = texts.iter().map(String::as_str).collect();
        match self.0.encode_batch(inputs, false) {
            Ok(encodings) => encodings.iter().map(|e| e.len() as u64).collect(),
            // The encoding of plain text does not fail; if it does, the text is not counted
            // twice or guessed: each one counts by itself.
            Err(_) => texts
                .iter()
                .map(|t| {
                    self.0
                        .encode(t.as_str(), false)
                        .map_or(0, |e| e.len() as u64)
                })
                .collect(),
        }
    }
}

/// A counter for the `tokenizer.json` at `path`.
pub fn load_tokenizer_file(path: &Path) -> Result<HfTokenizerCounter, String> {
    tokenizers::Tokenizer::from_file(path)
        .map(HfTokenizerCounter)
        .map_err(|e| e.to_string())
}

/// What [`TokenizerStore::get`] found: a counter, or a note that says why there is none.
#[derive(Clone)]
pub struct Loaded {
    pub counter: Option<Arc<dyn TextCounter>>,
    pub note: Option<&'static str>,
    pub detail: Option<String>,
}

impl Loaded {
    fn none(note: &'static str, detail: Option<String>) -> Self {
        Self {
            counter: None,
            note: Some(note),
            detail,
        }
    }
}

type Download = Shared<BoxFuture<'static, Result<(), String>>>;

/// The tokenizer files of one agent: the cache directory, the files that are loaded, and the
/// downloads that run.
///
/// A file is used from the cache when it is there (a user with no network can put it there:
/// `<cache>/<name>-<first 12 characters of the revision>.json`). Else it is downloaded once,
/// from `HF_ENDPOINT` (default `https://huggingface.co`), at the pinned revision, and its
/// SHA-256 is checked when the manifest has one. `ZYCODE_TOKENIZER_DOWNLOAD=0` turns the
/// downloads off.
pub struct TokenizerStore {
    pub cache_dir: PathBuf,
    table: Option<Manifest>,
    env: Option<HashMap<String, String>>,
    wait: Duration,
    client: reqwest::Client,
    loaded: Mutex<HashMap<String, Arc<dyn TextCounter>>>,
    downloads: Mutex<HashMap<String, Download>>,
}

impl TokenizerStore {
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            table: None,
            env: None,
            wait: DOWNLOAD_WAIT,
            client: zycode_llm::http::client_from_env(zycode_core::env::var),
            loaded: Mutex::new(HashMap::new()),
            downloads: Mutex::new(HashMap::new()),
        }
    }

    /// A store with its own manifest, environment and wait (for tests).
    pub fn with(
        cache_dir: PathBuf,
        table: Manifest,
        env: HashMap<String, String>,
        wait: Duration,
    ) -> Self {
        Self {
            table: Some(table),
            env: Some(env),
            wait,
            ..Self::new(cache_dir)
        }
    }

    pub fn table(&self) -> &Manifest {
        self.table.as_ref().unwrap_or_else(|| manifest())
    }

    fn getenv(&self, name: &str) -> Option<String> {
        match &self.env {
            Some(env) => env.get(name).cloned(),
            None => zycode_core::env::var(name),
        }
    }

    pub fn path(&self, spec: &TokenizerSpec) -> PathBuf {
        self.cache_dir.join(spec.cache_name())
    }

    /// The counter of the tokenizer `name`. It can wait up to the wait of the store for a
    /// download; a longer one goes on, and the note is `downloading`.
    pub async fn get(&self, name: &str) -> Loaded {
        if let Some(counter) = self.loaded.lock_ignore_poison().get(name) {
            return Loaded {
                counter: Some(counter.clone()),
                note: None,
                detail: None,
            };
        }
        let Some(spec) = self.table().get(name).cloned() else {
            return Loaded::none(NOTE_NO_TOKENIZER, None);
        };
        let path = self.path(&spec);
        if !path.is_file() {
            if self.getenv(DOWNLOAD_ENV).as_deref().map(str::trim) == Some("0") {
                return Loaded::none(NOTE_DOWNLOAD_OFF, None);
            }
            let download = self.download_for(&spec, &path);
            match tokio::time::timeout(self.wait, download.clone()).await {
                Err(_) => return Loaded::none(NOTE_DOWNLOADING, None),
                Ok(Err(error)) => return Loaded::none(NOTE_DOWNLOAD_FAILED, Some(error)),
                Ok(Ok(())) => {}
            }
        }
        let read = path.clone();
        let counter = match zycode_core::panic_scope::spawn_blocking(move || {
            load_tokenizer_file(&read)
        })
        .await
        {
            Ok(Ok(counter)) => Arc::new(counter) as Arc<dyn TextCounter>,
            Ok(Err(error)) => {
                let file = path.file_name().unwrap_or_default().to_string_lossy();
                return Loaded::none(
                    NOTE_DOWNLOAD_FAILED,
                    Some(format!("cannot read {file}: {}", short(&error))),
                );
            }
            Err(error) => return Loaded::none(NOTE_DOWNLOAD_FAILED, Some(error.to_string())),
        };
        self.loaded
            .lock_ignore_poison()
            .insert(name.to_string(), counter.clone());
        Loaded {
            counter: Some(counter),
            note: None,
            detail: None,
        }
    }

    /// The download of `spec`: the one that runs, or a new one. A download that failed is
    /// started again.
    fn download_for(&self, spec: &TokenizerSpec, path: &Path) -> Download {
        let mut downloads = self.downloads.lock_ignore_poison();
        if let Some(running) = downloads.get(&spec.name) {
            match running.peek() {
                Some(Err(_)) => {}
                _ => return running.clone(),
            }
        }
        let endpoint = self
            .getenv(ENDPOINT_ENV)
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| DEFAULT_ENDPOINT.to_string());
        let task = zycode_core::panic_scope::spawn(download(
            self.client.clone(),
            spec.url(&endpoint),
            spec.sha256.clone(),
            path.to_path_buf(),
        ));
        let shared = async move { task.await.unwrap_or_else(|e| Err(e.to_string())) }
            .boxed()
            .shared();
        downloads.insert(spec.name.clone(), shared.clone());
        shared
    }
}

async fn download(
    client: reqwest::Client,
    url: String,
    sha256: Option<String>,
    path: PathBuf,
) -> Result<(), String> {
    let mut response = client
        .get(&url)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| format!("{} from {url}", zycode_llm::http::error_chain(&e)))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!("HTTP {status} from {url}"));
    }
    let mut data = Vec::new();
    let mut digest = Sha256::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("{} from {url}", zycode_llm::http::error_chain(&e)))?
    {
        if data.len() + chunk.len() > MAX_TOKENIZER_BYTES {
            return Err(format!("{url} is larger than {MAX_TOKENIZER_BYTES} bytes"));
        }
        digest.update(&chunk);
        data.extend_from_slice(&chunk);
    }
    if let Some(expected) = sha256
        && hex::encode(digest.finalize()) != expected
    {
        return Err(format!(
            "the SHA-256 of {url} is not the one in the manifest"
        ));
    }
    zycode_core::panic_scope::spawn_blocking(move || write_atomic(&path, &data))
        .await
        .map_err(|e| e.to_string())?
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or("no cache directory")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}.part", std::process::id()));
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    // A file that the library cannot read is not kept.
    if let Err(error) = load_tokenizer_file(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "cannot read the downloaded file: {}",
            short(&error)
        ));
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn short(text: &str) -> String {
    text.trim().chars().take(300).collect()
}

// ── The count of the provider (Anthropic `count_tokens`) ────────────────────────────────────

/// Sends one `count_tokens` body and returns `input_tokens`. The error has no key.
#[async_trait]
pub trait CountCall: Send + Sync {
    async fn count(&self, body: &Value) -> Result<u64, String>;
}

/// The Anthropic endpoint at `base_url`.
pub struct AnthropicCountCall {
    pub client: reqwest::Client,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}

#[async_trait]
impl CountCall for AnthropicCountCall {
    async fn count(&self, body: &Value) -> Result<u64, String> {
        zycode_llm::anthropic::count_tokens(
            &self.client,
            self.base_url.as_deref(),
            self.api_key.as_deref(),
            body,
            PROVIDER_TIMEOUT,
        )
        .await
    }
}

/// The counts that the provider gave, by the hash of what was sent (the oldest go first).
#[derive(Default)]
pub struct ProviderCache {
    counts: HashMap<String, u64>,
    order: VecDeque<String>,
}

impl ProviderCache {
    fn get(&mut self, key: &str) -> Option<u64> {
        let tokens = *self.counts.get(key)?;
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_string());
        Some(tokens)
    }

    fn put(&mut self, key: String, tokens: u64) {
        if self.counts.insert(key.clone(), tokens).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > PROVIDER_CACHE_SIZE {
            if let Some(old) = self.order.pop_front() {
                self.counts.remove(&old);
            }
        }
    }
}

/// Counts with Anthropic's `count_tokens`, part by part, by difference: the count of a small
/// base request (one user message `.`) with the part's text as the system prompt, less the
/// count of the base request. The tool definitions go in the `tools` field the same way, so the
/// tokens that the provider adds for tool use are in that part. The calls are sent one by one.
pub struct AnthropicCounter {
    pub model_id: String,
    pub call: Arc<dyn CountCall>,
    pub cache: Arc<Mutex<ProviderCache>>,
}

impl AnthropicCounter {
    fn base(&self) -> serde_json::Map<String, Value> {
        let mut body = serde_json::Map::new();
        body.insert("model".into(), Value::String(self.model_id.clone()));
        body.insert(
            "messages".into(),
            serde_json::json!([{"role": "user", "content": "."}]),
        );
        body
    }

    async fn count(&self, extra: Option<(&str, Value)>) -> Result<u64, String> {
        let mut body = self.base();
        if let Some((key, value)) = extra {
            body.insert(key.into(), value);
        }
        let body = Value::Object(body);
        let key = hex::encode(Sha256::digest(body.to_string().as_bytes()));
        if let Some(tokens) = self.cache.lock_ignore_poison().get(&key) {
            return Ok(tokens);
        }
        let tokens = self.call.count(&body).await?;
        self.cache.lock_ignore_poison().put(key, tokens);
        Ok(tokens)
    }

    /// The count of each text as a system prompt, less the base request.
    pub async fn count_texts(&self, texts: &[String]) -> Result<Vec<u64>, String> {
        let base = self.count(None).await?;
        let mut out = Vec::with_capacity(texts.len());
        for text in texts {
            if text.is_empty() {
                out.push(0);
                continue;
            }
            let with = self
                .count(Some(("system", Value::String(text.clone()))))
                .await?;
            out.push(with.saturating_sub(base));
        }
        Ok(out)
    }

    /// The tokens that the tool definitions add to the base request.
    pub async fn count_tools(&self, tools: &[Value]) -> Result<u64, String> {
        if tools.is_empty() {
            return Ok(0);
        }
        let base = self.count(None).await?;
        let with = self
            .count(Some(("tools", Value::Array(tools.to_vec()))))
            .await?;
        Ok(with.saturating_sub(base))
    }
}
