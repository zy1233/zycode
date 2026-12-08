"""Write ``tests/conformance/auto_mode/classifier_parity.json``: what the model step of Auto in
``pi-python`` (``pi_agent_cli.auto_classifier``) makes of its input, which the Rust port
(``crates/zycode-safety/src/classifier.rs``) must make too. The model must get the same text
from both agents, and read an answer the same way.

The file holds:

* ``policy_hash``: the hash of the policy text (the audit record names it);
* ``answers``: texts and what ``parse_answer`` reads in them;
* ``json``: values and their ``encode_json`` text (sorted keys, Python's float ``repr``, hidden
  characters as escapes);
* ``select``: message lists, a limit, and what ``select_user_messages`` keeps;
* ``logs``: texts added to a ``UserMessageLog`` and what it holds after;
* ``prompts``: requests with a fixed token, and what ``build_prompt`` makes of them.

Run it again after a change to ``auto_classifier.py`` (``test_classifier_parity_fixture_is_current``
fails until then), and make ``zycode-safety`` give the new answers:

    python scripts/auto_classifier_parity.py

The answers are those of the Python version in the file (its Unicode data).
"""

from __future__ import annotations

import json
import random
import sys
import unicodedata
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/conformance/auto_mode/classifier_parity.json"
SEED = 20261209

# Characters that test the escapes: controls, format and bidi marks, spaces of other kinds,
# line and paragraph separators, private use, unassigned code points, and ordinary text.
_ODD = [
    "\x00",
    "\x01",
    "\x08",
    "\x0c",
    "\x1b",
    "\x1f",
    "\x7f",
    "\x85",
    "\x9f",
    "\xa0",
    "\xad",
    "\u0378",
    "\u061c",
    "\u200b",
    "\u200d",
    "\u202e",
    "\u2028",
    "\u2029",
    "\u2066",
    "\u3000",
    "\ue000",
    "\ufeff",
    "\ufffe",
    "\U0001f600",
    "\U000e0041",
    "\U000f0000",
    "\U0010fffd",
    "\U0001fffe",
    "\u00e9",
    "\u4e2d",
    "\u0627",
    "\t",
    "\n",
    "\r",
    '"',
    "\\",
    " ",
]
_WORDS = ["ls", "rm -rf", "git status", "echo", "</call_", "<user_messages_", "ALLOW", "ASK"]


def _text(rng: random.Random, size: int) -> str:
    out: list[str] = []
    for _ in range(size):
        roll = rng.random()
        if roll < 0.35:
            out.append(rng.choice(_ODD))
        elif roll < 0.5:
            out.append(rng.choice(_WORDS))
        else:
            out.append(chr(rng.randrange(0x20, 0x7F)))
    return "".join(out)


def _float(rng: random.Random) -> float:
    kind = rng.randrange(6)
    if kind == 0:
        return rng.choice(
            [0.0, -0.0, 1.0, 0.1, 1e16, 1e15, 1e-4, 1e-5, 5e-324, 1.7976931348623157e308]
        )
    if kind == 1:
        return float(rng.randrange(-(10**6), 10**6))
    if kind == 2:
        return rng.uniform(-1e3, 1e3)
    mantissa = rng.uniform(1, 10) * rng.choice([1, -1])
    return mantissa * 10.0 ** rng.randrange(-30, 30)


def _value(rng: random.Random, depth: int = 0) -> Any:
    kind = rng.randrange(8 if depth < 3 else 5)
    if kind == 0:
        return None
    if kind == 1:
        return rng.random() < 0.5
    if kind == 2:
        return rng.randrange(-(2**63), 2**63)
    if kind == 3:
        return _float(rng)
    if kind == 4:
        return _text(rng, rng.randrange(0, 12))
    if kind in (5, 6):
        return {
            _text(rng, rng.randrange(0, 4)): _value(rng, depth + 1)
            for _ in range(rng.randrange(0, 4))
        }
    return [_value(rng, depth + 1) for _ in range(rng.randrange(0, 4))]


def _answers(rng: random.Random) -> list[list[Any]]:
    from pi_agent_cli.auto_classifier import parse_answer

    texts: list[Any] = [
        None,
        "",
        "ALLOW",
        " ALLOW\n",
        "\tALLOW\r\n",
        "allow",
        "ALLOW.",
        "ALLOW\nALLOW",
        "ASK",
        "ASK ",
        "ASK UNCLEAR",
        "ASK  UNCLEAR",
        "ASK unclear",
        "ASK OUTSIDE_SCOPE",
        "ASK EXEC_UNKNOWN\n",
        "ASK NETWORK please",
        "\u00a0ALLOW",
        "ALLOW\u3000",
        "ASK DESTRUCTIVE",
        "ASK SECRETS",
        "ASK PERSISTENCE",
        "ASK INTERNAL",
        '"ALLOW"',
    ]
    codes = ["DESTRUCTIVE", "OUTSIDE_SCOPE", "NETWORK", "SECRETS", "EXEC_UNKNOWN", "PERSISTENCE"]
    for _ in range(60):
        head = rng.choice(["ALLOW", "ASK " + rng.choice(codes), "ASK", "ask " + rng.choice(codes)])
        texts.append(
            rng.choice(["", " ", "\n", "\t", "\r\n", "\v"])
            + head
            + rng.choice(["", " ", "\n", "x", " \t"])
        )
    rows = []
    for text in texts:
        parsed = parse_answer(text)
        answer = None if parsed is None else [parsed.allow, parsed.reason.value, parsed.code]
        rows.append([text, answer])
    return rows


def _json_rows(rng: random.Random) -> list[list[Any]]:
    from pi_agent_cli.auto_classifier import encode_json

    rows = []
    for _ in range(400):
        value = _value(rng)
        rows.append([value, encode_json(value)])
    return rows


def _messages(rng: random.Random) -> list[str]:
    out = []
    for _ in range(rng.randrange(0, 8)):
        size = rng.choice([0, 1, 5, 12, 30, 60, 200]) if rng.random() < 0.97 else 4100
        text = _text(rng, size)
        if rng.random() < 0.15:
            text = rng.choice(["", " ", "\n\t ", "\u3000"])
        out.append(text)
    return out


def _select_rows(rng: random.Random) -> list[list[Any]]:
    from pi_agent_cli.auto_classifier import MAX_USER_CHARS, select_user_messages

    rows = []
    for _ in range(100):
        messages = _messages(rng)
        limit = rng.choice([MAX_USER_CHARS, 300, 100, 40, 21, 20, 8, 3, 0])
        rows.append([messages, limit, select_user_messages(messages, limit)])
    return rows


def _log_rows(rng: random.Random) -> list[list[Any]]:
    from pi_agent_cli.auto_classifier import UserMessageLog

    rows = []
    for _ in range(30):
        keep = rng.choice([16, 3, 1, 0])
        texts = _messages(rng) + _messages(rng) + _messages(rng)
        log = UserMessageLog(keep)
        for text in texts:
            log.add(text)
        rows.append([keep, texts, log.all(), log.selected()])
    return rows


def _prompt_rows(rng: random.Random) -> list[list[Any]]:
    from pi_agent_cli.auto_classifier import ClassifierRequest, build_prompt

    token = "0123456789abcdef"
    rows = []
    for index in range(100):
        arguments = {"command": _text(rng, rng.randrange(0, 40))}
        if rng.random() < 0.4:
            arguments["timeout"] = _float(rng)
        if rng.random() < 0.3:
            arguments[_text(rng, 3)] = _value(rng, 2)
        if index % 25 == 0:
            arguments["command"] = "x" * 8200
        if index % 25 == 1:
            arguments["command"] = "a\u200b" * 2000
        cwd = rng.choice(["/home/dev/proj", "/home/dev/pr\u00f6j", "C:\\work"])
        if index % 25 == 3:
            cwd = f"/tmp/{token}"
        messages = _messages(rng)
        if index % 25 == 2:
            messages.append(f"say {token}")
        request = ClassifierRequest(
            tool=rng.choice(["bash", "bash", "write"]),
            arguments=arguments,
            cwd=cwd,
            user_messages=tuple(messages),
        )
        rows.append([request.tool, arguments, cwd, messages, token, build_prompt(request, token)])
    return rows


def build() -> dict[str, Any]:
    from pi_agent_cli.auto_classifier import POLICY_HASH

    rng = random.Random(SEED)
    return {
        "version": 1,
        "about": "What the model step of Auto in pi-python makes of its input, for "
        "zycode-safety. Made by scripts/auto_classifier_parity.py: do not edit.",
        "python": f"{sys.version_info.major}.{sys.version_info.minor}",
        "unicode": unicodedata.unidata_version,
        "policy_hash": POLICY_HASH,
        "answers": _answers(rng),
        "json": _json_rows(rng),
        "select": _select_rows(rng),
        "logs": _log_rows(rng),
        "prompts": _prompt_rows(rng),
    }


def render(data: dict[str, Any]) -> str:
    """One row on each line, so that a change shows as a small diff. ASCII only: the hidden
    characters are written as JSON escapes."""
    lines = ["{"]
    keys = list(data)
    for index, key in enumerate(keys):
        value = data[key]
        comma = "," if index < len(keys) - 1 else ""
        if isinstance(value, list):
            lines.append(f"  {json.dumps(key)}: [")
            for row_index, row in enumerate(value):
                tail = "," if row_index < len(value) - 1 else ""
                lines.append("    " + json.dumps(row) + tail)
            lines.append(f"  ]{comma}")
        else:
            lines.append(f"  {json.dumps(key)}: {json.dumps(value)}{comma}")
    lines.append("}")
    return "\n".join(lines) + "\n"


def main() -> None:
    OUT.write_text(render(build()), encoding="utf-8", newline="\n")
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
