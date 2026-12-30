"""The state of one turn, built from the agent's ``session/update`` notifications."""

from __future__ import annotations

import time
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

from .text import without_iui

STATUSES = ("thinking", "running", "waiting", "done", "cancelled", "error")


@dataclass
class ToolLine:
    tool_call_id: str
    title: str
    kind: str
    status: str
    raw_input: Any
    started: float
    ended: float | None = None
    # The tool's own name (``bash``, ``edit``) from ``_meta["pi/toolName"]`` (X12), when the
    # agent sends it. The title has the command in it; this does not.
    name: str = ""


def _text_of(content: Any) -> str:
    if getattr(content, "type", None) == "text":
        return getattr(content, "text", "") or ""
    return ""


def _add_part(parts: list[str], text: str) -> None:
    """Add *text* as a new paragraph: the model wrote it after a tool call or a steered message."""
    end = "".join(parts[-2:])[-2:]
    if end:
        parts.append("\n" * (2 - (len(end) - len(end.rstrip("\n")))))
    parts.append(text)


def _tool_name(update: Any) -> str:
    meta = getattr(update, "field_meta", None) or {}
    name = meta.get("pi/toolName") if isinstance(meta, dict) else None
    return name if isinstance(name, str) else ""


class TurnView:
    def __init__(self, clock: Callable[[], float] = time.monotonic) -> None:
        self._clock = clock
        self.status = "thinking"
        self.text_parts: list[str] = []
        self.thought_parts: list[str] = []
        # The next text (thought) starts a new paragraph.
        self._new_text = False
        self._new_thought = False
        self.tools: dict[str, ToolLine] = {}
        self.used: int | None = None
        self.size: int | None = None
        self.stop_reason: str | None = None
        self.error: str | None = None
        self.error_plain = False
        # Turns that another process took on this session since this one last wrote (X11).
        self.synced = 0
        # The turn was started by another client of the daemon (desktop, zypi), not by the chat.
        self.elsewhere = False

    @property
    def text(self) -> str:
        return without_iui("".join(self.text_parts))

    @property
    def thought(self) -> str:
        return "".join(self.thought_parts)

    @property
    def finished(self) -> bool:
        return self.status in ("done", "cancelled", "error")

    def apply(self, update: Any) -> bool:
        """Take one update in. ``True`` when something the card shows changed."""
        kind = getattr(update, "session_update", None)
        if kind == "agent_message_chunk":
            text = _text_of(update.content)
            if text:
                if self._new_text:
                    self._new_text = False
                    _add_part(self.text_parts, text)
                else:
                    self.text_parts.append(text)
                if self.status == "thinking":
                    self.status = "running"
                return True
        elif kind == "agent_thought_chunk":
            text = _text_of(update.content)
            if text:
                if self._new_thought:
                    self._new_thought = False
                    _add_part(self.thought_parts, text)
                else:
                    self.thought_parts.append(text)
                return True
        elif kind == "tool_call":
            if update.tool_call_id not in self.tools:
                self.end_part()
            self.tools[update.tool_call_id] = ToolLine(
                tool_call_id=update.tool_call_id,
                title=update.title or update.kind or "tool",
                kind=update.kind or "other",
                status=update.status or "pending",
                raw_input=update.raw_input,
                started=self._clock(),
                name=_tool_name(update),
            )
            if self.status == "thinking":
                self.status = "running"
            return True
        elif kind == "tool_call_update":
            line = self.tools.get(update.tool_call_id)
            if line is None:
                line = ToolLine(
                    tool_call_id=update.tool_call_id,
                    title=update.title or "tool",
                    kind=update.kind or "other",
                    status=update.status or "pending",
                    raw_input=update.raw_input,
                    started=self._clock(),
                    name=_tool_name(update),
                )
                self.tools[update.tool_call_id] = line
            if update.title:
                line.title = update.title
            if update.raw_input is not None:
                line.raw_input = update.raw_input
            if update.status:
                line.status = update.status
                if update.status in ("completed", "failed"):
                    line.ended = self._clock()
            return True
        elif kind == "usage_update":
            self.used = getattr(update, "used", None)
            self.size = getattr(update, "size", None)
            return True
        return False

    def end_part(self) -> None:
        """A tool call or a steered message came: what the model writes next is a new paragraph."""
        self._new_text = self._new_thought = True

    def replace_text(self, text: str) -> None:
        """The answer so far, whole (from a daemon snapshot, after deltas were missed)."""
        self.text_parts = [text]
        if self.status == "thinking":
            self.status = "running"

    def raw_input_of(self, tool_call_id: str) -> Any:
        line = self.tools.get(tool_call_id)
        return line.raw_input if line else None

    def waiting(self) -> None:
        if not self.finished:
            self.status = "waiting"

    def resumed(self) -> None:
        if self.status == "waiting":
            self.status = "running"

    def finish(self, stop_reason: str | None) -> None:
        self.stop_reason = stop_reason
        self.status = "cancelled" if stop_reason == "cancelled" else "done"

    def fail(self, error: str, *, plain: bool = False) -> None:
        """The turn ended with *error*. ``plain``: the text says it all (no "the agent failed")."""
        self.error = error
        self.error_plain = plain
        self.status = "error"
