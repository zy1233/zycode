//! The scripted test model: every call answers `Hello from mock` (`mock_stream.py`).

use async_trait::async_trait;
use zycode_core::stream::{LlmContext, PartialBuilder, StreamOptions, stream_of};
use zycode_core::{AssistantStream, Model, StopReason, StreamFn};

pub const MOCK_REPLY: &str = "Hello from mock";

pub struct MockStream;

#[async_trait]
impl StreamFn for MockStream {
    async fn stream(
        &self,
        model: &Model,
        _context: LlmContext,
        _options: StreamOptions,
    ) -> AssistantStream {
        let mut b = PartialBuilder::new(model);
        b.start();
        b.text_delta(MOCK_REPLY);
        b.done(StopReason::Stop);
        stream_of(b.drain())
    }
}
