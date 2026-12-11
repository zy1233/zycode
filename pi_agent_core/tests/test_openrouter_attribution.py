"""zycode names itself to OpenRouter (``adapters/openrouter.py``), and only to OpenRouter.

OpenRouter puts a request under an app by its ``HTTP-Referer`` and ``X-OpenRouter-Title``
headers. These tests send real requests through LangChain and the SDK to an
``httpx.MockTransport`` and read the headers there, on the ``openai_native`` path and on the
LangChain path. pi-rust has the same values (``crates/zycode-llm/src/openrouter.rs``).
"""

from __future__ import annotations

import importlib
import json
from collections.abc import Callable
from typing import Any

import httpx
import pytest

pytest.importorskip("langchain_openai")

from pi_agent_core.adapters.deepseek_replay import replaying_chat_deepseek
from pi_agent_core.adapters.openai_native import LANGCHAIN_STREAM_ENV
from pi_agent_core.adapters.openai_reasoning import reasoning_chat_openai
from pi_agent_core.adapters.openrouter import (
    ATTRIBUTION_HEADERS,
    attribution_headers,
    endpoint_of,
    is_openrouter,
    missing_headers,
)
from pi_agent_core.messages import UserMessage
from pi_agent_core.types import LlmContext, Model, StreamOptions

ls_mod = importlib.import_module("pi_agent_core.adapters.langchain_stream")

OPENROUTER = "https://openrouter.ai/api/v1"
GATEWAY = "http://gateway.test/v1"
ENDPOINT_ENV = (
    "OPENAI_API_BASE",
    "OPENAI_BASE_URL",
    "DEEPSEEK_API_BASE",
    "ANTHROPIC_API_URL",
    "ANTHROPIC_BASE_URL",
)


@pytest.fixture(autouse=True)
def _clean_env(monkeypatch: pytest.MonkeyPatch) -> None:
    for name in ENDPOINT_ENV:
        monkeypatch.delenv(name, raising=False)


# ---------------------------------------------------------------------------
# The values and the host test
# ---------------------------------------------------------------------------


def test_the_headers_name_zycode_publicly():
    assert ATTRIBUTION_HEADERS == {
        "HTTP-Referer": "https://zycode.dev",
        "X-OpenRouter-Title": "zycode",
        "X-OpenRouter-Categories": "cli-agent,ide-extension",
    }
    # The user asked for a public app, so nothing asks OpenRouter to hide it.
    assert not any(k.lower() == "x-openrouter-app-visibility" for k in ATTRIBUTION_HEADERS)
    # OpenRouter takes at most two categories in one request.
    assert len(ATTRIBUTION_HEADERS["X-OpenRouter-Categories"].split(",")) <= 2


@pytest.mark.parametrize(
    "url",
    [
        "https://openrouter.ai/api/v1",
        "https://openrouter.ai/api/v1/",
        "https://OpenRouter.AI/api",
        "https://eu.openrouter.ai/api/v1",
        "openrouter.ai/api/v1",
        " https://openrouter.ai./api/v1 ",
    ],
)
def test_openrouter_hosts(url: str):
    assert is_openrouter(url)
    assert attribution_headers(url) == ATTRIBUTION_HEADERS


@pytest.mark.parametrize(
    "url",
    [
        None,
        "",
        "https://api.openai.com/v1",
        "https://api.deepseek.com",
        "https://notopenrouter.ai/v1",
        "https://openrouter.ai.example.com/v1",
        "https://gateway.test/openrouter.ai/v1",
        "https://user@evil.test/?next=openrouter.ai",
        "http://[::1",
    ],
)
def test_other_hosts_get_no_headers(url: str | None):
    assert not is_openrouter(url)
    assert attribution_headers(url) == {}


def test_a_header_that_is_already_set_is_kept():
    have = {"http-referer": "https://example.test"}
    extra = missing_headers(have, OPENROUTER)
    assert "HTTP-Referer" not in extra
    assert extra["X-OpenRouter-Title"] == "zycode"


def test_the_endpoint_falls_back_to_the_variable_of_each_class(monkeypatch: pytest.MonkeyPatch):
    assert endpoint_of("openai", None) is None
    monkeypatch.setenv("OPENAI_BASE_URL", OPENROUTER)
    assert endpoint_of("openai", None) == OPENROUTER
    monkeypatch.setenv("OPENAI_API_BASE", GATEWAY)  # LangChain reads this one first
    assert endpoint_of("openai", None) == GATEWAY
    # The model entry wins over every variable.
    assert endpoint_of("openai", OPENROUTER) == OPENROUTER
    monkeypatch.setenv("DEEPSEEK_API_BASE", OPENROUTER)
    assert endpoint_of("deepseek", None) == OPENROUTER
    monkeypatch.setenv("ANTHROPIC_BASE_URL", "https://openrouter.ai/api")
    assert endpoint_of("anthropic", None) == "https://openrouter.ai/api"
    assert endpoint_of("google_genai", None) is None


# ---------------------------------------------------------------------------
# The chat model of each provider
# ---------------------------------------------------------------------------


def _headers_of(chat: Any) -> dict[str, str]:
    return dict(getattr(chat, "default_headers", None) or {})


@pytest.mark.parametrize("provider", ["openai", "deepseek"])
def test_resolve_chat_model_names_zycode_to_openrouter(provider: str):
    chat = ls_mod.resolve_chat_model(
        Model(provider=provider, model_id="m", base_url=OPENROUTER), api_key="sk-test"
    )
    assert _headers_of(chat) == ATTRIBUTION_HEADERS


@pytest.mark.parametrize("provider", ["openai", "deepseek"])
def test_resolve_chat_model_sends_nothing_to_another_endpoint(provider: str):
    chat = ls_mod.resolve_chat_model(
        Model(provider=provider, model_id="m", base_url=GATEWAY), api_key="sk-test"
    )
    assert _headers_of(chat) == {}


def test_an_endpoint_from_the_variable_counts(monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("OPENAI_BASE_URL", OPENROUTER)
    chat = ls_mod.resolve_chat_model(Model(provider="openai", model_id="m"), api_key="sk-test")
    assert _headers_of(chat) == ATTRIBUTION_HEADERS


def test_anthropic_format_on_openrouter():
    pytest.importorskip("langchain_anthropic")
    chat = ls_mod.resolve_chat_model(
        Model(provider="anthropic", model_id="m", base_url="https://openrouter.ai/api"),
        api_key="sk-test",
    )
    assert _headers_of(chat) == ATTRIBUTION_HEADERS


# ---------------------------------------------------------------------------
# On the wire
# ---------------------------------------------------------------------------


def _sse() -> bytes:
    def chunk(delta: dict[str, Any], finish: str | None = None) -> dict[str, Any]:
        return {
            "id": "c1",
            "object": "chat.completion.chunk",
            "created": 0,
            "model": "m",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        }

    items = [chunk({"role": "assistant", "content": "hi"}), chunk({}, "stop")]
    return ("".join(f"data: {json.dumps(i)}\n\n" for i in items) + "data: [DONE]\n\n").encode()


async def _sent_headers(
    monkeypatch: pytest.MonkeyPatch, model: Model, *, native: bool
) -> list[httpx.Headers]:
    if native:
        monkeypatch.delenv(LANGCHAIN_STREAM_ENV, raising=False)
    else:
        monkeypatch.setenv(LANGCHAIN_STREAM_ENV, "1")
    seen: list[httpx.Headers] = []

    def handle(request: httpx.Request) -> httpx.Response:
        seen.append(request.headers)
        return httpx.Response(200, headers={"content-type": "text/event-stream"}, content=_sse())

    def with_transport(factory: Callable[[], type]) -> Callable[[], type]:
        base = factory()

        class Mocked(base):  # type: ignore[misc, valid-type]
            def __init__(self, **kwargs: Any) -> None:
                super().__init__(
                    **kwargs,
                    http_async_client=httpx.AsyncClient(transport=httpx.MockTransport(handle)),
                    max_retries=0,
                )

        return lambda: Mocked

    monkeypatch.setattr(ls_mod, "reasoning_chat_openai", with_transport(reasoning_chat_openai))
    monkeypatch.setattr(ls_mod, "replaying_chat_deepseek", with_transport(replaying_chat_deepseek))
    stream = await ls_mod.langchain_stream(
        model,
        LlmContext(system_prompt="s", messages=[UserMessage(content="hello", timestamp=0)]),
        StreamOptions(api_key="sk-test"),
    )
    async for _ in stream:
        pass
    message = await stream.message_result()
    assert message.stopReason != "error", message.errorMessage
    return seen


@pytest.mark.parametrize("native", [True, False], ids=["native", "langchain"])
@pytest.mark.parametrize("provider", ["openai", "deepseek"])
async def test_the_request_to_openrouter_carries_the_headers(
    monkeypatch: pytest.MonkeyPatch, provider: str, native: bool
):
    model = Model(provider=provider, model_id="m", base_url=OPENROUTER)
    (headers,) = await _sent_headers(monkeypatch, model, native=native)
    assert headers["http-referer"] == "https://zycode.dev"
    assert headers["x-openrouter-title"] == "zycode"
    assert headers["x-openrouter-categories"] == "cli-agent,ide-extension"
    assert "x-openrouter-app-visibility" not in headers
    assert headers["authorization"] == "Bearer sk-test"


@pytest.mark.parametrize("native", [True, False], ids=["native", "langchain"])
async def test_a_request_to_another_endpoint_carries_none(
    monkeypatch: pytest.MonkeyPatch, native: bool
):
    model = Model(provider="openai", model_id="m", base_url=GATEWAY)
    (headers,) = await _sent_headers(monkeypatch, model, native=native)
    for name in ("http-referer", "x-openrouter-title", "x-openrouter-categories", "x-title"):
        assert name not in headers
