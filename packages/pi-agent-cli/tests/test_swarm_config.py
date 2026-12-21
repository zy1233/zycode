"""``[swarm]`` and ``[task]`` of ``agent.toml`` (``docs/specs/2026-12-21-swarm-v1-design.md``
section 5): defaults, bad values, and what the session's tools become."""

from __future__ import annotations

from pathlib import Path

import pytest

from pi_agent_cli.config import load_config
from pi_agent_cli.factory import create_session_harness
from pi_agent_core.tests.mock_stream import mock_text_stream
from pi_agent_harness import JsonlSessionRepo

_TOML = """
[model]
provider = "mock"
id = "main"
"""


def _load(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, extra: str):
    monkeypatch.setenv("PI_HOME", str(tmp_path / "home"))
    (tmp_path / "agent.toml").write_text(_TOML + extra, encoding="utf-8")
    return load_config(tmp_path)


def test_defaults_swarm_off_task_on(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    config = _load(tmp_path, monkeypatch, "")
    assert config.swarm.enabled is False
    assert config.swarm.to_dict() == {
        "enabled": False,
        "workers": 3,
        "rounds": 2,
        "timeout_seconds": 900.0,
        "prefer": False,
    }
    assert config.task.enabled is True


def test_a_full_swarm_table(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    extra = (
        "\n[swarm]\nenabled = true\nworkers = 5\nrounds = 0\ntimeout_seconds = 60\n"
        "prefer = true\n\n[task]\nenabled = false\n"
    )
    config = _load(tmp_path, monkeypatch, extra)
    assert config.swarm.to_dict() == {
        "enabled": True,
        "workers": 5,
        "rounds": 0,
        "timeout_seconds": 60.0,
        "prefer": True,
    }
    assert config.swarm.notes == ()
    assert config.task.enabled is False


def test_bad_values_keep_defaults_with_notes(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    extra = (
        '\n[swarm]\nenabled = "yes"\nworkers = 9\nrounds = true\ntimeout_seconds = -1\n'
        'color = "red"\n\n[task]\nenabled = 1\nmode = "x"\n'
    )
    config = _load(tmp_path, monkeypatch, extra)
    assert config.swarm.to_dict() == {
        "enabled": False,
        "workers": 3,
        "rounds": 2,
        "timeout_seconds": 900.0,
        "prefer": False,
    }
    assert len(config.swarm.notes) == 5
    assert config.task.enabled is True
    assert len(config.task.notes) == 2
    # Notes reach the user with the other configuration notes.
    assert all(note in config.auto.notes for note in config.swarm.notes + config.task.notes)


async def _tools(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, extra: str) -> set[str]:
    config = _load(tmp_path, monkeypatch, extra)
    session = await JsonlSessionRepo(tmp_path / "sessions").create({"cwd": str(tmp_path)})
    harness = await create_session_harness(
        session=session,
        cwd=tmp_path,
        config=config,
        stream_fn=mock_text_stream,
        home=tmp_path / "home",
    )
    assert harness.get_extension_settings("pi-dynamic-workflows") == {
        "task": {"enabled": config.task.enabled},
        "swarm": config.swarm.to_dict(),
    }
    await harness.load_extensions()
    return set(harness.active_tool_names)


async def test_the_default_session_has_task_and_no_swarm(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    tools = await _tools(tmp_path, monkeypatch, "")
    assert "task" in tools and "swarm" not in tools


async def test_the_swarm_row_of_the_comparison(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    extra = "\n[task]\nenabled = false\n\n[swarm]\nenabled = true\nprefer = true\n"
    tools = await _tools(tmp_path, monkeypatch, extra)
    assert "swarm" in tools and "task" not in tools
