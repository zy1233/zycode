"""Tests for Intelligent UI (X18): single-source data copies, setting, negotiation, and prompt."""

from __future__ import annotations

import json
from importlib.resources import files
from pathlib import Path
from typing import Any

import pytest
from acp import text_block
from acp.schema import (
    ClientCapabilities,
    DeniedOutcome,
    Implementation,
    RequestPermissionResponse,
)

from pi_agent_cli.agent import PiAcpAgent
from pi_agent_cli.config import CliConfig, load_config
from pi_agent_cli.intelligent_ui import (
    ACP_INTELLIGENT_UI_CAPABILITY,
    agent_cap_value,
    parse_client_cap,
    render_prompt,
)
from pi_agent_core.tests.mock_stream import mock_text_stream

ROOT = Path(__file__).resolve().parents[3]


@pytest.mark.parametrize("name", ["iui-catalog-v1.json", "iui-prompt-v1.txt"])
def test_data_files_match_zycode_protocol(name: str):
    ours = (files("pi_agent_cli") / "data" / name).read_text(encoding="utf-8")
    theirs = ROOT / "crates" / "zycode-protocol" / "data" / name
    assert ours == theirs.read_text(encoding="utf-8")


def test_vscode_catalog_matches_zycode_protocol():
    theirs = ROOT / "crates" / "zycode-protocol" / "data" / "iui-catalog-v1.json"
    vscode = ROOT / "vscode" / "src" / "core" / "iui-catalog-v1.json"
    assert vscode.read_text(encoding="utf-8") == theirs.read_text(encoding="utf-8")


class TestTheSetting:
    @pytest.mark.parametrize(
        ("text", "enabled", "note"),
        [
            ("", False, None),
            ("[intelligent_ui]\nenabled = true\n", True, None),
            ("[intelligent_ui]\nenabled = false\n", False, None),
            (
                '[intelligent_ui]\nenabled = "yes"\n',
                False,
                "enabled in [intelligent_ui] must be true or false. Intelligent UI is off.",
            ),
            (
                "[intelligent_ui]\nenabled = true\nsize = 1\n",
                True,
                'The key "size" in [intelligent_ui] is not known, and it is ignored.',
            ),
            (
                "intelligent_ui = true\n",
                False,
                "intelligent_ui in agent.toml is not a table, and it is ignored.",
            ),
        ],
    )
    def test_the_table(self, tmp_path: Path, text: str, enabled: bool, note: str | None):
        (tmp_path / "agent.toml").write_text(text, encoding="utf-8")
        config = load_config(tmp_path)
        assert config.intelligent_ui is enabled
        assert [n for n in config.auto.notes if "intelligent_ui" in n] == ([note] if note else [])


def _all_v1_components() -> list[str]:
    raw = json.loads(
        (files("pi_agent_cli") / "data" / "iui-catalog-v1.json").read_text(encoding="utf-8")
    )
    return list(raw["components"].keys())


def test_parse_client_cap_validation():
    assert parse_client_cap(None) is None
    bool_caps = ClientCapabilities(field_meta={"pi/capabilities": {"intelligentUi": True}})
    assert parse_client_cap(bool_caps) is None
    assert (
        parse_client_cap(
            ClientCapabilities(
                field_meta={
                    "pi/capabilities": {
                        "intelligentUi": {"version": 2, "components": _all_v1_components()}
                    }
                }
            )
        )
        is None
    )
    assert (
        parse_client_cap(
            ClientCapabilities(
                field_meta={
                    "pi/capabilities": {"intelligentUi": {"version": 1, "components": ["Card"]}}
                }
            )
        )
        is None
    )
    parsed = parse_client_cap(
        ClientCapabilities(
            field_meta={
                "pi/capabilities": {
                    "intelligentUi": {"version": 1, "components": _all_v1_components()}
                }
            }
        )
    )
    assert parsed is not None
    assert parsed.version == 1


def test_render_prompt_filters_components_and_ask_user_question():
    base = ["Card", "Row", "Metric", "Slider", "Button", "Text"]
    prompt_base = render_prompt(base, has_ask_user_question=False)
    assert prompt_base is not None
    assert "Other elements:" not in prompt_base
    assert "ask_user_question" not in prompt_base
    assert "To ask the user, use plain text." in prompt_base

    prompt_all = render_prompt(_all_v1_components(), has_ask_user_question=True)
    assert prompt_all is not None
    assert "Other elements: <Col>, <Grid cols={2}>" in prompt_all
    assert "ask_user_question" in prompt_all
    assert "{{components}}" not in prompt_all


class _StubClient:
    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        return None

    async def request_permission(
        self, session_id: str, tool_call: Any, options: list[Any], **kwargs: Any
    ) -> RequestPermissionResponse:
        return RequestPermissionResponse(outcome=DeniedOutcome(outcome="cancelled"))


async def _session_system_prompt(
    tmp_path: Path,
    *,
    enabled: bool,
    client_name: str,
    client_capabilities: ClientCapabilities | None,
    plan_mode: bool = True,
    session_meta: dict[str, Any] | None = None,
) -> tuple[Any, str]:
    home = tmp_path / "home"
    work = tmp_path / "work"
    home.mkdir(parents=True, exist_ok=True)
    work.mkdir(parents=True, exist_ok=True)
    seen_prompts: list[str] = []

    async def fake_stream(model: Any, context: Any, options: Any = None) -> Any:
        seen_prompts.append(context.system_prompt or "")
        return await mock_text_stream(model, context, options)

    config = CliConfig(
        permission="ask",
        provider="mock",
        model_id="mock",
        intelligent_ui=enabled,
    )
    agent = PiAcpAgent(stream_fn=fake_stream, home=home, config=config)
    agent.on_connect(_StubClient())  # type: ignore[arg-type]
    init = await agent.initialize(
        protocol_version=1,
        client_info=Implementation(name=client_name, version="1.0.0"),
        client_capabilities=client_capabilities,
    )
    extra: dict[str, Any] = {} if plan_mode else {"planMode": False}
    extra.update(session_meta or {})
    session = (await agent.new_session(cwd=str(work), **extra)).session_id
    await agent.prompt(session_id=session, prompt=[text_block("hello")])
    assert seen_prompts
    return init, seen_prompts[0]


def _x18_caps(components: list[str] | None = None) -> ClientCapabilities:
    comps = _all_v1_components() if components is None else components
    return ClientCapabilities(
        field_meta={"pi/capabilities": {"intelligentUi": {"version": 1, "components": comps}}}
    )


@pytest.mark.asyncio
async def test_initialize_announces_intelligent_ui_only_when_enabled(tmp_path: Path):
    off_home = tmp_path / "off"
    off_home.mkdir()
    agent_off = PiAcpAgent(home=off_home, config=load_config(off_home))
    resp_off = await agent_off.initialize(protocol_version=1)
    assert resp_off.field_meta is not None
    assert ACP_INTELLIGENT_UI_CAPABILITY not in resp_off.field_meta["pi/capabilities"]

    on_home = tmp_path / "on"
    on_home.mkdir()
    (on_home / "agent.toml").write_text("[intelligent_ui]\nenabled = true\n", encoding="utf-8")
    agent_on = PiAcpAgent(home=on_home, config=load_config(on_home))
    resp_on = await agent_on.initialize(
        protocol_version=1,
        client_info=Implementation(name="zycode-vscode", version="1.0.0"),
        client_capabilities=_x18_caps(),
    )
    assert resp_on.field_meta is not None
    assert resp_on.field_meta["pi/capabilities"][ACP_INTELLIGENT_UI_CAPABILITY] == agent_cap_value()


@pytest.mark.asyncio
async def test_session_receives_prompt_only_when_enabled_negotiated_and_interactive(tmp_path: Path):
    # Enabled + interactive client + X18 v1 (even with planMode=False: independent of Plan mode).
    init_on, prompt_on = await _session_system_prompt(
        tmp_path / "on",
        enabled=True,
        client_name="zycode-vscode",
        client_capabilities=_x18_caps(),
        plan_mode=False,
    )
    assert init_on.field_meta is not None
    assert init_on.field_meta["pi/capabilities"][ACP_INTELLIGENT_UI_CAPABILITY] == agent_cap_value()
    expected_no_ask = render_prompt(_all_v1_components(), has_ask_user_question=False)
    assert expected_no_ask is not None and expected_no_ask in prompt_on
    assert "ask_user_question" not in prompt_on

    # Setting off: no capability announcement and no iui prompt.
    init_off, prompt_off = await _session_system_prompt(
        tmp_path / "off",
        enabled=False,
        client_name="zycode-vscode",
        client_capabilities=_x18_caps(),
    )
    assert init_off.field_meta is not None
    assert ACP_INTELLIGENT_UI_CAPABILITY not in init_off.field_meta["pi/capabilities"]
    assert "```iui" not in prompt_off

    # Missing X18 capability (or boolean true): no iui prompt.
    _, prompt_no_cap = await _session_system_prompt(
        tmp_path / "no_cap",
        enabled=True,
        client_name="zycode-vscode",
        client_capabilities=ClientCapabilities(),
    )
    assert "```iui" not in prompt_no_cap

    bool_caps = ClientCapabilities(field_meta={"pi/capabilities": {"intelligentUi": True}})
    _, prompt_bool_cap = await _session_system_prompt(
        tmp_path / "bool_cap",
        enabled=True,
        client_name="zycode-vscode",
        client_capabilities=bool_caps,
    )
    assert "```iui" not in prompt_bool_cap


@pytest.mark.asyncio
async def test_chat_gateway_never_receives_intelligent_ui_prompt(tmp_path: Path):
    """Real session opened by ``zycode-chat`` gets no Intelligent UI prompt even with setting on."""
    _, prompt_gw = await _session_system_prompt(
        tmp_path / "gw",
        enabled=True,
        client_name="zycode-chat",
        client_capabilities=_x18_caps(),
    )
    assert "```iui" not in prompt_gw


@pytest.mark.asyncio
async def test_a_session_opened_without_views_gets_no_prompt_although_the_client_announced_x18(
    tmp_path: Path,
):
    """The daemon announces X18 once for all its clients. It opens the session of a remote client
    (the chat gateway, which cannot draw a view) with ``_meta.intelligentUi: false``."""
    _, prompt = await _session_system_prompt(
        tmp_path / "remote",
        enabled=True,
        client_name="zycode-daemon",
        client_capabilities=_x18_caps(),
        plan_mode=False,
        session_meta={"intelligentUi": False},
    )
    assert prompt
    assert "```iui" not in prompt
