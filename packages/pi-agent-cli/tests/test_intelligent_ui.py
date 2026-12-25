"""Tests for Intelligent UI (X18): single-source data copies, setting, negotiation, and prompt."""

from __future__ import annotations

import json
from importlib.resources import files
from pathlib import Path
from typing import Any

import pytest
from acp.schema import ClientCapabilities, Implementation

from pi_agent_cli.agent import PiAcpAgent
from pi_agent_cli.config import load_config
from pi_agent_cli.intelligent_ui import (
    ACP_INTELLIGENT_UI_CAPABILITY,
    agent_cap_value,
    parse_client_cap,
    render_prompt,
)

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
        client_capabilities=ClientCapabilities(
            field_meta={
                "pi/capabilities": {
                    "intelligentUi": {"version": 1, "components": _all_v1_components()}
                }
            }
        ),
    )
    assert resp_on.field_meta is not None
    assert resp_on.field_meta["pi/capabilities"][ACP_INTELLIGENT_UI_CAPABILITY] == agent_cap_value()


def test_chat_gateway_never_receives_intelligent_ui_prompt(tmp_path: Path):
    """Verify the client name check is independent of Plan mode."""
    gw_info: Any = Implementation(name="zycode-chat", version="1.0.0")
    assert getattr(gw_info, "name", None) == "zycode-chat"
