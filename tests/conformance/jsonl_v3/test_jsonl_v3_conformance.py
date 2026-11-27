"""JSONL v3 bidirectional byte-compatibility conformance tests (Phase 0)."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from pi_agent_core.messages import AssistantMessage
from pi_agent_harness import (
    JsonlSessionRepo,
    JsonlSessionStorage,
    Session,
    UserMessage,
)

DIR = Path(__file__).resolve().parent
EXPECTED = json.loads((DIR / "expected.json").read_text(encoding="utf-8"))


def _role(msg: Any) -> str:
    return getattr(msg, "role", None) or msg.get("role")


def _field(msg: Any, name: str) -> Any:
    return getattr(msg, name, None) if hasattr(msg, name) else msg.get(name)


@pytest.mark.asyncio
@pytest.mark.parametrize("spec", EXPECTED["fixtures"], ids=lambda f: f["file"])
async def test_jsonl_v3_golden_fixture_replay(spec: dict[str, Any]) -> None:
    fixture_path = DIR / spec["file"]
    # Fixtures must be UTF-8 LF JSONL so byte-level expectations match across OSes.
    raw = fixture_path.read_bytes()
    assert b"\r" not in raw
    assert raw.endswith(b"\n")

    storage = await JsonlSessionStorage.open_path(fixture_path)
    session = Session(storage)

    meta = await session.get_metadata()
    assert meta.id == spec["session_id"]
    assert meta.cwd == spec["cwd"]
    assert meta.parentSessionPath == spec["parent_session"]
    assert await session.get_leaf_id() == spec["leaf_id"]

    ctx = await session.build_context()
    assert [_role(m) for m in ctx.messages] == spec["message_roles"]

    if "thinking_level" in spec:
        assert ctx.thinkingLevel == spec["thinking_level"]
    if "model" in spec:
        assert ctx.model == spec["model"]
    if "active_tools" in spec:
        assert ctx.activeToolNames == spec["active_tools"]
    if "extra_field_check" in spec:
        chk = spec["extra_field_check"]
        entry = await session.get_entry(chk["entry_id"])
        assert entry is not None
        assert entry.model_dump(exclude_none=True)[chk["key"]] == chk["value"]
    if "label_check" in spec:
        chk = spec["label_check"]
        assert await session.get_label(chk["target_id"]) == chk["label"]
    if "compaction_summary" in spec:
        assert _field(ctx.messages[0], "summary") == spec["compaction_summary"]
    if "branch_summary" in spec:
        assert _field(ctx.messages[-1], "summary") == spec["branch_summary"]


@pytest.mark.asyncio
async def test_jsonl_v3_roundtrip_emits_valid_v3_schema_and_reloads(tmp_path: Path) -> None:
    repo = JsonlSessionRepo(tmp_path)
    session = await repo.create({"cwd": "/workspace/roundtrip"})
    await session.append_thinking_level_change("medium")
    await session.append_model_change("openai", "gpt-4o-mini")
    u1 = await session.append_message(UserMessage(content="turn one", timestamp=1000))
    await session.append_message(
        AssistantMessage(
            content=[{"type": "text", "text": "reply one"}],
            provider="openai",
            model="gpt-4o-mini",
            stopReason="stop",
            timestamp=1001,
        )
    )
    await session.append_label(u1, "v1-start")

    files = list(tmp_path.rglob("*.jsonl"))
    assert len(files) == 1
    raw = files[0].read_bytes()
    assert b"\r" not in raw
    assert raw.endswith(b"\n")
    lines = [json.loads(line) for line in raw.decode("utf-8").splitlines()]
    assert lines[0]["type"] == "session"
    assert lines[0]["version"] == 3
    assert lines[0]["cwd"] == "/workspace/roundtrip"

    reloaded = Session(await JsonlSessionStorage.open_path(files[0]))
    ctx = await reloaded.build_context()
    assert ctx.thinkingLevel == "medium"
    assert [_role(m) for m in ctx.messages] == ["user", "assistant"]
    assert await reloaded.get_label(u1) == "v1-start"
