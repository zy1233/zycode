//! `zycode-llm`: stream functions of `pi-rust` (the LLM boundary, Invariants 4–7).

pub mod mock;
pub mod openai;
pub mod sse;

use std::sync::Arc;

use async_trait::async_trait;
use zycode_core::stream::{LlmContext, StreamOptions, error_stream};
use zycode_core::{AssistantStream, Model, StreamFn};

pub use mock::{MOCK_REPLY, MockStream};
pub use openai::OpenAiStream;

/// Picks the stream function for the provider of each model.
pub struct ProviderRouter {
    openai: Arc<OpenAiStream>,
}

impl Default for ProviderRouter {
    fn default() -> Self {
        Self {
            openai: Arc::new(OpenAiStream::new()),
        }
    }
}

/// The text a turn fails with when no model is configured (`config.no_model_message`).
pub fn no_model_message(agent_toml: &str) -> String {
    format!(
        "No model is set. Run the agent with --setup, or add a [model] table to {agent_toml}."
    )
}

#[async_trait]
impl StreamFn for ProviderRouter {
    async fn stream(
        &self,
        model: &Model,
        context: LlmContext,
        options: StreamOptions,
    ) -> AssistantStream {
        match model.provider.to_ascii_lowercase().as_str() {
            "openai" | "deepseek" => self.openai.stream(model, context, options).await,
            other => error_stream(
                model,
                false,
                format!("pi-rust does not support the provider '{other}' yet"),
            ),
        }
    }
}
