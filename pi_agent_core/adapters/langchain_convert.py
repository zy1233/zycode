"""Convert pi messages to LangChain BaseMessage."""

from __future__ import annotations

import copy
import functools
from typing import Any

from langchain_core.messages import AIMessage, BaseMessage, HumanMessage, SystemMessage, ToolMessage
from pydantic import BaseModel

from pi_agent_core.adapters.deepseek_replay import (
    REASONING_CONTENT,
    details_gate,
    reasoning_text,
    replayed_thinking,
)
from pi_agent_core.adapters.reasoning_details import REASONING_DETAILS
from pi_agent_core.messages import (
    AssistantMessage,
    ImageContent,
    Message,
    ToolResultMessage,
    UserMessage,
    is_image_content,
    is_text_content,
    is_thinking_content,
    is_tool_call_content,
)
from pi_agent_core.types import AgentMessage, Model


def default_convert_to_llm(messages: list[AgentMessage]) -> list[Message]:
    result: list[Message] = []
    for m in messages:
        role = getattr(m, "role", None)
        if role in ("user", "assistant", "toolResult"):
            result.append(m)
    return result


def _image_block_to_lc(block: ImageContent) -> dict:
    return {
        "type": "image_url",
        "image_url": {"url": f"data:{block['mimeType']};base64,{block['data']}"},
    }


def _user_content_to_lc(content: str | list) -> str | list:
    if isinstance(content, str):
        return content
    parts: list = []
    for block in content:
        if is_text_content(block):
            parts.append({"type": "text", "text": block["text"]})
        elif is_image_content(block):
            parts.append(_image_block_to_lc(block))
    return parts if parts else ""


def convert_to_langchain(
    messages: list[Message],
    system_prompt: str | None = None,
    model: Model | None = None,
) -> list[BaseMessage]:
    """Convert pi messages to LangChain messages.

    `model` drives provider-specific handling of tool-result images: Anthropic
    accepts content blocks on tool messages natively, other providers get a
    follow-up user message fallback, and models with supports_images=False get
    a text placeholder instead.
    """
    provider = (model.provider if model else "").lower()
    supports_images = model.supports_images if model else True
    is_anthropic = provider == "anthropic"

    # The messages that can bring their ``reasoning_details`` (``Model.replay_reasoning``).
    gate = details_gate(model) if model is not None else None

    out: list[BaseMessage] = []
    if system_prompt:
        if is_anthropic:
            out.append(
                SystemMessage(
                    content=[
                        {
                            "type": "text",
                            "text": system_prompt,
                            "cache_control": {"type": "ephemeral"},
                        }
                    ]
                )
            )
        else:
            out.append(SystemMessage(content=system_prompt))

    # For Anthropic prompt caching: mark the last user or toolResult message
    # before the current turn as a sliding cache breakpoint.
    cache_breakpoint_idx: int | None = None
    if is_anthropic and len(messages) > 1:
        for i in range(len(messages) - 2, -1, -1):
            if isinstance(messages[i], (UserMessage, ToolResultMessage)):
                cache_breakpoint_idx = i
                break

    pending_image_messages: list[HumanMessage] = []

    def flush_pending_images() -> None:
        if pending_image_messages:
            out.extend(pending_image_messages)
            pending_image_messages.clear()

    for idx, msg in enumerate(messages):
        add_cache = is_anthropic and (idx == cache_breakpoint_idx)
        if isinstance(msg, UserMessage):
            flush_pending_images()
            lc_content = _user_content_to_lc(msg.content)
            if add_cache:
                if isinstance(lc_content, str):
                    lc_content = [
                        {
                            "type": "text",
                            "text": lc_content,
                            "cache_control": {"type": "ephemeral"},
                        }
                    ]
                elif isinstance(lc_content, list) and lc_content:
                    lc_content = [
                        *lc_content[:-1],
                        {**lc_content[-1], "cache_control": {"type": "ephemeral"}},
                    ]
            out.append(HumanMessage(content=lc_content))
        elif isinstance(msg, AssistantMessage):
            flush_pending_images()
            text_parts: list[str] = []
            thinking_blocks: list[dict] = []
            tool_calls: list[dict] = []
            for block in msg.content:
                if is_text_content(block):
                    text_parts.append(block["text"])
                elif is_thinking_content(block):
                    # Replay thinking blocks (Anthropic requires them, with
                    # signature, ahead of tool_use when thinking is enabled).
                    tb: dict = {"type": "thinking", "thinking": block["thinking"]}
                    if block.get("signature"):
                        tb["signature"] = block["signature"]
                    thinking_blocks.append(tb)
                elif is_tool_call_content(block):
                    tool_calls.append(
                        {
                            "id": block["id"],
                            "name": block["name"],
                            "args": block["arguments"],
                        }
                    )
            # Nothing to send (an empty answer, or a failed one): pi-ai and pi-rust skip it, and
            # some providers refuse it with HTTP 400.
            if not "".join(text_parts) and not tool_calls and not thinking_blocks:
                continue
            content: str | list
            if thinking_blocks:
                content = list(thinking_blocks)
                if text_parts:
                    content.append({"type": "text", "text": "".join(text_parts)})
            else:
                content = "".join(text_parts) if text_parts else ""
            # DeepSeek wants its thinking back as ``reasoning_content`` (see deepseek_replay), and
            # a gateway of the OpenAI format can take it when the user asks for that
            # (``Model.replay_reasoning``). The chat model decides whether this request sends it.
            replays = provider == "deepseek" or (
                provider == "openai"
                and model is not None
                and (model.replay_reasoning or gate is not None)
            )
            extra: dict[str, Any] = {}
            if replays and model is not None:
                thinking = replayed_thinking(msg, model, gate)
                if isinstance(thinking, list):
                    extra[REASONING_DETAILS] = thinking
                elif thinking:
                    extra[REASONING_CONTENT] = thinking
            elif replays:
                kept = reasoning_text(msg.content)
                extra = {REASONING_CONTENT: kept} if kept else {}
            if tool_calls:
                ai = AIMessage(content=content, tool_calls=tool_calls, additional_kwargs=extra)
            else:
                ai = AIMessage(content=content, additional_kwargs=extra)
            out.append(ai)
        elif isinstance(msg, ToolResultMessage):
            text = " ".join(b["text"] for b in msg.content if is_text_content(b))
            image_blocks = [b for b in msg.content if is_image_content(b)]

            if image_blocks and not supports_images:
                suffix = "[image content removed]"
                out.append(
                    ToolMessage(
                        content=f"{text} {suffix}".strip(),
                        tool_call_id=msg.toolCallId,
                        name=msg.toolName,
                    )
                )
            elif image_blocks and is_anthropic:
                # Anthropic tool_result accepts content blocks natively.
                blocks: list = []
                if text:
                    blocks.append({"type": "text", "text": text})
                blocks.extend(_image_block_to_lc(b) for b in image_blocks)
                if add_cache and blocks:
                    blocks[-1] = {**blocks[-1], "cache_control": {"type": "ephemeral"}}
                out.append(
                    ToolMessage(
                        content=blocks,
                        tool_call_id=msg.toolCallId,
                        name=msg.toolName,
                    )
                )
            elif image_blocks:
                # Other providers reject non-string tool message content; send
                # the image as a follow-up user message referencing the call.
                out.append(
                    ToolMessage(
                        content=text or "(image output attached below)",
                        tool_call_id=msg.toolCallId,
                        name=msg.toolName,
                    )
                )
                parts: list = [
                    {
                        "type": "text",
                        "text": f"Image output of tool call {msg.toolCallId} ({msg.toolName}):",
                    }
                ]
                parts.extend(_image_block_to_lc(b) for b in image_blocks)
                pending_image_messages.append(HumanMessage(content=parts))
            elif is_anthropic and add_cache:
                out.append(
                    ToolMessage(
                        content=[
                            {
                                "type": "text",
                                "text": text or "(empty)",
                                "cache_control": {"type": "ephemeral"},
                            }
                        ],
                        tool_call_id=msg.toolCallId,
                        name=msg.toolName,
                    )
                )
            else:
                out.append(
                    ToolMessage(
                        content=text or "(empty)",
                        tool_call_id=msg.toolCallId,
                        name=msg.toolName,
                    )
                )
    flush_pending_images()
    return out


@functools.lru_cache(maxsize=512)
def _model_json_schema(params: type[BaseModel]) -> dict:
    return params.model_json_schema()


def agent_tool_to_lc_schema(tool: Any) -> dict | None:
    """Build JSON schema dict for bind_tools from AgentTool.parameters.

    The schema of a pydantic class is made once per class (pydantic takes about 0.25 ms for
    each tool, and the adapter asks for every tool on every LLM call). Each call gets its own
    copy, so a caller that changes the dict does not change the next request's.
    """
    params = tool.parameters
    if isinstance(params, type) and issubclass(params, BaseModel):
        return copy.deepcopy(_model_json_schema(params))
    if isinstance(params, dict):
        return params
    return None
