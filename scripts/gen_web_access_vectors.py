"""Write ``tests/conformance/web_access/vectors.json`` from what ``pi-python`` does.

``pi-python`` (``packages/pi-web-access``) is the reference. This script runs its code on each
input of the vectors and writes the result as the expected value. No request leaves the
machine: name lookups come from the table ``DNS`` and every HTTP answer comes from a mock
transport.

Two tests read the file: ``tests/conformance/web_access/test_web_access_conformance.py``
(``pi-python``) and ``crates/zycode-web/tests/conformance.rs`` (``pi-rust``).

To add a case, add its input to a list below and run the script with the repository's
``.venv`` (``pi-web-access`` must be installed, ``trafilatura`` is not used):

    .venv/bin/python scripts/gen_web_access_vectors.py          # write the file
    .venv/bin/python scripts/gen_web_access_vectors.py --check  # exit 1 if it is not current
"""

from __future__ import annotations

import argparse
import asyncio
import ipaddress
import json
import os
import sys
import urllib.request
from pathlib import Path
from typing import Any

OUT = (
    Path(__file__).resolve().parent.parent / "tests" / "conformance" / "web_access" / "vectors.json"
)

# The simple converter is the reference: the packaged agent does not have trafilatura.
sys.modules["trafilatura"] = None  # type: ignore[assignment]

import httpx  # noqa: E402
from pi_web_access import fetch_url  # noqa: E402
from pi_web_access.fetch_url import (  # noqa: E402
    FetchUrlParams,
    _embedded_ipv4,
    _is_public,
    _simple_html_to_text,
    fetch_url_execute,
)
from pi_web_access.web_search import WebSearchParams, web_search_execute  # noqa: E402

HTML = [
    "<p>Hello <b>world</b></p>",
    "a<!-- hidden -->b",
    "<!DOCTYPE html><p>x</p>",
    "<?xml version='1.0'?><p>x</p>",
    "<![CDATA[ not shown ]]>after",
    "<p>one</p><p>two</p>",
    "a<br>b",
    "1 < 2 and 3 > 2",
    "<p>a   \t b</p>",
    "a &amp; b&nbsp;c &#65;&#x42;",
    "x&#99999999999999999999y",
    "x&#xfffffffffy",
    "x&#1114112;y&#0000065;",
    "<SCRIPT>x</SCRIPT>y",
    "<script type='x'>if (a<b) { s = '</p>' }</script>after",
    "<style>p { color: red }</style>after",
    "<div>a</div>\n\n\n\n<div>b</div>",
    "a \n b",
    "a\r\nb",
    "a<!-- x > y -->b",
    "<h1>T</h1>x",
    "a</script>b",
    "a<div>b</div>c",
    "&#128512;&#x1F600;&#x10FFFD;",
    "<title>T</title><p>x</p>",
    '<a title="a>b">tail</a>',
    "before<script>alert(1)",
    "a<style>b<p>c</p>",
    "before<!-- never closed",
    "before<a href='x'",
    "before</script",
    "&notit; &notin; &amp &ampx &AElig &AElig; &unknown; &",
    "&#x80;&#x9F;&#0;&#xD800;&#1;&#xB;&#x10FFFE;&#65&#x41",
    "<P>caps</P><Td>cell</tD>",
    "a\u00a0\u00a0b",  # two no-break spaces
    "a\x0b\x0cb",
    "<my-tag>c</my-tag>d",
    "  \n\n  lead and trail  \n\n  ",
]

ADDRESSES = [
    "93.184.216.34",
    "8.8.8.8",
    "127.0.0.1",
    "0.0.0.0",
    "10.0.0.5",
    "172.16.0.1",
    "192.168.1.1",
    "169.254.169.254",
    "100.64.0.1",
    "224.0.0.1",
    "240.0.0.1",
    "255.255.255.255",
    "192.0.0.9",
    "192.0.0.8",
    "192.0.2.1",
    "198.18.0.1",
    "::1",
    "::",
    "fe80::1",
    "fc00::1",
    "fd00:ec2::254",
    "ff02::1",
    "fec0::1",
    "2606:4700::1111",
    "2001:4:112::1",
    "2001:4:113::1",
    "2001:db8::1",
    "::ffff:8.8.8.8",
    "::ffff:127.0.0.1",
    "::ffff:7f00:1",
    "::7f00:1",
    "64:ff9b::808:808",
    "64:ff9b::a00:1",
    "64:ff9b:1::1",
    "2002:808:808::",
    "2002:7f00:1::",
]

EMBEDDED = [
    "::ffff:8.8.8.8",
    "::ffff:808:808",
    "2002:808:808::",
    "64:ff9b::808:808",
    "2606:4700::1111",
    "::1",
    "64:ff9b:1::1",
    "fe80::1",
]

# Each of these is refused before any request is sent.
REFUSED = [
    "http://127.0.0.1/admin",
    "http://127.1/",
    "http://2130706433/",
    "http://0x7f.1/",
    "http://0177.0.0.1/",
    "http://[::1]/",
    "http://[::ffff:7f00:1]/",
    "http://[64:ff9b::7f00:1]/",
    "http://127.0.0.1./",
    "http://\uff11\uff12\uff17.\uff10.\uff10.\uff11/",  # full-width digits
    "http://localhost/",
    "http://LOCALHOST./",
    "http://app.localhost/",
    "http://printer.local/",
    "http://metadata.google.internal/",
    "http://box.localdomain/",
    "http://router.home.arpa/",
    "http://intranet/",
    "file:///etc/passwd",
    "ftp://example.com/x",
    "example.com/no-scheme",
    "//example.com/x",
    " http://example.com/",
    "http:///no-host",
    "http://",
    "http:example.com",
    "http://:80/",
    "https://user:secret@example.com/",
    "https://user@example.com/",
    "http://a.example\\@b.example/",
    "http://%31%32%37.0.0.1/",
    "http://exa mple.com/",
    "http://exa\tmple.com/",
    "http://[::1/",
    "http://example.com:abc/",
    "https://evil.example/",
    "https://rebind.example/",
    "https://empty.example/",
]

DNS = {
    "evil.example": ["127.0.0.1"],
    "rebind.example": ["93.184.216.34", "10.0.0.7"],
    "empty.example": [],
    "example.com": ["93.184.216.34"],
    "b.example": ["93.184.216.35"],
    "internal.example": ["10.0.0.9"],
}

REDIRECT_BASE = "http://example.com/dir/start"

# Each one is the Location of a 302 answer to REDIRECT_BASE.
LOCATIONS = [
    "/next?x=1",
    "next",
    "../up",
    "http:next",
    "HTTP:/top",
    "///x",
    "http:///x",
    " //evil.example/",
    "a//b/./c/../d",
    "..",
    "./",
    "//b.example/x",
    "https://b.example/y",
    "https:elsewhere",
    "ftp://b.example/",
    "http://169.254.169.254/latest/",
    "http://internal.example/",
    "http://[::1/",
    "/a\tb",
    "http://user@b.example/",
    "//%31%32%37.0.0.1/",
    "#frag",
    "?q=2",
    "",
]

# httpx's own words for a Location it cannot read depend on the library: keep the prefix.
INVALID_LOCATION = f"Failed to fetch {REDIRECT_BASE}: Invalid URL in location header: "

SEARCH_ANSWERS: dict[str, Any] = {
    "brave": {
        "web": {
            "results": [
                {"title": "Result 1", "url": "https://example.com", "description": "Snippet 1"},
                {"title": "No snippet", "url": "https://example.org", "description": ""},
                {"title": None, "url": "https://example.net"},
                {"title": "Fourth", "url": "https://four.example", "description": "four"},
            ]
        }
    },
    "tavily": {
        "results": [
            {"title": "T", "url": "https://t.example", "content": "C"},
            {"title": True, "url": 7, "content": 0},
        ]
    },
    "searxng": {"results": []},
    "ateve": {
        "results": [
            {"title": "Ateve Result", "url": "https://ateve.example/docs", "snippet": "Snippet A"},
            {"title": "", "url": "https://ateve.example/bare", "snippet": ""},
            {"title": "Bad URL", "url": "javascript:alert(1)", "snippet": "ignored"},
        ]
    },
}

SEARCHES = [
    ("brave", "BRAVE_API_KEY", "k", {"query": "a b&c", "max_results": 3}),
    ("tavily", "TAVILY_API_KEY", "k", {"query": "q"}),
    ("searxng", "SEARXNG_URL", "http://searx.example", {"query": "nothing"}),
    ("ateve", "ATEVE_API_KEY", "sk_test_key", {"query": "ateve docs", "max_results": 5}),
]

PROVIDER_VARS = ("BRAVE_API_KEY", "TAVILY_API_KEY", "SEARXNG_URL", "ATEVE_API_KEY")


def _text(result: Any) -> str:
    return result.content[0]["text"]


def _use_fake_network(handler: Any) -> None:
    """Send fetch_url's lookups to DNS and its requests to *handler*; no proxy."""

    async def resolve(host: str, port: int) -> list[str]:
        if host not in DNS:
            raise OSError(f"cannot resolve {host}")
        return list(DNS[host])

    def make_client(proxy: Any) -> httpx.AsyncClient:
        async def handle(request: httpx.Request) -> httpx.Response:
            return handler(request)

        return httpx.AsyncClient(transport=httpx.MockTransport(handle), follow_redirects=False)

    fetch_url._resolve = resolve  # type: ignore[attr-defined]
    fetch_url._make_client = make_client  # type: ignore[attr-defined]
    urllib.request.getproxies = lambda: {}  # type: ignore[assignment]
    urllib.request.proxy_bypass = lambda host: False  # type: ignore[assignment]


def _refusals() -> list[dict[str, str]]:
    out = []
    for url in REFUSED:
        sent: list[httpx.Request] = []

        def handler(request: httpx.Request, sent: list[httpx.Request] = sent) -> httpx.Response:
            sent.append(request)
            return httpx.Response(200, content=b"ok")

        _use_fake_network(handler)
        text = _text(asyncio.run(fetch_url_execute("tc", FetchUrlParams(url=url))))
        if sent:
            raise SystemExit(f"{url!r} sent a request; a refusal must come before any request")
        out.append({"url": url, "text": text})
    return out


def _redirects() -> dict[str, Any]:
    cases = []
    for location in LOCATIONS:
        sent: list[httpx.Request] = []

        def handler(
            request: httpx.Request, location: str = location, sent: list[httpx.Request] = sent
        ) -> httpx.Response:
            sent.append(request)
            if len(sent) == 1:
                return httpx.Response(302, headers={"location": location})
            return httpx.Response(200, headers={"content-type": "text/plain"}, content=b"ok")

        _use_fake_network(handler)
        result = asyncio.run(fetch_url_execute("tc", FetchUrlParams(url=REDIRECT_BASE)))
        entry: dict[str, Any] = {"location": location, "requests": len(sent)}
        if result.details:
            entry["finalUrl"] = result.details["finalUrl"]
        else:
            text = _text(result)
            entry["text"] = INVALID_LOCATION if text.startswith(INVALID_LOCATION) else text
        cases.append(entry)
    return {"base": REDIRECT_BASE, "cases": cases}


def _web_search() -> list[dict[str, Any]]:
    real_client = httpx.AsyncClient
    saved = {name: os.environ.get(name) for name in PROVIDER_VARS}
    out = []
    try:
        for provider, var, value, args in SEARCHES:
            for name in PROVIDER_VARS:
                os.environ.pop(name, None)
            os.environ[var] = value
            answer = SEARCH_ANSWERS[provider]

            def client(answer: Any = answer, **kwargs: Any) -> httpx.AsyncClient:
                # trust_env=False: a proxy from the environment would take the request
                # away from the mock transport.
                transport = httpx.MockTransport(lambda request: httpx.Response(200, json=answer))
                return real_client(transport=transport, trust_env=False, **kwargs)

            httpx.AsyncClient = client  # type: ignore[assignment,misc]
            try:
                result = asyncio.run(web_search_execute("tc", WebSearchParams(**args)))
            finally:
                httpx.AsyncClient = real_client  # type: ignore[misc]
            out.append(
                {
                    "provider": provider,
                    "args": args,
                    "answer": answer,
                    "text": _text(result),
                    "details": result.details,
                }
            )
    finally:
        for name, old in saved.items():
            if old is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = old
    return out


def build() -> str:
    """The text of vectors.json."""
    vectors: dict[str, Any] = {
        "version": 1,
        "description": (
            "web_search and fetch_url (packages/pi-web-access): HTML to text, which addresses are "
            "public, what fetch_url refuses before any request (exact text), where a redirect "
            "leads (Location joined as httpx and urljoin join it), and the text web_search makes "
            "of a provider's answer. Computed with pi-python; consumers: "
            "tests/conformance/web_access/test_web_access_conformance.py and "
            "crates/zycode-web/tests/conformance.rs."
        ),
        "html_to_text": [{"html": h, "text": _simple_html_to_text(h)} for h in HTML],
        "is_public": [
            {"address": a, "public": _is_public(ipaddress.ip_address(a))} for a in ADDRESSES
        ],
        "embedded_ipv4": [
            {"address": a, "ipv4": None if e is None else str(e)}
            for a in EMBEDDED
            for e in [_embedded_ipv4(ipaddress.IPv6Address(a))]
        ],
        "dns": DNS,
        "refusals": _refusals(),
        "redirects": _redirects(),
        "web_search": _web_search(),
    }
    return json.dumps(vectors, ensure_ascii=False, indent=2) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--check", action="store_true", help="do not write; exit 1 if the file is not current"
    )
    args = parser.parse_args()
    text = build()
    if args.check:
        if OUT.read_text(encoding="utf-8") != text:
            print(f"{OUT} is not current: run {Path(__file__).name}", file=sys.stderr)
            return 1
        print(f"{OUT.name} is current")
        return 0
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
