"""A record of what one run does, built from the events of the harness.

The record has the answer of the model, the tool calls, the tokens and the times. The tool calls
are also what ``references.find_contact`` reads, to tell whether the agent went looking for a
hidden picture.
"""

from __future__ import annotations

import json
import time
from collections.abc import Callable, Iterator
from dataclasses import dataclass, field
from typing import Any

# The text of a tool call or a tool result is kept up to this size. The contact check needs
# names and paths, which are in the first part of a call, and a result can be a whole file.
MAX_KEPT = 400_000


def text_of(value: Any) -> str:
    """The text in a message, a content list, a tool result, or a plain value."""
    if value is None:
        return ""
    if isinstance(value, str):
        return value
    if isinstance(value, dict):
        if value.get("type") in ("image", "thinking", "toolCall"):
            return ""
        if "text" in value:
            return str(value["text"])
        return text_of(value.get("content"))
    if isinstance(value, list | tuple):
        return "".join(text_of(item) for item in value)
    content = getattr(value, "content", None)
    if content is not None:
        return text_of(content)
    return str(value)


def thinking_size(value: Any) -> int:
    """The number of characters of thinking in a message (zero when it has none)."""
    content = value.get("content") if isinstance(value, dict) else getattr(value, "content", None)
    if not isinstance(content, list | tuple):
        return 0
    return sum(
        len(str(block.get("thinking") or ""))
        for block in content
        if isinstance(block, dict) and block.get("type") == "thinking"
    )


def _arguments(value: Any) -> str:
    if isinstance(value, str):
        return value
    try:
        return json.dumps(value, ensure_ascii=False, default=str)
    except (TypeError, ValueError):
        return str(value)


@dataclass
class ToolTrace:
    name: str
    arguments: str
    result: str = ""
    is_error: bool = False
    done: bool = False


@dataclass
class UsageTotals:
    input: int = 0
    output: int = 0
    cache_read: int = 0
    reasoning: int = 0
    cost: float = 0.0
    requests: int = 0

    def add(self, usage: Any) -> None:
        self.requests += 1
        self.input += int(getattr(usage, "input", 0) or 0)
        self.output += int(getattr(usage, "output", 0) or 0)
        self.cache_read += int(getattr(usage, "cacheRead", 0) or 0)
        self.reasoning += int(getattr(usage, "reasoningTokens", 0) or 0)
        self.cost += float(getattr(getattr(usage, "cost", None), "total", 0) or 0)

    def to_dict(self) -> dict[str, float | int]:
        return {
            "requests": self.requests,
            "input_tokens": self.input,
            "output_tokens": self.output,
            "cache_read_tokens": self.cache_read,
            "reasoning_tokens": self.reasoning,
            "cost": round(self.cost, 6),
        }


@dataclass
class Trace:
    """Subscribe ``listener`` to the harness before the prompt."""

    clock: Callable[[], float] = time.monotonic
    progress: Callable[[str], None] | None = None
    progress_every: float = 15.0
    started: float | None = None
    first_token: float | None = None
    ended: float | None = None
    messages: list[Any] = field(default_factory=list)  # the finished assistant messages
    tools: list[ToolTrace] = field(default_factory=list)
    usage: UsageTotals = field(default_factory=UsageTotals)
    _open: dict[str, ToolTrace] = field(default_factory=dict, init=False, repr=False)
    _writing: Any = field(default=None, init=False, repr=False)  # the message being written
    _last_progress: float = field(default=0.0, init=False, repr=False)

    def start(self) -> None:
        self.started = self.clock()
        self._last_progress = self.started

    def finish(self) -> None:
        self.ended = self.clock()

    @property
    def seconds(self) -> float:
        if self.started is None:
            return 0.0
        return (self.ended if self.ended is not None else self.clock()) - self.started

    @property
    def first_token_seconds(self) -> float | None:
        if self.started is None or self.first_token is None:
            return None
        return self.first_token - self.started

    @property
    def partial(self) -> str:
        """The text of the assistant message that was being written (empty when none was)."""
        return text_of(self._writing)

    @property
    def partial_thinking(self) -> int:
        """The characters of thinking in the message that was being written."""
        return thinking_size(self._writing)

    def listener(self, event: Any, signal: Any = None) -> None:
        kind = getattr(event, "type", None)
        if kind == "message_update":
            self._update(event)
        elif kind == "message_end":
            message = getattr(event, "message", None)
            if getattr(message, "role", None) == "assistant":
                self.messages.append(message)
                self.usage.add(getattr(message, "usage", None))
                self._writing = None
        elif kind == "tool_execution_start":
            trace = ToolTrace(
                str(getattr(event, "tool_name", "")),
                _arguments(getattr(event, "args", None))[:MAX_KEPT],
            )
            self.tools.append(trace)
            self._open[str(getattr(event, "tool_call_id", ""))] = trace
        elif kind == "tool_execution_end":
            trace = self._open.pop(str(getattr(event, "tool_call_id", "")), None)
            if trace is None:
                trace = ToolTrace(str(getattr(event, "tool_name", "")), "")
                self.tools.append(trace)
            trace.result = text_of(getattr(event, "result", None))[:MAX_KEPT]
            trace.is_error = bool(getattr(event, "is_error", False))
            trace.done = True

    def _update(self, event: Any) -> None:
        now = self.clock()
        delta = getattr(event, "assistant_message_event", None)
        if self.first_token is None and getattr(delta, "type", "") in (
            "text_delta",
            "thinking_delta",
        ):
            self.first_token = now
        self._writing = getattr(event, "message", None)
        if self.progress is not None and now - self._last_progress >= self.progress_every:
            self._last_progress = now
            start = self.started if self.started is not None else now
            line = f"{now - start:.0f} s, {len(self.partial):,} characters of text"
            thinking = self.partial_thinking
            if thinking:
                # A model can think for minutes before the first text. Without this, the line says
                # "0 characters" and the run looks dead.
                line += f", {thinking:,} of thinking"
            self.progress(f"{line} so far")

    def texts(self) -> Iterator[tuple[str, str]]:
        """The text of each tool call and result, with a place name (for the contact check)."""
        for number, tool in enumerate(self.tools, 1):
            yield f"tool call {number} ({tool.name}), arguments", tool.arguments
            if tool.result:
                yield f"tool call {number} ({tool.name}), result", tool.result
