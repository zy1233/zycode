"""Send the chat requests of ``openai`` and ``deepseek`` without LangChain messages.

On each LLM call, the LangChain path of ``langchain_stream`` does two things whose cost grows:

- It turns each pi message into a LangChain message, and LangChain then turns each one into a
  dict of the OpenAI format. With a history of 3,000 messages, this took about 180 ms of each
  call (``docs/benchmarks/RUNTIME-SPEED.md``, 4.1).
- For each streamed chunk, the OpenAI SDK makes a pydantic object, LangChain turns it back into a
  dict and makes a message chunk of it (4.2).

This module does the two steps directly: pi messages to dicts of the OpenAI format, and the dict
of each streamed event to the fields that ``langchain_stream`` reads. All the rest is LangChain's
own, so it does not change: the chat model of ``resolve_chat_model`` still makes the SDK client
(base URL, key, proxy, and the timeouts and retries of the SDK), the parameters of the request
(``_get_request_payload``), the tool list (``bind_tools``), the timeouts of the stream and the
error classes. The body of the request has the same bytes, and the agent gets the same events:
``test_openai_native.py`` sends each request on both paths and compares them.

``langchain_stream`` uses this path for ``openai`` and ``deepseek`` only when it can give the
same request. In these cases the request goes through LangChain, as before:

- ``PI_LANGCHAIN_STREAM=1`` is set;
- the chat model is not one that ``resolve_chat_model`` makes (a test can put in its own);
- the request has a ``response_format`` (structured output without tools): LangChain sends it
  with the beta helper of the SDK;
- LangChain sends the request of this ``ChatOpenAI`` to the Responses API;
- LangSmith tracing is on: only LangChain's path reports the call to it;
- the installed LangChain has no helper that this module uses (``_langchain_parts``).

One thing is different on purpose: the ``on_payload`` hook gets the messages as dicts of the OpenAI
format, as the ``onPayload`` hook of pi gets the request of the provider. A hook that gives back
LangChain messages sends that request through LangChain.
"""

from __future__ import annotations

import functools
import json
import os
import re
from collections.abc import AsyncIterator, Callable
from types import SimpleNamespace
from typing import Any

from pi_agent_core.adapters.deepseek_replay import (
    REASONING_CONTENT,
    details_gate,
    replayed_thinking,
)
from pi_agent_core.adapters.langchain_convert import _image_block_to_lc, _user_content_to_lc
from pi_agent_core.adapters.openai_reasoning import GOOGLE_THOUGHT_FLAG, delta_reasoning
from pi_agent_core.adapters.reasoning_details import REASONING_DETAILS
from pi_agent_core.adapters.sdk_passthrough import PassthroughCompletions
from pi_agent_core.messages import (
    AssistantMessage,
    Message,
    ToolResultMessage,
    UserMessage,
    is_image_content,
    is_text_content,
    is_thinking_content,
    is_tool_call_content,
)
from pi_agent_core.types import Model

LANGCHAIN_STREAM_ENV = "PI_LANGCHAIN_STREAM"

# LangSmith traces when one of these is "true" (``langsmith.utils.tracing_is_enabled``).
_TRACING_ENV = (
    "LANGSMITH_TRACING_V2",
    "LANGCHAIN_TRACING_V2",
    "LANGSMITH_TRACING",
    "LANGCHAIN_TRACING",
)

# ``ChatOpenAI`` sends the system message of an o-series model with the role "developer".
_O_SERIES = re.compile(r"^o\d")


@functools.cache
def _langchain_parts() -> SimpleNamespace | None:
    """The parts of LangChain and of the OpenAI SDK that this path uses, or None.

    Most of them are private. With a LangChain release that does not have one of them, every
    request goes through LangChain again; ``test_langchain_private_api.py`` names the missing one.
    """
    try:
        import openai
        from langchain_openai import ChatOpenAI
        from langchain_openai.chat_models._client_utils import (
            _astream_with_chunk_timeout,
            _await_stream_open,
        )
        from langchain_openai.chat_models.base import (
            BaseChatOpenAI,
            _create_usage_metadata,
            _handle_openai_api_error,
            _handle_openai_bad_request,
        )
    except ImportError:
        return None
    return SimpleNamespace(
        APIError=openai.APIError,
        BadRequestError=openai.BadRequestError,
        # A stream of the SDK that gives each event as the dict of its JSON: the SDK gives the
        # data as it is to the type ``object``.
        dict_stream=openai.AsyncStream[object],
        BaseChatOpenAI=BaseChatOpenAI,
        ChatOpenAI=ChatOpenAI,
        create_usage_metadata=_create_usage_metadata,
        handle_api_error=_handle_openai_api_error,
        handle_bad_request=_handle_openai_bad_request,
        await_stream_open=_await_stream_open,
        astream_with_chunk_timeout=_astream_with_chunk_timeout,
    )


def preload() -> None:
    """Import what this path uses (for the warm standby agent, ``preload_chat_model``)."""
    _langchain_parts()


def _tracing_is_on() -> bool:
    return any(os.environ.get(name, "").strip().lower() == "true" for name in _TRACING_ENV)


# The thinking of each assistant entry, by ``id``: its text, or its ``reasoning_details``.
ThinkingOf = dict[int, "str | list[dict[str, Any]]"]


def openai_messages(
    messages: list[Message], system_prompt: str | None, model: Model
) -> tuple[list[dict[str, Any]], ThinkingOf]:
    """The messages of a request in the OpenAI format, as LangChain makes them.

    The list is the one that ``convert_to_langchain`` and then ``_convert_message_to_dict`` of
    ``langchain_openai`` make, before the steps of the chat class (``finish_messages``). The dict
    gives the thinking of each assistant entry (by ``id``), for a request that sends the thinking
    back: its text, or the list of its ``reasoning_details``. It is filled only for a model that
    can get the thinking back, as in ``convert_to_langchain``.
    """
    provider = model.provider.lower()
    gate = details_gate(model)
    replays = provider == "deepseek" or (
        provider == "openai" and (model.replay_reasoning or gate is not None)
    )

    out: list[dict[str, Any]] = []
    thinking_of: ThinkingOf = {}
    if system_prompt:
        out.append({"content": system_prompt, "role": "system"})

    # The images of a tool result go in a user message after the tool results of the turn.
    pending_images: list[dict[str, Any]] = []
    for msg in messages:
        if isinstance(msg, UserMessage):
            if pending_images:
                out.extend(pending_images)
                pending_images.clear()
            out.append({"content": _user_content_to_lc(msg.content), "role": "user"})
        elif isinstance(msg, AssistantMessage):
            if pending_images:
                out.extend(pending_images)
                pending_images.clear()
            text_parts: list[str] = []
            has_thinking = False
            calls: list[Any] = []
            for block in msg.content:
                if is_text_content(block):
                    text_parts.append(block["text"])
                elif is_thinking_content(block):
                    has_thinking = True
                elif is_tool_call_content(block):
                    calls.append(block)
            # Nothing to send: ``convert_to_langchain`` skips it too.
            if not "".join(text_parts) and not calls and not has_thinking:
                continue
            content: str | list[dict[str, Any]] | None
            if has_thinking:
                # LangChain takes the thinking blocks out of the content and keeps a list.
                content = [{"type": "text", "text": "".join(text_parts)}] if text_parts else []
            else:
                content = "".join(text_parts)
            entry: dict[str, Any] = {"content": content, "role": "assistant"}
            if calls:
                entry["tool_calls"] = [
                    {
                        "type": "function",
                        "id": call["id"],
                        "function": {
                            "name": call["name"],
                            "arguments": json.dumps(call["arguments"], ensure_ascii=False),
                        },
                    }
                    for call in calls
                ]
                # The content of a message with tool calls and no text is null.
                entry["content"] = content or None
            if replays:
                thinking_of[id(entry)] = replayed_thinking(msg, model, gate)
            out.append(entry)
        elif isinstance(msg, ToolResultMessage):
            text = " ".join(b["text"] for b in msg.content if is_text_content(b))
            images = [b for b in msg.content if is_image_content(b)]
            if images and not model.supports_images:
                result = f"{text} [image content removed]".strip()
            elif images:
                result = text or "(image output attached below)"
                parts: list[dict[str, Any]] = [
                    {
                        "type": "text",
                        "text": f"Image output of tool call {msg.toolCallId} ({msg.toolName}):",
                    }
                ]
                parts.extend(_image_block_to_lc(b) for b in images)
                pending_images.append({"content": parts, "role": "user"})
            else:
                result = text or "(empty)"
            out.append({"content": result, "role": "tool", "tool_call_id": msg.toolCallId})
    out.extend(pending_images)
    return out, thinking_of


def _text_of(content: list[Any]) -> str:
    """The text blocks of a list content, joined (``flatten_assistant_content``)."""
    return "".join(
        str(block.get("text", ""))
        for block in content
        if isinstance(block, dict) and block.get("type") == "text"
    )


def finish_messages(
    messages: list[dict[str, Any]],
    thinking_of: ThinkingOf,
    model: Model,
    *,
    replay: bool,
    details: bool = False,
) -> list[dict[str, Any]]:
    """Take the steps that the chat class takes after ``_convert_message_to_dict``.

    In LangChain's order: ``ChatOpenAI`` sends the system message of an o-series model with the
    role "developer". ``ChatDeepSeek`` sends the content of an assistant message as text, and a
    list content of a tool message as JSON. With *replay*, each assistant message carries its
    thinking as ``reasoning_content`` (``apply_reasoning_replay``), and the ``openai`` class then
    sends its content as text (``flatten_assistant_content``). With *details*, a message whose
    thinking is a list carries it as ``reasoning_details`` in place of that, also without
    *replay*.

    A changed entry is a copy. So the list that the ``on_payload`` hook saw does not change, and a
    request that is made again without the thinking starts from it. An entry that the thinking
    map does not know (one that a hook made) sends the ``reasoning_content`` that it has.
    """
    provider = model.provider.lower()
    deepseek = provider == "deepseek"
    developer = provider == "openai" and bool(_O_SERIES.match(model.model_id))
    if not (deepseek or developer or replay or details):
        return messages
    out = list(messages)
    for i, entry in enumerate(messages):
        role = entry.get("role")
        content: Any = entry.get("content")
        if role == "system":
            if developer:
                out[i] = {**entry, "role": "developer"}
        elif role == "tool":
            if deepseek and isinstance(content, list):
                out[i] = {**entry, "content": json.dumps(content)}
        elif role == "assistant":
            flatten = deepseek and isinstance(content, list)
            kept = thinking_of.get(id(entry))
            entries = kept if details and isinstance(kept, list) else None
            if not (flatten or replay or entries):
                continue
            changed = dict(entry)
            if flatten:
                text_parts = [
                    block.get("text", "")
                    for block in content
                    if isinstance(block, dict) and block.get("type") == "text"
                ]
                changed["content"] = "".join(text_parts) if text_parts else ""
            if replay or entries:
                if entries:
                    changed[REASONING_DETAILS] = entries
                elif isinstance(kept, list):
                    changed[REASONING_CONTENT] = ""
                else:
                    if kept is None:
                        own = entry.get(REASONING_CONTENT)
                        kept = own if isinstance(own, str) else ""
                    changed[REASONING_CONTENT] = kept
                if changed.get("tool_calls") and changed.get("content") is None:
                    changed["content"] = ""
                if not deepseek and isinstance(changed.get("content"), list):
                    changed["content"] = _text_of(changed["content"])
            out[i] = changed
    return out


class StreamDelta:
    """The parts of one streamed chunk that ``langchain_stream`` reads.

    The names are those of LangChain's ``AIMessageChunk``, so that one ``handle_chunk`` reads
    the chunks of both paths.
    """

    __slots__ = ("additional_kwargs", "content", "tool_call_chunks", "usage_metadata")

    def __init__(
        self,
        content: Any,
        usage_metadata: dict[str, Any] | None,
        additional_kwargs: dict[str, Any],
        tool_call_chunks: list[dict[str, Any]],
    ) -> None:
        self.content = content
        self.usage_metadata = usage_metadata
        self.additional_kwargs = additional_kwargs
        self.tool_call_chunks = tool_call_chunks


def _with_deepseek_cache_hits(usage: dict[str, Any], chunk: dict[str, Any]) -> dict[str, Any]:
    """DeepSeek's ``prompt_cache_hit_tokens`` as ``cache_read`` (``ChatDeepSeek``)."""
    raw = chunk.get("usage")
    hits = raw.get("prompt_cache_hit_tokens") if isinstance(raw, dict) else None
    if not isinstance(hits, int):
        return usage
    details = usage.get("input_token_details") or {}
    if "cache_read" in details:
        return usage
    return {**usage, "input_token_details": {**details, "cache_read": hits}}


def stream_delta(
    chunk: dict[str, Any],
    *,
    deepseek: bool,
    details: bool = False,
    create_usage: Callable[[dict[str, Any], str | None], dict[str, Any]],
) -> StreamDelta | None:
    """What LangChain makes of one streamed chunk of the API, or None when it makes nothing.

    That is ``_convert_chunk_to_generation_chunk`` and ``_convert_delta_to_message_chunk`` of
    ``BaseChatOpenAI``, and then the change of the chat class: ``keep_streamed_reasoning`` for
    ``openai``, the thinking and the cache hits of ``ChatDeepSeek`` for ``deepseek``. With
    *details*, the ``reasoning_details`` come along (``keep_streamed_details``). The role of
    a delta is not read: the deltas of a chat completion are the assistant's.

    LangChain reads the chunk after the SDK made a pydantic object of it and LangChain dumped
    that object again. The dump has each field that the SDK declares, with ``None`` for one that
    the server did not send. So a declared field is read with ``get`` here (``delta`` of a choice,
    ``index`` and ``function`` of a tool call), where LangChain reads it with ``[]``. And a
    ``usage`` object is never empty after the dump: an empty one gives a usage of zeros.
    """
    if chunk.get("type") == "content.delta":  # an event of the SDK's beta helper
        return None
    token_usage = chunk.get("usage")
    choices = chunk.get("choices", []) or chunk.get("chunk", {}).get("choices", [])
    usage = (
        create_usage(token_usage, chunk.get("service_tier"))
        if isinstance(token_usage, dict) or token_usage
        else None
    )
    if usage is not None and deepseek:
        usage = _with_deepseek_cache_hits(usage, chunk)
    if len(choices) == 0:
        return StreamDelta("", usage, {}, [])
    delta = choices[0].get("delta")
    if delta is None:
        return None

    tool_call_chunks: list[dict[str, Any]] = []
    raw_calls = delta.get("tool_calls")
    if raw_calls:
        tool_call_chunks = [
            {
                "name": call.get("function").get("name"),
                "args": call.get("function").get("arguments"),
                "id": call.get("id"),
                "index": call.get("index"),
            }
            for call in raw_calls
        ]

    extra: dict[str, Any] = {}
    if deepseek:
        thinking = delta.get(REASONING_CONTENT)
        if thinking is None:
            thinking = delta.get("reasoning")
        if thinking is not None:
            extra[REASONING_CONTENT] = thinking
    else:
        text, google_thought = delta_reasoning(delta)
        if google_thought:
            extra[GOOGLE_THOUGHT_FLAG] = True
        if text:
            extra[REASONING_CONTENT] = text
    if details and delta.get(REASONING_DETAILS):
        extra[REASONING_DETAILS] = delta[REASONING_DETAILS]
    return StreamDelta(delta.get("content") or "", usage, extra, tool_call_chunks)


class NativeRequest:
    """One LLM call on this path: the parameters of the request, and the stream of each try."""

    def __init__(
        self, chat: Any, model: Model, payload: dict[str, Any], parts: SimpleNamespace
    ) -> None:
        self._chat = chat
        self._model = model
        self._payload = payload
        self._parts = parts
        self._deepseek = model.provider.lower() == "deepseek"

    def finish(
        self,
        messages: list[dict[str, Any]],
        thinking_of: ThinkingOf,
        *,
        replay: bool,
        details: bool = False,
    ) -> list[dict[str, Any]]:
        return finish_messages(messages, thinking_of, self._model, replay=replay, details=details)

    async def stream(self, messages: list[dict[str, Any]]) -> AsyncIterator[StreamDelta]:
        """Send the request with *messages* and give what LangChain would make of each chunk.

        The call, the timeouts and the errors are those of ``BaseChatOpenAI._astream``.
        """
        parts = self._parts
        chat = self._chat
        timeout = getattr(chat, "stream_chunk_timeout", None)
        name = chat.model_name
        deepseek = self._deepseek
        details = getattr(chat, "keep_details", False) is True
        create_usage = parts.create_usage_metadata
        try:
            raw = await parts.await_stream_open(
                chat.async_client.with_raw_response.create(
                    **{**self._payload, "messages": messages}
                ),
                timeout,
                model_name=name,
            )
            response = raw.parse(to=parts.dict_stream)
            async with response:
                async for chunk in parts.astream_with_chunk_timeout(
                    response, timeout, model_name=name
                ):
                    delta = stream_delta(
                        chunk, deepseek=deepseek, details=details, create_usage=create_usage
                    )
                    if delta is not None:
                        yield delta
        except parts.BadRequestError as e:
            parts.handle_bad_request(e)
        except parts.APIError as e:
            parts.handle_api_error(e)


def native_request(chat: Any, model: Model, bound_kwargs: Any) -> NativeRequest | None:
    """The request of this call on this path, or None when it goes through LangChain.

    *chat* is the chat model of ``resolve_chat_model`` and *bound_kwargs* are the keyword
    arguments that its ``bind_tools`` added (the formatted tools).
    """
    if os.environ.get(LANGCHAIN_STREAM_ENV) == "1":
        return None
    if model.provider.lower() not in ("openai", "deepseek") or _tracing_is_on():
        return None
    parts = _langchain_parts()
    if parts is None or not isinstance(chat, parts.BaseChatOpenAI):
        return None
    if not isinstance(chat.async_client, PassthroughCompletions):
        return None
    if not isinstance(bound_kwargs, dict):
        return None
    kwargs = dict(bound_kwargs)
    # ``ChatOpenAI._astream`` sends some requests to the Responses API.
    if isinstance(chat, parts.ChatOpenAI) and chat._use_responses_api(
        {**kwargs, **chat.model_kwargs}
    ):
        return None
    # The parameters as ``BaseChatOpenAI._astream`` makes them, with no messages yet.
    kwargs["stream"] = True
    if chat._should_stream_usage(None, **kwargs):
        kwargs["stream_options"] = {"include_usage": True}
    payload = chat._get_request_payload([], stop=None, **kwargs)
    if "response_format" in payload or payload.get("messages") != []:
        return None
    return NativeRequest(chat, model, payload, parts)
