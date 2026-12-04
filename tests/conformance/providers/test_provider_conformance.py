"""Provider adapter conformance tests: Invariants 4-7, replay downgrade, transform_messages."""

from __future__ import annotations

import importlib
import json
import time
from pathlib import Path
from typing import Any

import pytest

from pi_agent_core.adapters.langchain_stream import (
    _apply_reasoning_params,
    _merge_usage_meta,
    _usage_from_meta,
    langchain_stream,
)
from pi_agent_core.messages import AssistantMessage, ToolResultMessage, UserMessage
from pi_agent_core.transform import transform_messages
from pi_agent_core.types import LlmContext, Model, StreamOptions

DIR = Path(__file__).resolve().parent
VECTORS = json.loads((DIR / "vectors.json").read_text(encoding="utf-8"))


@pytest.mark.parametrize("vec", VECTORS["thinking_gating"], ids=lambda v: v["id"])
def test_invariant5_thinking_gating(vec: dict[str, Any], monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("DEEPSEEK_API_BASE", raising=False)
    model = Model(**vec["model"])
    kwargs = _apply_reasoning_params({}, model, vec["level"])

    if "expected_kwargs" in vec:
        assert kwargs == vec["expected_kwargs"]
    if "expected_thinking" in vec:
        assert kwargs["thinking"] == vec["expected_thinking"]
    if "require_max_tokens_above" in vec:
        assert kwargs["max_tokens"] > vec["require_max_tokens_above"]
    if vec.get("expected_extra_body_thinking_disabled"):
        assert kwargs.get("extra_body", {}).get("thinking") == {"type": "disabled"}


@pytest.mark.parametrize("vec", VECTORS["usage_accumulation"], ids=lambda v: v["id"])
def test_invariant6_usage_per_field_max(vec: dict[str, Any]) -> None:
    acc: dict[str, Any] = {}
    for chunk in vec["chunks"]:
        _merge_usage_meta(acc, chunk)
    usage = _usage_from_meta(acc)
    for field_name, expected in vec["expected"].items():
        assert getattr(usage, field_name) == expected


@pytest.mark.parametrize("vec", VECTORS["transform_replay"], ids=lambda v: v["id"])
def test_cross_provider_transform_messages(vec: dict[str, Any]) -> None:
    now_ms = int(time.time() * 1000)
    target = Model(**vec["target"])
    messages = [
        UserMessage(
            content=[
                {"type": "text", "text": "inspect"},
                {"type": "image", "data": "abc", "mimeType": "image/png"},
            ],
            timestamp=now_ms,
        ),
        AssistantMessage(
            content=[
                {"type": "thinking", "thinking": "chain"},
                {"type": "text", "text": "calling"},
                {
                    "type": "toolCall",
                    "id": vec["source_tool_call_id"],
                    "name": "read",
                    "arguments": {},
                },
            ],
            provider="openai",
            model="src",
            timestamp=now_ms + 1,
        ),
        ToolResultMessage(
            toolCallId=vec["source_tool_call_id"],
            toolName="read",
            content=[{"type": "text", "text": "ok"}],
            timestamp=now_ms + 2,
        ),
    ]
    out = transform_messages(messages, target)
    has_image = any(b.get("type") == "image" for b in out[0].content)
    has_thinking = any(b.get("type") == "thinking" for b in out[1].content)
    assert has_image is (not vec["expect_images_stripped"])
    assert has_thinking is (not vec["expect_thinking_stripped"])
    assert out[1].content[-1]["id"] == vec["expected_tool_call_id"]
    assert out[2].toolCallId == vec["expected_tool_call_id"]


@pytest.mark.asyncio
async def test_invariant4_stream_fn_never_raises(monkeypatch: pytest.MonkeyPatch) -> None:
    """StreamFn must encode provider errors as an error event rather than raising."""
    ls_mod = importlib.import_module("pi_agent_core.adapters.langchain_stream")

    def boom(*args: Any, **kwargs: Any) -> Any:
        raise RuntimeError("simulated provider failure")

    monkeypatch.setattr(ls_mod, "resolve_chat_model", boom)
    model = Model(provider="openai", model_id="gpt-4o-mini")
    ctx = LlmContext(system_prompt=None, messages=[UserMessage(content="hi", timestamp=1)])
    stream = await langchain_stream(model, ctx, StreamOptions(api_key="test"))
    msg = await stream.message_result()
    assert msg.stopReason == "error"
    assert "simulated provider failure" in (msg.errorMessage or "")


@pytest.mark.asyncio
async def test_invariant5_opt_in_reasoning_replay_downgrades_on_400_and_caches(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Opt-in replay_reasoning retries immediately on 400 naming reasoning_content and caches."""
    pytest.importorskip("langchain_openai")
    from pi_agent_core.tests.fake_gateway import GATEWAY_URL, Stream, api_error, chunk, wire_up

    ls_mod = importlib.import_module("pi_agent_core.adapters.langchain_stream")
    ls_mod._REPLAY_REFUSED.clear()
    try:
        seen_payloads: list[list[dict[str, Any]]] = []

        class _RejectThenAcceptClient:
            async def create(self, **kwargs: Any) -> Any:
                msgs = kwargs.get("messages", [])
                seen_payloads.append(msgs)
                if any("reasoning_content" in m for m in msgs):
                    raise api_error(400, "unknown field: reasoning_content")
                return Stream([chunk({"content": "recovered"}, finish="stop")])

        wire_up(monkeypatch, _RejectThenAcceptClient())
        model = Model(
            provider="openai",
            model_id="gateway-model",
            base_url=GATEWAY_URL,
            reasoning=True,
            replay_reasoning=True,
        )
        ctx = LlmContext(
            system_prompt=None,
            messages=[
                UserMessage(content="turn 1", timestamp=1),
                AssistantMessage(
                    content=[
                        {"type": "thinking", "thinking": "prior reasoning"},
                        {"type": "text", "text": "prior answer"},
                    ],
                    provider="openai",
                    model="gateway-model",
                    timestamp=2,
                ),
                UserMessage(content="turn 2", timestamp=3),
            ],
        )
        opts = StreamOptions(api_key="test", reasoning="medium")

        first = await (await langchain_stream(model, ctx, opts)).message_result()
        assert first.stopReason == "stop"
        assert len(seen_payloads) == 2
        assert any("reasoning_content" in m for m in seen_payloads[0])
        assert not any("reasoning_content" in m for m in seen_payloads[1])

        # Second call to the same (base_url, model_id) skips reasoning_content immediately.
        second = await (await langchain_stream(model, ctx, opts)).message_result()
        assert second.stopReason == "stop"
        assert len(seen_payloads) == 3
        assert not any("reasoning_content" in m for m in seen_payloads[2])
    finally:
        ls_mod._REPLAY_REFUSED.clear()
