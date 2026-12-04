"""Stress probes for task t2 (``skill_invocation_command`` and where clients show it)."""

from __future__ import annotations

import json
from types import SimpleNamespace

import pytest

import pi_agent_harness
from pi_agent_cli.events import project_message_replay, project_steered_user_message
from pi_agent_cli.session_list import read_session_preview
from pi_agent_harness.skills import Skill, format_skill_invocation, skill_invocation_command


def _skill(name="review", content="Check the diff.\n\nBe brief.", path="/s/review/SKILL.md"):
    return Skill(name=name, description="d", content=content, filePath=path)


@pytest.mark.parametrize(
    "path",
    [
        "/s/review/SKILL.md",
        "/my skills/a b/SKILL.md",
        "C:\\Users\\Me\\My Skills\\review\\SKILL.md",
        "relative/review/SKILL.md",
    ],
)
@pytest.mark.parametrize("args", [None, "", "x", "a  b", "line one\nline two\n\nline four"])
def test_probe_round_trip(path, args):
    text = format_skill_invocation(_skill(path=path), args)
    expected = "/skill:review" + (f" {args.strip()}" if args and args.strip() else "")
    assert skill_invocation_command(text) == expected


def test_probe_names_with_dashes_and_dots():
    for name in ("my-skill", "v1.2", "a_b"):
        assert skill_invocation_command(format_skill_invocation(_skill(name=name))) == (
            f"/skill:{name}"
        )


def test_probe_empty_and_odd_skill_text():
    for content in ("", "\n", "Additional instructions:\nnot from the user"):
        text = format_skill_invocation(_skill(content=content), "user args")
        assert skill_invocation_command(text) == "/skill:review user args"


@pytest.mark.parametrize(
    "text",
    [
        "",
        "hi",
        "/skill:review",
        "Use skill `review`.",
        "Use skill `review`.\nReferences are relative to /s.",
        " Use skill `review`.\nReferences are relative to /s.\n\nbody",
        "Use skill `review`.\nsomething else\n\nbody",
        "Use skill ``.\nReferences are relative to /s.\n\nbody",
    ],
)
def test_probe_other_text_is_none(text):
    assert skill_invocation_command(text) is None


def test_probe_exported_from_the_package():
    assert pi_agent_harness.skill_invocation_command is skill_invocation_command


def _user(text):
    return {"role": "user", "content": [{"type": "text", "text": text}], "timestamp": 1}


def test_probe_replay_and_steer_show_the_typed_line():
    text = format_skill_invocation(_skill(), "focus  on tests")
    chunks = [
        u for u in project_message_replay(_user(text)) if u.session_update == "user_message_chunk"
    ]
    assert [c.content.text for c in chunks] == ["/skill:review focus  on tests"]
    steered = project_steered_user_message(SimpleNamespace(**_user(text), timestamp_ms=1))
    assert steered is not None and steered.content.text == "/skill:review focus  on tests"


def test_probe_replay_of_a_plain_message_is_unchanged():
    chunks = [
        u
        for u in project_message_replay(_user("hello there"))
        if u.session_update == "user_message_chunk"
    ]
    assert [c.content.text for c in chunks] == ["hello there"]


def test_probe_list_title(tmp_path):
    path = tmp_path / "s.jsonl"
    header = {
        "type": "session",
        "version": 3,
        "id": "x",
        "timestamp": "2026-01-01T00:00:00Z",
        "cwd": "/w",
    }
    entry = {
        "type": "message",
        "id": "1",
        "parentId": None,
        "timestamp": "2026-01-01T00:00:01Z",
        "message": _user(format_skill_invocation(_skill(content="x" * 5000), "a\nb")),
    }
    path.write_text(json.dumps(header) + "\n" + json.dumps(entry) + "\n", encoding="utf-8")
    preview = read_session_preview(path, "2026-01-01T00:00:00Z")
    assert preview.title == "/skill:review a b"
