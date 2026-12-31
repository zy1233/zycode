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
        "max_workers": 6,
        "rounds": 2,
        "timeout_seconds": 1800.0,
    }
    assert config.task.enabled is True


def test_a_full_swarm_table(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    extra = (
        "\n[swarm]\nenabled = true\nworkers = 5\nrounds = 0\ntimeout_seconds = 60\n"
        "\n[task]\nenabled = false\n"
    )
    config = _load(tmp_path, monkeypatch, extra)
    assert config.swarm.to_dict() == {
        "enabled": True,
        "workers": 5,
        "max_workers": 6,
        "rounds": 0,
        "timeout_seconds": 60.0,
    }
    assert config.swarm.notes == ()
    assert config.task.enabled is False


def test_max_workers_raises_and_lowers_worker_ceiling(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    raised = _load(tmp_path, monkeypatch, "\n[swarm]\nmax_workers = 12\nworkers = 8\n")
    assert raised.swarm.to_dict() == {
        "enabled": False,
        "workers": 8,
        "max_workers": 12,
        "rounds": 2,
        "timeout_seconds": 1800.0,
    }
    assert raised.swarm.notes == ()

    # Lowering max_workers below the default 3 caps the default workers without a note.
    lowered = _load(tmp_path, monkeypatch, "\n[swarm]\nmax_workers = 2\n")
    assert lowered.swarm.max_workers == 2
    assert lowered.swarm.workers == 2
    assert lowered.swarm.notes == ()

    # Explicit workers above max_workers falls back to min(3, max_workers) with a note.
    too_many = _load(tmp_path, monkeypatch, "\n[swarm]\nmax_workers = 2\nworkers = 5\n")
    assert too_many.swarm.max_workers == 2
    assert too_many.swarm.workers == 2
    assert too_many.swarm.notes == (
        "workers in [swarm] must be a whole number from 1 to 2. The swarm uses 2.",
    )

    # max_workers above the hard safety cap (32) falls back to 6 with a note.
    bad_max = _load(tmp_path, monkeypatch, "\n[swarm]\nmax_workers = 99\n")
    assert bad_max.swarm.max_workers == 6
    assert bad_max.swarm.notes == (
        "max_workers in [swarm] must be a whole number from 1 to 32. The swarm uses 6.",
    )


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
        "max_workers": 6,
        "rounds": 2,
        "timeout_seconds": 1800.0,
    }
    assert len(config.swarm.notes) == 5
    assert (
        "timeout_seconds in [swarm] must be a number above 0. The swarm uses 1800."
        in config.swarm.notes
    )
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
    extra = "\n[task]\nenabled = false\n\n[swarm]\nenabled = true\n"
    tools = await _tools(tmp_path, monkeypatch, extra)
    assert "swarm" in tools and "task" not in tools


def test_prefer_was_removed(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """``prefer`` asked the model to call ``swarm`` by itself; two models did not (design
    record section 6.2). The user now turns swarm mode on with ``/swarm``."""
    config = _load(tmp_path, monkeypatch, "\n[swarm]\nprefer = true\n")
    assert "prefer" not in config.swarm.to_dict()
    assert len(config.swarm.notes) == 1
    assert "/swarm on or /swarm <job>" in config.swarm.notes[0]


async def test_slash_swarm_turns_swarm_mode_on_for_the_session(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """With no ``[swarm]`` table, ``/swarm <job>`` gives the model the tool and the sentence that
    asks for it; later turns keep the tool and the mode line until ``/swarm off``."""
    from pi_dynamic_workflows.swarm import COMMAND_INSTRUCTION, MODE_GUIDELINE

    offered: list[set[str]] = []
    users: list[str] = []
    systems: list[str] = []

    async def stream(model, context, options=None):
        offered.append({tool.name for tool in context.tools})
        systems.append(context.system_prompt or "")
        last = [m for m in context.messages if getattr(m, "role", None) == "user"][-1]
        content = last.content
        users.append(content if isinstance(content, str) else content[0]["text"])
        return await mock_text_stream(model, context, options)

    config = _load(tmp_path, monkeypatch, "")
    session = await JsonlSessionRepo(tmp_path / "sessions").create({"cwd": str(tmp_path)})
    harness = await create_session_harness(
        session=session, cwd=tmp_path, config=config, stream_fn=stream, home=tmp_path / "home"
    )
    await harness.prompt("Hello")
    await harness.prompt("/swarm Add a CLI and its tests.")
    await harness.prompt("Now rename the CLI.")
    await harness.prompt("/swarm off")
    await harness.prompt("What changed?")
    assert ["swarm" in names for names in offered] == [False, True, True, False]
    assert [MODE_GUIDELINE in system for system in systems] == [False, True, True, False]
    assert users[1] == f"{COMMAND_INSTRUCTION}\n\nAdd a CLI and its tests."
    assert users[2] == "Now rename the CLI."
