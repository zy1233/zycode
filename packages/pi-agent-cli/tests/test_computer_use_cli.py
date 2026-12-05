"""Tests for ``[computer_use]`` CLI config, factory wiring, ACP permissions, events, and prompts."""

from __future__ import annotations

import asyncio
import importlib.util
from collections.abc import Sequence
from pathlib import Path
from typing import Any

import pytest
from acp import text_block
from acp.schema import AllowedOutcome, RequestPermissionResponse

from pi_agent_cli.agent import PiAcpAgent
from pi_agent_cli.config import (
    AutoConfig,
    CliConfig,
    CodemodeConfig,
    ComputerUseConfig,
    load_config,
)
from pi_agent_cli.events import tool_kind, tool_title
from pi_agent_cli.factory import create_session_harness
from pi_agent_cli.system_prompt import BuildSystemPromptOptions, build_system_prompt
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import ToolCallContent
from pi_agent_core.tests.mock_stream import _base_partial, mock_text_stream
from pi_agent_core.types import DoneEvent, StartEvent
from pi_agent_harness import JsonlSessionRepo

_FAKE_DRIVER_MODULE = (
    Path(__file__).resolve().parents[2] / "pi-computer-use" / "tests" / "fake_cua_driver.py"
)


def _make_fake_driver_wrapper(directory: Path) -> Path:
    spec = importlib.util.spec_from_file_location("fake_cua_driver_fixture", _FAKE_DRIVER_MODULE)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.make_fake_driver_wrapper(directory)


class _Client:
    def __init__(self, *, allow: bool = True, responses: Sequence[bool] | None = None) -> None:
        self.allow = allow
        self._responses = list(responses) if responses is not None else None
        self._resp_idx = 0
        self.updates: list[Any] = []
        self.requests: list[Any] = []

    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        self.updates.append(update)

    async def request_permission(
        self, session_id: str, tool_call: Any, options: Any, **kwargs: Any
    ) -> RequestPermissionResponse:
        self.requests.append(tool_call)
        if self._responses is not None and self._resp_idx < len(self._responses):
            decision = self._responses[self._resp_idx]
            self._resp_idx += 1
        else:
            decision = self.allow
        option_id = "allow-once" if decision else "reject-once"
        return RequestPermissionResponse(
            outcome=AllowedOutcome(outcome="selected", option_id=option_id)
        )


def _cua_tool_stream(tool_name: str, arguments: dict[str, Any]):
    async def stream(model: Any, context: Any, options: Any = None):
        tool_msgs = [m for m in context.messages if getattr(m, "role", None) == "toolResult"]
        if tool_msgs:
            return await mock_text_stream(model, context, options)
        events = AssistantMessageEventStream()
        calls: list[ToolCallContent] = [
            {"type": "toolCall", "id": "call_cua_1", "name": tool_name, "arguments": arguments}
        ]
        partial = _base_partial(model, calls)
        partial.stopReason = "toolUse"
        events.push(StartEvent(partial=partial.model_copy(deep=True)))
        events.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
        events.set_final_message(partial)
        events.end()
        return events

    return stream


# ---------------------------------------------------------------------------- config & factory


def test_computer_use_config_defaults_and_valid_overrides(tmp_path: Path) -> None:
    home = tmp_path / "home"
    home.mkdir()
    assert load_config(home).computer_use == ComputerUseConfig()

    manifest = tmp_path / "manifest.yaml"
    manifest.write_text("version: 3\n", encoding="utf-8")

    (home / "agent.toml").write_text(
        f"""
[computer_use]
enabled = true
command = "/opt/bin/cua-driver"
direct = true
permission_mode = "BOUNDED"
capability_manifest = "{manifest.as_posix()}"
approve_capability_manifest = true
text_only = false
overlay = true
native_wayland = true
telemetry = true
exposure = "ALL"
startup_timeout_seconds = 45.5
call_timeout_seconds = 90
max_screenshots_in_context = 8
save_screenshots = true
""".strip(),
        encoding="utf-8",
    )
    cfg = load_config(home)
    assert cfg.computer_use == ComputerUseConfig(
        enabled=True,
        command="/opt/bin/cua-driver",
        socket="",
        direct=True,
        permission_mode="bounded",
        capability_manifest=manifest.as_posix(),
        approve_capability_manifest=True,
        text_only=False,
        overlay=True,
        native_wayland=True,
        telemetry=True,
        exposure="all",
        startup_timeout_seconds=45.5,
        call_timeout_seconds=90.0,
        max_screenshots_in_context=8,
        save_screenshots=True,
        notes=(),
    )
    assert cfg.auto.notes == ()


def test_computer_use_config_rejects_invalid_values_and_policy_conflicts(tmp_path: Path) -> None:
    home = tmp_path / "home"
    home.mkdir()
    (home / "agent.toml").write_text(
        """
[computer_use]
enabled = "yes"
socket = "/tmp/cua.sock"
direct = true
permission_mode = "unrestricted"
exposure = "everything"
startup_timeout_seconds = 0
call_timeout_seconds = 9999
max_screenshots_in_context = -1
text_only = "nope"
unknown_key = 123
""".strip(),
        encoding="utf-8",
    )
    cfg = load_config(home)
    assert cfg.computer_use.enabled is False
    assert cfg.computer_use.permission_mode == "standard"
    assert cfg.computer_use.exposure == "curated"
    assert cfg.computer_use.startup_timeout_seconds == 30.0
    assert cfg.computer_use.call_timeout_seconds == 60.0
    assert cfg.computer_use.max_screenshots_in_context == 4
    assert cfg.computer_use.text_only is None
    assert len(cfg.computer_use.notes) >= 8
    assert set(cfg.computer_use.notes) <= set(cfg.auto.notes)

    # Non-table [computer_use] and bounded/relative manifest policy notes
    (home / "agent.toml").write_text('computer_use = "bad"\n', encoding="utf-8")
    non_table = load_config(home)
    assert non_table.computer_use.enabled is False
    assert any("not a table" in n for n in non_table.auto.notes)

    (home / "agent.toml").write_text(
        """
[computer_use]
permission_mode = "bounded"
capability_manifest = ".pi/manifest.yaml"
approve_capability_manifest = false
""".strip(),
        encoding="utf-8",
    )
    bounded = load_config(home)
    assert any("absolute" in n for n in bounded.auto.notes)
    assert any('permission_mode = "bounded"' in n for n in bounded.auto.notes)


def test_load_config_merges_pi_computer_use_config_json_overrides(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import json

    home = tmp_path / "home"
    home.mkdir()
    manifest = tmp_path / "manifest.yaml"
    manifest.write_text("version: 3\n", encoding="utf-8")

    # Works even before agent.toml exists.
    monkeypatch.setenv(
        "PI_COMPUTER_USE_CONFIG_JSON",
        json.dumps({"enabled": True, "exposure": "all"}),
    )
    no_file_cfg = load_config(home)
    assert no_file_cfg.computer_use.enabled is True
    assert no_file_cfg.computer_use.exposure == "all"
    assert no_file_cfg.computer_use.notes == ()

    # Merges over [computer_use] in agent.toml while preserving unspecified keys, and allows
    # explicit null on text_only / overlay to reset back to None ("auto").
    (home / "agent.toml").write_text(
        """
[computer_use]
enabled = false
command = "/opt/bin/cua-driver"
text_only = true
overlay = false
max_screenshots_in_context = 6
""".strip(),
        encoding="utf-8",
    )
    monkeypatch.setenv(
        "PI_COMPUTER_USE_CONFIG_JSON",
        json.dumps(
            {
                "enabled": True,
                "text_only": None,
                "overlay": None,
                "save_screenshots": True,
            }
        ),
    )
    merged = load_config(home)
    assert merged.computer_use.enabled is True
    assert merged.computer_use.command == "/opt/bin/cua-driver"
    assert merged.computer_use.text_only is None
    assert merged.computer_use.overlay is None
    assert merged.computer_use.max_screenshots_in_context == 6
    assert merged.computer_use.save_screenshots is True
    assert merged.computer_use.notes == ()

    # Invalid JSON / non-object JSON fails closed and records a note.
    for bad_payload in ("{not json", '["list"]', "123"):
        monkeypatch.setenv("PI_COMPUTER_USE_CONFIG_JSON", bad_payload)
        bad_cfg = load_config(home)
        assert bad_cfg.computer_use.enabled is False
        assert bad_cfg.computer_use.command == "/opt/bin/cua-driver"
        assert any("PI_COMPUTER_USE_CONFIG_JSON" in n for n in bad_cfg.computer_use.notes)
        assert any("PI_COMPUTER_USE_CONFIG_JSON" in n for n in bad_cfg.auto.notes)

    # Validation checks still run after merging overrides.
    monkeypatch.setenv(
        "PI_COMPUTER_USE_CONFIG_JSON",
        json.dumps(
            {
                "permission_mode": "bounded",
                "capability_manifest": ".pi/manifest.yaml",
                "approve_capability_manifest": False,
                "socket": "/tmp/cua.sock",
                "direct": True,
            }
        ),
    )
    policy_bad = load_config(home)
    assert any("absolute" in n for n in policy_bad.computer_use.notes)
    assert any("mutually exclusive" in n for n in policy_bad.computer_use.notes)
    assert any('permission_mode = "bounded"' in n for n in policy_bad.computer_use.notes)

    # Non-table computer_use in agent.toml + valid bounded override records table note + works.
    (home / "agent.toml").write_text('computer_use = "oops"\n', encoding="utf-8")
    monkeypatch.setenv(
        "PI_COMPUTER_USE_CONFIG_JSON",
        json.dumps(
            {
                "enabled": True,
                "permission_mode": "bounded",
                "capability_manifest": manifest.as_posix(),
                "approve_capability_manifest": True,
            }
        ),
    )
    non_table_merged = load_config(home)
    assert non_table_merged.computer_use.enabled is True
    assert non_table_merged.computer_use.permission_mode == "bounded"
    assert any("not a table" in n for n in non_table_merged.computer_use.notes)


@pytest.mark.asyncio
async def test_factory_passes_computer_use_settings_and_model_supports_images(
    tmp_path: Path,
) -> None:
    home = tmp_path / "home"
    project = tmp_path / "project"
    home.mkdir()
    project.mkdir()

    repo = JsonlSessionRepo(str(home / "sessions"))
    session = await repo.create({"cwd": str(project)})
    cfg = CliConfig(
        provider="deepseek",
        model_id="deepseek-chat",
        computer_use=ComputerUseConfig(enabled=False, max_screenshots_in_context=2),
    )
    harness = await create_session_harness(
        session=session,
        cwd=project,
        config=cfg,
        stream_fn=mock_text_stream,
        home=home,
        extensions=[],
    )
    try:
        passed = harness.get_extension_settings("pi-computer-use")
        assert passed == {
            **cfg.computer_use.to_dict(),
            "model_supports_images": False,
        }
    finally:
        await harness.close()


# ---------------------------------------------------------------------------- events & prompts


def test_events_tool_kind_and_safe_titles() -> None:
    assert tool_kind("cua_get_window_state") == "read"
    assert tool_kind("cua_list_apps") == "read"
    assert tool_kind("cua_zoom") == "read"
    assert tool_kind("cua_click") == "execute"
    assert tool_kind("cua_type_text") == "execute"
    assert tool_kind("cua_future_unknown_tool") == "execute"

    assert (
        tool_title("cua_get_window_state", {"pid": 12, "window_id": 34})
        == "cua_get_window_state (pid=12, window=34)"
    )
    assert (
        tool_title("cua_click", {"target": {"kind": "desktop", "display_id": "primary"}})
        == "cua_click (desktop=primary)"
    )
    assert tool_title("cua_launch_app", {"app": "Calculator"}) == "cua_launch_app Calculator"
    assert tool_title("cua_run_steps", {"steps": [{"tool": "click"}, {"tool": "press_key"}]}) == (
        "cua_run_steps (2 steps)"
    )

    # Sensitive text/value/clipboard payloads must never leak into tool_title
    type_title = tool_title("cua_type_text", {"pid": 99, "text": "SUPER_SECRET_TEXT"})
    assert type_title == "cua_type_text (pid=99)"
    assert "SUPER_SECRET_TEXT" not in type_title


def test_system_prompt_groups_deferred_cua_tools() -> None:
    prompt = build_system_prompt(
        BuildSystemPromptOptions(
            cwd="/tmp/project",
            selected_tools=["read", "codemode", "tool_search"],
            tool_snippets={"read": "read", "codemode": "code", "tool_search": "search"},
            deferred_tool_names=["cua_zoom", "cua_set_window_frame", "mcp__demo__ping"],
        )
    )
    assert "- cua_* (2 tools: cua_set_window_frame, cua_zoom)" in prompt
    assert "- mcp__demo (1 tool: mcp__demo__ping)" in prompt


# ---------------------------------------------------------------------------- ACP permissions


@pytest.mark.asyncio
@pytest.mark.parametrize("permission", ["ask", "auto"])
async def test_acp_read_only_cua_tools_skip_prompt_in_ask_and_auto(
    tmp_path: Path, permission: str
) -> None:
    home = tmp_path / "home"
    project = tmp_path / "project"
    home.mkdir()
    project.mkdir()
    driver = _make_fake_driver_wrapper(tmp_path)

    cfg = CliConfig(
        permission=permission,  # type: ignore[arg-type]
        provider="mock",
        model_id="mock",
        auto=AutoConfig(classifier="rules"),
        codemode=CodemodeConfig(enabled=False),
        computer_use=ComputerUseConfig(enabled=True, command=str(driver), exposure="all"),
    )
    agent = PiAcpAgent(
        stream_fn=_cua_tool_stream("cua_get_window_state", {"pid": 10, "window_id": 20}),
        home=home,
        config=cfg,
    )
    client = _Client(allow=False)
    agent.on_connect(client)
    created = await agent.new_session(cwd=str(project))
    await asyncio.gather(*agent._background_tasks)
    try:
        res = await agent.prompt(
            session_id=created.session_id, prompt=[text_block("inspect window")]
        )
        assert res.stop_reason == "end_turn"
        assert client.requests == []
    finally:
        await agent.close_session(session_id=created.session_id)


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("tool_name", "args"),
    [
        ("cua_click", {"target": {"kind": "window", "pid": 10, "window_id": 20}, "x": 1, "y": 2}),
        ("cua_set_window_frame", {"pid": 10, "window_id": 20}),
        ("cua_move_cursor", {"x": 5, "y": 6}),
        ("cua_clipboard_read", {}),
        ("cua_future_unknown_tool", {}),
    ],
)
@pytest.mark.parametrize("permission", ["ask", "auto"])
async def test_acp_mutating_clipboard_and_unknown_cua_tools_always_prompt(
    tmp_path: Path, permission: str, tool_name: str, args: dict[str, Any]
) -> None:
    home = tmp_path / "home"
    project = tmp_path / "project"
    home.mkdir()
    project.mkdir()
    driver = _make_fake_driver_wrapper(tmp_path)

    cfg = CliConfig(
        permission=permission,  # type: ignore[arg-type]
        provider="mock",
        model_id="mock",
        auto=AutoConfig(classifier="rules"),
        codemode=CodemodeConfig(enabled=False),
        computer_use=ComputerUseConfig(enabled=True, command=str(driver), exposure="all"),
    )
    agent = PiAcpAgent(stream_fn=_cua_tool_stream(tool_name, args), home=home, config=cfg)
    client = _Client(allow=False)
    agent.on_connect(client)
    created = await agent.new_session(cwd=str(project))
    await asyncio.gather(*agent._background_tasks)
    try:
        await agent.prompt(session_id=created.session_id, prompt=[text_block("act")])
        assert len(client.requests) == 1
        assert tool_name in str(client.requests[0].title)
    finally:
        await agent.close_session(session_id=created.session_id)


@pytest.mark.asyncio
async def test_acp_always_approve_runs_mutating_cua_tool_without_prompt(tmp_path: Path) -> None:
    home = tmp_path / "home"
    project = tmp_path / "project"
    home.mkdir()
    project.mkdir()
    driver = _make_fake_driver_wrapper(tmp_path)

    cfg = CliConfig(
        permission="always-approve",
        provider="mock",
        model_id="mock",
        auto=AutoConfig(classifier="rules"),
        codemode=CodemodeConfig(enabled=False),
        computer_use=ComputerUseConfig(enabled=True, command=str(driver), exposure="all"),
    )
    agent = PiAcpAgent(
        stream_fn=_cua_tool_stream("cua_click", {"x": 10, "y": 20}),
        home=home,
        config=cfg,
    )
    client = _Client(allow=False)
    agent.on_connect(client)
    created = await agent.new_session(cwd=str(project))
    await asyncio.gather(*agent._background_tasks)
    try:
        res = await agent.prompt(session_id=created.session_id, prompt=[text_block("click")])
        assert res.stop_reason == "end_turn"
        assert client.requests == []
    finally:
        await agent.close_session(session_id=created.session_id)


# ---------------------------------------------------------------------- H1 / M1 / M2 regressions


def test_computer_use_config_notes_bounded_socket_and_macos_proxy(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    home = tmp_path / "home"
    home.mkdir()
    manifest = tmp_path / "manifest.yaml"
    manifest.write_text("version: 3\n", encoding="utf-8")

    (home / "agent.toml").write_text(
        f"""
[computer_use]
permission_mode = "bounded"
socket = "/tmp/cua-driver.sock"
capability_manifest = "{manifest.as_posix()}"
approve_capability_manifest = true
""".strip(),
        encoding="utf-8",
    )
    cfg_sock = load_config(home)
    assert any("cannot be enforced with socket" in n for n in cfg_sock.computer_use.notes)

    monkeypatch.setattr("pi_agent_cli.config.sys.platform", "darwin")
    (home / "agent.toml").write_text(
        f"""
[computer_use]
permission_mode = "bounded"
direct = false
capability_manifest = "{manifest.as_posix()}"
approve_capability_manifest = true
""".strip(),
        encoding="utf-8",
    )
    cfg_mac = load_config(home)
    assert any("requires direct = true on macOS" in n for n in cfg_mac.computer_use.notes)


def test_cua_element_index_parses_tree_markdown_elements_truncated_json_and_sanitizes() -> None:
    import json

    from pi_agent_cli.cua_targets import CuaElementIndex

    index = CuaElementIndex()
    # 1. Lean cua-driver 0.73.0 tree_markdown format + macOS U+200E BiDi mark.
    index.record_tool_result(
        "cua_get_window_state",
        [
            {
                "type": "text",
                "text": json.dumps(
                    {
                        "snapshot_id": "s0000002c",
                        "tree_markdown": (
                            '  [5] AXButton "\u200eSeven"\n'
                            '  [6] AXButton "Plus"\n'
                            '  [9] AXTextField "Search\t\x1b[31mRed"'
                        ),
                        "elements": [
                            {"element_token": "tok-1", "role": "button", "label": "OK"},
                            {
                                "element_token": "tok-2",
                                "role": "AXTextField",
                                "label": "Line1\nLine2\x1b[31m",
                            },
                        ],
                    }
                ),
            }
        ],
    )
    assert index.describe_tool_input("cua_click", {"element_token": "s0000002c:5"}) == (
        'AXButton "Seven"'
    )
    assert index.describe_tool_input("cua_click", {"element_token": "tok-1"}) == 'button "OK"'
    sanitized = index.describe_tool_input("cua_type_text", {"element_token": "s0000002c:9"})
    assert sanitized == 'AXTextField "Search Red"'
    assert "\x1b" not in sanitized
    sanitized_elem = index.describe_tool_input("cua_type_text", {"element_token": "tok-2"})
    assert sanitized_elem == 'AXTextField "Line1 Line2"'
    assert "\n" not in sanitized_elem and "\x1b" not in sanitized_elem

    # Drag pair and run_steps batch summary.
    assert (
        index.describe_tool_input(
            "cua_drag",
            {"from_element_token": "s0000002c:5", "to_element_token": "s0000002c:6"},
        )
        == 'AXButton "Seven" -> AXButton "Plus"'
    )
    assert (
        index.describe_tool_input(
            "cua_run_steps",
            {
                "steps": [
                    {"tool": "click", "arguments": {"element_token": "s0000002c:5"}},
                    {"tool": "click", "arguments": {"element_token": "s0000002c:6"}},
                ]
            },
        )
        == 'AXButton "Seven", AXButton "Plus"'
    )

    # 2. Truncated JSON fallback (e.g. cut at 64 KB MAX_RESULT_BYTES).
    truncated = (
        '{"snapshot_id":"s000000ff","tree_markdown":'
        '"  [11] AXButton \\"Save\\"\\n  [12] AXButton \\"Canc'
    )
    index.record_tool_result("cua_get_window_state", [{"type": "text", "text": truncated}])
    assert index.describe_tool_input("cua_click", {"element_token": "s000000ff:11"}) == (
        'AXButton "Save"'
    )

    # Unknown token returns None cleanly.
    assert index.describe_tool_input("cua_click", {"element_token": "s99999999:99"}) is None


@pytest.mark.asyncio
async def test_acp_m1_placeholders_and_m2_click_target_resolution_direct_and_auto(
    tmp_path: Path,
) -> None:
    import json

    home = tmp_path / "home"
    project = tmp_path / "project"
    home.mkdir()
    project.mkdir()
    driver = _make_fake_driver_wrapper(tmp_path)

    tiny_png = (
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwC"
        "AAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
    )
    seen_model_images: list[int] = []

    async def two_step_stream(model: Any, context: Any, options: Any = None):
        tool_msgs = [m for m in context.messages if getattr(m, "role", None) == "toolResult"]
        img_count = sum(
            1
            for m in tool_msgs
            for b in (getattr(m, "content", None) or [])
            if (isinstance(b, dict) and b.get("type") == "image")
            or getattr(b, "type", None) == "image"
        )
        seen_model_images.append(img_count)

        if len(tool_msgs) == 0:
            calls: list[ToolCallContent] = [
                {
                    "type": "toolCall",
                    "id": "call_obs_1",
                    "name": "cua_get_window_state",
                    "arguments": {"pid": 101, "window_id": 202},
                }
            ]
        elif len(tool_msgs) == 1:
            calls = [
                {
                    "type": "toolCall",
                    "id": "call_click_1",
                    "name": "cua_click",
                    "arguments": {"element_token": "s0000002c:5"},
                }
            ]
        else:
            return await mock_text_stream(model, context, options)

        events = AssistantMessageEventStream()
        partial = _base_partial(model, calls)
        partial.stopReason = "toolUse"
        events.push(StartEvent(partial=partial.model_copy(deep=True)))
        events.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
        events.set_final_message(partial)
        events.end()
        return events

    cfg = CliConfig(
        permission="ask",
        provider="mock",
        model_id="mock",
        auto=AutoConfig(classifier="rules"),
        codemode=CodemodeConfig(enabled=False),
        computer_use=ComputerUseConfig(enabled=True, command=str(driver), exposure="all"),
    )
    agent = PiAcpAgent(stream_fn=two_step_stream, home=home, config=cfg)
    client = _Client(allow=True)
    agent.on_connect(client)
    created = await agent.new_session(cwd=str(project))
    await asyncio.gather(*agent._background_tasks)
    try:
        res = await agent.prompt(
            session_id=created.session_id, prompt=[text_block("inspect and click Seven")]
        )
        assert res.stop_reason == "end_turn"

        # M1: Model STILL saw the live screenshot on Turn 2 while session JSONL and ACP
        # tool_call_update carry placeholders instead of raw base64 PNGs.
        assert seen_model_images[1] == 1

        tool_updates = [
            u for u in client.updates if getattr(u, "session_update", "") == "tool_call_update"
        ]
        obs_updates = [u for u in tool_updates if getattr(u, "tool_call_id", "") == "call_obs_1"]
        assert obs_updates
        obs_raw = obs_updates[-1].raw_output
        assert tiny_png not in json.dumps(obs_raw)
        assert any(
            "Computer-use screenshot omitted from ACP update" in b.get("text", "")
            for b in obs_raw["content"]
        )

        # Disk session JSONL holds zero base64 PNG payloads and contains the placeholder.
        session_files = list((home / "sessions").rglob("*.jsonl"))
        assert len(session_files) == 1
        disk_text = session_files[0].read_text(encoding="utf-8")
        assert tiny_png not in disk_text
        assert "Computer-use screenshot omitted from session history" in disk_text

        # M2: Approval prompt for cua_click resolves s0000002c:5 to AXButton "Seven"
        # without mutating raw_input sent to the driver.
        assert len(client.requests) == 1
        assert client.requests[0].title == 'cua_click — AXButton "Seven"'
        assert client.requests[0].raw_input == {"element_token": "s0000002c:5"}

        # Tool execution start card also shows the resolved target label.
        click_starts = [
            u
            for u in client.updates
            if getattr(u, "session_update", "") == "tool_call"
            and getattr(u, "tool_call_id", "") == "call_click_1"
        ]
        assert click_starts
        assert click_starts[0].title == 'cua_click — AXButton "Seven"'
    finally:
        await agent.close_session(session_id=created.session_id)


@pytest.mark.asyncio
async def test_acp_m2_click_target_resolution_works_inside_codemode(tmp_path: Path) -> None:
    home = tmp_path / "home"
    project = tmp_path / "project"
    home.mkdir()
    project.mkdir()
    driver = _make_fake_driver_wrapper(tmp_path)

    code = (
        "await tools.cua_get_window_state(pid=101, window_id=202)\n"
        'return await tools.cua_click(element_token="s0000002c:5")\n'
    )
    cfg = CliConfig(
        permission="ask",
        provider="mock",
        model_id="mock",
        auto=AutoConfig(classifier="rules"),
        codemode=CodemodeConfig(enabled=True, require_approval=False),
        computer_use=ComputerUseConfig(enabled=True, command=str(driver), exposure="curated"),
    )
    agent = PiAcpAgent(
        stream_fn=_cua_tool_stream("codemode", {"code": code}), home=home, config=cfg
    )
    client = _Client(allow=True)
    agent.on_connect(client)
    created = await agent.new_session(cwd=str(project))
    await asyncio.gather(*agent._background_tasks)
    try:
        res = await agent.prompt(
            session_id=created.session_id, prompt=[text_block("click Seven via codemode")]
        )
        assert res.stop_reason == "end_turn"
        assert len(client.requests) == 1
        assert client.requests[0].title == 'cua_click — AXButton "Seven" (codemode)'
        assert client.requests[0].raw_input == {"element_token": "s0000002c:5"}
    finally:
        await agent.close_session(session_id=created.session_id)


def test_cua_element_index_parses_real_cua_driver_text_tree() -> None:
    """A real ``get_window_state`` text (cua-driver 0.73.0): a plain header and list bullets."""
    from pi_agent_cli.cua_targets import CuaElementIndex

    text = (
        "window_id=10692 pid=45717 elements=34 snapshot_id=s0000002e "
        "ui_tree_revision=1796448620487316\n"
        'element_token for row [N] = s0000002e:N (row [1] is "s0000002e:1")\n'
        "\n"
        '- [0] AXWindow "计算器" [id=main actions=[raise]]\n'
        '    - AXStaticText = "0" (编辑字段)\n'
        "    - [1] AXButton (删除) [id=Delete actions=[press]]\n"
        "    - [5] AXButton (7) [id=Seven actions=[press]]\n"
    )
    index = CuaElementIndex()
    added = index.record_tool_result("cua_get_window_state", [{"type": "text", "text": text}])
    assert added == 3  # the AXStaticText row has no [N] index, so it has no token
    assert index.describe_tool_input("cua_click", {"element_token": "s0000002e:5"}) == (
        "AXButton (7) [id=Seven actions=[press]]"
    )
    assert index.describe_tool_input("cua_click", {"element_token": "s0000002e:0"}) == (
        'AXWindow "计算器" [id=main actions=[raise]]'
    )
    assert index.lookup("s0000002e:2") is None
