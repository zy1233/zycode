"""The path without LangChain messages (``adapters/openai_native.py``) sends the same request.

For ``openai`` and ``deepseek``, ``langchain_stream`` makes the messages of the OpenAI format and
reads the streamed chunks itself, and LangChain does all the rest. These tests send each request
twice through the real LangChain and SDK code, to an ``httpx.MockTransport``: once on that path
and once through LangChain (``PI_LANGCHAIN_STREAM=1``). The two bodies must have the same bytes,
and the agent must get the same events.
"""

from __future__ import annotations

import asyncio
import dataclasses
import importlib
import json
import time
from collections.abc import AsyncIterator, Callable
from typing import Any, ClassVar

import httpx
import pytest
from pydantic import BaseModel

pytest.importorskip("langchain_openai")

from langchain_core.messages import HumanMessage

from pi_agent_core.adapters import openai_native
from pi_agent_core.adapters.deepseek_replay import replaying_chat_deepseek
from pi_agent_core.adapters.langchain_convert import convert_to_langchain
from pi_agent_core.adapters.openai_native import (
    LANGCHAIN_STREAM_ENV,
    finish_messages,
    native_request,
    openai_messages,
    stream_delta,
)
from pi_agent_core.adapters.openai_reasoning import reasoning_chat_openai
from pi_agent_core.messages import AssistantMessage, ToolResultMessage, Usage, UserMessage
from pi_agent_core.types import LlmContext, Model, StreamOptions

ls_mod = importlib.import_module("pi_agent_core.adapters.langchain_stream")

GATEWAY = "http://gateway.test/v1"
GEMINI = "https://generativelanguage.googleapis.com/v1beta/openai/"
SYSTEM = "You are a test."


def now() -> int:
    return int(time.time() * 1000)


# ---------------------------------------------------------------------------
# Histories and replies
# ---------------------------------------------------------------------------


def assistant(*blocks: dict[str, Any], stop: str = "stop") -> AssistantMessage:
    return AssistantMessage(
        content=list(blocks),
        api="openai",
        provider="openai",
        model="m",
        usage=Usage(),
        stopReason=stop,
        timestamp=now(),
    )


def tool_result(call_id: str, *blocks: dict[str, Any]) -> ToolResultMessage:
    return ToolResultMessage(
        toolCallId=call_id, toolName="read", content=list(blocks), timestamp=now()
    )


def image(data: str = "AAAA", mime: str = "image/png") -> dict[str, Any]:
    return {"type": "image", "data": data, "mimeType": mime}


def history() -> list[Any]:
    """A session with each kind of message that the conversion treats in its own way."""
    return [
        UserMessage(content="Read a.txt", timestamp=now()),
        assistant(
            {"type": "thinking", "thinking": "I will read it", "signature": "sig"},
            {"type": "text", "text": "Reading."},
            {"type": "toolCall", "id": "call_1", "name": "read", "arguments": {"path": "a.txt"}},
            stop="toolUse",
        ),
        tool_result("call_1", {"type": "text", "text": "héllo ✓"}, image()),
        assistant(
            {"type": "thinking", "thinking": "only thinking, then two calls"},
            {"type": "toolCall", "id": "call_2", "name": "read", "arguments": {"path": "ü"}},
            {"type": "toolCall", "id": "call_3", "name": "read", "arguments": {}},
            stop="toolUse",
        ),
        tool_result("call_2", image("BBBB")),
        tool_result("call_3"),
        assistant({"type": "thinking", "thinking": "   "}, {"type": "text", "text": "Done 🎉"}),
        UserMessage(
            content=[{"type": "text", "text": "And this?"}, image("CCCC", "image/jpeg")],
            timestamp=now(),
        ),
        assistant({"type": "text", "text": ""}),
        UserMessage(content=[], timestamp=now()),
        assistant(
            {"type": "toolCall", "id": "call_4", "name": "read", "arguments": {"p": [1, "x"]}},
            stop="toolUse",
        ),
        tool_result("call_4", {"type": "text", "text": "a"}, {"type": "text", "text": "b"}),
    ]


def chunk(delta: dict[str, Any] | None, finish: str | None = None, **extra: Any) -> dict:
    body: dict[str, Any] = {
        "id": "c1",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "m",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
    }
    body.update(extra)
    return body


def usage_chunk(**usage: Any) -> dict:
    return {"id": "c1", "object": "chat.completion.chunk", "created": 0, "model": "m",
            "choices": [], "usage": usage}  # fmt: skip


def call(index: int, arguments: str, **fields: Any) -> dict:
    return {"tool_calls": [{"index": index, "function": {"arguments": arguments}, **fields}]}


FULL = [
    chunk({"role": "assistant", "content": "", "reasoning_content": "think "}),
    chunk({"reasoning_content": "more"}),
    chunk({"content": "Hello"}),
    chunk({"content": " wörld"}),
    chunk(call(0, "", id="call_a", type="function", function={"name": "read", "arguments": ""})),
    chunk(call(0, '{"path": ')),
    chunk(call(0, '"a.txt"}')),
    chunk(
        call(1, "{}", id="call_b", type="function", function={"name": "read", "arguments": "{}"})
    ),
    chunk({}, "tool_calls"),
    usage_chunk(
        prompt_tokens=100,
        completion_tokens=20,
        total_tokens=120,
        prompt_tokens_details={"cached_tokens": 64},
        completion_tokens_details={"reasoning_tokens": 7},
    ),
]

# Usage on every chunk (vLLM-style), the thinking under other names, a delta that LangChain
# makes nothing of, an empty usage object and DeepSeek's own count of cached tokens.
ODD = [
    chunk({"role": "assistant", "reasoning": "via reasoning"},
          usage={"prompt_tokens": 9, "completion_tokens": 1, "total_tokens": 10}),
    chunk({"reasoning_content": "", "reasoning": "fallthrough"},
          usage={"prompt_tokens": 9, "completion_tokens": 2, "total_tokens": 11}),
    chunk({"reasoning_details": [{"type": "reasoning.text", "text": "details"},
                                 {"type": "reasoning.summary", "summary": " sum"}]}),
    chunk(None),
    chunk({"content": "text"}, usage={}),
    chunk({}, "stop", usage={"prompt_tokens": 9, "completion_tokens": 3, "total_tokens": 12,
                             "prompt_cache_hit_tokens": 5}),
]  # fmt: skip

# Tool calls without an index: LangChain gets ``"index": null`` from the SDK's dump. As in pi,
# a chunk with a new id starts a call, and a chunk without an id continues the open call.
NO_INDEX_CALLS = [
    chunk({"role": "assistant", "content": "a"}),
    chunk({"tool_calls": [{"id": "call_a", "function": {"name": "read", "arguments": ""}}]}),
    chunk({"tool_calls": [{"function": {"arguments": '{"path": '}}]}),
    chunk({"tool_calls": [{"function": {"arguments": '"a.txt"}'}}]}),
    chunk({"tool_calls": [{"id": "call_b", "function": {"name": "read",
                                                        "arguments": '{"path": "b.txt"}'}}]}),
    chunk({"tool_calls": [{"id": "call_b", "function": {"arguments": ""}}]}),
    chunk({}, "tool_calls"),
]  # fmt: skip

GEMINI_THOUGHTS = [
    chunk({"role": "assistant", "content": "<thought>plan",
           "extra_content": {"google": {"thought": True}}}),
    chunk({"content": " more</thought>Answer", "extra_content": {"google": {"thought": True}}}),
    chunk({"content": " end"}),
    chunk({}, "stop"),
]  # fmt: skip

TEXT = [
    chunk({"role": "assistant", "content": "hi"}),
    chunk({"content": " there"}),
    chunk({}, "stop"),
]


def sse(chunks: list[Any]) -> bytes:
    out = "".join(
        f"data: {item if isinstance(item, str) else json.dumps(item)}\n\n" for item in chunks
    )
    return (out + "data: [DONE]\n\n").encode()


# ---------------------------------------------------------------------------
# The HTTP side
# ---------------------------------------------------------------------------

Reply = list[Any] | httpx.Response | Callable[[], httpx.Response]


class Server:
    """Answers each request with the next reply and records the body of each request."""

    def __init__(self, replies: list[Reply]) -> None:
        self.replies = list(replies)
        self.bodies: list[bytes] = []

    def handle(self, request: httpx.Request) -> httpx.Response:
        self.bodies.append(request.content)
        reply = self.replies.pop(0) if len(self.replies) > 1 else self.replies[0]
        if isinstance(reply, httpx.Response):
            return reply
        if callable(reply):
            return reply()
        return httpx.Response(
            200, headers={"content-type": "text/event-stream"}, content=sse(reply)
        )


def install(monkeypatch: pytest.MonkeyPatch, server: Server) -> None:
    """The chat classes of ``resolve_chat_model``, with their HTTP sent to *server*."""

    def with_transport(factory: Callable[[], type]) -> Callable[[], type]:
        base = factory()

        class Mocked(base):  # type: ignore[misc, valid-type]
            def __init__(self, **kwargs: Any) -> None:
                transport = httpx.MockTransport(server.handle)
                super().__init__(
                    **kwargs,
                    http_async_client=httpx.AsyncClient(transport=transport),
                    max_retries=0,
                )

        return lambda: Mocked

    monkeypatch.setattr(ls_mod, "reasoning_chat_openai", with_transport(reasoning_chat_openai))
    monkeypatch.setattr(ls_mod, "replaying_chat_deepseek", with_transport(replaying_chat_deepseek))


class _Tool:
    name = "read"
    label = "read"
    description = "Read a file"
    parameters: ClassVar[dict[str, Any]] = {
        "type": "object",
        "properties": {"path": {"type": "string"}},
    }


def normalize(value: Any) -> Any:
    """An event or message as plain data, without the time stamps."""
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        data = {f.name: normalize(getattr(value, f.name)) for f in dataclasses.fields(value)}
        return {"event": type(value).__name__, **data}
    if isinstance(value, BaseModel):
        return normalize(value.model_dump())
    if isinstance(value, dict):
        return {k: normalize(v) for k, v in value.items() if k != "timestamp"}
    if isinstance(value, list | tuple):
        return [normalize(v) for v in value]
    return value


@dataclasses.dataclass
class Run:
    bodies: list[bytes]
    events: list[Any]
    message: Any
    hook_messages: list[Any]


async def run(
    monkeypatch: pytest.MonkeyPatch,
    model: Model,
    replies: list[Reply],
    *,
    native: bool,
    messages: list[Any] | None = None,
    tools: bool = True,
    hook: Callable[[dict[str, Any]], Any] | None = None,
    **options: Any,
) -> Run:
    if native:
        monkeypatch.delenv(LANGCHAIN_STREAM_ENV, raising=False)
    else:
        monkeypatch.setenv(LANGCHAIN_STREAM_ENV, "1")
    monkeypatch.setattr(ls_mod, "_REPLAY_REFUSED", set())
    server = Server(replies)
    install(monkeypatch, server)
    seen: list[Any] = []

    def on_payload(payload: dict[str, Any]) -> Any:
        seen.append(payload["messages"])
        return hook(payload) if hook else None

    stream = await ls_mod.langchain_stream(
        model,
        LlmContext(
            system_prompt=SYSTEM,
            messages=history() if messages is None else messages,
            tools=[_Tool()] if tools else [],
        ),
        StreamOptions(
            **{"reasoning": "high", "api_key": "sk-test", "retry_base_delay": 0.001, **options},
            on_payload=on_payload,
        ),
    )
    events = [normalize(event) async for event in stream]
    message = normalize(await stream.message_result())
    return Run(server.bodies, events, message, seen[0] if seen else [])


async def both(
    monkeypatch: pytest.MonkeyPatch, model: Model, replies: list[Reply], **kwargs: Any
) -> tuple[Run, Run]:
    via_langchain = await run(monkeypatch, model, replies, native=False, **kwargs)
    native = await run(monkeypatch, model, replies, native=True, **kwargs)
    # Each run shows its path: the hook gets LangChain messages on one, dicts on the other.
    assert not any(isinstance(m, dict) for m in via_langchain.hook_messages)
    assert native.hook_messages and all(isinstance(m, dict) for m in native.hook_messages)
    return via_langchain, native


def assert_same(via_langchain: Run, native: Run) -> None:
    assert native.bodies == via_langchain.bodies
    assert native.events == via_langchain.events
    assert native.message == via_langchain.message


@pytest.fixture(autouse=True)
def _clean_env(monkeypatch: pytest.MonkeyPatch) -> None:
    for name in (
        "DEEPSEEK_API_BASE",
        "OPENAI_API_BASE",
        "OPENAI_BASE_URL",
        *openai_native._TRACING_ENV,
    ):
        monkeypatch.delenv(name, raising=False)  # fmt: skip


# ---------------------------------------------------------------------------
# The same bytes and the same events
# ---------------------------------------------------------------------------

MODELS = {
    "openai": Model(provider="openai", model_id="gpt-x", base_url=GATEWAY, reasoning=True),
    "openai-replay": Model(
        provider="openai", model_id="gpt-x", base_url=GATEWAY, reasoning=True,
        replay_reasoning=True,
    ),
    "openai-o-series": Model(
        provider="openai", model_id="o3-mini", base_url=GATEWAY, reasoning=True
    ),
    "openai-no-images": Model(
        provider="openai", model_id="gpt-x", base_url=GATEWAY, supports_images=False
    ),
    "gemini": Model(provider="openai", model_id="gemini-3-pro", base_url=GEMINI, reasoning=True),
    "deepseek-gateway": Model(provider="deepseek", model_id="ds", base_url=GATEWAY, reasoning=True),
    "deepseek-gateway-replay": Model(
        provider="deepseek", model_id="ds", base_url=GATEWAY, reasoning=True,
        replay_reasoning=True,
    ),
    "deepseek-api": Model(provider="deepseek", model_id="deepseek-chat", reasoning=True),
    "deepseek-api-off": Model(provider="deepseek", model_id="deepseek-chat"),
}  # fmt: skip


@pytest.mark.asyncio
@pytest.mark.parametrize("name", list(MODELS))
@pytest.mark.parametrize("reply", ["full", "odd", "gemini", "text", "no-index"])
async def test_both_paths_send_the_same_bytes_and_give_the_same_events(
    monkeypatch: pytest.MonkeyPatch, name: str, reply: str
):
    replies = {
        "full": FULL,
        "odd": ODD,
        "gemini": GEMINI_THOUGHTS,
        "text": TEXT,
        "no-index": NO_INDEX_CALLS,
    }[reply]
    assert_same(*await both(monkeypatch, MODELS[name], [replies]))


@pytest.mark.asyncio
async def test_tool_calls_without_an_index_are_read_as_pi_reads_them(
    monkeypatch: pytest.MonkeyPatch,
):
    via_langchain, native = await both(monkeypatch, MODELS["openai"], [NO_INDEX_CALLS])
    assert_same(via_langchain, native)
    calls = [block for block in native.message["content"] if block["type"] == "toolCall"]
    assert [(c["id"], c["name"], c["arguments"]) for c in calls] == [
        ("call_a", "read", {"path": "a.txt"}),
        ("call_b", "read", {"path": "b.txt"}),
    ]
    assert native.message["stopReason"] == "toolUse"


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "options",
    [
        {"reasoning": None},
        {"reasoning": "off"},
        {"reasoning": "max"},
        {"temperature": 0.25, "max_tokens": 512},
    ],
    ids=["no-reasoning", "off", "max", "sampling"],
)
@pytest.mark.parametrize("name", ["openai", "deepseek-api"])
async def test_the_parameters_of_the_request_are_langchains(
    monkeypatch: pytest.MonkeyPatch, name: str, options: dict[str, Any]
):
    via_langchain, native = await both(monkeypatch, MODELS[name], [FULL], **options)
    assert_same(via_langchain, native)
    body = json.loads(native.bodies[0])
    if "max_tokens" in options:
        # ChatOpenAI and ChatDeepSeek each name the limit their way.
        assert body.get("max_completion_tokens", body.get("max_tokens")) == 512


@pytest.mark.asyncio
async def test_a_request_without_tools_or_system_prompt(monkeypatch: pytest.MonkeyPatch):
    messages = [UserMessage(content="hi", timestamp=now())]
    assert_same(*await both(monkeypatch, MODELS["openai"], [TEXT], messages=messages, tools=False))


@pytest.mark.asyncio
async def test_the_tool_calls_and_usage_are_read(monkeypatch: pytest.MonkeyPatch):
    native = await run(monkeypatch, MODELS["deepseek-gateway"], [FULL], native=True)
    message = native.message
    assert [b["type"] for b in message["content"]] == ["thinking", "text", "toolCall", "toolCall"]
    assert message["content"][2]["arguments"] == {"path": "a.txt"}
    assert message["stopReason"] == "toolUse"
    assert message["usage"]["cacheRead"] == 64
    assert message["usage"]["reasoningTokens"] == 7
    body = json.loads(native.bodies[0])
    assert body["stream"] is True
    assert body["stream_options"] == {"include_usage": True}


@pytest.mark.asyncio
@pytest.mark.parametrize("name", ["openai", "openai-o-series", "deepseek-api"])
async def test_a_system_prompt_from_the_hook_is_sent(monkeypatch: pytest.MonkeyPatch, name: str):
    def hook(payload: dict[str, Any]) -> dict[str, Any]:
        return {**payload, "system_prompt": "Replaced."}

    via_langchain, native = await both(monkeypatch, MODELS[name], [FULL], hook=hook)
    assert_same(via_langchain, native)
    first = json.loads(native.bodies[0])["messages"][0]
    assert first["role"] in ("system", "developer")
    assert first["content"] == "Replaced."


# ---------------------------------------------------------------------------
# Errors, retries, the refused thinking and abort
# ---------------------------------------------------------------------------


STREAM_ERROR = {"error": {"message": "boom", "type": "server_error"}}


def status(code: int, message: str) -> Callable[[], httpx.Response]:
    return lambda: httpx.Response(
        code, json={"error": {"message": message, "type": "invalid_request_error"}}
    )


@pytest.mark.asyncio
async def test_a_refused_thinking_is_dropped_the_same_way(monkeypatch: pytest.MonkeyPatch):
    refusal = status(400, "Unknown parameter: 'messages[2].reasoning_content'.")
    via_langchain, native = await both(monkeypatch, MODELS["openai-replay"], [refusal, FULL])
    assert_same(via_langchain, native)
    first, second = (json.loads(body) for body in native.bodies)
    assert any("reasoning_content" in m for m in first["messages"])
    assert not any("reasoning_content" in m for m in second["messages"])


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "replies",
    [
        [status(401, "bad key")],
        [status(404, "no such model")],
        [status(503, "busy"), status(503, "busy"), FULL],
        [status(503, "busy")],
        [[chunk({"role": "assistant", "content": "a"}), json.dumps(STREAM_ERROR)]],
        [[chunk({"role": "assistant", "content": "a"}), "not json"]],
    ],
    ids=["401", "404", "503-then-ok", "503-always", "error-event", "bad-json"],
)  # fmt: skip
async def test_errors_and_retries_are_the_same(monkeypatch: pytest.MonkeyPatch, replies: list):
    via_langchain, native = await both(monkeypatch, MODELS["openai"], replies, max_retries=2)
    assert_same(via_langchain, native)


class _StallingBody(httpx.AsyncByteStream):
    """Sends one chunk and then nothing, until it is closed."""

    def __init__(self, first: bytes) -> None:
        self.first = first
        self.closed = False

    async def __aiter__(self) -> AsyncIterator[bytes]:
        yield self.first
        await asyncio.Event().wait()

    async def aclose(self) -> None:
        self.closed = True


def stalling() -> httpx.Response:
    """One chunk, then nothing: the stream stays open."""
    first = sse([chunk({"role": "assistant", "content": "first"})])[: -len(b"data: [DONE]\n\n")]
    return httpx.Response(
        200, headers={"content-type": "text/event-stream"}, stream=_StallingBody(first)
    )


def refused() -> httpx.Response:
    raise httpx.ConnectError("connection refused")


def timed_out() -> httpx.Response:
    raise httpx.ReadTimeout("timed out")


@pytest.mark.asyncio
@pytest.mark.parametrize("failure", [refused, timed_out], ids=["refused", "timeout"])
async def test_a_connection_error_is_retried_the_same(
    monkeypatch: pytest.MonkeyPatch, failure: Callable[[], httpx.Response]
):
    # langchain-openai raises its own subclasses of the SDK's errors (``OpenAIConnectionError``,
    # ``OpenAITimeoutError``); the agent retries them as it retries the SDK's errors.
    via_langchain, native = await both(monkeypatch, MODELS["openai"], [failure], max_retries=2)
    assert_same(via_langchain, native)
    assert native.events[-1]["type"] == "error"
    assert len(native.bodies) == 3

    via_langchain, native = await both(
        monkeypatch, MODELS["openai"], [failure, FULL], max_retries=2
    )
    assert_same(via_langchain, native)
    assert native.events[-1]["type"] == "done"
    assert len(native.bodies) == 2


@pytest.mark.asyncio
async def test_langchains_chunk_timeout_applies(monkeypatch: pytest.MonkeyPatch):
    # The chat model reads it when it is made (``stream_chunk_timeout``).
    monkeypatch.setenv("LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S", "0.2")
    via_langchain, native = await asyncio.wait_for(
        both(monkeypatch, MODELS["openai"], [stalling], max_retries=0), 20
    )
    assert_same(via_langchain, native)
    assert "No streaming chunk received for 0.2s" in native.message["errorMessage"]


@pytest.mark.asyncio
async def test_abort_ends_the_native_stream(monkeypatch: pytest.MonkeyPatch):
    from pi_agent_core.agent import _AbortSignal

    server = Server([stalling])
    monkeypatch.delenv(LANGCHAIN_STREAM_ENV, raising=False)
    install(monkeypatch, server)
    signal = _AbortSignal()
    stream = await ls_mod.langchain_stream(
        MODELS["openai"],
        LlmContext(system_prompt=SYSTEM, messages=history(), tools=[]),
        StreamOptions(api_key="sk-test", signal=signal),
    )

    async def read() -> list[Any]:
        events = []
        async for event in stream:
            events.append(event)
            if type(event).__name__ == "TextDeltaEvent":
                signal.abort()
        return events

    events = await asyncio.wait_for(read(), 10)
    assert type(events[-1]).__name__ == "ErrorEvent"
    assert events[-1].reason == "aborted"


# ---------------------------------------------------------------------------
# Which path a request takes
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_structured_output_without_tools_goes_through_langchain(
    monkeypatch: pytest.MonkeyPatch,
):
    schema = {"type": "object", "properties": {"a": {"type": "integer"}}}
    reply = [chunk({"role": "assistant", "content": '{"a": 1}'}), chunk({}, "stop")]
    result = await run(
        monkeypatch, MODELS["openai"], [reply], native=True, tools=False, response_schema=schema
    )
    assert not any(isinstance(m, dict) for m in result.hook_messages)
    assert json.loads(result.bodies[0])["response_format"]["type"] == "json_schema"
    assert result.message["structured_output"] == {"a": 1}

    # With tools, LangChain binds no response_format: the request takes the native path.
    with_tools = await both(monkeypatch, MODELS["openai"], [FULL], response_schema=schema)
    assert_same(*with_tools)


@pytest.mark.asyncio
async def test_a_model_that_langchain_sends_to_the_responses_api_goes_through_langchain(
    monkeypatch: pytest.MonkeyPatch,
):
    model = Model(provider="openai", model_id="gpt-x-codex", base_url=GATEWAY)
    chat = ls_mod.resolve_chat_model(model, "sk-test", None)
    assert native_request(chat, model, {}) is None
    other = ls_mod.resolve_chat_model(MODELS["openai"], "sk-test", None)
    assert native_request(other, MODELS["openai"], {}) is not None


@pytest.mark.parametrize("variable", openai_native._TRACING_ENV)
def test_langsmith_tracing_keeps_the_langchain_path(monkeypatch: pytest.MonkeyPatch, variable: str):
    chat = ls_mod.resolve_chat_model(MODELS["openai"], "sk-test", None)
    assert native_request(chat, MODELS["openai"], {}) is not None
    monkeypatch.setenv(variable, "true")
    assert native_request(chat, MODELS["openai"], {}) is None


def test_the_switch_and_the_test_doubles_keep_the_langchain_path(monkeypatch: pytest.MonkeyPatch):
    model = MODELS["openai"]
    chat = ls_mod.resolve_chat_model(model, "sk-test", None)
    assert native_request(chat, model, {}) is not None
    assert native_request(chat, model, None) is None
    monkeypatch.setenv(LANGCHAIN_STREAM_ENV, "1")
    assert native_request(chat, model, {}) is None
    monkeypatch.delenv(LANGCHAIN_STREAM_ENV)
    # A fake SDK client (as in test_openai_reasoning.py) or a fake chat model.
    chat.async_client = object()
    assert native_request(chat, model, {}) is None
    assert native_request(object(), model, {}) is None
    anthropic = Model(provider="anthropic", model_id="m")
    assert native_request(chat, anthropic, {}) is None


# ---------------------------------------------------------------------------
# The on_payload hook
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_the_hook_gets_dicts_and_can_replace_them(monkeypatch: pytest.MonkeyPatch):
    replaced = [{"content": "only this", "role": "user"}]
    result = await run(
        monkeypatch,
        MODELS["openai-replay"],
        [TEXT],
        native=True,
        hook=lambda payload: {"payload": {**payload, "messages": replaced}},
    )
    assert json.loads(result.bodies[0])["messages"] == replaced
    # The list that the hook saw is what LangChain makes before the chat class adds the
    # thinking: the thinking goes into copies.
    assert result.hook_messages[0] == {"content": SYSTEM, "role": "system"}
    assert not any("reasoning_content" in m for m in result.hook_messages)


@pytest.mark.asyncio
async def test_langchain_messages_from_the_hook_go_through_langchain(
    monkeypatch: pytest.MonkeyPatch,
):
    hook = lambda payload: {"payload": {**payload, "messages": [HumanMessage("only this")]}}  # noqa: E731
    result = await run(monkeypatch, MODELS["openai"], [TEXT], native=True, hook=hook)
    assert json.loads(result.bodies[0])["messages"] == [{"content": "only this", "role": "user"}]
    assert result.message["content"] == [{"type": "text", "text": "hi there"}]


# ---------------------------------------------------------------------------
# The two conversions, one step at a time
# ---------------------------------------------------------------------------


def _langchain_wire(model: Model, replay: bool, system_prompt: str | None) -> list[dict]:
    chat = ls_mod.resolve_chat_model(model, "sk-test", "high")
    chat.replay_reasoning = replay
    lc = convert_to_langchain(history(), system_prompt, model)
    return chat._get_request_payload(lc, stream=True)["messages"]


@pytest.mark.parametrize("name", list(MODELS))
@pytest.mark.parametrize("replay", [False, True])
@pytest.mark.parametrize("system_prompt", [SYSTEM, None, ""])
def test_the_messages_are_langchains_in_order_and_bytes(
    name: str, replay: bool, system_prompt: str | None
):
    model = MODELS[name]
    if replay and not (model.provider == "deepseek" or model.replay_reasoning):
        pytest.skip("the chat class turns the thinking on only for these models")
    wire, thinking_of = openai_messages(history(), system_prompt, model)
    native = finish_messages(wire, thinking_of, model, replay=replay)
    expected = _langchain_wire(model, replay, system_prompt)
    assert json.dumps(native, ensure_ascii=False) == json.dumps(expected, ensure_ascii=False)


def test_finishing_does_not_change_what_the_hook_saw():
    model = MODELS["deepseek-gateway-replay"]
    wire, thinking_of = openai_messages(history(), SYSTEM, model)
    before = json.dumps(wire)
    finished = finish_messages(wire, thinking_of, model, replay=True)
    assert json.dumps(wire) == before
    assert finished is not wire
    # The five assistant messages of the history without the empty one, which is not sent.
    assert sum("reasoning_content" in m for m in finished) == 4
    assert finish_messages(wire, thinking_of, MODELS["openai"], replay=False) is wire


RAW_CHUNKS = [*FULL, *ODD, *GEMINI_THOUGHTS, *NO_INDEX_CALLS, usage_chunk(),
              {"choices": None, "usage": None},
              usage_chunk(prompt_tokens=3, service_tier="priority",
                          prompt_tokens_details={"cached_tokens": 1}),
              chunk({"content": [{"type": "text", "text": "list content"}]}),
              {"choices": [{"index": 0}]}]  # fmt: skip


@pytest.mark.parametrize("name", ["openai", "deepseek-gateway"])
def test_each_chunk_gives_what_langchain_makes_of_it(name: str):
    from langchain_core.messages import AIMessageChunk
    from openai._models import construct_type
    from openai.types.chat import ChatCompletionChunk

    from pi_agent_core.adapters.openai_native import _langchain_parts

    parts = _langchain_parts()
    assert parts is not None
    chat = ls_mod.resolve_chat_model(MODELS[name], "sk-test", "high")
    deepseek = name.startswith("deepseek")
    for raw in RAW_CHUNKS:
        # What ``_astream`` gives LangChain: the SDK's object of the chunk, dumped again.
        dumped = construct_type(type_=ChatCompletionChunk, value=raw).model_dump(warnings=False)
        expected = chat._convert_chunk_to_generation_chunk(dumped, AIMessageChunk, {})
        got = stream_delta(raw, deepseek=deepseek, create_usage=parts.create_usage_metadata)
        if expected is None:
            assert got is None, raw
            continue
        message = expected.message
        assert got is not None, raw
        assert got.content == message.content, raw
        assert got.usage_metadata == message.usage_metadata, raw
        assert got.additional_kwargs == message.additional_kwargs, raw
        assert got.tool_call_chunks == [
            {k: tc.get(k) for k in ("name", "args", "id", "index")}
            for tc in message.tool_call_chunks
        ], raw
