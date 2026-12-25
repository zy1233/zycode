"""web_search and fetch_url (packages/pi-web-access) against the shared vectors.

The Rust consumer of the same file is ``crates/zycode-web/tests/conformance.rs``.
"""

from __future__ import annotations

import ipaddress
import json
import sys
import urllib.request
from pathlib import Path
from typing import Any

import httpx
import pytest
from pi_web_access import fetch_url
from pi_web_access.fetch_url import (
    FetchUrlParams,
    _embedded_ipv4,
    _is_public,
    _simple_html_to_text,
    fetch_url_execute,
)
from pi_web_access.web_search import WebSearchParams, web_search_execute

VECTORS = json.loads((Path(__file__).parent / "vectors.json").read_text(encoding="utf-8"))
INVALID_LOCATION = "Invalid URL in location header: "
VARIABLES = {
    "brave": "BRAVE_API_KEY",
    "tavily": "TAVILY_API_KEY",
    "searxng": "SEARXNG_URL",
    "ateve": "ATEVE_API_KEY",
}


def test_the_vectors_have_no_part_without_a_consumer() -> None:
    assert set(VECTORS) == {
        *("version", "description", "html_to_text", "is_public", "embedded_ipv4", "dns"),
        *("refusals", "redirects", "web_search"),
    }


class Net:
    """What was sent, and the server's answer to each request (by default: 200, "ok")."""

    def __init__(self) -> None:
        self.sent: list[httpx.Request] = []
        self.handler: Any = lambda request: httpx.Response(200, content=b"ok")


@pytest.fixture
def net(monkeypatch: pytest.MonkeyPatch) -> Net:
    """The DNS table of the vectors, no proxy, and the server of ``Net``."""
    network = Net()

    async def resolve(host: str, port: int) -> list[str]:
        if host not in VECTORS["dns"]:
            raise OSError(f"cannot resolve {host}")
        return list(VECTORS["dns"][host])

    def make_client(proxy: str | None) -> httpx.AsyncClient:
        async def handle(request: httpx.Request) -> httpx.Response:
            network.sent.append(request)
            return network.handler(request)

        return httpx.AsyncClient(transport=httpx.MockTransport(handle), follow_redirects=False)

    monkeypatch.setattr(fetch_url, "_resolve", resolve)
    monkeypatch.setattr(fetch_url, "_make_client", make_client)
    monkeypatch.setattr(urllib.request, "getproxies", lambda: {})
    monkeypatch.setattr(urllib.request, "proxy_bypass", lambda host: False)
    monkeypatch.setitem(sys.modules, "trafilatura", None)
    return network


def _text(result: Any) -> str:
    return result.content[0]["text"]


@pytest.mark.parametrize("case", VECTORS["html_to_text"], ids=lambda c: repr(c["html"])[:40])
def test_html_to_text(case: dict[str, str]) -> None:
    assert _simple_html_to_text(case["html"]) == case["text"]


@pytest.mark.parametrize("case", VECTORS["is_public"], ids=lambda c: c["address"])
def test_is_public(case: dict[str, Any]) -> None:
    assert _is_public(ipaddress.ip_address(case["address"])) is case["public"]


@pytest.mark.parametrize("case", VECTORS["embedded_ipv4"], ids=lambda c: c["address"])
def test_embedded_ipv4(case: dict[str, Any]) -> None:
    found = _embedded_ipv4(ipaddress.IPv6Address(case["address"]))
    assert (str(found) if found else None) == case["ipv4"]


@pytest.mark.parametrize("case", VECTORS["refusals"], ids=lambda c: repr(c["url"]))
async def test_refusals(net: Net, case: dict[str, str]) -> None:
    result = await fetch_url_execute("tc", FetchUrlParams(url=case["url"]))

    assert _text(result) == case["text"]
    assert net.sent == []


@pytest.mark.parametrize("case", VECTORS["redirects"]["cases"], ids=lambda c: repr(c["location"]))
async def test_redirects(net: Net, case: dict[str, Any]) -> None:
    def handler(request: httpx.Request) -> httpx.Response:
        if len(net.sent) == 1:
            return httpx.Response(302, headers={"location": case["location"]})
        return httpx.Response(200, headers={"content-type": "text/plain"}, content=b"ok")

    net.handler = handler

    result = await fetch_url_execute("tc", FetchUrlParams(url=VECTORS["redirects"]["base"]))

    assert len(net.sent) == case["requests"]
    if "finalUrl" in case:
        assert _text(result) == "ok"
        assert result.details["finalUrl"] == case["finalUrl"]
    elif case["text"].endswith(INVALID_LOCATION):
        # What follows is the URL library's own description of the fault.
        assert _text(result).startswith(case["text"])
    else:
        assert _text(result) == case["text"]


@pytest.mark.parametrize("case", VECTORS["web_search"], ids=lambda c: c["provider"])
async def test_web_search(monkeypatch: pytest.MonkeyPatch, case: dict[str, Any]) -> None:
    for name in VARIABLES.values():
        monkeypatch.delenv(name, raising=False)
    value = "http://searx.example" if case["provider"] == "searxng" else "key"
    monkeypatch.setenv(VARIABLES[case["provider"]], value)
    real = httpx.AsyncClient
    transport = httpx.MockTransport(lambda request: httpx.Response(200, json=case["answer"]))
    monkeypatch.setattr(httpx, "AsyncClient", lambda **kw: real(transport=transport, **kw))

    result = await web_search_execute("tc", WebSearchParams(**case["args"]))

    assert _text(result) == case["text"]
    assert result.details == case["details"]
