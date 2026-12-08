//! What went wrong, in words the user can read, and whether a server is gone (`errors.py`).

use crate::redact::{one_line, redact};
use crate::settings::{MAX_RESULT_BYTES, REASON_LIMIT};

/// How a request to a server failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// The request never left (the stream was closed before it, no connection could be made,
    /// or the server answered that the session is over): it is safe to send it again after a
    /// reconnect.
    Unsent(String),
    /// The connection ended while the request was out: the server may have done the work, so
    /// the request is not sent again.
    Lost(String),
    /// The server answered with a JSON-RPC error.
    Rpc { code: i64, message: String },
    /// The answer could not be read.
    Invalid(String),
    /// The program of a stdio server is not there.
    CommandNotFound,
}

impl RequestError {
    /// The text of the error, as the MCP SDK's exception would give it.
    pub fn message(&self) -> &str {
        match self {
            Self::Unsent(m) | Self::Lost(m) | Self::Invalid(m) => m,
            Self::Rpc { message, .. } => message,
            Self::CommandNotFound => "command not found",
        }
    }

    /// Whether the error says that the server is gone (`connection_lost` is not `None`).
    pub fn connection_lost(&self) -> bool {
        matches!(self, Self::Unsent(_) | Self::Lost(_))
    }
}

/// `StartupTimeout`: a server did not finish its start-up in time.
pub fn startup_timeout_text(seconds: f64) -> String {
    format!(
        "it did not answer within {} s",
        crate::settings::format_g(seconds)
    )
}

/// One line about an error for a user: cleaned of secrets, cut at `limit` characters. The
/// cleaning comes first: a secret that the limit cut in two could not be found any more.
pub fn describe_error_with(text: &str, secrets: &[String], limit: usize, kind: &str) -> String {
    let mut line = one_line(&redact(text, secrets));
    if line.is_empty() {
        line = kind.to_string();
    }
    if line.chars().count() > limit {
        let cut: String = line.chars().take(limit - 3).collect();
        line = format!("{}...", cut.trim_end());
    }
    line
}

/// [`describe_error_with`] at the limit of a reason (300 characters).
pub fn describe_error(text: &str, secrets: &[String]) -> String {
    describe_error_with(text, secrets, REASON_LIMIT, "Error")
}

/// The text of an error that goes to the model: all lines are kept (a server may send a
/// traceback or JSON), secrets are masked, and a very long text is cut.
pub fn error_text_for_model(text: &str, secrets: &[String]) -> String {
    let cleaned = redact(text, secrets);
    let mut text = zycode_safety::pytext::strip(&cleaned).to_string();
    if text.is_empty() {
        text = "RuntimeError".into();
    }
    if text.len() > MAX_RESULT_BYTES {
        let mut end = MAX_RESULT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text = format!("{}\n[Error text cut.]", &text[..end]);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_error_is_one_line_clean_and_short() {
        let text = describe_error_with(
            &format!("boom\nSECRET-TOKEN {}", "x".repeat(500)),
            &["SECRET-TOKEN".into()],
            100,
            "Error",
        );
        assert!(!text.contains('\n') && !text.contains("SECRET-TOKEN") && text.contains("***"));
        assert!(text.chars().count() <= 100 && text.ends_with("..."));
        let cut = describe_error_with(
            &format!("{}SECRET", "x".repeat(95)),
            &["SECRET".into()],
            100,
            "E",
        );
        assert!(!cut.contains("SECRET") && !cut.contains("SEC"));
        assert_eq!(describe_error("", &[]), "Error");
        assert_eq!(startup_timeout_text(60.0), "it did not answer within 60 s");
        assert_eq!(startup_timeout_text(0.5), "it did not answer within 0.5 s");
    }

    #[test]
    fn the_text_for_the_model_keeps_lines_and_is_cut_when_huge() {
        assert_eq!(
            error_text_for_model(
                "Traceback:\n  line 1\n  token=abcd1234\n",
                &["abcd1234".into()]
            ),
            "Traceback:\n  line 1\n  token=***"
        );
        let huge = error_text_for_model(&"é".repeat(40_000), &[]);
        assert!(huge.ends_with("[Error text cut.]") && huge.len() < 60_000);
    }
}
