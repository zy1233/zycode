//! `zycode-acp`: the stdio ACP agent of `pi-rust` (port of `pi_agent_cli`).

pub mod advisor;
pub mod agent;
pub mod agents;
pub mod ask;
pub mod auto;
pub mod btw;
pub mod codemode;
pub mod config;
pub mod context_usage;
pub mod git_context;
pub mod goal;
pub mod mcp_apps;
pub mod memory;
pub mod pdd_kit;
pub mod plan;
pub mod post_edit;
pub mod projection;
pub mod rpc;
pub mod secret_text;
pub mod service;
pub mod session_search;
pub mod swarm;
pub mod system_prompt;
pub mod task;
pub mod token_count;
pub mod trust;

use std::sync::Arc;

use zycode_core::StreamFn;

/// The model of the agent, from the environment, for the ACP program and for a program that runs
/// the agent in its own process (`zypi`, Phase 3 step W2): the mock model when `PI_USE_MOCK=1`
/// (with the second value `true`), else the provider router.
pub fn stream_from_env() -> (Arc<dyn StreamFn>, bool) {
    if std::env::var("PI_USE_MOCK").as_deref() == Ok("1") {
        (Arc::new(mock_stream()), true)
    } else {
        (Arc::new(zycode_llm::ProviderRouter::default()), false)
    }
}

/// The mock model of `PI_USE_MOCK=1`. `PI_TEST_TOOL_CALL` (the JSON of
/// `packages/pi-agent-cli/tests/_tool_agent.py`) makes it call one tool in each turn that has
/// no tool result yet; the tool tests over stdio use it. A value that does not parse is
/// reported and the mock model answers as usual.
fn mock_stream() -> zycode_llm::MockStream {
    let Ok(text) = std::env::var("PI_TEST_TOOL_CALL") else {
        return zycode_llm::MockStream::new();
    };
    match zycode_llm::mock::ScriptedCall::parse(&text) {
        Ok(call) => zycode_llm::MockStream::with_tool_call(call),
        Err(error) => {
            tracing::error!(%error, "PI_TEST_TOOL_CALL is not a tool call; it is not used");
            zycode_llm::MockStream::new()
        }
    }
}
