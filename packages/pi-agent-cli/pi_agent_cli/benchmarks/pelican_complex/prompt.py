"""The prompt of the complex Pelican benchmark.

The text is in ``prompt.txt``, next to this file, with LF line ends. The model gets it as it
is. It has no answers: the answer key is in ``key.py`` and is used only when a result is scored.
"""

from __future__ import annotations

import hashlib
from pathlib import Path

PROMPT_FILE = Path(__file__).with_name("prompt.txt")


def load_prompt(path: Path = PROMPT_FILE) -> str:
    """The prompt text: CRLF becomes LF, and the white space around the text is cut off."""
    text = path.read_text(encoding="utf-8")
    return text.replace("\r\n", "\n").replace("\r", "\n").strip()


def prompt_sha256(prompt: str) -> str:
    """The SHA-256 of the prompt as UTF-8. A report names it, so two runs can be compared."""
    return hashlib.sha256(prompt.encode("utf-8")).hexdigest()


PELICAN_COMPLEX_PROMPT = load_prompt()
