//! The model description that the loop passes to a stream function (`types.py` `Model`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingLevel {
    #[default]
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ThinkingLevel {
    /// The levels in the order the ACP `thinking_level` option lists them (highest first).
    pub const ALL_DESC: [ThinkingLevel; 7] = [
        Self::Max,
        Self::Xhigh,
        Self::High,
        Self::Medium,
        Self::Low,
        Self::Minimal,
        Self::Off,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL_DESC
            .into_iter()
            .find(|level| level.as_str() == value)
    }
}

/// Wire format of thinking requests for OpenAI-compatible endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingFormat {
    Openai,
    Gemini,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub provider: String,
    pub model_id: String,
    pub api: String,
    pub context_window: u64,
    pub supports_images: bool,
    pub reasoning: bool,
    pub base_url: Option<String>,
    pub thinking_format: Option<ThinkingFormat>,
    /// Whether the thinking of the earlier assistant messages goes back to the endpoint. `None`:
    /// not set, and only OpenRouter gets it, as the `reasoning_details` that it gave
    /// (`zycode-llm/src/openai.rs`).
    pub replay_reasoning: Option<bool>,
}

impl Model {
    pub fn new(provider: impl Into<String>, model_id: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model_id: model_id.into(),
            api: "langchain".into(),
            context_window: 128_000,
            supports_images: true,
            reasoning: false,
            base_url: None,
            thinking_format: None,
            replay_reasoning: None,
        }
    }

    /// Invariant 5: reasoning parameters go out only when the model can think and the level
    /// is not `off`.
    pub fn thinking_enabled(&self, level: Option<ThinkingLevel>) -> bool {
        self.reasoning && level.is_some_and(|l| l != ThinkingLevel::Off)
    }
}
