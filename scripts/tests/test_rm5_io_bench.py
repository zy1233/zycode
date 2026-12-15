"""``scripts/rm5_io_bench.py``: the input it makes is a pi v3 session that ``pi_agent_harness``
reads, and its ``pi-python`` run writes every message and finds a compaction cut."""

from __future__ import annotations

import asyncio
import importlib.util
import json
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "rm5_io_bench.py"


@pytest.fixture(scope="module")
def mod():
    spec = importlib.util.spec_from_file_location("rm5_io_bench", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_input_is_a_readable_session(mod, tmp_path: Path) -> None:
    from pi_agent_harness.session.jsonl_storage import JsonlSessionStorage

    path = tmp_path / "input.jsonl"
    mod.make_input(path, 10)
    storage = asyncio.run(JsonlSessionStorage.open_path(path))
    entries = asyncio.run(storage.get_entries())
    assert len(entries) == 10
    assert [e.message["role"] for e in entries[:4]] == [
        "user",
        "assistant",
        "toolResult",
        "assistant",
    ]
    assert asyncio.run(storage.get_leaf_id()) == "0000000a"


def test_python_run(mod, tmp_path: Path) -> None:
    path = tmp_path / "input.jsonl"
    mod.make_input(path, 400)
    work = tmp_path / "work"
    result = asyncio.run(mod.python_run(path, work))
    assert result["messages"] == 400
    assert result["summarized_messages"] + result["kept_messages"] == 400
    assert result["summarized_messages"] > 0
    for step in mod.STEPS:
        assert result[step] > 0
    # Four session files (two warm-up runs and two measured ones), each with every message.
    files = sorted(work.glob("*.jsonl"))
    assert len(files) == 4
    for file in files:
        lines = file.read_text(encoding="utf-8").splitlines()
        assert json.loads(lines[0])["type"] == "session"
        assert len(lines) == 401
