//! Auto mode of pi-rust: the port of `pi_agent_cli.auto_rules`, `auto_reasons` and
//! `auto_classifier`.
//!
//! The rules read a tool call and say ALLOW, ASK, or JUDGE (a model decides: [`classifier`]).
//! They guard what a call writes or runs, not what it reads or sends. They are not a sandbox.

mod bash;
pub mod classifier;
pub mod pydantic;
#[doc(hidden)]
pub mod pyglob;
#[doc(hidden)]
pub mod pyjson;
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

/// The text tests of Python that the session code of Auto uses (`str.isprintable`,
/// `str.isspace`, `str.strip`, `str.split`), with the Unicode of [`PYTHON_UNICODE_VERSION`].
pub mod pytext {
    /// `str.isprintable()` of one character.
    pub fn is_printable(c: char) -> bool {
        crate::pyuni::is_printable(c)
    }

    /// `str.isspace()` of one character.
    pub fn is_space(c: char) -> bool {
        crate::pyuni::is_space(c)
    }

    /// `str.strip()`.
    pub fn strip(text: &str) -> &str {
        crate::pyuni::strip(text)
    }

    /// `str.split()` with no argument: the runs of text between runs of space.
    pub fn split(text: &str) -> impl Iterator<Item = &str> {
        text.split(is_space).filter(|part| !part.is_empty())
    }

    /// `repr(text)` of a `str`: single quotes, unless the text holds one and no double quote;
    /// a character that is not printable is escaped.
    pub fn repr(text: &str) -> String {
        let quote = if text.contains('\'') && !text.contains('"') {
            '"'
        } else {
            '\''
        };
        let mut out = String::from(quote);
        for c in text.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c == quote => {
                    out.push('\\');
                    out.push(c);
                }
                c if !is_printable(c) => {
                    let code = c as u32;
                    if code < 0x100 {
                        out.push_str(&format!("\\x{code:02x}"));
                    } else if code < 0x10000 {
                        out.push_str(&format!("\\u{code:04x}"));
                    } else {
                        out.push_str(&format!("\\U{code:08x}"));
                    }
                }
                c => out.push(c),
            }
        }
        out.push(quote);
        out
    }
}

/// `os.path.expanduser` of this host (`~` and `~user`), as the rules read a path.
pub fn expanduser(path: &str) -> String {
    realfs::expanduser(Flavor::host(), path)
}

/// The Unicode version of the Python whose answers the rules follow.
pub const PYTHON_UNICODE_VERSION: &str = pyuni_tables::UNICODE_VERSION;
