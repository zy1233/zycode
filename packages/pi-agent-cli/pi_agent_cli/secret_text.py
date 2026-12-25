"""Texts that look like a secret: a note with one is not saved (``memory.py``), and the search
in old sessions hides them (``session_search.py``).

It finds the usual shapes only. It is a help against mistakes, not a guard: a password that is an
ordinary word looks like any other word. ``crates/zycode-acp/src/secret_text.rs`` has the same
patterns (``tests/conformance/memory/secrets.json``).
"""

from __future__ import annotations

import re

HIDDEN_SECRET = "[secret hidden]"

# Each with the text that takes its place. The syntax is the part that Rust's ``regex`` has too.
_PATTERNS: tuple[tuple[re.Pattern[str], str], ...] = tuple(
    (re.compile(pattern), shown)
    for pattern, shown in (
        (
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----"
            r"(?:[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----|[\s\S]*)",
            HIDDEN_SECRET,
        ),
        # The keys of model providers, GitHub, GitLab, Slack, AWS, Google, npm; a JSON web token.
        (r"\bsk-[A-Za-z0-9_-]{16,}", HIDDEN_SECRET),
        (r"\bgh[oprsu]_[A-Za-z0-9]{20,}", HIDDEN_SECRET),
        (r"\bgithub_pat_[A-Za-z0-9_]{20,}", HIDDEN_SECRET),
        (r"\bglpat-[A-Za-z0-9_-]{16,}", HIDDEN_SECRET),
        (r"\bxox[a-z]-[A-Za-z0-9-]{10,}", HIDDEN_SECRET),
        (r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b", HIDDEN_SECRET),
        (r"\bAIza[A-Za-z0-9_-]{30,}", HIDDEN_SECRET),
        (r"\bnpm_[A-Za-z0-9]{30,}", HIDDEN_SECRET),
        (r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*", HIDDEN_SECRET),
        (r"\b([Bb]earer )[A-Za-z0-9._~+/=-]{16,}", rf"\1{HIDDEN_SECRET}"),
        # The password in a URL.
        (r"(://[^/\s:@]+:)[^/\s@]+(@)", rf"\1{HIDDEN_SECRET}\2"),
        # ``password = ...``, ``"api_key": "..."``.
        (
            r"(?i)((?:password|passwd|secret|token|api[_-]?key|access[_-]?key)"
            r"[\"']?[ \t]*[:=][ \t]*[\"']?)[^\s\"',;]{8,}",
            rf"\1{HIDDEN_SECRET}",
        ),
    )
)


def hide_secrets(text: str) -> str:
    """*text* with everything that looks like a secret replaced."""
    for pattern, shown in _PATTERNS:
        text = pattern.sub(shown, text)
    return text


def holds_secret(text: str) -> bool:
    return any(pattern.search(text) for pattern, _ in _PATTERNS)
