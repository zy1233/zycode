//! New-architecture tool implementations (NewTool trait).
//!
//! Each sub-module here contains a tool that implements `NewTool` instead
//! of the old `Tool` trait. During migration, old implementations live in
//! `implementations/<tool>/` and new implementations live in
//! `implementations/grok_build/<tool>/`.
//!
//! The [`register_all()`] function is the single entry-point for wiring up
//! the standard toolset. It inserts shared resources (`Terminal`,
//! `AvailableSkills`, `BashParams`) and registers every built-in tool.
pub mod ask_user_question;
pub(crate) mod bash;
pub(crate) mod enter_plan_mode;
pub mod exit_plan_mode;
pub(crate) mod grep;
pub(crate) mod image_edit;
pub(crate) mod image_gen;
pub(crate) mod kill_task;
pub(crate) mod list_dir;
pub(crate) mod lsp;
pub(crate) mod monitor;
pub(crate) mod read_file;
pub(crate) mod scheduler;
pub(crate) mod search_replace;
pub(crate) mod task;
pub(crate) mod task_output;
pub mod todo;
pub(crate) mod update_goal;
pub mod video_gen;
pub(crate) mod web_fetch;
pub(crate) mod web_search;
pub(crate) mod workflow;
pub use task::is_task_tool_id;
