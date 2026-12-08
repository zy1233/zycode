"""The SDK pass-through (``adapters/sdk_passthrough.py``) sends the same bytes and skips the walk.

The pass-through gives the messages and tools of a chat request to the OpenAI SDK in
``extra_body``. These tests send one request through the real LangChain and SDK code with an
``httpx.MockTransport``, once with the pass-through and once without it, and compare the bodies
byte for byte.
"""

from __future__ import annotations

import importlib
import json
from typing import Any

import httpx
import pytest
from langchain_core.messages import AIMessage, HumanMessage, SystemMessage, ToolMessage

from pi_agent_core.adapters.openai_reasoning import reasoning_chat_openai
from pi_agent_core.adapters.sdk_passthrough import (
    PassthroughCompletions,
    _passthrough,
    pass_lists_through,
)
from pi_agent_core.types import Model

ls_mod = importlib.import_module("pi_agent_core.adapters.langchain_stream")

_CHUNK = '{"id":"c1","object":"chat.completion.chunk","created":0,"model":"m","choices":[%s]}'
SSE = (
    "data: "
    + _CHUNK % '{"index":0,"delta":{"role":"assistant","content":"hi"},"finish_reason":null}'
    + "\n\ndata: "
    + _CHUNK % '{"index":0,"delta":{},"finish_reason":"stop"}'
    + "\n\ndata: [DONE]\n\n"
)

READ_TOOL = {
    "type": "function",
    "function": {
        "name": "read",
        "description": "Read a file",
        "parameters": {
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"],
        },
    },
}


def history() -> list[Any]:
    return [
        SystemMessage("You are a test."),
        HumanMessage("Read a.txt"),
        AIMessage("", tool_calls=[{"id": "call_1", "name": "read", "args": {"path": "a.txt"}}]),
        ToolMessage("héllo ✓", tool_call_id="call_1"),
        HumanMessage(
            [
                {"type": "text", "text": "And this?"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            ]
        ),
    ]


def chat_model(cls: type, bodies: list[bytes], **kwargs: Any) -> Any:
    """A chat model of *cls* whose HTTP requests go to a mock transport that records them."""

    def handler(request: httpx.Request) -> httpx.Response:
        bodies.append(request.content)
        return httpx.Response(
            200, headers={"content-type": "text/event-stream"}, content=SSE.encode()
        )

    return cls(
        model="m",
        api_key="sk-test",
        base_url="http://gateway.test/v1",
        http_async_client=httpx.AsyncClient(transport=httpx.MockTransport(handler)),
        max_retries=0,
        stream_usage=True,
        **kwargs,
    )


async def send(chat: Any) -> str:
    text = ""
    async for chunk in chat.bind_tools([READ_TOOL]).astream(history()):
        text += chunk.content
    return text


def chat_classes() -> list[Any]:
    classes = [pytest.param(reasoning_chat_openai, id="openai")]
    try:
        from pi_agent_core.adapters.deepseek_replay import replaying_chat_deepseek

        replaying_chat_deepseek()
    except ImportError:
        classes.append(pytest.param(None, id="deepseek", marks=pytest.mark.skip("not installed")))
    else:
        classes.append(pytest.param(replaying_chat_deepseek, id="deepseek"))
    return classes


@pytest.mark.asyncio
@pytest.mark.parametrize("make_cls", chat_classes())
@pytest.mark.parametrize("raw_response", [False, True], ids=["create", "with_raw_response"])
async def test_the_body_on_the_wire_has_the_same_bytes(make_cls: Any, raw_response: bool):
    cls = make_cls()
    # ``include_response_headers`` makes LangChain call ``with_raw_response.create``. The SDK
    # puts ``top_p`` after ``tools`` in the body, so a ``tools`` key that moved would show.
    options = {"include_response_headers": raw_response, "replay_reasoning": True, "top_p": 0.5}
    plain: list[bytes] = []
    passed: list[bytes] = []
    plain_chat = chat_model(cls, plain, **options)
    passed_chat = pass_lists_through(chat_model(cls, passed, **options))
    assert isinstance(passed_chat.async_client, PassthroughCompletions)

    assert await send(plain_chat) == "hi"
    assert await send(passed_chat) == "hi"

    assert len(plain) == len(passed) == 1
    assert passed[0] == plain[0]
    body = json.loads(passed[0])
    assert [m["role"] for m in body["messages"]] == ["system", "user", "assistant", "tool", "user"]
    assert body["tools"][0]["function"]["name"] == "read"


@pytest.mark.asyncio
async def test_the_sdk_walk_gets_no_lists(monkeypatch: pytest.MonkeyPatch):
    """The SDK's request walk sees empty lists: the cost that the pass-through takes away."""
    completions = importlib.import_module("openai.resources.chat.completions.completions")
    real = completions.async_maybe_transform
    walked: list[tuple[int, int]] = []

    async def spy(data: Any, *args: Any, **kwargs: Any) -> Any:
        if isinstance(data, dict) and "messages" in data:
            walked.append((len(data["messages"]), len(data.get("tools") or [])))
        return await real(data, *args, **kwargs)

    monkeypatch.setattr(completions, "async_maybe_transform", spy)
    cls = reasoning_chat_openai()
    await send(chat_model(cls, []))
    await send(pass_lists_through(chat_model(cls, [])))

    assert walked == [(5, 1), (0, 0)]


def test_a_request_with_its_own_extra_body_lists_is_left_alone():
    request = {"model": "m", "messages": [{"role": "user"}], "extra_body": {"messages": []}}
    assert _passthrough(request) is request


def test_the_lists_move_into_extra_body_and_other_keys_stay():
    messages = [{"role": "user", "content": "hi"}]
    tools = [READ_TOOL]
    request = {
        "model": "m",
        "messages": messages,
        "tools": tools,
        "stream": True,
        "extra_body": {"thinking": {"type": "enabled"}},
    }
    out = _passthrough(request)
    assert out == {
        "model": "m",
        "messages": [],
        "tools": [],
        "stream": True,
        "extra_body": {"thinking": {"type": "enabled"}, "messages": messages, "tools": tools},
    }
    # The caller's request is not changed.
    assert request["messages"] is messages
    assert request["extra_body"] == {"thinking": {"type": "enabled"}}


def test_a_request_without_tools_gets_no_tools_key():
    out = _passthrough({"model": "m", "messages": []})
    assert "tools" not in out
    assert out["extra_body"] == {"messages": []}


@pytest.mark.parametrize("provider", ["openai", "deepseek"])
def test_resolve_chat_model_wraps_both_sdk_clients_once(provider: str):
    if provider == "deepseek":
        pytest.importorskip("langchain_deepseek")
    model = Model(provider=provider, model_id="m", base_url="http://gateway.test/v1")
    chat = ls_mod.resolve_chat_model(model, "sk-test", None)
    assert isinstance(chat.client, PassthroughCompletions)
    assert isinstance(chat.async_client, PassthroughCompletions)
    inner = chat.async_client
    assert pass_lists_through(chat).async_client is inner
