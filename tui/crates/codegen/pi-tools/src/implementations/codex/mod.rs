//! Codex-specific tool implementations.
//!
//! This module contains tools ported from the [openai/codex] project
//! (`codex-rs/core/src/tools/handlers/`), which is licensed under the
//! Apache License, Version 2.0. Copyright 2025 OpenAI. The ports have
//! been modified from the originals; see `THIRD_PARTY_NOTICES.md` at the
//! crate root for the full license text and change notice.
//!
//! Each tool lives in `ToolNamespace::Codex` and is a faithful port of
//! its codex counterpart.
//!
//! [openai/codex]: https://github.com/openai/codex

pub(crate) mod apply_patch;
pub(crate) mod grep_files;
pub(crate) mod list_dir;
pub(crate) mod read_file;
