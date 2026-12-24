"""The parts of MCP Apps (``pi_agent_cli.mcp_apps``, X17) that need no MCP server. The whole way is
in ``packages/pi-mcp/tests/test_app_pages.py``."""

from __future__ import annotations

import base64
from importlib.resources import files
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli.config import load_config
from pi_agent_cli.mcp_apps import (
    MAX_CALLS,
    MAX_OPEN,
    MAX_PAGE_BYTES,
    MAX_RESULT_BYTES,
    MIME_TYPE,
    AppCall,
    AppCsp,
    AppResource,
    AppServers,
    AppStore,
    Look,
    PageError,
)

ROOT = Path(__file__).resolve().parents[3]


class Connection:
    server = "mock"

    def tool(self, name: str) -> None:
        return None

    def public_name(self, tool: str) -> str:
        return tool

    async def call_tool(self, tool: str, arguments: dict[str, Any]) -> dict[str, Any]:
        return {}

    async def read_resource(self, uri: str) -> dict[str, Any]:
        return {}


def put(store: AppStore, call_id: str, text: str = "") -> bool:
    return store.put(
        call_id,
        connection=Connection(),
        tool="t",
        resource_uri="ui://t",
        arguments={},
        result={"content": [{"type": "text", "text": text}]},
    )


def page(**item: Any) -> AppResource:
    return AppResource.from_read({"contents": [item]})


@pytest.mark.parametrize("name", ["mcp_apps.html", "mcp_apps.js"])
def test_the_host_page_is_the_one_of_pi_rust(name: str):
    ours = (files("pi_agent_cli") / "data" / name).read_text(encoding="utf-8")
    theirs = ROOT / "crates" / "zycode-acp" / "src" / name
    assert ours == theirs.read_text(encoding="utf-8")


class TestTheSetting:
    @pytest.mark.parametrize(
        ("text", "enabled", "note"),
        [
            ("", False, None),
            ("[mcp_apps]\nenabled = true\n", True, None),
            ("[mcp_apps]\nenabled = false\n", False, None),
            (
                '[mcp_apps]\nenabled = "yes"\n',
                False,
                "enabled in [mcp_apps] must be true or false. MCP Apps are off.",
            ),
            (
                "[mcp_apps]\nenabled = true\nsize = 1\n",
                True,
                'The key "size" in [mcp_apps] is not known, and it is ignored.',
            ),
            (
                "mcp_apps = true\n",
                False,
                "mcp_apps in agent.toml is not a table, and it is ignored.",
            ),
        ],
    )
    def test_the_table(self, tmp_path: Path, text: str, enabled: bool, note: str | None):
        (tmp_path / "agent.toml").write_text(text, encoding="utf-8")
        config = load_config(tmp_path)
        assert config.mcp_apps is enabled
        assert [n for n in config.auto.notes if "mcp_apps" in n] == ([note] if note else [])


class TestTheStore:
    def test_the_oldest_call_goes(self):
        store = AppStore()
        for number in range(MAX_CALLS + 1):
            assert put(store, str(number))
        assert store.get("0") is None and store.get("1") is not None

    def test_a_result_that_is_too_large_has_no_page(self):
        store = AppStore()
        assert not put(store, "a", "é" * (MAX_RESULT_BYTES // 2))
        assert store.get("a") is None


class TestTheResource:
    def test_a_page_is_read(self):
        found = page(
            mimeType="Text/HTML; charset=utf-8; profile=mcp-app",
            text="<p>hi",
            _meta={
                "ui": {
                    "prefersBorder": False,
                    "csp": {"connectDomains": ["https://api.example.com"]},
                }
            },
        )
        assert found.html == "<p>hi" and found.prefers_border is False
        assert found.csp.connect == ("https://api.example.com",)
        blob = base64.b64encode(b"<p>hi").decode()
        assert page(mimeType=MIME_TYPE, blob=blob).html == "<p>hi"

    @pytest.mark.parametrize(
        "item",
        [
            {"mimeType": "text/html", "text": "x"},
            {"text": "x"},
            {"mimeType": MIME_TYPE},
            {"mimeType": MIME_TYPE, "blob": "%%%"},
            {"mimeType": MIME_TYPE, "blob": base64.b64encode(b"\xff").decode()},
            {"mimeType": MIME_TYPE, "text": "x" * (MAX_PAGE_BYTES + 1)},
        ],
    )
    def test_what_is_no_page(self, item: dict[str, Any]):
        with pytest.raises(PageError):
            page(**item)

    def test_an_empty_answer(self):
        for answer in ({}, {"contents": []}, {"contents": ["x"]}):
            with pytest.raises(PageError):
                AppResource.from_read(answer)


class TestThePolicy:
    def test_a_page_that_declares_nothing_loads_nothing(self):
        assert AppCsp().header("http://127.0.0.1:1") == (
            "default-src 'none'; script-src 'self' 'unsafe-inline'; "
            "style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; "
            "font-src 'self' data:; media-src 'self' data: blob:; connect-src 'none'; "
            "frame-src 'none'; base-uri 'self'; worker-src blob:; object-src 'none'; "
            "form-action 'none'; webrtc 'block'; frame-ancestors http://127.0.0.1:1"
        )

    def test_a_source_cannot_add_a_directive_or_open_every_host(self):
        csp = AppCsp.from_meta(
            {
                "connectDomains": [
                    "https://ok.example.com",
                    "https://*.example.com:443",
                    "wss://ws.example.com/a/b",
                    "http://localhost:3000",
                    "*",
                    "https:",
                    "https://*",
                    "https://a.com; script-src *",
                    "https://a.com https://b.com",
                    "https://a.com,b",
                    "https://a.com\n",
                    "https://a.com/x\n",
                    "https://a.com:80\n",
                    "javascript://x",
                    "data:",
                    "https://a.com/'x'",
                    "https://",
                    "https://a..com",
                    "https://a.com:x",
                    "https://a.com:٣",
                    7,
                ],
                "resourceDomains": ["https://cdn.example.com", "wss://no.example.com"],
                "frameDomains": "https://a.com",
            }
        )
        assert csp.connect == (
            "https://ok.example.com",
            "https://*.example.com:443",
            "wss://ws.example.com/a/b",
            "http://localhost:3000",
        )
        assert csp.resource == ("https://cdn.example.com",)
        assert csp.frame == ()
        header = csp.header("x")
        assert "script-src 'self' 'unsafe-inline' https://cdn.example.com;" in header


def test_how_the_client_shows_a_page():
    look = Look.from_params({"theme": "dark", "locale": "zh-Hans-CN", "browser": True})
    assert look == Look(theme="dark", locale="zh-Hans-CN", browser=True)
    assert Look.from_params({"theme": "red", "locale": "a b", "browser": 1}) == Look()
    assert Look.from_params({"embed": "vscode", "browser": True}) == Look(vscode=True)
    assert Look.from_params({"embed": True}) == Look()


async def test_the_oldest_page_ends_for_a_new_one():
    async def call_tool(*_: Any) -> dict[str, Any]:
        return {}

    servers = AppServers()
    call = AppCall(Connection(), "t", "ui://t", {}, {})
    resource = AppResource("<p>", AppCsp(), None)
    try:
        opened = [
            await servers.open(str(n), call, resource, Look(), call_tool)
            for n in range(MAX_OPEN + 1)
        ]
        assert len({app.url for app in opened}) == MAX_OPEN + 1
        assert not servers.close(opened[0].id)
        assert servers.close(opened[1].id)
    finally:
        servers.close_all()
    assert not servers.close(opened[-1].id)
