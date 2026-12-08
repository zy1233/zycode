//! Auto mode of pi-rust: the port of `pi_agent_cli.auto_rules` and `auto_reasons`.
//!
//! The rules read a tool call and say ALLOW, ASK, or JUDGE (a model decides). They guard what a
//! call writes or runs, not what it reads or sends. They are not a sandbox.

mod bash;
#[doc(hidden)]
pub mod pyglob;
#[doc(hidden)]
pub mod pypath;
mod pyuni;
mod pyuni_tables;
mod realfs;
pub mod reasons;
pub mod rules;
mod shell;

pub use pypath::Flavor;
pub use realfs::RealFs;
pub use reasons::{Reason, ask_title};
pub use rules::{
    AutoContext, BARRED_KINDS, By, DEFAULT_PROTECTED_GLOBS, FsProbe, Outcome, RuleDecision,
    ToolCall, decide, decide_rules_only, declares_itself_harmless, default_protected_globs,
    is_absolute_folder,
};
pub use shell::may_hold_comment;

/// The Unicode version of the Python whose answers the rules follow.
pub const PYTHON_UNICODE_VERSION: &str = pyuni_tables::UNICODE_VERSION;
