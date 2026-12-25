"""Exercise the opt-in search provider without making network calls."""

import json

import httpx
import pytest
from pi_web_access.web_search import WebSearchParams, _detect_provider, web_search_execute


async def test_explicit_ateve(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("ATEVE_API_KEY", "fixture")
    monkeypatch.setenv("BRAVE_API_KEY", "other")
    assert _detect_provider() == ("brave", "other")
    requests: list[httpx.Request] = []

    async def send(
        _client: httpx.AsyncClient, request: httpx.Request, **kwargs: object
    ) -> httpx.Response:
        requests.append(request)
        hit = {"title": "Guide", "url": "https://example.org/", "snippet": "Example"}
        return httpx.Response(200, request=request, json={"results": [hit, hit]})

    monkeypatch.setattr(httpx.AsyncClient, "send", send)
    result = await web_search_execute(
        "test", WebSearchParams(query="docs", provider="ateve", max_results=1)
    )
    assert len(requests) == 1
    request = requests[0]
    assert request.method == "POST"
    assert str(request.url) == "https://api.ateve.ai/v1/search"
    assert request.headers["Authorization"] == "Bearer fixture"
    assert request.headers["User-Agent"] == "ateve-zycode/0.1.0"
    assert json.loads(request.content) == {"query": "docs", "max_results": 1}
    assert result.details["resultCount"] == 1
    assert "Example" in result.content[0]["text"]


async def test_auto_detect_uses_ateve_only_after_existing_providers(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("BRAVE_API_KEY", raising=False)
    monkeypatch.delenv("TAVILY_API_KEY", raising=False)
    monkeypatch.delenv("SEARXNG_URL", raising=False)
    monkeypatch.setenv("ATEVE_API_KEY", " fixture ")
    assert _detect_provider() == ("ateve", "fixture")

    monkeypatch.setenv("BRAVE_API_KEY", "other")
    assert _detect_provider() == ("brave", "other")


async def test_missing_key_never_falls_back(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("ATEVE_API_KEY", raising=False)
    monkeypatch.setenv("BRAVE_API_KEY", "other")
    result = await web_search_execute("test", WebSearchParams(query="docs", provider="ateve"))
    assert "ATEVE_API_KEY" in result.content[0]["text"]


@pytest.mark.parametrize("status", [401, 429, 503, 200, 0])
async def test_errors_hide_credentials(monkeypatch: pytest.MonkeyPatch, status: int) -> None:
    monkeypatch.setenv("ATEVE_API_KEY", "fixture")

    async def send(
        _client: httpx.AsyncClient, request: httpx.Request, **kwargs: object
    ) -> httpx.Response:
        if not status:
            raise httpx.ConnectError("Bearer fixture")
        return httpx.Response(status, request=request, content=b"Bearer fixture")

    monkeypatch.setattr(httpx.AsyncClient, "send", send)
    result = await web_search_execute("t", WebSearchParams(query="docs", provider="ateve"))
    text = result.content[0]["text"]
    assert "fixture" not in text and "Ateve" in text
    if status >= 400:
        assert str(status) in text


async def test_filter_before_limit(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("ATEVE_API_KEY", "fixture")

    async def send(
        _client: httpx.AsyncClient, request: httpx.Request, **kwargs: object
    ) -> httpx.Response:
        urls = ["file:///a", "https://", "https://user:pass@example.org", "https://example.org"]
        return httpx.Response(200, request=request, json={"results": [{"url": u} for u in urls]})

    monkeypatch.setattr(httpx.AsyncClient, "send", send)
    args = WebSearchParams(query="docs", provider="ateve", max_results=1)
    result = await web_search_execute("t", args)
    assert "https://example.org" in result.content[0]["text"]
