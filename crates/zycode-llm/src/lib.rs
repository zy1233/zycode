//! `zycode-llm`: stream functions of `pi-rust` (the LLM boundary, Invariants 4–7).

pub mod anthropic;
pub mod gemini;
pub mod http;
pub mod mock;
pub mod openai;
pub mod openrouter;
pub mod reasoning_details;
pub mod sse;
pub mod thought;
pub mod transform;

use std::sync::Arc;

use async_trait::async_trait;
use zycode_core::stream::{LlmContext, StreamOptions, error_stream};
use zycode_core::{AssistantStream, Model, StreamFn};

pub use anthropic::AnthropicStream;
pub use gemini::GeminiStream;
pub use mock::{MOCK_REPLY, MockStream};
pub use openai::OpenAiStream;

/// The wire format of a provider name, as `agent.toml` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `openai`, and `deepseek` (gateways and the OpenAI-compatible DeepSeek API).
    OpenAi,
    Anthropic,
    /// `google_genai` (LangChain's name, which `pi-python` takes), `google`, `gemini`.
    Gemini,
}

pub fn format_of(provider: &str) -> Option<Format> {
    match provider.to_ascii_lowercase().as_str() {
        "openai" | "deepseek" => Some(Format::OpenAi),
        "anthropic" => Some(Format::Anthropic),
        "google_genai" | "google" | "gemini" => Some(Format::Gemini),
        _ => None,
    }
}

/// Picks the stream function for the provider of each model.
pub struct ProviderRouter {
    openai: Arc<OpenAiStream>,
    anthropic: Arc<AnthropicStream>,
    gemini: Arc<GeminiStream>,
}

impl Default for ProviderRouter {
    fn default() -> Self {
        Self {
            openai: Arc::new(OpenAiStream::new()),
            anthropic: Arc::new(AnthropicStream::default()),
            gemini: Arc::new(GeminiStream::default()),
        }
    }
}

/// The text a turn fails with when no model is configured (`config.no_model_message`).
/// `setup_flag`: the agent has a `--setup` that writes the file (`pi-python` has; `pi-rust`
/// has not, so it names only the file).
pub fn no_model_message(agent_toml: &str, setup_flag: bool) -> String {
    if setup_flag {
        format!(
            "No model is set. Run the agent with --setup, or add a [model] table to {agent_toml}."
        )
    } else {
        format!("No model is set. Add a [model] table to {agent_toml}.")
    }
}

#[async_trait]
impl StreamFn for ProviderRouter {
    async fn stream(
        &self,
        model: &Model,
        context: LlmContext,
        options: StreamOptions,
    ) -> AssistantStream {
        match format_of(&model.provider) {
            Some(Format::OpenAi) => self.openai.stream(model, context, options).await,
            Some(Format::Anthropic) => self.anthropic.stream(model, context, options).await,
            Some(Format::Gemini) => self.gemini.stream(model, context, options).await,
            None => error_stream(
                model,
                false,
                format!(
                    "pi-rust does not support the provider '{}' (openai, deepseek, anthropic, google_genai)",
                    model.provider
                ),
            ),
        }
    }
}
