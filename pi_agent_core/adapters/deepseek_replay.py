"""Send DeepSeek's ``reasoning_content`` back on the assistant messages (audit P6-03).

In thinking mode, DeepSeek's own API answers 400 to a request that carries tools unless the
earlier assistant messages bring their ``reasoning_content`` with them ("The `reasoning_content`
in the thinking mode must be passed back to the API"). The adapter already records it as a
``thinking`` block, and ``convert_to_langchain`` keeps it in ``AIMessage.additional_kwargs``;
``ChatDeepSeek`` takes the field in but leaves it out when it builds the request. This module
puts it back.

The shape follows pi's own OpenAI-compatible provider for DeepSeek: the thinking goes back as
``reasoning_content`` (blocks joined by a newline), and an assistant message that has none gets
an empty string, since the API wants the field on all of them. A tool-call message also gets a
string ``content`` rather than ``null``, as DeepSeek's own samples send it.

Only the request to DeepSeek's own API while thinking is on is changed by default
(``resolve_chat_model`` decides). A gateway that serves DeepSeek models has its own idea of both
and may refuse the field, so it gets the thinking only when the user asks
(``Model.replay_reasoning``, ``replay_reasoning`` in ``agent.toml``; OpenRouter gets its own
``reasoning_details`` back without that). The request to such a
gateway has the same shape: the OpenAI-format chat class of ``provider = "openai"`` uses
``apply_reasoning_replay`` and ``flatten_assistant_content`` too (``openai_reasoning``), and
``langchain_stream`` asks again without the thinking when the gateway refuses it.
"""

from __future__ import annotations

import functools
import os
from collections.abc import Iterable, Sequence
from typing import Any
from urllib.parse import urlsplit

from langchain_core.messages import BaseMessage

from pi_agent_core.adapters.reasoning_details import (
    REASONING_DETAILS,
    Gate,
    details_by_default,
    to_text,
)
from pi_agent_core.messages import AssistantMessage
from pi_agent_core.types import Model

REASONING_CONTENT = "reasoning_content"


def is_deepseek_api(base_url: str | None) -> bool:
    """True for DeepSeek's own API: no custom endpoint, or one on deepseek.com.

    A gateway that serves DeepSeek models (SiliconFlow, vLLM, ...) has its own idea of
    "thinking" and may refuse these parameters, so it is left alone. Without a `base_url`,
    ChatDeepSeek reads DEEPSEEK_API_BASE, so that decides the same way.
    """
    url = (base_url or os.environ.get("DEEPSEEK_API_BASE") or "").strip()
    if not url:
        return True
    host = urlsplit(url if "://" in url else f"//{url}").hostname or ""
    return host == "deepseek.com" or host.endswith(".deepseek.com")


def _is_official(model: Model) -> bool:
    return model.provider.lower() == "deepseek" and is_deepseek_api(model.base_url)


def details_gate(model: Model) -> Gate | None:
    """The gate for the ``reasoning_details`` of a request that sends the thinking back.

    None for a model that sends none, and for DeepSeek's own API, which has no such field.
    """
    if _is_official(model) or not (model.replay_reasoning or details_by_default(model)):
        return None
    return Gate.of(model)


def replayed_thinking(
    message: AssistantMessage, model: Model, gate: Gate | None
) -> str | list[dict[str, Any]]:
    """What *message* sends back to *model*: its ``reasoning_details`` (a list), or its text.

    The text of a message with ``reasoning_details`` is a summary, or another model's. So when
    these cannot go, it sends an empty text. Only DeepSeek's own API must have what there is.
    """
    details = gate.details(message) if gate is not None else None
    if details is not None:
        return details
    if message.reasoningReplay and not _is_official(model):
        return ""
    return reasoning_text(message.content)


def reasoning_text(blocks: Iterable[Any]) -> str:
    """The thinking of one assistant message, as DeepSeek takes it back.

    The blocks that say something, joined by a newline: pi joins them the same way.
    """
    return "\n".join(
        block["thinking"]
        for block in blocks
        if isinstance(block, dict)
        and block.get("type") == "thinking"
        and str(block.get("thinking") or "").strip()
    )


def apply_reasoning_replay(
    messages: Sequence[BaseMessage],
    wire: list[dict[str, Any]],
    *,
    details: bool = True,
    text: bool = True,
) -> bool:
    """Put each assistant message's thinking into the request's messages, in place.

    *messages* are the LangChain messages the request was built from and *wire* is what
    LangChain made of them, one entry each. If they do not line up (a LangChain release that
    drops or merges messages) nothing is touched and the answer is False: a request without the
    field is the old, known behaviour, a misplaced one would be worse.

    A message that has ``reasoning_details`` (``convert_to_langchain`` puts them there) sends
    these in place of the text. With *details* off it sends neither. With *text* off, only the
    messages with ``reasoning_details`` change.
    """
    if len(messages) != len(wire):
        return False
    for message, entry in zip(messages, wire, strict=True):
        if entry.get("role") != "assistant":
            continue
        entries = message.additional_kwargs.get(REASONING_DETAILS)
        if details and entries:
            entry[REASONING_DETAILS] = entries
        elif not text:
            continue
        else:
            kept = message.additional_kwargs.get(REASONING_CONTENT)
            entry[REASONING_CONTENT] = kept if isinstance(kept, str) else ""
        if entry.get("tool_calls") and entry.get("content") is None:
            entry["content"] = ""
    return True


def flatten_assistant_content(wire: list[dict[str, Any]]) -> None:
    """Turn the list content of each assistant message into plain text, in place.

    ``ChatDeepSeek`` does this itself: DeepSeek's API wants a string for the content of an
    assistant message, not a list of blocks. The text blocks are joined; a list with none
    (a message of thinking only) gives an empty string.
    """
    for entry in wire:
        content = entry.get("content")
        if entry.get("role") == "assistant" and isinstance(content, list):
            entry["content"] = "".join(
                str(block.get("text", ""))
                for block in content
                if isinstance(block, dict) and block.get("type") == "text"
            )


def keep_streamed_details(chunk: Any, generation_chunk: Any) -> None:
    """Copy the ``reasoning_details`` of one streamed *chunk* into *generation_chunk*, in place."""
    message = getattr(generation_chunk, "message", None)
    choices = chunk.get("choices") if isinstance(chunk, dict) else None
    if message is None or not isinstance(choices, list) or not choices:
        return
    delta = choices[0].get("delta") if isinstance(choices[0], dict) else None
    pieces = delta.get(REASONING_DETAILS) if isinstance(delta, dict) else None
    if pieces:
        message.additional_kwargs[REASONING_DETAILS] = to_text(pieces)


@functools.cache
def replaying_chat_deepseek() -> type:
    """``ChatDeepSeek`` that sends ``reasoning_content`` back while ``replay_reasoning`` is on.

    Built on first use: ``langchain-deepseek`` is an optional dependency.
    """
    from langchain_deepseek import ChatDeepSeek

    class ReplayingChatDeepSeek(ChatDeepSeek):
        replay_reasoning: bool = False
        # Whether the answer keeps its ``reasoning_details`` and the request carries those of
        # the earlier messages.
        keep_details: bool = False
        # Off after the gateway refused the ``reasoning_details`` of this request.
        replay_details: bool = True

        def _convert_chunk_to_generation_chunk(self, chunk: Any, *args: Any, **kwargs: Any) -> Any:
            generation_chunk = super()._convert_chunk_to_generation_chunk(chunk, *args, **kwargs)
            if self.keep_details:
                keep_streamed_details(chunk, generation_chunk)
            return generation_chunk

        def _get_request_payload(
            self, input_: Any, *, stop: list[str] | None = None, **kwargs: Any
        ) -> dict:
            payload = super()._get_request_payload(input_, stop=stop, **kwargs)
            if (self.replay_reasoning or self.keep_details) and isinstance(
                payload.get("messages"), list
            ):
                sent = self._convert_input(input_).to_messages()
                apply_reasoning_replay(
                    sent,
                    payload["messages"],
                    details=self.keep_details and self.replay_details,
                    text=self.replay_reasoning,
                )
            return payload

    return ReplayingChatDeepSeek
