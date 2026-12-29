//! OpenRouter's `reasoning_details`: the thinking of a model as structured entries
//! (`pi_agent_core/adapters/reasoning_details.py`).
//!
//! Some models show only a summary of their thinking, or none. The thinking itself comes as an
//! encrypted entry (`reasoning.encrypted`), and only that entry gives the model its thinking back.
//! With `replay_reasoning` on, or not set and the endpoint is OpenRouter, an answer keeps its entries (`AssistantMessage::reasoning_replay`)
//! and the later requests carry them, unchanged and in their order, as pi's `openai-completions`
//! does. Such a message sends no `reasoning_content`: its text is only a part of the thinking.
//!
//! An entry is of use only to the service that made it, so it goes back only to the same model at
//! the same address. Behind that address, a gateway can still move a chat to another host, which
//! cannot open the entry of the first one and answers 400. The request is then sent one more time
//! without the entries, and the entries made before it stay out of the later requests.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde_json::Value;
use zycode_core::{AssistantMessage, Model, ReasoningReplay};

/// The field of a delta and of an assistant message.
pub const REASONING_DETAILS: &str = "reasoning_details";

/// After so many refusals the entries stay out until the process ends.
const MAX_REFUSALS: u32 = 3;

/// What providers say about a request that is too large, in lower case.
const TOO_LARGE: [&str; 7] = [
    "context length",
    "context_length",
    "context window",
    "too long",
    "too large",
    "too many tokens",
    "token count",
];

/// The address of the service of `model`, in one form: no user name, no query, no `/` at the end,
/// lower case. `None` with no `base_url`: the default addresses give no entries.
pub fn service_address(model: &Model) -> Option<String> {
    let url = model.base_url.as_deref()?.trim();
    let url = crate::http::url_for_log(url);
    let url = url.trim_end_matches('/').to_lowercase();
    (!url.is_empty()).then_some(url)
}

/// The entries of one answer, from the pieces of its stream.
#[derive(Debug, Default)]
pub struct Collector {
    entries: Vec<Value>,
}

/// The field that holds the content of an entry, for the types that this file knows.
fn payload_of(kind: &str) -> Option<&'static str> {
    match kind {
        "reasoning.text" => Some("text"),
        "reasoning.summary" => Some("summary"),
        "reasoning.encrypted" => Some("data"),
        _ => None,
    }
}

fn has_text(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|s| !s.is_empty())
}

impl Collector {
    /// The `reasoning_details` of one delta. Pieces of text and of a summary with the same
    /// `index` that follow each other are one entry (`appendOpenAIReasoningDetail` of pi-ai).
    /// Each other entry, also of an unknown type, stays as it is.
    pub fn add(&mut self, delta: &Value) {
        for piece in delta.as_array().into_iter().flatten() {
            self.add_piece(piece);
        }
    }

    fn add_piece(&mut self, piece: &Value) {
        let Some(kind) = piece.get("type").and_then(Value::as_str) else {
            return;
        };
        let mut piece = piece.clone();
        if let Some(field) = payload_of(kind)
            && !piece[field].is_string()
        {
            // The last piece of a text can bring only its signature.
            if kind != "reasoning.text" || !has_text(piece.get("signature")) {
                return;
            }
            piece[field] = Value::String(String::new());
        }
        if matches!(kind, "reasoning.text" | "reasoning.summary")
            && let Some(last) = self.entries.last_mut()
            && last["type"] == piece["type"]
            && same_index(last, &piece)
        {
            join(last, &piece, payload_of(kind).unwrap_or("text"));
            return;
        }
        self.entries.push(piece);
    }

    /// What the message keeps, or `None` when the answer had no entry.
    pub fn finish(self, endpoint: &str) -> Option<ReasoningReplay> {
        (!self.entries.is_empty()).then(|| ReasoningReplay {
            endpoint: endpoint.to_string(),
            details: self.entries,
        })
    }
}

fn same_index(one: &Value, two: &Value) -> bool {
    match (
        one.get("index").filter(|v| !v.is_null()),
        two.get("index").filter(|v| !v.is_null()),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// Add `piece` to the end of `entry`. A field that `entry` lacks comes from the piece.
fn join(entry: &mut Value, piece: &Value, field: &str) {
    let text = format!(
        "{}{}",
        entry[field].as_str().unwrap_or(""),
        piece[field].as_str().unwrap_or("")
    );
    entry[field] = Value::String(text);
    for (key, value) in piece.as_object().into_iter().flatten() {
        let missing = entry
            .get(key)
            .is_none_or(|v| v.is_null() || v.as_str() == Some(""));
        if key != field && missing && !value.is_null() {
            entry[key.as_str()] = value.clone();
        }
    }
}

/// By address and model: how often a service refused the entries, and the time before which an
/// answer's entries stay out.
type Refusals = HashMap<(String, String), (u32, i64)>;

static REFUSED: LazyLock<Mutex<Refusals>> = LazyLock::new(Default::default);

/// Which messages of a request to `model` can bring their entries.
#[derive(Debug, Clone)]
pub struct Gate {
    endpoint: String,
    model_id: String,
    since: i64,
}

impl Gate {
    /// `None` when no message can (no address).
    pub fn of(model: &Model) -> Option<Self> {
        let endpoint = service_address(model)?;
        let key = (endpoint.clone(), model.model_id.clone());
        let since = REFUSED
            .lock()
            .ok()
            .and_then(|seen| seen.get(&key).map(|(_, since)| *since))
            .unwrap_or(i64::MIN);
        Some(Self {
            endpoint,
            model_id: model.model_id.clone(),
            since,
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The entries of `message`, when this request can bring them.
    pub fn details<'a>(&self, message: &'a AssistantMessage) -> Option<&'a [Value]> {
        let replay = message.reasoning_replay.as_ref()?;
        (replay.endpoint == self.endpoint
            && message.model == self.model_id
            && message.timestamp >= self.since
            && !replay.details.is_empty())
        .then_some(replay.details.as_slice())
    }

    /// The service took the request without the entries after it refused it with them. The
    /// entries of the answers before `now` stay out from here on. A host that made them may not
    /// answer again, and the new host gives its own.
    pub fn remember_refusal(&self, now: i64) {
        if let Ok(mut seen) = REFUSED.lock() {
            let key = (self.endpoint.clone(), self.model_id.clone());
            let entry = seen.entry(key).or_insert((0, i64::MIN));
            entry.0 += 1;
            entry.1 = if entry.0 >= MAX_REFUSALS {
                i64::MAX
            } else {
                now
            };
        }
    }
}

/// Whether an answer can be a refusal of the entries of a request that carried some: 400 or 422.
/// The text need not say so. OpenRouter can hide the words of the provider ("Provider returned
/// error"), and each later request would carry the same entries, so the session could not go on.
/// If the entries are not to blame, the request without them fails too, and that error is shown.
///
/// Two errors have their own cure and must not take the thinking away: a request that is too
/// large, and one that names only `reasoning_content` (`is_replay_refusal`).
pub fn is_refusal(status: u16, body: &str) -> bool {
    if !matches!(status, 400 | 422) {
        return false;
    }
    let text = body.to_lowercase();
    let names_only_the_text =
        text.contains("reasoning_content") && !text.contains(REASONING_DETAILS);
    !names_only_the_text && !TOO_LARGE.iter().any(|words| text.contains(words))
}

/// Whether the messages of a request bring entries.
pub fn carried(messages: &Value) -> bool {
    messages
        .as_array()
        .into_iter()
        .flatten()
        .any(|m| m.get(REASONING_DETAILS).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn collected(deltas: &[Value]) -> Vec<Value> {
        let mut c = Collector::default();
        for delta in deltas {
            c.add(delta);
        }
        c.finish("e").map(|r| r.details).unwrap_or_default()
    }

    #[test]
    fn the_shared_vectors() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/conformance/providers/reasoning_details.json"
        );
        let vectors: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in vectors["collect"].as_array().unwrap() {
            let deltas = case["deltas"].as_array().unwrap();
            assert_eq!(
                Value::Array(collected(deltas)),
                case["entries"],
                "{}",
                case["name"]
            );
        }
        for case in vectors["address"].as_array().unwrap() {
            let mut model = Model::new("openai", "m");
            model.base_url = case["base_url"].as_str().map(str::to_string);
            assert_eq!(
                service_address(&model).as_deref(),
                case["address"].as_str(),
                "{case}"
            );
        }
        for case in vectors["refusal"].as_array().unwrap() {
            assert_eq!(
                is_refusal(
                    case["status"].as_u64().unwrap() as u16,
                    case["body"].as_str().unwrap()
                ),
                case["refused"].as_bool().unwrap(),
                "{case}"
            );
        }
    }

    #[test]
    fn the_entries_go_back_only_where_they_came_from() {
        let mut model = Model::new("openai", "gate-model");
        model.base_url = Some("https://gate.example/v1/".into());
        let gate = Gate::of(&model).unwrap();
        let mut message = AssistantMessage::empty("langchain", "openai", "gate-model");
        assert!(gate.details(&message).is_none(), "nothing kept");
        message.reasoning_replay = Some(ReasoningReplay {
            endpoint: "https://gate.example/v1".into(),
            details: vec![json!({"type": "reasoning.encrypted", "data": "x"})],
        });
        assert!(gate.details(&message).is_some());

        let mut other = model.clone();
        other.model_id = "another-model".into();
        assert!(Gate::of(&other).unwrap().details(&message).is_none());
        other = model.clone();
        other.base_url = Some("https://other.example/v1".into());
        assert!(Gate::of(&other).unwrap().details(&message).is_none());
        other.base_url = None;
        assert!(Gate::of(&other).is_none());
    }

    #[test]
    fn a_refusal_keeps_the_older_entries_out_and_the_third_one_all() {
        let mut model = Model::new("openai", "refused-model");
        model.base_url = Some("https://refused.example/v1".into());
        let mut message = AssistantMessage::empty("langchain", "openai", "refused-model");
        message.timestamp = 100;
        message.reasoning_replay = Some(ReasoningReplay {
            endpoint: "https://refused.example/v1".into(),
            details: vec![json!({"type": "reasoning.encrypted", "data": "x"})],
        });
        let goes = |m: &AssistantMessage| Gate::of(&model).unwrap().details(m).is_some();
        assert!(goes(&message));
        Gate::of(&model).unwrap().remember_refusal(200);
        assert!(!goes(&message), "made before the refusal");
        message.timestamp = 200;
        assert!(goes(&message), "the answer to the refused request");
        Gate::of(&model).unwrap().remember_refusal(300);
        Gate::of(&model).unwrap().remember_refusal(400);
        message.timestamp = 500;
        assert!(!goes(&message));
    }
}
