//! `zycode-core`: the agent loop of `pi-rust`, a faithful port of `pi_agent_core`.
//!
//! This crate has no HTTP client and no UI. Providers live in `zycode-llm`, tools in
//! `zycode-tools`, sessions in `zycode-harness`.

pub mod agent_loop;
pub mod env;
pub mod events;
pub mod messages;
pub mod model;
pub mod panic_scope;
pub mod stream;
pub mod structured;
pub mod sync;
pub mod tool;

pub use agent_loop::{
    AgentContext, AgentLoopConfig, LoopError, LoopHooks, MAX_TURNS_MESSAGE, run_agent_loop,
    run_agent_loop_continue,
};
pub use events::{AgentEvent, AgentEventKind, EventSink};
pub use messages::{
    AssistantMessage, ContentBlock, Message, ReasoningReplay, StopReason, ToolCall,
    ToolResultMessage, Usage, UserContent, UserMessage,
};
pub use model::{Model, ThinkingLevel};
pub use stream::{AssistantEventKind, AssistantMessageEvent, AssistantStream, StreamFn};
pub use tool::{AgentTool, ExecutionMode, ToolAnnotations, ToolRef, ToolResult};
