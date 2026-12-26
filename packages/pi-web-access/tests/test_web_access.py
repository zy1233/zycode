"""Tests for pi-web-access extension (mock HTTP, no real API keys)."""

from __future__ import annotations

from typing import Any
from unittest.mock import AsyncMock, MagicMock, patch

import pytest
from pi_web_access.fetch_url import _simple_html_to_text, create_fetch_url_tool
from pi_web_access.web_search import (
    WebSearchParams,
    _detect_provider,
    create_web_search_tool,
    web_search_execute,
)

# ---------------------------------------------------------------------------
# _simple_html_to_text
# ---------------------------------------------------------------------------


class TestHtmlToText:
    def test_strips_tags(self) -> None:
        html = "<p>Hello <b>world</b></p>"
        assert "Hello world" in _simple_html_to_text(html)

    def test_strips_scripts(self) -> None:
        html = "<script>alert('x')</script><p>Content</p>"
        text = _simple_html_to_text(html)
        assert "alert" not in text
        assert "Content" in text

    def test_strips_styles(self) -> None:
        html = "<style>body{color:red}</style><p>Text</p>"
        text = _simple_html_to_text(html)
        assert "color" not in text
        assert "Text" in text

    def test_decodes_entities(self) -> None:
        html = "&amp; &lt; &gt; &quot; &#39;"
        text = _simple_html_to_text(html)
        assert "& < > " in text


# ---------------------------------------------------------------------------
# web_search — provider detection
# ---------------------------------------------------------------------------


class TestProviderDetection:
    def test_brave_detected(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.setenv("BRAVE_API_KEY", "test-key")
        monkeypatch.delenv("TAVILY_API_KEY", raising=False)
        monkeypatch.delenv("SEARXNG_URL", raising=False)
        name, cred = _detect_provider()
        assert name == "brave"
        assert cred == "test-key"

    def test_tavily_detected(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.delenv("BRAVE_API_KEY", raising=False)
        monkeypatch.setenv("TAVILY_API_KEY", "tvly-key")
        monkeypatch.delenv("SEARXNG_URL", raising=False)
        name, _cred = _detect_provider()
        assert name == "tavily"

    def test_searxng_detected(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.delenv("BRAVE_API_KEY", raising=False)
        monkeypatch.delenv("TAVILY_API_KEY", raising=False)
        monkeypatch.setenv("SEARXNG_URL", "http://localhost:8080")
        name, _cred = _detect_provider()
        assert name == "searxng"

    def test_none_detected(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.delenv("BRAVE_API_KEY", raising=False)
        monkeypatch.delenv("TAVILY_API_KEY", raising=False)
        monkeypatch.delenv("SEARXNG_URL", raising=False)
        name, _cred = _detect_provider()
        assert name == ""


# ---------------------------------------------------------------------------
# web_search — execute with mock
# ---------------------------------------------------------------------------


class TestWebSearchExecute:
    async def test_no_provider_configured(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.delenv("BRAVE_API_KEY", raising=False)
        monkeypatch.delenv("TAVILY_API_KEY", raising=False)
        monkeypatch.delenv("SEARXNG_URL", raising=False)
        result = await web_search_execute("tc-1", WebSearchParams(query="test"))
        text = result.content[0]["text"]
        assert "No search provider configured" in text

    async def test_brave_search_mock(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.setenv("BRAVE_API_KEY", "fake-key")
        mock_results = [
            {"title": "Result 1", "url": "https://example.com", "description": "Snippet 1"}
        ]
        mock_response = MagicMock()
        mock_response.status_code = 200
        mock_response.json.return_value = {"web": {"results": mock_results}}
        mock_response.raise_for_status = MagicMock()

        mock_client = AsyncMock()
        mock_client.get.return_value = mock_response
        mock_client.__aenter__ = AsyncMock(return_value=mock_client)
        mock_client.__aexit__ = AsyncMock(return_value=False)

        with patch("pi_web_access.providers.brave.httpx.AsyncClient", return_value=mock_client):
            result = await web_search_execute(
                "tc-1", WebSearchParams(query="test", provider="brave")
            )

        text = result.content[0]["text"]
        assert "Result 1" in text
        assert "example.com" in text

    async def test_unknown_provider(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.setenv("BRAVE_API_KEY", "x")
        result = await web_search_execute(
            "tc-1", WebSearchParams(query="test", provider="unknown_provider")
        )
        text = result.content[0]["text"]
        assert "Unknown provider" in text


# fetch_url's execution (network, safety, limits, output) is tested in test_fetch_url_safety.py.


# ---------------------------------------------------------------------------
# ToolDefinition shapes
# ---------------------------------------------------------------------------


class TestToolDefinitions:
    def test_web_search_tool_definition(self) -> None:
        tool = create_web_search_tool()
        assert tool.name == "web_search"
        assert tool.prompt_snippet is not None

    def test_fetch_url_tool_definition(self) -> None:
        tool = create_fetch_url_tool()
        assert tool.name == "fetch_url"
        assert tool.prompt_snippet is not None


# ---------------------------------------------------------------------------
# activate() entry point
# ---------------------------------------------------------------------------


PROVIDER_VARIABLES = ("BRAVE_API_KEY", "TAVILY_API_KEY", "SEARXNG_URL", "ATEVE_API_KEY")


class TestActivate:
    """``web_search`` is in a session only with a search provider: without one it can only answer
    that none is set up, and each request would carry its definition and its prompt lines."""

    @staticmethod
    def activated(monkeypatch: pytest.MonkeyPatch, **env: str) -> Any:
        from pi_web_access import activate

        from pi_agent_core.extensions import ExtensionAPI, ExtensionRegistry
        from pi_agent_core.extensions.types import ExtensionMeta

        for name in PROVIDER_VARIABLES:
            monkeypatch.delenv(name, raising=False)
        for name, value in env.items():
            monkeypatch.setenv(name, value)
        reg = ExtensionRegistry()
        api = ExtensionAPI(registry=reg, meta=ExtensionMeta(name="pi-web-access"))
        activate(api)
        return reg

    @pytest.mark.parametrize("variable", PROVIDER_VARIABLES)
    def test_with_a_provider_both_tools_are_there(
        self, variable: str, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        reg = self.activated(monkeypatch, **{variable: "x"})
        assert list(reg.get_tools()) == ["web_search", "fetch_url"]
        lines = reg.get_tools()["fetch_url"].prompt_guidelines
        assert lines[1].startswith("Combine with web_search")
        assert reg.get_commands()["web_search"].passthrough is True

    @pytest.mark.parametrize("env", [{}, {"BRAVE_API_KEY": ""}, {"ATEVE_API_KEY": "  "}])
    def test_without_a_provider_nothing_names_web_search(
        self, env: dict[str, str], monkeypatch: pytest.MonkeyPatch
    ) -> None:
        reg = self.activated(monkeypatch, **env)
        assert list(reg.get_tools()) == ["fetch_url"]
        assert "web_search" not in " ".join(reg.get_tools()["fetch_url"].prompt_guidelines)

    async def test_without_a_provider_the_command_says_how_to_set_one_up(
        self, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        """The prompt would reach a model that has no such tool, so no model call is made."""
        from pi_web_access import activate
        from pi_web_access.web_search import NO_PROVIDER

        from pi_agent_core.tests.mock_stream import mock_text_stream
        from pi_agent_core.types import Model
        from pi_agent_harness import AgentHarness, MemorySessionStorage, Session

        for name in PROVIDER_VARIABLES:
            monkeypatch.delenv(name, raising=False)
        calls: list[Any] = []

        async def stream(model: Any, context: Any, options: Any = None) -> Any:
            calls.append(context)
            return await mock_text_stream(model, context, options)

        harness = AgentHarness(
            session=Session(await MemorySessionStorage.create()),
            model=Model(provider="mock", model_id="m1"),
            stream_fn=stream,
            extensions=[activate],
        )
        reply = await harness.prompt("/web_search rust news")
        assert reply.content[0]["text"] == NO_PROVIDER
        assert calls == []
