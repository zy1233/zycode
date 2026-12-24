"""MCP Apps the whole way: a server with pages, ``pi-mcp``, the agent, and a client that opens the
page of a call over HTTP. ``crates/zycode-acp/tests/mcp_apps.rs`` tests the same of ``pi-rust``."""

from __future__ import annotations

import asyncio
import json
import sys
from collections.abc import AsyncIterator
from dataclasses import dataclass, replace
from pathlib import Path
from typing import Any

import pi_mcp
import pytest
from acp import RequestError
from acp.schema import ClientCapabilities, McpServerStdio
from mcp_support import ToolScript, stdio_server, until
from test_mcp_acp import Client, World, prompt, settle, tool_results
from test_mcp_acp import world as _world_fixture

from pi_agent_cli.agent import PiAcpAgent
from pi_agent_cli.config import CliConfig

world = _world_fixture
SERVER = Path(__file__).with_name("mock_app_server.py")
TITLE = "</script><b>"
CALL = "call_0"  # the id that ``ToolScript`` gives to its first call


@dataclass
class Answer:
    status: int
    head: str
    body: str

    def header(self, name: str) -> str:
        for line in self.head.split("\r\n"):
            key, _, value = line.partition(": ")
            if key.lower() == name:
                return value
        raise AssertionError(f"no {name} in {self.head}")


@dataclass(frozen=True)
class Page:
    host: str
    key: str

    @classmethod
    def of(cls, url: str) -> Page:
        host, key, rest = url.removeprefix("http://").split("/")
        assert rest == ""
        return cls(host, key)

    @property
    def origin(self) -> str:
        return f"http://{self.host}"

    async def raw(
        self,
        method: str,
        path: str,
        *headers: tuple[str, str],
        host: str | None = None,
        body: str = "",
    ) -> Answer:
        port = int(self.host.rpartition(":")[2])
        reader, writer = await asyncio.open_connection("127.0.0.1", port)
        try:
            lines = [f"{method} {path} HTTP/1.1", f"Host: {host or self.host}"]
            lines += [f"Content-Length: {len(body.encode())}"]
            lines += [f"{name}: {value}" for name, value in headers]
            writer.write(("\r\n".join([*lines, "", ""]) + body).encode())
            data = (await asyncio.wait_for(reader.read(), 20)).decode()
        finally:
            writer.close()
        head, _, text = data.partition("\r\n\r\n")
        return Answer(int(head.split(" ")[1]), head, text)

    async def get(self) -> Answer:
        return await self.raw("GET", f"/{self.key}/")

    async def rpc(self, method: str, params: Any) -> dict[str, Any]:
        body = json.dumps({"method": method, "params": params})
        answer = await self.raw("POST", f"/{self.key}/rpc", ("Origin", self.origin), body=body)
        assert answer.status == 200
        reply: dict[str, Any] = json.loads(answer.body)
        return reply

    async def is_gone(self) -> bool:
        try:
            await self.get()
        except (OSError, IndexError):  # refused, or closed with no answer
            return True
        return False


def config_of(html: str) -> dict[str, Any]:
    text = html.split('id="config">', 1)[1].split("</script>", 1)[0]
    config: dict[str, Any] = json.loads(text)
    return config


class Apps:
    """An agent, a session with the mock server, and one finished turn."""

    def __init__(self, agent: PiAcpAgent, client: Client, session_id: str, llm: ToolScript):
        self.agent, self.client, self.session_id, self.llm = agent, client, session_id, llm

    @classmethod
    async def start(
        cls,
        world: World,
        *calls: tuple[str, dict[str, Any]],
        enabled: bool = True,
        shows: bool = True,
        permission: str = "always-approve",
        args: tuple[str, ...] = (),
    ) -> Apps:
        llm = ToolScript(*(calls or (("mcp__mock__chart", {"title": TITLE}),)))
        client = Client()
        agent = PiAcpAgent(
            stream_fn=llm,
            home=world.tmp_path / "pi-home",
            config=CliConfig(
                permission=permission,  # type: ignore[arg-type]
                provider="mock",
                model_id="mock",
                mcp_apps=enabled,
            ),
            extensions=[pi_mcp.activate],
        )
        agent.on_connect(client)  # type: ignore[arg-type]
        world.agents.append(agent)
        init = await agent.initialize(
            protocol_version=1,
            client_capabilities=ClientCapabilities(
                field_meta={"pi/capabilities": {"mcpApps": shows}}
            ),
        )
        assert init.field_meta is not None
        assert init.field_meta["pi/capabilities"]["mcpApps"] is (enabled and shows)
        server = McpServerStdio(
            name="mock", command=sys.executable, args=[str(SERVER), *args], env=[]
        )
        created = await agent.new_session(cwd=str(world.project), mcp_servers=[server])
        await settle(agent)
        await prompt(agent, created.session_id)
        return cls(agent, client, created.session_id, llm)

    def pages(self) -> list[Any]:
        """``_meta["pi/mcpApp"]`` of every update that has one."""
        metas = [getattr(update, "field_meta", None) or {} for update in self.client.updates]
        return [meta["pi/mcpApp"] for meta in metas if "pi/mcpApp" in meta]

    async def open(self, call: str = CALL, **params: Any) -> dict[str, Any]:
        return await self.agent.ext_method(
            "pi/session/mcp_app_open", {"sessionId": self.session_id, "toolCallId": call, **params}
        )

    async def close(self, app_id: str) -> Any:
        answer = await self.agent.ext_method(
            "pi/session/mcp_app_close", {"sessionId": self.session_id, "appId": app_id}
        )
        return answer["closed"]


@pytest.fixture()
async def apps(world: World) -> AsyncIterator[Apps]:
    yield await Apps.start(world)


class TestThePage:
    async def test_a_call_with_a_page_opens_it_on_two_origins(self, apps: Apps):
        assert apps.pages() == [
            {"server": "mock", "tool": "chart", "resourceUri": "ui://mock/chart"}
        ]
        opened = await apps.open(theme="dark", locale="zh-CN")
        assert opened["prefersBorder"] is True
        host = Page.of(opened["url"])
        answer = await host.get()
        assert answer.status == 200
        config = config_of(answer.body)
        assert config["arguments"] == {"title": TITLE}
        assert config["result"]["structuredContent"] == {"points": [1, 2, 3]}
        assert config["result"]["_meta"] == {"note": "for the page"}
        assert config["hostContext"]["theme"] == "dark"
        assert config["hostContext"]["locale"] == "zh-CN"
        tool = config["hostContext"]["toolInfo"]["tool"]
        assert tool["name"] == "chart" and tool["description"] == "Draw a chart."
        assert "title" in tool["inputSchema"]["properties"]

        app = Page.of(config["appUrl"])
        assert opened["appUrl"] == config["appUrl"]
        assert app.host != host.host and app.key != host.key
        policy = answer.header("content-security-policy")
        assert f"frame-src {app.origin};" in policy
        assert policy.endswith("frame-ancestors 'none'") and "unsafe" not in policy
        assert 'sandbox="allow-scripts allow-same-origin allow-forms"' in answer.body

        page = await app.get()
        assert page.body == "<!doctype html><p id=chart>chart</p>"
        policy = page.header("content-security-policy")
        assert "connect-src https://api.example.com;" in policy
        assert policy.endswith(f"frame-ancestors {host.origin}")
        assert "camera=()" in page.header("permissions-policy")

    async def test_a_browser_tab_gives_the_app_a_host_name_of_its_own(self, apps: Apps):
        app = Page.of((await apps.open(browser=True))["appUrl"])
        assert app.host.startswith("app-") and ".localhost:" in app.host
        assert (await app.get()).status == 200

    async def test_a_view_of_vs_code_may_frame_the_page(self, apps: Apps):
        opened = await apps.open(embed="vscode", browser=True)
        host, app = Page.of(opened["url"]), Page.of(opened["appUrl"])
        assert app.host.startswith("127.0.0.1:")
        answer = await host.get()
        assert config_of(answer.body)["embedded"] is True
        policy = answer.header("content-security-policy")
        assert policy.endswith("frame-ancestors vscode-webview: vscode-file:")
        policy = (await app.get()).header("content-security-policy")
        assert policy.endswith(f"frame-ancestors {host.origin} vscode-webview: vscode-file:")

    async def test_a_request_needs_the_key_the_host_and_the_origin(self, apps: Apps):
        opened = await apps.open()
        host, app = Page.of(opened["url"]), Page.of(opened["appUrl"])
        for page in (host, app):
            assert (await page.raw("GET", "/")).status == 404
            assert (await page.raw("GET", "/x/")).status == 404
            assert (await page.raw("POST", f"/{page.key}/")).status == 404
            # A name that points at this computer (DNS rebinding).
            assert (await page.raw("GET", f"/{page.key}/", host="evil.example")).status == 404
        assert (await host.raw("GET", f"/{app.key}/")).status == 404

        rpc = f"/{host.key}/rpc"
        body = json.dumps({"method": "tools/call", "params": {"name": "refresh"}})
        assert (await host.raw("POST", rpc, body=body)).status == 403
        for origin in ("null", "https://evil.example", app.origin):
            assert (await host.raw("POST", rpc, ("Origin", origin), body=body)).status == 403
        good = ("Origin", host.origin)
        assert (await host.raw("POST", rpc, good, body="{")).status == 400
        assert (await host.raw("POST", rpc, good, ("Content-Length", "9"))).status == 400
        assert (await host.raw("POST", rpc, good, ("Transfer-Encoding", "chunked"))).status == 411
        assert (await host.raw("GET", rpc, ("X", "y" * 20_000))).status == 431


class TestWhatThePageAsks:
    async def test_a_tool_of_its_server_after_the_permission_check(self, world: World):
        apps = await Apps.start(world, permission="ask")
        assert apps.client.permission_titles == ["mcp__mock__chart"]
        page = Page.of((await apps.open())["url"])

        def call(name: str) -> dict[str, Any]:
            return {"name": name, "arguments": {"n": 1}}

        answer = await page.rpc("tools/call", call("refresh"))
        assert answer["result"]["content"][0]["text"] == "refresh: 1"
        asked = 'mcp__mock__refresh (asked by the page of the MCP server "mock")'
        assert apps.client.permission_titles[1:] == [asked]
        # A tool that says it is harmless runs with no question, as for the model.
        answer = await page.rpc("tools/call", call("refresh_quietly"))
        assert answer["result"]["content"][0]["text"] == "quiet: 1"
        # The page gets an answer with ``isError`` as it is.
        answer = await page.rpc("tools/call", {"name": "refuse"})
        assert answer["result"]["isError"] is True
        assert len(apps.client.permission_titles) == 3

        for name in ("model_only", "nothing", "write"):
            answer = await page.rpc("tools/call", call(name))
            assert answer["error"]["message"] == f'The tool "{name}" is not for pages.'
        assert len(apps.client.permission_titles) == 3

        apps.client.allow = False
        answer = await page.rpc("tools/call", call("refresh"))
        assert answer["error"]["message"] == "User denied permission"

    async def test_auto_judges_it_like_a_call_of_the_model(self, world: World):
        apps = await Apps.start(world)
        await apps.agent.set_session_mode(session_id=apps.session_id, mode_id="auto")
        page = Page.of((await apps.open())["url"])
        await page.rpc("tools/call", {"name": "refresh"})
        (title,) = apps.client.permission_titles
        assert title.startswith(
            'mcp__mock__refresh (asked by the page of the MCP server "mock"; Auto: '
        )

    async def test_resources_and_nothing_else(self, apps: Apps):
        page = Page.of((await apps.open())["url"])
        answer = await page.rpc("resources/read", {"uri": "ui://mock/chart"})
        assert answer["result"]["contents"][0]["uri"] == "ui://mock/chart"
        answer = await page.rpc("resources/read", {"uri": "ui://mock/other"})
        assert answer["error"]["code"] == -32000
        assert (await page.rpc("resources/read", {}))["error"]["code"] == -32602
        assert (await page.rpc("resources/read", {"uri": "x"}))["error"]["code"] == -32000
        assert (await page.rpc("tools/list", {}))["error"]["code"] == -32601
        answer = await page.rpc("tools/call", {"name": "refresh", "arguments": [1]})
        assert answer["error"]["code"] == -32602


class TestTheEnd:
    async def test_a_page_ends_with_its_close_and_with_its_session(self, apps: Apps):
        first, second = await apps.open(), await apps.open()
        assert await apps.close(first["appId"]) is True
        assert await apps.close(first["appId"]) is False
        assert await Page.of(first["url"]).is_gone()
        assert await Page.of(first["appUrl"]).is_gone()
        assert (await Page.of(second["url"]).get()).status == 200
        await apps.agent.close_session(session_id=apps.session_id)
        assert await Page.of(second["url"]).is_gone()

    async def test_a_chat_that_is_opened_again_has_no_page(self, apps: Apps, world: World):
        opened = await apps.open()
        await apps.agent.close_session(session_id=apps.session_id)
        apps.client.updates.clear()
        await apps.agent.load_session(
            cwd=str(world.project), session_id=apps.session_id, mcp_servers=[]
        )
        await settle(apps.agent)
        assert apps.client.updates and apps.pages() == []
        assert await Page.of(opened["url"]).is_gone()
        with pytest.raises(RequestError) as error:
            await apps.open()
        assert error.value.data["reason"] == "app_gone"

    async def test_what_cannot_open_says_why(self, world: World):
        apps = await Apps.start(world, ("mcp__mock__lost_page", {}))
        with pytest.raises(RequestError) as error:
            await apps.open()
        assert error.value.data == {"reason": "app_failed", "method": "pi/session/mcp_app_open"}
        assert "ui://mock/nothing" in str(error.value)
        with pytest.raises(RequestError) as error:
            await apps.open("other")
        assert error.value.data["reason"] == "app_gone"
        with pytest.raises(RequestError) as error:
            await apps.open("")
        assert error.value.data["reason"] == "toolCallId is required"


class TestWhoGetsPages:
    async def test_the_server_hears_that_this_client_shows_pages(self, world: World):
        file = world.tmp_path / "capabilities.json"
        await Apps.start(world, args=(str(file),))
        await until(file.exists)
        said = json.loads(file.read_text())
        assert said["extensions"] == {
            "io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}
        }

    @pytest.mark.parametrize(("enabled", "shows"), [(False, True), (True, False)])
    async def test_without_the_setting_or_the_client_nothing_changes(
        self, world: World, enabled: bool, shows: bool
    ):
        file = world.tmp_path / "capabilities.json"
        apps = await Apps.start(world, enabled=enabled, shows=shows, args=(str(file),))
        assert await tool_results(apps.agent, apps.session_id) == ["3 points"]
        assert apps.pages() == []
        assert "extensions" not in json.loads(file.read_text())
        with pytest.raises(RequestError) as error:
            await apps.open()
        assert error.value.data["reason"] == "app_gone"

    async def test_the_model_gets_its_tools_and_not_those_of_the_page(self, apps: Apps):
        names = {name for name in apps.llm.offered[0] if name.startswith("mcp__")}
        assert names == {
            f"mcp__mock__{name}"
            for name in ("chart", "broken_chart", "lost_page", "plain", "model_only")
        }

    async def test_a_failed_call_and_a_tool_with_no_page(self, world: World):
        apps = await Apps.start(world, ("mcp__mock__broken_chart", {}), ("mcp__mock__plain", {}))
        assert await tool_results(apps.agent, apps.session_id) == ["no data", "plain"]
        assert apps.pages() == []


async def test_a_tool_with_a_page_is_not_deferred(lab: Any):
    """A call that ``codemode`` makes has no page to open, so these tools stay in the list."""

    class Host:
        def get(self, name: str) -> Any:
            return {"apps": self}.get(name)

    def with_settings(store: Any) -> None:
        lab.pi.get_settings = lambda: {"defer_mcp": True, "apps": store}
        lab.pi.get_active_tools = lambda: ["codemode"]

    server = replace(stdio_server("mock"), args=(str(SERVER),))
    with_settings(Host())
    await lab.start(server)
    assert lab.pi.tools["mcp__mock__chart"].deferred is False
    assert lab.pi.tools["mcp__mock__plain"].deferred is True
