//! Every `session/prompt` gets an answer, also when the turn panics (review finding 1).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc;
use zycode_acp::agent::Agent;
use zycode_acp::rpc::Connection;
use zycode_core::stream::{LlmContext, StreamOptions};
use zycode_core::{AssistantStream, Model, StreamFn};

/// A model stream that panics, like a bug in a stream function.
struct Panicky;

#[async_trait]
impl StreamFn for Panicky {
    async fn stream(
        &self,
        _model: &Model,
        _context: LlmContext,
        _options: StreamOptions,
    ) -> AssistantStream {
        panic!("the stream broke");
    }
}

#[tokio::test]
async fn a_turn_that_panics_is_answered_and_frees_the_session() {
    let home = tempfile::tempdir().unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let conn = Arc::new(Connection::new(tx));
    let agent = Arc::new(Agent::new(
        conn,
        home.path().to_path_buf(),
        Arc::new(Panicky),
        true,
    ));
    let new = agent
        .handle_request("session/new", json!({"cwd": home.path(), "mcpServers": []}))
        .await
        .unwrap();
    let session = new["sessionId"].as_str().unwrap().to_string();
    // Python answers an uncaught error with -32603, and the next prompt is not `busy`.
    for _ in 0..2 {
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            agent.handle_request(
                "session/prompt",
                json!({"sessionId": session, "prompt": [{"type": "text", "text": "hi"}]}),
            ),
        )
        .await
        .expect("the prompt is answered");
        let error = answer.unwrap_err();
        assert_eq!(error.code, -32603);
        assert!(
            error.data.unwrap().to_string().contains("the stream broke"),
            "the error says why"
        );
    }
}
