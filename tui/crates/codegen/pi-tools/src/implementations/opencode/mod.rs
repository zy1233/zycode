//! OpenCode-specific tool implementations.
//!
//! This module contains tools ported from the [sst/opencode] project
//! (`packages/opencode/src/tool/`), which is licensed under the MIT
//! License. Copyright (c) 2025 opencode. See `THIRD_PARTY_NOTICES.md` at
//! the crate root for the full license text.
//!
//! [sst/opencode]: https://github.com/sst/opencode
//!
//! Most tools follow the opencode parameter
//! naming conventions (e.g., `read`/`edit` use `filePath`, `oldString`,
//! `newString`); `write` is the exception — its input was normalized to
//! snake_case (`file_path`) for grok_build consistency.

pub(crate) mod bash;
pub(crate) mod edit;
pub(crate) mod glob;
pub(crate) mod grep;
pub(crate) mod read;
pub(crate) mod skill;
pub(crate) mod todowrite;
pub(crate) mod write;
