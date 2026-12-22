"""Rules for the desktop app UI (`apps/zycode-app`) that its headless `nsh test` run cannot see.

The headless engine has no platform text input, so it never auto-capitalizes or auto-corrects.
A real macOS NSTextView does, and it changed what a user typed in the chat composer: `hello`
reached the model as `Hello`. The multiline input (NSTextView) ignores `autoCapitalize` and
capitalizes as part of the system's corrections, so it needs `autoCorrect={false}` too.
"""

from __future__ import annotations

import json
import re
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
APP = REPO / "apps" / "zycode-app"
ADE = APP / "src" / "ade"

INPUT_TAG = re.compile(r"<Input\b(?P<attrs>.*?)/>", re.DOTALL)


def test_every_input_turns_auto_capitalize_and_auto_correct_off() -> None:
    """The app's inputs hold prompts for a coding agent, paths, URLs, model ids and commands.

    None of it is prose that a platform should capitalize."""
    offenders: list[str] = []
    seen = 0
    for path in sorted(ADE.glob("*.tsx")):
        text = path.read_text(encoding="utf-8")
        for match in INPUT_TAG.finditer(text):
            seen += 1
            attrs = match.group("attrs")
            if 'autoCapitalize="none"' not in attrs or "autoCorrect={false}" not in attrs:
                line = text.count("\n", 0, match.start()) + 1
                offenders.append(f"{path.relative_to(REPO)}:{line}")
    assert seen > 0, "found no <Input> in src/ade: the pattern in this test is out of date"
    assert not offenders, (
        'every <Input> in apps/zycode-app/src/ade needs autoCapitalize="none" and '
        "autoCorrect={false} (nsh turns both on, and the system then turns the first letter of a "
        "prompt into a capital); missing at: " + ", ".join(offenders)
    )


def _flatten(prefix: str, node: object, out: dict[str, str]) -> None:
    if isinstance(node, dict):
        for key, value in node.items():
            _flatten(f"{prefix}.{key}" if prefix else key, value, out)
    else:
        out[prefix] = str(node)


def test_state_labels_exist_in_both_languages() -> None:
    """`stateLabel()` shows a session or tool status and the permission mode in the user's language.

    A value without a translation in one language shows an empty text or a raw key there."""
    wanted = {
        "states.session.idle",
        "states.session.busy",
        "states.session.aborting",
        "states.tool.pending",
        "states.tool.in_progress",
        "states.tool.running",
        "states.tool.completed",
        "states.tool.failed",
        "states.mode.ask",
        "states.mode.auto",
        "states.mode.always-approve",
    }
    for name in ("en", "zh", "ja", "ko", "fr", "es"):
        flat: dict[str, str] = {}
        _flatten("", json.loads((APP / "locales" / f"{name}.json").read_text("utf-8")), flat)
        missing = sorted(wanted - flat.keys())
        assert not missing, f"locales/{name}.json lacks {missing}"
        empty = sorted(k for k in wanted if not flat[k].strip())
        assert not empty, f"locales/{name}.json has empty text for {empty}"
    en: dict[str, str] = {}
    _flatten("", json.loads((APP / "locales" / "en.json").read_text("utf-8")), en)
    # The English text stays the raw value: tests and docs read `status=idle` and `ask · think:`.
    assert en["states.session.idle"] == "idle"
    assert en["states.mode.ask"] == "ask"


def test_the_status_lines_of_the_diff_page_are_translated() -> None:
    """A Windows test of 1.9.0 found these lines in English in four languages."""
    lines = ("diff.statusSummary", "diff.workspaceLabel", "diff.metaLine")
    texts: dict[str, dict[str, str]] = {}
    for name in ("en", "zh", "ja", "ko", "fr", "es"):
        flat: dict[str, str] = {}
        _flatten("", json.loads((APP / "locales" / f"{name}.json").read_text("utf-8")), flat)
        texts[name] = {key: flat[key] for key in lines}
    for name, text in texts.items():
        for key in lines:
            assert re.findall(r"%\{\w+\}", text[key]) == re.findall(
                r"%\{\w+\}", texts["en"][key]
            ), f"locales/{name}.json: {key} has other values than en.json"
            if name != "en":
                assert text[key] != texts["en"][key], f"locales/{name}.json: {key} is in English"
