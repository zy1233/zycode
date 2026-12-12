"""G4: the gateway as a remote client of ``zycode-daemon`` (design §13).

The unit tests check the translation of daemon events, the approvals that another client
answers, and the configuration. The integration tests start the real ``zycode-daemon`` binary
(``ZYCODE_DAEMON_BIN``, else ``crates/target/debug/zycode-daemon``; skipped when neither is
there) with its mock engine as the stand-in for the LLM, and a fake chat platform. A second,
local connection in the test plays the desktop app.
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
import signal
import sys
from collections.abc import AsyncIterator
from dataclasses import replace
from pathlib import Path
from typing import Any

import pytest
from acp.schema import PermissionOption
from gateway_support import SECRET, T, finished_turn, make_config, notices_text, running_gateway

from pi_chat_gateway import daemon_client
from pi_chat_gateway.approvals import ApprovalBroker, Resolution
from pi_chat_gateway.config import ConfigError, load_config
from pi_chat_gateway.daemon_backend import (
    REQUEST_ID_KEY,
    _update_of,
    approval_tool_call,
    config_options,
    permission_options,
)
from pi_chat_gateway.platforms.fake import FakePlatform

REPO = Path(__file__).resolve().parents[3]


def _daemon_bin() -> str | None:
    found = os.environ.get("ZYCODE_DAEMON_BIN", "").strip()
    if found:
        return found
    name = "zycode-daemon.exe" if sys.platform == "win32" else "zycode-daemon"
    built = REPO / "crates" / "target" / "debug" / name
    return str(built) if built.is_file() else None


DAEMON = _daemon_bin()
needs_daemon = pytest.mark.skipif(DAEMON is None, reason="no zycode-daemon binary built")


# -- units -----------------------------------------------------------------------------------


def test_config_takes_the_backend_and_refuses_unknown_values(tmp_path: Path) -> None:
    project = tmp_path / "p"
    project.mkdir()
    base = (
        f'[[projects]]\nname = "p"\npath = {json.dumps(str(project))}\n'
        '[[platforms]]\nid = "f"\ntype = "feishu"\n'
    )
    path = tmp_path / "chat.toml"
    path.write_text(base, encoding="utf-8")
    config = load_config(tmp_path)
    assert config.backend == "agents"  # the default (the user, 2026-12-10)
    path.write_text(
        '[gateway]\nbackend = "daemon"\ndaemon_command = ["/opt/zd", "--x"]\n'
        'daemon_engine = "rust"\n' + base,
        encoding="utf-8",
    )
    config = load_config(tmp_path)
    assert (config.backend, config.daemon_command, config.daemon_engine) == (
        "daemon",
        ("/opt/zd", "--x"),
        "rust",
    )
    for bad in ('backend = "cloud"', 'daemon_engine = "mock"', "daemon_command = 3"):
        path.write_text(f"[gateway]\n{bad}\n" + base, encoding="utf-8")
        with pytest.raises(ConfigError):
            load_config(tmp_path)


def test_daemon_events_become_acp_updates() -> None:
    text = _update_of({"type": "text_delta", "delta": "hi"})
    assert (text.session_update, text.content.text) == ("agent_message_chunk", "hi")
    start = _update_of(
        {
            "type": "tool_start",
            "tool_call_id": "t1",
            "name": "Run ls",
            "tool_name": "bash",
            "raw_input": {"command": "ls"},
        }
    )
    assert (start.session_update, start.kind, start.raw_input) == (
        "tool_call",
        "execute",
        {"command": "ls"},
    )
    assert start.field_meta == {"pi/toolName": "bash"}
    end = _update_of(
        {
            "type": "tool_end",
            "tool_call_id": "t1",
            "status": "completed",
            "diffs": [{"path": "a.txt", "old_text": "a", "new_text": "b"}],
        }
    )
    assert end.status == "completed" and end.content[0].path == "a.txt"
    assert _update_of({"type": "tool_end", "tool_call_id": "t", "status": "odd"}).status == "failed"
    steer = _update_of({"type": "steer_announced", "steer_id": "s1"})
    assert steer.field_meta == {"pi/steered": True, "pi/steerId": "s1"}
    usage = _update_of({"type": "context_usage_updated", "usage": {"used": 5, "size": 9}})
    assert (usage.used, usage.size) == (5, 9)
    assert _update_of({"type": "message_committed"}) is None


def test_settings_and_approvals_take_the_daemon_shapes() -> None:
    options = config_options(
        {
            "model": "b",
            "models": [{"id": "a", "name": "A"}, {"id": "b", "name": "B"}],
            "thinking_level": "low",
            "thinking_levels": ["off", "low"],
        }
    )
    assert [(o.category, o.current_value) for o in options] == [
        ("model", "b"),
        ("thought_level", "low"),
    ]
    assert config_options({}) == []
    forwarded = {
        "request_id": "perm-1",
        "tool_name": "Run ls",
        "payload": {
            "toolCall": {"toolCallId": "tc", "title": "Run ls", "rawInput": {"command": "ls"}},
            "options": [
                {"optionId": "allow-once", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"},
            ],
        },
    }
    assert [o.option_id for o in permission_options(forwarded)] == ["allow-once", "reject-once"]
    call = approval_tool_call(forwarded)
    assert (call.tool_call_id, call.raw_input) == ("tc", {"command": "ls"})
    assert call.field_meta[REQUEST_ID_KEY] == "perm-1"
    own = {"request_id": "r", "options": [{"option_id": "x", "name": "X", "kind": "allow_once"}]}
    assert permission_options(own)[0].option_id == "x"
    bare = approval_tool_call({"request_id": "r2", "tool_name": "edit"})
    assert bare.title == "edit" and bare.field_meta[REQUEST_ID_KEY] == "r2"


async def test_an_approval_answered_by_another_client_closes_or_is_drawn_again() -> None:
    closed: list[Resolution | None] = []
    broker = ApprovalBroker(timeout=60, on_closed=lambda p: closed.append(p.resolution))
    options = [
        PermissionOption(option_id="allow-once", name="Allow", kind="allow_once"),
        PermissionOption(option_id="reject-once", name="Reject", kind="reject_once"),
    ]
    open_one = broker.open(
        session_key="k", chat_id="c", title="t", options=options, external_id="req-1"
    )
    assert broker.resolve_elsewhere("req-1", "reject-once") is open_one
    assert open_one.resolution is Resolution.ELSEWHERE and open_one.elsewhere == "rejected"
    assert open_one.future.result().outcome.outcome == "cancelled"  # nothing to send
    # The chat answered, but the daemon took the other client's answer first.
    lost = broker.open(
        session_key="k", chat_id="c", title="t", options=options, external_id="req-2"
    )
    broker.tap(
        request_id=lost.request_id,
        nonce=lost.nonce,
        option_id="allow-once",
        actor="ou",
        may_approve=lambda _: True,
    )
    assert lost.resolution is Resolution.ALLOWED
    broker.resolve_elsewhere("req-2", "allow_once")
    assert lost.resolution is Resolution.ELSEWHERE and lost.elsewhere == "allowed"
    assert closed == [Resolution.ELSEWHERE, Resolution.ALLOWED, Resolution.ELSEWHERE]
    assert broker.resolve_elsewhere("unknown", None) is None


# -- with the real daemon --------------------------------------------------------------------


class Desktop:
    """A local client of the daemon, as the desktop app is (no ``client_scope``)."""

    def __init__(self, conn: daemon_client.DaemonConnection) -> None:
        self.conn = conn
        self.events: list[dict[str, Any]] = []

    @classmethod
    async def connect(cls, home: Path) -> Desktop:
        found = daemon_client.read_discovery(home)
        assert found is not None
        discovery, token = found
        reader, writer = await daemon_client._open_stream(discovery["ipc_endpoint"])
        desktop = cls.__new__(cls)
        desktop.events = []
        desktop.conn = daemon_client.DaemonConnection(
            reader, writer, on_event=desktop.events.append, on_closed=lambda _: None
        )
        hs = await desktop.conn.call(
            "zycode/daemon/handshake",
            {
                "token": token,
                "client_name": "test-desktop",
                "client_version": "0",
                "protocol_version": daemon_client.PROTOCOL_VERSION,
            },
        )
        assert hs["client_scope"] == "local"
        return desktop

    async def pending(self, session_id: str) -> list[dict[str, Any]]:
        attached = await self.conn.call("zycode/daemon/attach", {"session_id": session_id})
        return attached["snapshot"]["pending_approvals"]


def _stop_daemon(home: Path) -> None:
    found = daemon_client.read_discovery(home)
    if found is None:
        return
    with contextlib.suppress(OSError):
        os.kill(int(found[0]["pid"]), signal.SIGTERM)


@contextlib.asynccontextmanager
async def daemon_gateway(home: Path, project: Path, **overrides: Any) -> AsyncIterator[Any]:
    assert DAEMON is not None
    config = make_config(home, project, backend="daemon", **overrides)
    command = (DAEMON, "--mock-engine", "--idle-timeout-secs", "0")
    base = {**os.environ, "COPIED_SECRET": SECRET}
    try:
        async with running_gateway(
            config, command=("unused",), daemon_command=command, base_env=base
        ) as (gateway, platform):
            yield gateway, platform
    finally:
        _stop_daemon(home)


def _session_of(gateway: Any) -> str:
    runner = next(iter(gateway.runners.values()))
    return runner.session_id


def _approval(platform: FakePlatform):
    cards = [s for s in platform.sent if any(card.buttons for card in s.cards)]
    return cards[-1] if cards else None


@needs_daemon
async def test_the_gateway_starts_the_daemon_and_a_turn_runs_in_it(home: Path, project: Path):
    async with daemon_gateway(home, project) as (gateway, platform):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 60)
        assert "mock-echo: hello" in finished_turn(platform).text
        discovery, _ = daemon_client.read_discovery(home)
        if sys.platform.startswith("linux"):
            # The daemon (and so its agents) has the agent's environment: no credential.
            environ = Path(f"/proc/{discovery['pid']}/environ").read_bytes()
            assert SECRET.encode() not in environ
        # The connection is a remote one: the daemon refuses what a remote client may not do.
        backend = gateway.pool
        with pytest.raises(daemon_client.RpcFailure) as refused:
            await backend.call(
                "zycode/workspace/trust_set", {"path": str(project), "trusted": True}
            )
        assert refused.value.reason == "remote_client_forbidden"


@needs_daemon
async def test_the_chat_answers_an_approval(home: Path, project: Path):
    async with daemon_gateway(home, project) as (_, platform):
        await platform.say("/approve ls -la")
        await platform.wait_for(lambda: _approval(platform) is not None, 60)
        card = _approval(platform)
        assert "ls -la" in card.text
        await platform.tap(card.message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 60)
        assert "Approved (allow_once)" in finished_turn(platform).text


@needs_daemon
async def test_another_client_answers_first_and_the_chat_card_follows(home: Path, project: Path):
    async with daemon_gateway(home, project) as (gateway, platform):
        await platform.say("/approve rm -rf build")
        await platform.wait_for(lambda: _approval(platform) is not None, 60)
        card = _approval(platform)
        desktop = await Desktop.connect(home)
        sid = _session_of(gateway)
        (pending,) = await desktop.pending(sid)
        answer = await desktop.conn.call(
            "zycode/approval/respond",
            {"session_id": sid, "request_id": pending["request_id"], "decision": "reject-once"},
        )
        assert answer["claimed"] is True
        closed_title = T("approval_title_elsewhere")
        await platform.wait_for(
            lambda: platform.find(card.message_id).card.title.endswith(closed_title), 30
        )
        closed = platform.find(card.message_id)
        assert not closed.card.buttons
        assert T("approval_elsewhere_rejected", time="").split("·")[0].strip() in closed.text
        await platform.wait_for(lambda: finished_turn(platform) is not None, 60)
        assert "Rejected (reject_once)" in finished_turn(platform).text
        # A tap on the old card is too late.
        late = await platform.tap(card.message_id, T("btn_allow_once"))
        assert late.toast == T("approval_gone")
        log = (home / "chat" / "audit.log").read_text(encoding="utf-8")
        assert "elsewhere:rejected" in log
        await desktop.conn.close()


@needs_daemon
async def test_a_turn_of_another_client_shows_in_the_chat(home: Path, project: Path):
    async with daemon_gateway(home, project) as (gateway, platform):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 60)
        sid = _session_of(gateway)
        desktop = await Desktop.connect(home)
        prompt = asyncio.create_task(
            desktop.conn.call(
                "zycode/session/prompt",
                {"session_id": sid, "text": "/approve make"},
                timeout=None,
            )
        )

        def elsewhere_turn():
            return next(
                (s for s in platform.sent if T("turn_elsewhere") in s.text and s.live), None
            )

        await platform.wait_for(lambda: elsewhere_turn() is not None, 30)
        # The chat can answer the approval of the desktop's turn.
        await platform.wait_for(lambda: _approval(platform) is not None, 30)
        await platform.tap(_approval(platform).message_id, T("btn_allow_once"))
        result = await asyncio.wait_for(prompt, 30)
        assert result["stop_reason"] == "end_turn"
        ends = (T("status_done"),)
        await platform.wait_for(
            lambda: any(elsewhere_turn().card.title.endswith(e) for e in ends), 30
        )
        assert "Approved (allow_once)" in elsewhere_turn().text
        # The desktop's own words are not posted in the chat.
        assert "/approve make" not in notices_text(platform)
        await desktop.conn.close()


@needs_daemon
async def test_the_trust_question_waits_for_a_local_client(home: Path, project: Path):
    async with daemon_gateway(home, project) as (gateway, platform):
        await platform.say("/trust-approve /some/project")
        await platform.wait_for(lambda: T("trust_waiting_local") in notices_text(platform), 30)
        assert _approval(platform) is None  # no buttons for it
        sid = _session_of(gateway)
        desktop = await Desktop.connect(home)
        (pending,) = await desktop.pending(sid)
        assert pending["kind"] == "project_trust"
        # The gateway's connection may not answer it at all.
        with pytest.raises(daemon_client.RpcFailure):
            await gateway.pool.call(
                "zycode/approval/respond",
                {
                    "session_id": sid,
                    "request_id": pending["request_id"],
                    "decision": "dont-trust-project",
                },
            )
        await desktop.conn.call(
            "zycode/approval/respond",
            {
                "session_id": sid,
                "request_id": pending["request_id"],
                "decision": "dont-trust-project",
            },
        )
        await platform.wait_for(lambda: finished_turn(platform) is not None, 30)
        assert "Denied project trust" in finished_turn(platform).text
        await desktop.conn.close()


@needs_daemon
async def test_a_broken_connection_comes_back_and_the_approval_still_works(
    home: Path, project: Path
):
    async with daemon_gateway(home, project) as (gateway, platform):
        await platform.say("/approve echo again")
        await platform.wait_for(lambda: _approval(platform) is not None, 60)
        old = gateway.pool._conn
        await old.close()  # as if the socket broke
        loop = asyncio.get_running_loop()
        deadline = loop.time() + 20
        while not (gateway.pool.connected and gateway.pool._conn is not old):
            assert loop.time() < deadline, "the backend did not connect again"
            await asyncio.sleep(0.1)
        await asyncio.sleep(0.5)  # the session is attached again
        approvals = [s for s in platform.sent if any(c.buttons for c in s.cards)]
        assert len(approvals) == 1  # the snapshot did not post the same approval again
        await platform.tap(approvals[0].message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 60)
        assert "Approved (allow_once)" in finished_turn(platform).text


@needs_daemon
async def test_always_approve_needs_the_daemons_own_switch(home: Path, project: Path):
    async with daemon_gateway(home, project, allow_always_approve=True) as (gateway, platform):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 60)
        desktop = await Desktop.connect(home)
        # The daemon's own rule: always-approve needs a trusted folder (a local client trusts).
        await desktop.conn.call(
            "zycode/workspace/trust_set", {"path": str(project), "trusted": True}
        )
        await platform.say("/mode always-approve")
        await platform.wait_for(lambda: T("mode_refused_daemon") in notices_text(platform), 30)
        runner = next(iter(gateway.runners.values()))
        assert runner.desired_mode != "always-approve"
        assert runner.mode == "ask"
        (home / "agent.toml").write_text("[daemon]\nremote_always_approve = true\n")
        await platform.say("/mode always-approve")
        await platform.wait_for(lambda: runner.desired_mode == "always-approve", 30)
        assert runner.mode == "always-approve"
        await platform.say("/mode ask")
        await platform.wait_for(lambda: runner.mode == "ask", 30)
        await desktop.conn.close()


def test_the_daemon_backend_is_off_by_default(home: Path, project: Path) -> None:
    config = make_config(home, project)
    assert config.backend == "agents"
    assert replace(config, backend="daemon").backend == "daemon"
