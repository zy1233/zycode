"""ACP wire + X9 steer + X10 /btw + X13 context breakdown stdio conformance suite (Phase 0).

Drives any stdio ACP agent over real JSON-RPC stdio. Set ``PI_ACP_CONTRACT_COMMAND``
to test another implementation (e.g. ``zycode-agent`` or future ``pi-rust``).
Uses ``shlex.split(override, posix=(os.name != "nt"))`` so Windows backslash paths work.
"""

from __future__ import annotations

import asyncio
import json
import os
import shlex
import subprocess
import sys
import uuid
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

import pytest
from acp import PROTOCOL_VERSION, RequestError, spawn_agent_process, text_block
from acp.client.connection import ClientSideConnection
from acp.schema import ClientCapabilities, DeniedOutcome, RequestPermissionResponse

pytestmark = pytest.mark.asyncio

DIR = Path(__file__).resolve().parent
CONTRACT = json.loads((DIR / "wire_contract.json").read_text(encoding="utf-8"))
WIRE_TIMEOUT = 60.0
MOCK_REPLY = "Hello from mock"


def _agent_command() -> list[str]:
    override = os.environ.get("PI_ACP_CONTRACT_COMMAND")
    if not override:
        return [sys.executable, "-m", "pi_agent_cli"]
    return shlex.split(override, posix=(os.name != "nt"))


class _ConformanceClient:
    def __init__(self) -> None:
        self.updates: list[tuple[str, Any]] = []
        self.ext_notifications: list[tuple[str, dict[str, Any]]] = []

    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        self.updates.append((session_id, update))

    async def ext_notification(self, method: str, params: dict[str, Any]) -> None:
        self.ext_notifications.append((method, params))

    async def request_permission(self, **kwargs: Any) -> RequestPermissionResponse:
        return RequestPermissionResponse(outcome=DeniedOutcome(outcome="cancelled"))

    def agent_text(self, session_id: str) -> str:
        return "".join(
            getattr(getattr(u, "content", None), "text", "") or ""
            for sid, u in self.updates
            if sid == session_id and getattr(u, "session_update", None) == "agent_message_chunk"
        )

    def available_command_names(self, session_id: str) -> list[str]:
        names: list[str] = []
        for sid, u in self.updates:
            if (
                sid == session_id
                and getattr(u, "session_update", None) == "available_commands_update"
            ):
                names = [cmd.name for cmd in getattr(u, "available_commands", None) or []]
        return names


@asynccontextmanager
async def _running_agent(
    home: Path,
) -> AsyncIterator[tuple[ClientSideConnection, _ConformanceClient, asyncio.subprocess.Process]]:
    client = _ConformanceClient()
    env = {"ZYCODE_HOME": str(home), "PI_HOME": str(home), "PI_USE_MOCK": "1"}
    command, *args = _agent_command()
    async with spawn_agent_process(
        client,
        command,
        *args,
        env=env,
        cwd=home,
        transport_kwargs={"stderr": subprocess.DEVNULL, "shutdown_timeout": 10.0},
    ) as (conn, process):
        yield conn, client, process


async def _wire(coro: Any) -> Any:
    return await asyncio.wait_for(coro, WIRE_TIMEOUT)


async def test_acp_core_lifecycle_and_capabilities(tmp_path: Path) -> None:
    chosen = str(uuid.uuid4())
    async with _running_agent(tmp_path) as (conn, client, proc):
        caps = ClientCapabilities(
            field_meta={"pi/capabilities": {"steer": True, "btw": True}},
        )
        init = await _wire(
            conn.initialize(protocol_version=PROTOCOL_VERSION, client_capabilities=caps)
        )
        assert init.protocol_version >= 1
        assert init.agent_capabilities.load_session is True
        assert init.agent_capabilities.session_capabilities.list is not None
        pi_caps = (init.field_meta or {}).get("pi/capabilities", {})
        assert pi_caps.get("steer") is True
        assert pi_caps.get("btw") is True

        created = await _wire(conn.new_session(cwd=str(tmp_path), mcp_servers=[], sessionId=chosen))
        assert created.session_id == chosen

        reply = await _wire(conn.prompt(session_id=chosen, prompt=[text_block("conformance hi")]))
        assert reply.stop_reason == "end_turn"
        assert client.agent_text(chosen) == MOCK_REPLY

        # X9 steer when idle must report queued=False, reason="idle".
        x9 = CONTRACT["extensions"]["X9_steer"]
        steer_resp = await _wire(
            conn.ext_method(
                x9["request_method"],
                {
                    "sessionId": chosen,
                    "steerId": "st-1",
                    "prompt": [{"type": "text", "text": "nudge"}],
                },
            )
        )
        assert steer_resp["queued"] is False
        assert steer_resp["reason"] == x9["idle_reason"]

        await _wire(conn.close_session(session_id=chosen))
        with pytest.raises(RequestError):
            await _wire(conn.prompt(session_id=chosen, prompt=[text_block("after close")]))

    assert proc.returncode == 0


async def test_x10_btw_zero_jsonl_pollution_and_opt_in_isolation(tmp_path: Path) -> None:
    x10 = CONTRACT["extensions"]["X10_btw"]
    async with _running_agent(tmp_path) as (conn, client, _proc):
        caps = ClientCapabilities(field_meta={"pi/capabilities": {"steer": True, "btw": True}})
        await _wire(conn.initialize(protocol_version=PROTOCOL_VERSION, client_capabilities=caps))
        session = await _wire(conn.new_session(cwd=str(tmp_path), mcp_servers=[]))
        await _wire(conn.prompt(session_id=session.session_id, prompt=[text_block("seed turn")]))

        jsonl_files = list((tmp_path / "sessions").rglob("*.jsonl"))
        assert len(jsonl_files) == 1
        before_bytes = jsonl_files[0].read_bytes()

        btw_resp = await _wire(
            conn.ext_method(
                x10["request_method"],
                {
                    "sessionId": session.session_id,
                    "btwId": "btw-conf-1",
                    "prompt": [{"type": "text", "text": "quick side question"}],
                    "history": [],
                },
            )
        )
        assert btw_resp["btwId"] == "btw-conf-1"
        assert btw_resp["stopReason"] == "end_turn"
        assert btw_resp["error"] is None

        assert any(
            m == x10["notification_method"] and p.get("kind") == "done"
            for m, p in client.ext_notifications
        ), client.ext_notifications

        # Invariant: main session JSONL is byte-for-byte unchanged after /btw.
        assert jsonl_files[0].read_bytes() == before_bytes

    # Non-opt-in third-party client must NOT see /btw advertised,
    # and literal /btw must not write JSONL.
    other_home = tmp_path / "third-party"
    other_home.mkdir()
    async with _running_agent(other_home) as (conn, client, _proc):
        await _wire(conn.initialize(protocol_version=PROTOCOL_VERSION))
        session = await _wire(conn.new_session(cwd=str(other_home), mcp_servers=[]))
        await asyncio.sleep(0.1)
        assert "btw" not in client.available_command_names(session.session_id)

        res = await _wire(
            conn.prompt(session_id=session.session_id, prompt=[text_block("/btw literal fallback")])
        )
        assert res.stop_reason == "end_turn"
        assert list((other_home / "sessions").rglob("*.jsonl")) == []


async def test_x13_context_breakdown_shape(tmp_path: Path) -> None:
    """X13: every part in the contract's order, the counts, the sums, and no write."""
    x13 = CONTRACT["extensions"]["X13_context_breakdown"]
    async with _running_agent(tmp_path) as (conn, _client, _proc):
        init = await _wire(conn.initialize(protocol_version=PROTOCOL_VERSION))
        pi_caps = (init.field_meta or {}).get(x13["capability_key"], {})
        assert pi_caps.get(x13["capability_flag"]) is True
        created = await _wire(conn.new_session(cwd=str(tmp_path), mcp_servers=[]))
        sid = created.session_id
        await _wire(conn.prompt(session_id=sid, prompt=[text_block("conformance hi")]))
        sessions = sorted(p for p in tmp_path.rglob("*.jsonl") if "sessions" in p.parts)
        before = [p.read_bytes() for p in sessions]

        result = await _wire(conn.ext_method(x13["request_method"], {"sessionId": sid}))

        assert result["sessionId"] == sid
        assert result["estimator"] == x13["estimator"]
        assert [row["kind"] for row in result["parts"]] == x13["parts"]
        for row in result["parts"]:
            assert isinstance(row["tokens"], int) and row["tokens"] >= 0
            assert ("count" in row) == (row["kind"] in x13["counted_parts"])
        tokens = [row["tokens"] for row in result["parts"]]
        assert result["estimatedTokens"] == sum(tokens)
        assert result["prefixTokens"] == sum(tokens[: x13["prefix_parts"]])
        by_kind = {row["kind"]: row for row in result["parts"]}
        assert by_kind["user_messages"]["count"] == 1
        assert by_kind["assistant_text"]["tokens"] > 0
        assert by_kind["tool_definitions"]["count"] > 0
        # How each part was counted, and what counted the whole (section 7 of the record). The
        # mock model has no tokenizer and no count endpoint, so both engines give the estimate.
        for row in result["parts"]:
            assert row["method"] in x13["methods"]
        counter = result["counter"]
        assert counter["method"] in x13["methods"]
        assert counter.get("note") is None or counter["note"] in x13["counter_notes"]
        assert counter == {"method": "estimate", "note": "no_tokenizer"}
        asked = await _wire(
            conn.ext_method(
                x13["request_method"], {"sessionId": sid, x13["count_param"]: "provider"}
            )
        )
        assert asked["counter"] == {"method": "estimate", "note": "provider_unsupported"}
        assert asked["parts"] == result["parts"]
        assert [p.read_bytes() for p in sessions] == before
        with pytest.raises(RequestError):
            await _wire(conn.ext_method(x13["request_method"], {}))
        with pytest.raises(RequestError):
            await _wire(
                conn.ext_method(x13["request_method"], {"sessionId": sid, x13["count_param"]: "x"})
            )
