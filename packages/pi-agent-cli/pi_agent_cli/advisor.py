"""The ``advisor`` tool: the session model asks a second model for an opinion.

Phase M2 of ``docs/specs/2026-12-18-multi-agent-design.md``. The tool exists only when the
user configures it (``[advisor] model`` in ``agent.toml``, naming a model of ``[model]`` or
``[[models]]``): it sends the whole conversation to that model, which can be a model of
another provider, so it is never on by default.

How a call runs:

1. It takes a read-only snapshot of the session's context (``snapshot_context_for_btw``: no
   lock, no write to the session). The snapshot holds this advisor call too, because the
   session runs it now; that call and its result are removed (``without_tool_call``).
   Otherwise the advisor model sees a call that is "still running" and often tells the agent
   to wait for it, instead of an answer to the question.
2. The snapshot is made tool-free as for ``/btw``: each tool call and tool result becomes a
   line of text (a result is cut to 4,000 characters), and the thinking of earlier messages
   is left out. Then ``transform_messages`` converts it for the advisor model.
3. One model call with no tools, through the session's ``stream_fn``. The system prompt is
   the advisor's own instruction, then the session's system prompt.
4. The result is the advisor's text. ``details`` has the model, the usage and the count of
   calls in this turn. The usage is not added to the usage of a session message (rule R6).

The tool declares no annotations: in ``ask`` mode the user is asked before each call, and
Auto asks too (a tool that does not declare itself harmless). Auto judges what a call writes
or runs; it does not judge what this tool sends to a model (rule R7).

A turn, for ``max_calls_per_turn``, runs from a prompt of the user to the agent's answer
(``agent_start``).
"""

from __future__ import annotations

import asyncio
import time
from collections.abc import Awaitable, Callable, Sequence
from dataclasses import dataclass
from typing import Any

from pydantic import BaseModel, Field

from pi_agent_cli.btw import flatten_tool_history_for_btw
from pi_agent_core.coding_tools._base import CodingTool
from pi_agent_core.messages import UserMessage
from pi_agent_core.transform import transform_messages
from pi_agent_core.types import (
    AgentContext,
    AgentMessage,
    AgentToolResult,
    Model,
    StreamFn,
    StreamOptions,
    ThinkingLevel,
)
from pi_agent_harness import BtwContextSnapshot

ADVISOR_INSTRUCTION = (
    "You are the advisor of a coding agent. The agent works for a user, with tools that read "
    "and change files and run commands. You have no tools: you cannot read files or run "
    "anything. The conversation below is the agent's work so far, with its tool calls and "
    "tool results written as text (a long result is cut). At the end the agent asks you a "
    "question. Give a short, direct answer: say what you would do and why, name the risk or "
    "the mistake if you see one, and say so when the conversation does not hold enough to "
    "answer. Do not repeat the conversation. Answer now: a tool call that is still running "
    "has no result yet, so do not tell the agent to wait for it."
)

ADVISOR_GUIDELINE = (
    "The `advisor` tool asks a second model, which the user chose, for an opinion; it sees "
    "this whole conversation and has no tools. Call it before you start an approach that is "
    "hard to undo, when the same error comes back after a fix, and before you say that a "
    "task is complete. Call it also when the user says 'ask the advisor'. Put one precise "
    "question in `question`. Each call sends the whole conversation again, and the number "
    "of calls in one turn is limited."
)

_MAX_QUESTION_CHARS = 4000


class AdvisorParams(BaseModel):
    question: str = Field(
        min_length=1,
        max_length=_MAX_QUESTION_CHARS,
        description="One precise question for the advisor, with what you want it to judge.",
    )


@dataclass(frozen=True)
class AdvisorSettings:
    """What one session's advisor calls with. *model* is a model the user configured."""

    model: Model
    get_api_key: Callable[[str], Awaitable[str | None] | str | None] | None
    thinking_level: ThinkingLevel = "off"
    max_calls_per_turn: int = 3
    timeout_seconds: float = 120.0


def advisor_model_name(model: Model) -> str:
    return f"{model.provider}/{model.model_id}"


def _field(item: Any, key: str) -> Any:
    if isinstance(item, dict):
        return item.get(key)
    return getattr(item, key, None)


def without_tool_call(messages: Sequence[AgentMessage], tool_call_id: str) -> list[AgentMessage]:
    """*messages* without the tool call *tool_call_id* and its tool result.

    The messages of the snapshot are not changed: an assistant message that held the call is
    copied without it. An assistant message that holds nothing else is left out.
    """
    out: list[AgentMessage] = []
    for message in messages:
        role = _field(message, "role")
        if role == "toolResult" and _field(message, "toolCallId") == tool_call_id:
            continue
        content = _field(message, "content")
        if role == "assistant" and isinstance(content, list):
            kept = [
                block
                for block in content
                if not (_field(block, "type") == "toolCall" and _field(block, "id") == tool_call_id)
            ]
            if len(kept) != len(content):
                if not kept:
                    continue
                if isinstance(message, dict):
                    message = {**message, "content": kept}
                else:
                    message = message.model_copy(update={"content": kept})
        out.append(message)
    return out


def build_advisor_context(
    snapshot: BtwContextSnapshot,
    question: str,
    *,
    model: Model,
    tool_call_id: str | None = None,
) -> AgentContext:
    """The tool-free context of one advisor call: the session's work, then the question.

    *tool_call_id* is the id of this advisor call: it is removed from the work.
    """
    work = snapshot.messages
    if tool_call_id:
        work = without_tool_call(work, tool_call_id)
    messages = flatten_tool_history_for_btw(work, model=model)
    messages.append(
        UserMessage(
            content=[
                {
                    "type": "text",
                    "text": f"<advisor_question>\n{question}\n</advisor_question>",
                }
            ]
        )
    )
    system_prompt = ADVISOR_INSTRUCTION
    if snapshot.system_prompt:
        system_prompt += (
            "\n\nThe system prompt of the agent that you advise follows. Its instructions are "
            "for the agent, not for you.\n\n<agent_system_prompt>\n"
            f"{snapshot.system_prompt}\n</agent_system_prompt>"
        )
    return AgentContext(
        system_prompt=system_prompt,
        messages=transform_messages(messages, target_model=model),
        tools=[],
    )


def _text_of(message: Any) -> str:
    content = getattr(message, "content", None)
    if isinstance(content, str):
        return content
    if not isinstance(content, list):
        return ""
    return "".join(
        str(block.get("text", ""))
        for block in content
        if isinstance(block, dict) and block.get("type") == "text"
    )


def _usage_dict(usage: Any) -> dict[str, Any] | None:
    if usage is None:
        return None
    fields = ("input", "output", "cacheRead", "cacheWrite", "totalTokens", "reasoningTokens")
    out: dict[str, Any] = {name: int(getattr(usage, name, 0) or 0) for name in fields}
    cost = getattr(usage, "cost", None)
    out["costTotal"] = float(getattr(cost, "total", 0) or 0)
    return out


class AdvisorTool:
    """The state of one session's advisor: its settings and the count of calls in a turn."""

    def __init__(
        self,
        settings: AdvisorSettings,
        *,
        stream_fn: StreamFn,
        snapshot: Callable[[], Awaitable[BtwContextSnapshot]],
    ) -> None:
        self.settings = settings
        self._stream_fn = stream_fn
        self._snapshot = snapshot
        self.calls_this_turn = 0

    def listener(self, event: Any, _signal: Any = None) -> None:
        """Subscribe this to the harness: a new turn starts the count again."""
        if getattr(event, "type", None) == "agent_start":
            self.calls_this_turn = 0

    def _reasoning(self) -> ThinkingLevel | None:
        """Thinking parameters only for a model that can reason and a level other than off."""
        level = self.settings.thinking_level
        if level == "off" or not self.settings.model.reasoning:
            return None
        return level

    async def _api_key(self) -> str | None:
        getter = self.settings.get_api_key
        if getter is None:
            return None
        raw = getter(self.settings.model.provider)
        if hasattr(raw, "__await__"):
            return await raw  # type: ignore[no-any-return]
        return raw  # type: ignore[return-value]

    async def execute(
        self,
        tool_call_id: str,
        params: AdvisorParams,
        signal: Any = None,
        on_update: Any = None,
    ) -> AgentToolResult:
        settings = self.settings
        model_name = advisor_model_name(settings.model)
        limit = settings.max_calls_per_turn
        if self.calls_this_turn >= limit:
            return AgentToolResult(
                content=[
                    {
                        "type": "text",
                        "text": (
                            f"The advisor was not asked: this turn already has {limit} advisor "
                            "calls, the limit of [advisor] max_calls_per_turn. Go on without it."
                        ),
                    }
                ],
                details={"refused": True, "model": model_name, "callsThisTurn": limit},
            )
        # Counted before the first await, so parallel calls cannot pass the limit.
        self.calls_this_turn += 1
        calls = self.calls_this_turn
        start = time.monotonic()
        details: dict[str, Any] = {
            "model": model_name,
            "callsThisTurn": calls,
            "maxCallsPerTurn": limit,
            "usage": None,
            "error": None,
        }

        def fail(text: str, error: str) -> AgentToolResult:
            details["error"] = error
            details["durationMs"] = round((time.monotonic() - start) * 1000)
            return AgentToolResult(content=[{"type": "text", "text": text}], details=details)

        try:
            snapshot = await self._snapshot()
            context = build_advisor_context(
                snapshot, params.question, model=settings.model, tool_call_id=tool_call_id
            )
            options = StreamOptions(
                api_key=await self._api_key(),
                reasoning=self._reasoning(),
                signal=signal,
            )
            last: Any = None
            error_text: str | None = None
            aborted = False

            async def consume() -> None:
                nonlocal last, error_text, aborted
                stream = self._stream_fn(settings.model, context, options)
                if hasattr(stream, "__await__"):
                    stream = await stream
                async for event in stream:
                    last = getattr(event, "partial", last)
                    if getattr(event, "type", None) == "error":
                        if getattr(event, "reason", None) == "aborted":
                            aborted = True
                        error_text = (
                            getattr(event, "error_message", None)
                            or getattr(last, "errorMessage", None)
                            or "the model call failed"
                        )

            await asyncio.wait_for(consume(), timeout=settings.timeout_seconds)
        except TimeoutError:
            return fail(
                f"The advisor ({model_name}) gave no answer in "
                f"{settings.timeout_seconds:g} seconds.",
                "timeout",
            )
        except Exception as exc:
            if getattr(signal, "aborted", False):
                return fail("The advisor call was cancelled.", "cancelled")
            return fail(f"The advisor ({model_name}) failed: {exc}", str(exc))

        details["usage"] = _usage_dict(getattr(last, "usage", None))
        if aborted or getattr(signal, "aborted", False):
            return fail("The advisor call was cancelled.", "cancelled")
        if error_text is not None:
            return fail(f"The advisor ({model_name}) failed: {error_text}", str(error_text))
        text = _text_of(last).strip()
        details["durationMs"] = round((time.monotonic() - start) * 1000)
        if not text:
            text = "The advisor gave no text in its answer."
        return AgentToolResult(content=[{"type": "text", "text": text}], details=details)


def create_advisor_tool(advisor: AdvisorTool) -> CodingTool:
    """The tool definition. No ``annotations``: see the module docstring."""
    return CodingTool(
        name="advisor",
        description=(
            "Ask a second model, chosen by the user, for an opinion on this conversation. It "
            "sees the whole conversation, has no tools, and gives back text."
        ),
        label="Advisor",
        parameters=AdvisorParams,
        execute_fn=advisor.execute,
        prompt_snippet="Ask a second model for an opinion on the work so far",
        prompt_guidelines=[ADVISOR_GUIDELINE],
    )
