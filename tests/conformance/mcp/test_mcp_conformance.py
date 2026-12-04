"""MCP client hand-over, tool naming, and deferred exposure conformance tests (Phase 0)."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli.client_mcp import client_mcp_servers
from pi_agent_cli.mcp_notice import ignored_mcp_servers_notice
from pi_agent_core.extensions import ExtensionAPI, ToolDefinition
from pi_agent_core.types import AgentToolResult, Model
from pi_agent_harness import AgentHarness, MemorySessionStorage, Session

DIR = Path(__file__).resolve().parent
VECTORS = json.loads((DIR / "vectors.json").read_text(encoding="utf-8"))


@pytest.mark.parametrize("vec", VECTORS["handover_vectors"], ids=lambda v: v["id"])
def test_client_mcp_handover_normalization(vec: dict[str, Any]) -> None:
    records = client_mcp_servers(vec["input"])
    assert len(records) == len(vec["expected"])
    for rec, exp in zip(records, vec["expected"], strict=True):
        assert rec.name == exp["name"]
        assert rec.transport == exp["transport"]
        if "command" in exp:
            assert rec.command == exp["command"]
            assert list(rec.args) == exp["args"]
        if "url" in exp:
            assert rec.url == exp["url"]


def test_unclaimed_mcp_servers_notice_lists_names_only() -> None:
    notice = ignored_mcp_servers_notice(["github", "slack"], extension_installed=False)
    assert notice is not None
    assert "github" in notice and "slack" in notice
    assert ignored_mcp_servers_notice([], extension_installed=False) is None


def test_mcp_tool_naming_and_exposure_env(monkeypatch: pytest.MonkeyPatch) -> None:
    pi_mcp_tools = pytest.importorskip("pi_mcp.tools")
    pi_mcp_settings = pytest.importorskip("pi_mcp.settings")

    taken: set[str] = set()
    for vec in VECTORS["tool_naming_vectors"]:
        got = pi_mcp_tools.public_name(vec["server"], vec["tool"], taken)
        assert got == vec["expected"]

    # Collision suffixing and 64-char provider limit
    dup = pi_mcp_tools.public_name("github", "list_issues", taken)
    assert dup == "mcp__github__list_issues_2"
    long_name = pi_mcp_tools.public_name("a" * 40, "b" * 40, taken)
    assert len(long_name) <= 64

    for vec in VECTORS["exposure_env_vectors"]:
        settings = pi_mcp_settings.Settings.from_env(vec["env"])
        assert settings.exposure == vec["expected"]


@pytest.mark.asyncio
async def test_harness_deferred_tool_activation_contract() -> None:
    """Deferred MCP/extension tools are hidden from active tools until activated."""
    storage = await MemorySessionStorage.create(session_id="mcp_defer_conf")
    session = Session(storage)

    async def _noop(tcid: str, params: dict[str, Any], signal: Any = None, on_update: Any = None):
        return AgentToolResult(content=[{"type": "text", "text": "ok"}], details={})

    def _ext(pi: ExtensionAPI) -> None:
        pi.register_tool(
            ToolDefinition(
                name="mcp__demo__ping",
                description="Ping demo server",
                parameters={"type": "object", "properties": {}},
                execute=_noop,
                deferred=True,
            )
        )

    harness = AgentHarness(
        session=session,
        model=Model(provider="mock", model_id="mock"),
        stream_fn=lambda model, ctx, opts=None: None,  # type: ignore[arg-type,return-value]
    )
    harness.load_extension(_ext, name="demo-mcp")
    await harness.load_extensions()

    assert "mcp__demo__ping" in harness.deferred_tool_names
    assert "mcp__demo__ping" not in harness.active_tool_names

    harness.activate_tools(["mcp__demo__ping"])
    assert "mcp__demo__ping" not in harness.deferred_tool_names
    assert "mcp__demo__ping" in harness.active_tool_names

    harness.deactivate_tools(["mcp__demo__ping"])
    assert "mcp__demo__ping" in harness.deferred_tool_names
    assert "mcp__demo__ping" not in harness.active_tool_names
