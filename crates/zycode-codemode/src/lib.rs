//! Code mode of `pi-rust`: the model writes one JavaScript program, and the program calls the
//! session's tools. Design: `docs/specs/2027-01-01-rust-code-mode.md`.
//!
//! The crate knows no tool, no permission and no client. It runs a script and gives each tool
//! call of it, with its real arguments, to a [`ToolHost`]. The host checks the call and runs it;
//! a script can do nothing else, because its world has no files, no network, no timers and no
//! processes.
//!
//! - [`vm`]: the JavaScript world. It talks to the outside only in messages ([`protocol`]).
//! - [`worker`]: the process that holds the world: one process for one script. The end of the
//!   process is what stops a script for certain.
//! - [`run`]: one run of a script: the tool calls, their order, the limits and the clock.
//! - [`catalog`]: what a script can find out about the tools.
//! - [`report`]: the text that the model gets.
//!
//! This is not a security sandbox. QuickJS is a C library, and an error in it can become a way
//! out of the script's world into the worker process, which has the rights of the user. Use
//! `zypi --sandbox`, a container or a VM for a project that you do not trust.

pub mod catalog;
pub mod protocol;
pub mod report;
pub mod run;
pub mod vm;
pub mod worker;

pub use catalog::{ToolEntry, ToolMeta, catalog};
pub use protocol::{FailureKind, Image, VmLimits};
pub use run::{CallRecord, CallStatus, Clock, Ending, Limits, Outcome, ToolCall, ToolHost, run};
pub use worker::{Worker, run_if_worker};
