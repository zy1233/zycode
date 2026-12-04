"""CLI integration tests for ``zycode migrate-home`` and dual-home startup notices (RM-7)."""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli.__main__ import _run_migrate_home, main
from pi_agent_cli.agent import PiAcpAgent
from pi_agent_cli.headless import run_print
from pi_agent_core.home import LEGACY_DIR_NAME, MIGRATION_MARKER, ZYCODE_DIR_NAME
from pi_agent_core.messages import AssistantMessage, TextContent
from pi_agent_core.types import Model


class _FakeConn:
    def __init__(self) -> None:
        self.updates: list[tuple[str, Any]] = []

    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        self.updates.append((session_id, update))

    async def request_permission(self, **kwargs: Any) -> Any:
        raise AssertionError("unexpected permission request")


def _fake_stream_fn(model: Model, context: Any, options: Any) -> Any:
    from pi_agent_core.event_stream import AssistantMessageEventStream

    stream = AssistantMessageEventStream()
    msg = AssistantMessage(
        content=[TextContent(text="ok")],
        api=model.api,
        provider=model.provider,
        model=model.id,
        stopReason="stop",
    )
    stream.push({"type": "done", "reason": "stop", "message": msg})
    return stream


def test_cli_migrate_home_dry_run_and_apply(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    src = tmp_path / ".pi-python"
    dst = tmp_path / ".zycode"
    src.mkdir()
    (src / "agent.toml").write_text("[model]\nprovider = 'mock'\n", encoding="utf-8")

    assert _run_migrate_home(["--source", str(src), "--target", str(dst), "--dry-run"]) == 0
    out = capsys.readouterr().out
    assert "[dry-run]" in out
    assert not dst.exists()

    with pytest.raises(SystemExit) as exc:
        main(["migrate-home", "--source", str(src), "--target", str(dst)])
    assert exc.value.code == 0
    out = capsys.readouterr().out
    assert "copied=1" in out
    assert (dst / "agent.toml").read_text(encoding="utf-8") == "[model]\nprovider = 'mock'\n"
    assert (dst / MIGRATION_MARKER).is_file()
    assert (src / "agent.toml").is_file()


def test_cli_migrate_home_missing_source_returns_nonzero(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    code = _run_migrate_home(
        ["--source", str(tmp_path / "missing"), "--target", str(tmp_path / ".zycode")]
    )
    assert code == 1
    assert "does not exist" in capsys.readouterr().err


@pytest.mark.asyncio
async def test_acp_agent_emits_dual_home_notice_once_when_both_dirs_exist(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    user_home = tmp_path / "user"
    project = tmp_path / "project"
    (user_home / ZYCODE_DIR_NAME).mkdir(parents=True)
    (user_home / LEGACY_DIR_NAME).mkdir(parents=True)
    project.mkdir()
    monkeypatch.setattr(Path, "home", classmethod(lambda cls: user_home))

    agent = PiAcpAgent(stream_fn=_fake_stream_fn)
    conn = _FakeConn()
    agent.on_connect(conn)  # type: ignore[arg-type]

    first = await agent.new_session(cwd=str(project), mcp_servers=[])
    await asyncio.sleep(0.05)
    texts_first = [
        getattr(getattr(u, "content", None), "text", "")
        for sid, u in conn.updates
        if sid == first.session_id
    ]
    assert any("migrate-home" in t for t in texts_first), texts_first

    # Second session in the same process must not repeat the one-time notice.
    second = await agent.new_session(cwd=str(project), mcp_servers=[])
    await asyncio.sleep(0.05)
    texts_second = [
        getattr(getattr(u, "content", None), "text", "")
        for sid, u in conn.updates
        if sid == second.session_id
    ]
    assert not any("migrate-home" in t for t in texts_second), texts_second


@pytest.mark.asyncio
async def test_headless_prints_dual_home_notice_to_stderr_only(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    user_home = tmp_path / "user"
    project = tmp_path / "project"
    (user_home / ZYCODE_DIR_NAME).mkdir(parents=True)
    (user_home / LEGACY_DIR_NAME).mkdir(parents=True)
    project.mkdir()
    monkeypatch.setattr(Path, "home", classmethod(lambda cls: user_home))
    monkeypatch.setenv("PI_USE_MOCK", "1")

    code = await run_print("hi", cwd=project)
    assert code == 0
    captured = capsys.readouterr()
    assert "migrate-home" in captured.err
    assert "migrate-home" not in captured.out
