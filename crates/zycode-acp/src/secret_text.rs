//! Texts that look like a secret: a note with one is not saved ([`crate::memory`]), and the search
//! in old sessions hides them ([`crate::session_search`]).
//!
//! It finds the usual shapes only. It is a help against mistakes, not a guard.
//! `pi_agent_cli/secret_text.py` has the same patterns (`tests/conformance/memory/secrets.json`).

use std::sync::LazyLock;

use regex::Regex;

static PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----(?:[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----|[\s\S]*)",
            "[secret hidden]",
        ),
        // The keys of model providers, GitHub, GitLab, Slack, AWS, Google, npm; a JSON web token.
        (r"\bsk-[A-Za-z0-9_-]{16,}", "[secret hidden]"),
        (r"\bgh[oprsu]_[A-Za-z0-9]{20,}", "[secret hidden]"),
        (r"\bgithub_pat_[A-Za-z0-9_]{20,}", "[secret hidden]"),
        (r"\bglpat-[A-Za-z0-9_-]{16,}", "[secret hidden]"),
        (r"\bxox[a-z]-[A-Za-z0-9-]{10,}", "[secret hidden]"),
        (r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b", "[secret hidden]"),
        (r"\bAIza[A-Za-z0-9_-]{30,}", "[secret hidden]"),
        (r"\bnpm_[A-Za-z0-9]{30,}", "[secret hidden]"),
        (
            r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*",
            "[secret hidden]",
        ),
        (
            r"\b([Bb]earer )[A-Za-z0-9._~+/=-]{16,}",
            "${1}[secret hidden]",
        ),
        // The password in a URL.
        (r"(://[^/\s:@]+:)[^/\s@]+(@)", "${1}[secret hidden]${2}"),
        // `password = ...`, `"api_key": "..."`.
        (
            r#"(?i)((?:password|passwd|secret|token|api[_-]?key|access[_-]?key)["']?[ \t]*[:=][ \t]*["']?)[^\s"',;]{8,}"#,
            "${1}[secret hidden]",
        ),
    ]
    .into_iter()
    .map(|(pattern, shown)| (Regex::new(pattern).expect("a valid pattern"), shown))
    .collect()
});

/// `text` with everything that looks like a secret replaced.
pub fn hide_secrets(text: &str) -> String {
    let mut out = text.to_string();
    for (pattern, shown) in PATTERNS.iter() {
        if pattern.is_match(&out) {
            out = pattern.replace_all(&out, *shown).into_owned();
        }
    }
    out
}

pub fn holds_secret(text: &str) -> bool {
    PATTERNS.iter().any(|(pattern, _)| pattern.is_match(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shapes_are_those_of_the_shared_table() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/conformance/memory/secrets.json");
        let table: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in table["cases"].as_array().unwrap() {
            let (text, shown) = (
                case["text"].as_str().unwrap(),
                case["shown"].as_str().unwrap(),
            );
            assert_eq!(hide_secrets(text), shown);
            assert_eq!(holds_secret(text), text != shown, "{text}");
        }
    }
}
