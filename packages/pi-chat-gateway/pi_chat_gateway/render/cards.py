"""Platform-neutral cards: what a turn, an approval or a notice looks like.

An adapter turns a ``Card`` into its platform's format (Feishu: card JSON 2.0). Every string
that came from the agent is passed through ``sanitize`` here, so no adapter can forget it.
"""

from __future__ import annotations

import json
from collections.abc import Iterable, Mapping
from dataclasses import dataclass, field
from typing import Any

from ..commands import BUTTON_COMMANDS
from ..texts import Texts
from .diff import diff_lines, read_edits
from .text import Redactor, guard, preview, sanitize, split_markdown, tail, utf8_len
from .view import TurnView

# Feishu refuses a card above 30 KB. Leave room for the JSON around the text.
DEFAULT_CARD_BYTES = 20_000
MAX_TOOL_LINES = 8

COLORS = {
    "thinking": "blue",
    "running": "blue",
    "waiting": "orange",
    "done": "green",
    "cancelled": "grey",
    "error": "red",
}
TOOL_ICONS = {"pending": "⏳", "in_progress": "🔧", "completed": "✅", "failed": "❌"}


@dataclass(frozen=True)
class Button:
    label: str
    value: Mapping[str, str]
    style: str = "default"  # "primary" | "danger" | "default"


@dataclass(frozen=True)
class Card:
    title: str
    color: str = "blue"
    blocks: tuple[str, ...] = ()
    buttons: tuple[Button, ...] = ()
    note: str = ""
    summary: str = ""
    extra: Mapping[str, Any] = field(default_factory=dict)


def _status_label(t: Texts, status: str) -> str:
    return t(f"status_{status}")


def tool_lines(
    view: TurnView, t: Texts, redact: Redactor | None, *, names_only: bool = False
) -> str:
    """One line per tool call. ``names_only``: the tool's name, not the title, which holds the
    command, the path or the code (a group, whose approvals go to the owner's direct chat:
    design §5.2; review of PR 158, item 14)."""
    lines = list(view.tools.values())
    hidden = max(0, len(lines) - MAX_TOOL_LINES)
    out = []
    if hidden:
        out.append(t("tools_more", count=hidden))
    for line in lines[-MAX_TOOL_LINES:]:
        if names_only:
            title = line.name or line.kind or "tool"
        else:
            title = preview(redact(line.title) if redact else line.title, 120)
        icon = TOOL_ICONS.get(line.status, "🔧")
        seconds = ""
        if line.ended is not None:
            seconds = f" · {line.ended - line.started:.1f}s"
        out.append(f"{icon} {_inline_code(title)}{seconds}")
    return "\n".join(out)


def _inline_code(text: str) -> str:
    text = text.replace("`", "'")
    return f"`{text}`"


# ACP stop reasons that say more than the card's title does. ``end_turn`` (a normal end) and
# ``cancelled`` (the title says "stopped") get no words; an unknown one is not shown raw.
_STOP_TEXTS = {
    "max_tokens": "stop_max_tokens",
    "max_turn_requests": "stop_max_turn_requests",
    "refusal": "stop_refusal",
}


def _footer(view: TurnView, t: Texts) -> str:
    key = _STOP_TEXTS.get(view.stop_reason or "")
    parts = [t(key)] if key else []
    if view.used is not None and view.size:
        parts.append(t("footer_context", used=view.used, size=view.size))
    elif view.used is not None:
        parts.append(t("footer", used=view.used))
    return " · ".join(parts)


def turn_card(
    view: TurnView,
    t: Texts,
    *,
    redact: Redactor | None,
    show_thinking: bool,
    max_bytes: int = DEFAULT_CARD_BYTES,
    tool_names_only: bool = False,
) -> tuple[Card, list[Card]]:
    """The card of the turn, and, once it is over, any further cards for a long answer."""
    title = f"{t('title')} · {_status_label(t, view.status)}"
    blocks: list[str] = []
    if view.elsewhere:
        blocks.append(t("turn_elsewhere"))
    if view.synced:
        blocks.append(t("session_synced", count=view.synced))
    tools = tool_lines(view, t, redact, names_only=tool_names_only)
    if tools:
        blocks.append(tools)
    budget = max_bytes - utf8_len(tools) - 512
    if show_thinking and view.thought:
        thought_budget = max(512, budget // 4)
        thought = _live_end(view.thought, thought_budget, redact, finished=view.finished)
        quoted = "\n".join("> " + line for line in thought.split("\n"))
        blocks.append(quoted)
        budget -= utf8_len(quoted)
    overflow: list[Card] = []
    if view.text:
        if not view.finished:
            blocks.append(_live_end(view.text, max(1024, budget), redact, finished=False))
        else:
            answer = sanitize(view.text, redact)
            # A cut can fall inside inline code (a very long line): each piece is checked.
            pieces = [guard(piece) for piece in split_markdown(answer, max(1024, budget))]
            blocks.append(pieces[0])
            if len(pieces) > 1:
                blocks.append(t("answer_continued"))
                for index, piece in enumerate(pieces[1:], start=2):
                    part = t("answer_part", index=index, total=len(pieces))
                    overflow.append(
                        Card(
                            title=f"{t('title')} · {part}",
                            color=COLORS[view.status],
                            blocks=(piece,),
                        )
                    )
    if view.error:
        error = sanitize(view.error, redact)
        blocks.append(error if view.error_plain else t("agent_failed", error=error))
    note = _footer(view, t) if view.finished else ""
    card = Card(
        title=title,
        color=COLORS[view.status],
        blocks=tuple(blocks) or (t("status_thinking") + "...",),
        note=note,
        # The line of the chat list and of a push: the same rules as the body.
        summary=preview(sanitize(_held(view.text, redact, view.finished), redact), 60)
        if view.text
        else preview(title, 60),
    )
    return card, overflow


def _held(text: str, redact: Redactor | None, finished: bool) -> str:
    hold_back = getattr(redact, "hold_back", None)
    return text if finished or hold_back is None else hold_back(text)


def _live_end(text: str, max_bytes: int, redact: Redactor | None, *, finished: bool) -> str:
    """The end of *text* that a card in progress shows, safe to post.

    Redacted first (a cut inside a secret would hide it from the exact match), then cut, then
    neutralized: a cut inside a code block drops its opening fence, and what was code is prose
    from then on, so it is the cut text that must be checked (review of PR 158, 2 D)."""
    held = _held(text, redact, finished)
    redacted = redact(held) if redact is not None else held
    shown = sanitize(tail(redacted, max_bytes))
    if utf8_len(shown) > max_bytes:
        shown = guard(tail(shown, max_bytes))
    return shown


def request_text(tool_call: Any, fallback_raw_input: Any = None) -> str:
    """What a permission request asks to run, in full, as Markdown (not sanitized yet).

    The text of a request is shown as it is, with one exception: the replacements of an
    ``edit`` are shown as a diff (``render/diff.py``). The diff holds every line that changes,
    so the approver still sees all that the call does. ``write`` shows its whole text.
    """
    raw = getattr(tool_call, "raw_input", None)
    if raw is None:
        raw = fallback_raw_input
    title = getattr(tool_call, "title", None) or "tool"
    parts = [f"**{title}**"]
    if isinstance(raw, dict):
        shown: set[str] = set()
        for key, language in _SHOWN_FIELDS:
            value = raw.get(key)
            if isinstance(value, str) and value:
                parts.append(f"{key}:\n{_fenced(value, language)}")
                shown.add(key)
        edits = read_edits(raw)
        if edits is not None:
            parts.append(_edits_markdown(edits))
            shown.add("edits")
        rest = {k: v for k, v in raw.items() if k not in shown}
        if rest:
            parts.append(_fenced(json.dumps(rest, ensure_ascii=False, indent=2), "json"))
    elif raw is not None:
        parts.append(_fenced(str(raw), ""))
    return "\n\n".join(parts)


# The fields of the built-in tools, in the order a person reads them, with a language for the
# code block. Everything else of the input follows as JSON: nothing is left out.
_SHOWN_FIELDS = (
    ("command", "bash"),
    ("path", ""),
    ("code", "python"),
    ("script", "python"),
    ("name", ""),
    ("content", ""),
)


def _edits_markdown(edits: list[tuple[str, str]]) -> str:
    """The replacements of an ``edit`` as Markdown: a label with the counts of lines, then a
    diff block (a label and a block for each replacement when there are several)."""
    blocks: list[str] = []
    added = removed = 0
    for number, (old, new) in enumerate(edits, start=1):
        lines, plus, minus = diff_lines(old, new)
        added += plus
        removed += minus
        block = _fenced("\n".join(lines), "diff")
        if len(edits) > 1:
            block = f"edit {number} of {len(edits)} (+{plus} -{minus}):\n{block}"
        blocks.append(block)
    counts = f"(+{added} -{removed})"
    label = f"diff {counts}:" if len(edits) == 1 else f"diff, {len(edits)} edits {counts}:"
    return f"{label}\n" + "\n\n".join(blocks)


def _fenced(text: str, language: str) -> str:
    """A code block whose fence is longer than any run of backticks in *text*."""
    longest = max((len(run) for run in _backtick_runs(text)), default=0)
    fence = "`" * max(3, longest + 1)
    return f"{fence}{language}\n{text}\n{fence}"


def _backtick_runs(text: str) -> list[str]:
    runs: list[str] = []
    current = ""
    for ch in text:
        if ch == "`":
            current += ch
        elif current:
            runs.append(current)
            current = ""
    if current:
        runs.append(current)
    return runs


def approval_cards(
    *,
    t: Texts,
    request_md: str,
    redact: Redactor | None,
    buttons: list[Button],
    status_line: str = "",
    title_key: str = "approval_title",
    max_bytes: int = DEFAULT_CARD_BYTES,
) -> tuple[Card, list[Card]]:
    """The approval card and, when the request does not fit, cards that carry the full text.

    The text is never cut silently: if it is too long, the card says so and the rest follows.
    A closed card passes the *title_key* of its outcome, so its title no longer asks.
    """
    text = sanitize(request_md, redact)
    pieces = split_markdown(text, max_bytes - 1024)
    blocks = [pieces[0]]
    extra_cards: list[Card] = []
    if len(pieces) > 1:
        blocks.append(t("approval_full_above"))
        for index, piece in enumerate(pieces, start=1):
            extra_cards.append(
                Card(
                    title=t("approval_full_part", index=index, total=len(pieces)),
                    color="orange",
                    blocks=(piece,),
                )
            )
    if status_line:
        blocks.append(status_line)
    card = Card(
        title=f"{t('title')} · {t(title_key)}",
        color="orange" if buttons else "grey",
        blocks=tuple(blocks),
        buttons=tuple(buttons),
        summary=t(title_key),
    )
    return card, extra_cards


def notice_card(
    t: Texts, text: str, *, redact: Redactor | None = None, color: str = "grey"
) -> Card:
    body = sanitize(text, redact)
    return Card(
        title=f"{t('title')} · {t('status_notice')}",
        color=color,
        blocks=(body,),
        summary=preview(body, 60),
    )


def help_card(
    t: Texts,
    *,
    chat_id: str,
    thread_key: str,
    is_dm: bool,
    agent_commands: Iterable[str] = (),
    redact: Redactor | None = None,
) -> Card:
    """The commands as text, and a button for each one that needs no argument.

    A tap comes back as ``a="cmd"`` with the name of the command; ``Gateway._tap_command`` runs
    it as if the person had typed it. The value names the chat and the thread, so that the
    command lands where the card is. The names of the agent's commands come from the agent:
    they are sanitized like any other text of the agent.
    """
    text = t("help")
    names = " ".join("/" + name for name in agent_commands)
    if names:
        text += "\n" + t("help_agent_commands", commands=names)
    where = {"a": "cmd", "c": chat_id, "k": thread_key, "d": "1" if is_dm else "0"}
    return Card(
        title=f"{t('title')} · {t('help_title')}",
        color="blue",
        blocks=(sanitize(t("help_hint"), redact), sanitize(text, redact)),
        buttons=tuple(
            Button(label=t(f"btn_cmd_{name}"), value={**where, "n": name})
            for name in BUTTON_COMMANDS
        ),
        summary=t("help_title"),
    )
