//! Wire types for `pi/session/context` (ACP extension registry X13): what the next model call
//! carries, part by part. The agent advertises it with
//! `InitializeResponse._meta["pi/capabilities"].contextBreakdown`.
//!
//! Each part says how it was counted (`method`): `estimate` (4 characters count as 1 token),
//! `tokenizer` (the published tokenizer of the model) or `provider` (the provider's own count
//! endpoint, which the client asks for with `count: "provider"`). `counter` says what counted the
//! whole and, in `note`, why a count is less exact than asked. `used` is the provider's own count
//! from the last `usage_update`, so a client shows it beside the parts and never presents an
//! estimate as a measurement. See `docs/specs/2026-12-12-context-breakdown.md`.

use serde::{Deserialize, Serialize};

/// ACP extension request name (wire name `_pi/session/context`).
pub const CONTEXT_METHOD: &str = "pi/session/context";

/// Request payload for `pi/session/context`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextBreakdownRequest {
    pub session_id: String,
    /// `"local"` (the agent's default: the tokenizer of the model, else the estimate) or
    /// `"provider"` (ask the provider; slower, and only some providers can). Absent means local.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<String>,
}

/// `count` of [`ContextBreakdownRequest`] that asks the provider for its count.
pub const COUNT_PROVIDER: &str = "provider";

/// `method` of a part and of [`ContextCounter`] for the estimate (4 characters, 1 token).
pub const METHOD_ESTIMATE: &str = "estimate";

/// One part of the context. `kind` is one of the ten kinds in the registry entry; a client
/// shows a kind it does not know under its raw name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPart {
    pub kind: String,
    #[serde(default)]
    pub tokens: u64,
    /// How many items the part holds (files, skills, tools, messages, calls). Absent for the
    /// parts that are one block of text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    /// How the part was counted: `estimate`, `tokenizer` or `provider`. An agent that is older
    /// than real counts sends none, and that means `estimate`.
    #[serde(default = "estimate", skip_serializing_if = "is_estimate")]
    pub method: String,
}

fn estimate() -> String {
    METHOD_ESTIMATE.to_string()
}

fn is_estimate(method: &String) -> bool {
    method == METHOD_ESTIMATE
}

/// What counted the parts as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextCounter {
    /// `estimate`, `tokenizer` or `provider`.
    #[serde(default = "estimate")]
    pub method: String,
    /// The name of the tokenizer of the model (`o200k`, `qwen3`, ...), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenizer: Option<String>,
    /// Why the count is less exact than asked: `no_tokenizer`, `downloading`, `download_off`,
    /// `download_failed`, `library_missing`, `provider_unsupported` or `provider_failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A short reason with the note (an HTTP error, for example).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Default for ContextCounter {
    fn default() -> Self {
        Self {
            method: estimate(),
            tokenizer: None,
            note: None,
            detail: None,
        }
    }
}

/// One project instruction file (`AGENTS.md`, `CLAUDE.md`, ...) in the system prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextFileSize {
    pub path: String,
    /// The UTF-8 size of the text that the model gets.
    #[serde(default)]
    pub bytes: u64,
}

/// Response payload for `pi/session/context`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextBreakdownResponse {
    pub session_id: String,
    /// How an estimate is made (`"chars/4"`).
    #[serde(default)]
    pub estimator: String,
    /// What counted the parts. An agent that is older than real counts sends none: the parts
    /// are estimates.
    #[serde(default)]
    pub counter: ContextCounter,
    #[serde(default)]
    pub parts: Vec<ContextPart>,
    /// The sum of the parts, whatever counted them (the name is older than real counts).
    #[serde(default)]
    pub estimated_tokens: u64,
    /// The sum of the parts that stay the same from one request to the next (system prompt,
    /// project files, skills, tool definitions): the stable prefix a provider cache can reuse.
    #[serde(default)]
    pub prefix_tokens: u64,
    /// The provider's count from the last `usage_update`. Absent before the first reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    /// The declared context window. Absent when the model has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The project instruction files, in the order of the prompt, with their sizes. Empty when
    /// there are none, and from an agent older than this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_files: Vec<ContextFileSize>,
    /// A line for the user when the files together are over the agent's limit
    /// (`[prompt] context_files_hint_bytes`): rules that a tool can check work better as checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_files_hint: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn response_reads_the_agent_shape() {
        let raw = json!({
            "sessionId": "s1",
            "estimator": "chars/4",
            "parts": [
                {"kind": "system_prompt", "tokens": 10},
                {"kind": "tool_definitions", "tokens": 20, "count": 7},
            ],
            "estimatedTokens": 30,
            "prefixTokens": 30,
            "size": 1000,
        });
        let parsed: ContextBreakdownResponse = serde_json::from_value(raw).unwrap();
        assert_eq!(parsed.parts[1].count, Some(7));
        assert_eq!(parsed.parts[0].count, None);
        assert_eq!(parsed.used, None);
        assert_eq!(parsed.size, Some(1000));
        // An agent older than real counts: every part is an estimate.
        assert_eq!(parsed.parts[0].method, "estimate");
        assert_eq!(parsed.counter, ContextCounter::default());

        let req = serde_json::to_value(ContextBreakdownRequest {
            session_id: "s1".into(),
            count: None,
        })
        .unwrap();
        assert_eq!(req, json!({"sessionId": "s1"}));
        let req = serde_json::to_value(ContextBreakdownRequest {
            session_id: "s1".into(),
            count: Some(COUNT_PROVIDER.into()),
        })
        .unwrap();
        assert_eq!(req, json!({"sessionId": "s1", "count": "provider"}));
    }

    #[test]
    fn response_reads_the_real_counts() {
        let raw = json!({
            "sessionId": "s1",
            "estimator": "chars/4",
            "counter": {"method": "tokenizer", "tokenizer": "qwen3", "note": "provider_failed",
                        "detail": "HTTP 429"},
            "parts": [
                {"kind": "system_prompt", "tokens": 10, "method": "tokenizer"},
                {"kind": "user_messages", "tokens": 1210, "count": 1, "method": "estimate"},
            ],
            "estimatedTokens": 1220,
            "prefixTokens": 10,
        });
        let parsed: ContextBreakdownResponse = serde_json::from_value(raw).unwrap();
        assert_eq!(parsed.parts[0].method, "tokenizer");
        assert_eq!(parsed.parts[1].method, "estimate");
        assert_eq!(parsed.counter.method, "tokenizer");
        assert_eq!(parsed.counter.tokenizer.as_deref(), Some("qwen3"));
        assert_eq!(parsed.counter.note.as_deref(), Some("provider_failed"));
        assert_eq!(parsed.counter.detail.as_deref(), Some("HTTP 429"));
        assert!(parsed.context_files.is_empty());
        assert_eq!(parsed.context_files_hint, None);
    }

    #[test]
    fn response_reads_the_context_files_and_the_hint() {
        let raw = json!({
            "sessionId": "s1",
            "parts": [],
            "contextFiles": [{"path": "/w/AGENTS.md", "bytes": 9000}],
            "contextFilesHint": "Rules that a tool can check work better as a lint rule or a test.",
        });
        let parsed: ContextBreakdownResponse = serde_json::from_value(raw).unwrap();
        assert_eq!(
            parsed.context_files,
            vec![ContextFileSize {
                path: "/w/AGENTS.md".into(),
                bytes: 9000
            }]
        );
        assert!(parsed.context_files_hint.unwrap().contains("lint rule"));
    }
}
