//! `pi-rust`'s web tools: `web_search` and `fetch_url`, a port of `packages/pi-web-access`.
//!
//! `pi-python` loads them as an extension when `pi-web-access-py` is installed; `pi-rust` has
//! them built in, after the coding tools.

pub mod address;
pub mod body;
mod entities;
pub mod fetch;
pub mod html;
pub mod net;
pub mod search;

use std::sync::Arc;

use zycode_core::ToolRef;

pub use fetch::FetchUrlTool;
pub use search::WebSearchTool;

/// The web tools, in the order `pi-python` registers them. A session with no search provider
/// ([`search::configured`]) leaves `web_search` out.
pub fn web_tools() -> Vec<ToolRef> {
    vec![
        Arc::new(WebSearchTool::new()) as ToolRef,
        Arc::new(FetchUrlTool::new()) as ToolRef,
    ]
}

/// The slash commands of the extension: advertised for completion, and sent to the model as
/// an ordinary prompt so that it calls the tool. `(name, description)`.
pub const COMMANDS: [(&str, &str); 2] = [
    (search::NAME, search::PROMPT_SNIPPET),
    (fetch::NAME, fetch::PROMPT_SNIPPET),
];
