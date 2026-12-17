//! pi Computer Hub — unified runtime contract.
//!
//! Single home for the `Tool` trait, `ToolDispatch`, `ToolError`,
//! `ToolNotification`, `ToolSearchIndex`, `ToolCallContext`, `ToolStream`,
//! and the helper constructors that build well-formed streams. Adapters
//! for individual tool sources re-export from here so every tool author
//! sees the same surface.

#![forbid(unsafe_code)]

pub(crate) mod context;
pub(crate) mod dispatch;
pub mod error;
pub(crate) mod notification;
pub(crate) mod render;
pub(crate) mod search;
pub(crate) mod streaming;
pub(crate) mod tool;

pub use context::BehaviorVersion;

pub use context::Cwd;

pub use context::ListToolsContext;

pub use context::ToolCallContext;

pub use context::TraceContext;

pub use context::TypedExtensions;
pub use dispatch::ToolDispatch;
pub use error::ToolError;
pub use error::ToolErrorKind;
pub use notification::BashExecutionBackgrounded;
pub use notification::BashExecutionComplete;
pub use notification::BashExecutionFailed;
pub use notification::BashExecutionTimeout;
pub use notification::BashNotificationBase;
pub use notification::BashOutputChunk;
pub use notification::FileWritten;
pub use notification::LspServerCrashed;
pub use notification::LspServerFailed;
pub use notification::LspServerReady;
pub use notification::LspServerRetrying;
pub use notification::LspServerStarting;
pub use notification::MonitorEvent;
pub use notification::PlanModeEntered;
pub use notification::PlanModeExited;
pub use notification::ScheduledTaskCreated;
pub use notification::ScheduledTaskFired;
pub use notification::ScheduledTaskRemoved;
pub use notification::TaskKind;
pub use notification::TaskSnapshot;
pub use notification::ToolNotification;
pub use notification::ToolNotificationHandle;
pub use notification::UserQuestionAsked;
pub use render::ToolChatCompletion;
pub use render::ToolChatCompletionResponse;
pub use render::ToolCodeExecutionResult;
pub use render::ToolOutput;
pub use search::SearchSnapshot;
pub use search::ServerSummary;
pub use search::ToolIndex;
pub use search::ToolSearchIndex;
pub use search::ToolSearchResult;
pub use tool::ArcTool;
pub use tool::ContentBlock;
pub use tool::Tool;
pub use tool::ToolDyn;
pub use tool::ToolFamily;
pub use tool::ToolProgress;
pub use tool::ToolStream;
pub use tool::ToolStreamItem;
pub use tool::ToolVariant;
pub use tool::TypedToolOutput;
pub use tool::terminal_only;
pub use tool::with_progress;
