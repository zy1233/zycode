"""Tests for U1 aborted event projection, [skills].disabled, built-in /compact, and daemon_cli."""

from __future__ import annotations

import ast
import asyncio
import json
import socket
import sys
import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import pytest
from acp.helpers import text_block
from acp.schema import ClientCapabilities

from pi_agent_cli import __main__ as cli_main
from pi_agent_cli import daemon_cli
from pi_agent_cli.agent import PiAcpAgent
from pi_agent_cli.config import CliConfig, load_config
from pi_agent_cli.events import project_event
from pi_agent_cli.factory import load_session_resources
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.extensions import ExtensionLoader
from pi_agent_core.messages import AssistantMessage, Usage
from pi_agent_core.types import DoneEvent, Model, StartEvent, TextDeltaEvent


@pytest.fixture(autouse=True)
def _isolated(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(ExtensionLoader, "discover_entry_points", lambda self: [])


@dataclass
class _FakeMessageEndEvent:
    message: AssistantMessage
    type: str = "message_end"


class _RecordingClient:
    def __init__(self) -> None:
        self.updates: list[tuple[str, Any]] = []

    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        self.updates.append((session_id, update))


def _text_stream(model: Model, text: str) -> AssistantMessageEventStream:
    stream = AssistantMessageEventStream()
    final = AssistantMessage(
        content=[{"type": "text", "text": text}],
        api=model.api,
        provider=model.provider,
        model=model.model_id,
        usage=Usage(),
        stopReason="stop",
    )
    stream.push(StartEvent(partial=final.model_copy(deep=True)))
    stream.push(TextDeltaEvent(content_index=0, delta=text, partial=final))
    stream.push(DoneEvent(partial=final, reason="stop"))
    stream.set_final_message(final)
    stream.end()
    return stream


# ---------------------------------------------------------------------------
# 1. U1: aborted message_end suppresses "Error: ..." chunk
# ---------------------------------------------------------------------------


def test_aborted_message_end_emits_no_error_chunk():
    aborted = AssistantMessage(
        content=[],
        stopReason="aborted",
        errorMessage="Operation aborted",
        usage=Usage(),
    )
    assert list(project_event(_FakeMessageEndEvent(message=aborted))) == []  # type: ignore[arg-type]

    failed = AssistantMessage(
        content=[],
        stopReason="error",
        errorMessage="Upstream failure",
        usage=Usage(),
    )
    updates = list(project_event(_FakeMessageEndEvent(message=failed)))  # type: ignore[arg-type]
    assert len(updates) == 1
    assert "Error: Upstream failure" in str(updates[0])


# ---------------------------------------------------------------------------
# 2. [skills].disabled parses and filters loaded skills (including built-ins)
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_config_disabled_skills_filters_loaded_and_builtin_skills(tmp_path: Path):
    custom_dir = tmp_path / "custom-skills"
    (custom_dir / "alpha-skill").mkdir(parents=True)
    (custom_dir / "alpha-skill" / "SKILL.md").write_text(
        "---\nname: alpha-skill\ndescription: Alpha test skill\n---\nBody\n",
        encoding="utf-8",
    )
    (custom_dir / "beta-skill").mkdir(parents=True)
    (custom_dir / "beta-skill" / "SKILL.md").write_text(
        "---\nname: beta-skill\ndescription: Beta test skill\n---\nBody\n",
        encoding="utf-8",
    )
    home = tmp_path / "home"
    home.mkdir()
    (home / "agent.toml").write_text(
        f'[skills]\npaths = ["{custom_dir.as_posix()}"]\n'
        'disabled = ["skill-creator", "beta-skill"]\n',
        encoding="utf-8",
    )

    cfg = load_config(home)
    assert cfg.disabled_skills == ("skill-creator", "beta-skill")

    resources = await load_session_resources(cwd=tmp_path, config=cfg, trusted=False)
    names = [s.name for s in (resources.skills or [])]
    assert names == ["alpha-skill", "correction-to-check"]


# ---------------------------------------------------------------------------
# 3. ACP built-in /compact command advertisement and execution
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_compact_command_advertised_and_invokes_harness_compact(tmp_path: Path):
    prompt_calls: list[str] = []

    def _stream(m: Model, c: Any, o: Any = None) -> AssistantMessageEventStream:
        prompt_calls.append("called")
        return _text_stream(m, "normal reply")

    client = _RecordingClient()
    agent = PiAcpAgent(
        stream_fn=_stream, home=tmp_path, config=CliConfig(permission="always-approve")
    )
    agent.on_connect(client)
    await agent.initialize(protocol_version=1, client_capabilities=ClientCapabilities())
    session = await agent.new_session(cwd=str(tmp_path))
    await asyncio.sleep(0)
    await asyncio.sleep(0)

    advertised: set[str] = set()
    for _, update in client.updates:
        if getattr(update, "session_update", None) == "available_commands_update":
            advertised.update(c.name for c in update.available_commands)
    assert "compact" in advertised

    harness = agent._harnesses[session.session_id]
    compact_calls: list[str | None] = []

    @dataclass
    class _FakeCompactResult:
        tokensBefore: int
        summary: str

    async def _fake_compact(custom_instructions: str | None = None) -> _FakeCompactResult:
        compact_calls.append(custom_instructions)
        return _FakeCompactResult(tokensBefore=1234, summary="Kept important architecture notes.")

    harness.compact = _fake_compact  # type: ignore[method-assign]
    before_updates = len(client.updates)
    resp = await agent.prompt(
        session_id=session.session_id,
        prompt=[text_block("/compact focus on tests")],
    )
    assert resp.stop_reason == "end_turn"
    assert compact_calls == ["focus on tests"]
    assert prompt_calls == []
    emitted_text = "\n".join(str(u) for _, u in client.updates[before_updates:])
    assert "Compacted context (1234 tokens before)." in emitted_text
    assert "Kept important architecture notes." in emitted_text


# ---------------------------------------------------------------------------
# 4. daemon_cli.py stdlib-only & CLI subcommand tests
# ---------------------------------------------------------------------------


def test_daemon_cli_is_stdlib_only():
    src = Path(daemon_cli.__file__).read_text(encoding="utf-8")
    tree = ast.parse(src, filename=str(daemon_cli.__file__))
    allowed = set(sys.stdlib_module_names)
    third_party: list[str] = []
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                top = alias.name.split(".")[0]
                if top not in allowed:
                    third_party.append(top)
        elif isinstance(node, ast.ImportFrom) and node.module and node.level == 0:
            top = node.module.split(".")[0]
            if top not in allowed:
                third_party.append(top)
    assert third_party == []


@pytest.mark.parametrize("target", ["linux", "macos", "windows"])
def test_daemon_install_service_dry_run_renders_idle_timeout_zero(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], target: str
):
    rc = daemon_cli.run_daemon_cli(
        [
            "install-service",
            "--home",
            str(tmp_path / "zyhome"),
            "--daemon-bin",
            "/usr/local/bin/zycode-daemon",
            "--platform",
            target,
            "--dry-run",
        ]
    )
    assert rc == 0
    out = capsys.readouterr().out
    assert "--idle-timeout-secs 0" in out or "<string>0</string>" in out
    assert "zycode-daemon" in out


def test_daemon_status_stopped_home_exits_one(tmp_path: Path, capsys: pytest.CaptureFixture[str]):
    rc = daemon_cli.run_daemon_cli(["status", "--home", str(tmp_path / "empty"), "--json"])
    assert rc == 1
    payload = json.loads(capsys.readouterr().out)
    assert payload["running"] is False


def test_daemon_status_and_stop_via_main_over_unix_socket(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
):
    if not hasattr(socket, "AF_UNIX"):
        pytest.skip("AF_UNIX not supported on this platform")

    home = tmp_path / "h"
    daemon_dir = home / "daemon"
    daemon_dir.mkdir(parents=True)
    sock_path = Path("/tmp") / f"zcd-cli-test-{threading.get_ident()}.sock"
    sock_path.unlink(missing_ok=True)
    token = "tok-test-123"
    (daemon_dir / "daemon.token").write_text(token + "\n", encoding="utf-8")
    (daemon_dir / "daemon.json").write_text(
        json.dumps(
            {
                "pid": 4242,
                "daemon_epoch": "ep-1",
                "daemon_version": "1.4.0",
                "protocol_version": "0.2.0",
                "ipc_endpoint": str(sock_path),
                "ws_port": 0,
                "started_at_ms": 1,
            }
        ),
        encoding="utf-8",
    )

    seen_methods: list[tuple[str, Any]] = []
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(str(sock_path))
    srv.listen(4)

    def _serve() -> None:
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                break
            with conn:
                r = conn.makefile("r", encoding="utf-8")
                for line in r:
                    req = json.loads(line)
                    method = req["method"]
                    seen_methods.append((method, req.get("params")))
                    if method == "zycode/daemon/handshake":
                        res = {
                            "daemon_epoch": "ep-1",
                            "daemon_version": "1.4.0",
                            "protocol_version": "0.2.0",
                            "compatible": True,
                            "engine_default": "python",
                        }
                    elif method == "zycode/daemon/status":
                        res = {
                            "daemon_epoch": "ep-1",
                            "pid": 4242,
                            "active_turns": 0,
                            "pending_approvals": 0,
                            "attached_clients": 1,
                            "session_count": 2,
                        }
                    elif method == "zycode/daemon/drain_and_restart":
                        res = {
                            "drained": True,
                            "active_turns": 0,
                            "pending_approvals": 0,
                            "daemon_epoch": "ep-1",
                        }
                    else:
                        res = {}
                    conn.sendall(
                        (
                            json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": res}) + "\n"
                        ).encode("utf-8")
                    )

    thread = threading.Thread(target=_serve, daemon=True)
    thread.start()
    try:
        with pytest.raises(SystemExit) as exc1:
            cli_main.main(["daemon", "status", "--home", str(home), "--json"])
        assert exc1.value.code == 0
        st_out = json.loads(capsys.readouterr().out)
        assert st_out["running"] is True
        assert st_out["status"]["session_count"] == 2

        with pytest.raises(SystemExit) as exc2:
            cli_main.main(["daemon", "stop", "--home", str(home)])
        assert exc2.value.code == 0
        stop_out = capsys.readouterr().out
        assert "drained and stopping" in stop_out
    finally:
        srv.close()
        sock_path.unlink(missing_ok=True)
        thread.join(timeout=1.0)

    assert [m for m, _ in seen_methods] == [
        "zycode/daemon/handshake",
        "zycode/daemon/status",
        "zycode/daemon/handshake",
        "zycode/daemon/drain_and_restart",
    ]
