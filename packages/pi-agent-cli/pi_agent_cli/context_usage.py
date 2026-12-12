"""The context use that the agent tells a client: the ACP ``usage_update``.

A client can show how full the context window of the model is (the VS Code extension has a
Context row for it). ACP has one session update for this, ``usage_update``, with two numbers:
``used`` (the tokens in the context now) and ``size`` (the tokens that the window holds). This
module has the pure part: how the two numbers are found. ``agent.PiAcpAgent`` has the part that
sends them. The record is ``docs/specs/2026-11-13-agent-context-usage.md``.

Two rules decide what is never sent:

* **No window, no update.** ``size`` is the ``context_window`` that the user wrote for the model
  (``config.ModelChoice``). The core has a default of 128,000 tokens. That default is a
  placeholder, not a fact about the model, so it is never sent.
* **No provider number, no update.** ``used`` starts from the ``usage`` that the provider gave
  with an assistant message. A gateway can give none, and a failed or cancelled turn has none
  that can be trusted. Then the agent says nothing. A count that is only an estimate can be far
  from the truth (the estimate is 4 characters for 1 token, which is too low for Chinese,
  Japanese and Korean text).

One case has no provider number and still gets an update: a compaction. The count falls, and the
old number would stay on the screen until the next turn ends. After a compaction the number is an
estimate of the messages that remain (``estimated_context_tokens``). The next turn replaces it
with a number of the provider.

``cost`` is never sent: the agent has no price table.
"""

from __future__ import annotations

import json
from collections.abc import Sequence
from typing import Any

from acp.schema import Usage, UsageUpdate

from pi_agent_core.messages import AssistantMessage, ToolResultMessage
from pi_agent_harness.compaction import (
    calculate_context_tokens,
    estimate_context_tokens,
    estimate_message_tokens,
    estimate_tokens,
)
from pi_agent_harness.messages import BranchSummaryMessage, CompactionSummaryMessage
from pi_agent_harness.session.session import build_session_context
from pi_agent_harness.types import CompactionEntry, SessionTreeEntry

# A turn that ended with one of these has no usage that can be trusted (the harness ignores
# such a message when it counts the context for compaction, too).
_NO_NUMBER = ("error", "aborted")


def usage_update(used: int, size: int) -> UsageUpdate:
    """The ACP ``usage_update`` for ``used`` tokens in a window of ``size`` tokens.

    ``used`` can be more than ``size``: the user wrote a window that is too small, or the
    context is over the limit. The number is sent as it is.
    """
    return UsageUpdate(session_update="usage_update", used=used, size=size)


def prompt_usage(messages: Sequence[object]) -> Usage | None:
    """The tokens that one prompt used: the ACP ``PromptResponse.usage``, or ``None``.

    ``messages`` are the assistant messages of the prompt's run, one for each model call. A
    prompt can make many calls (one for each round of tool calls), and each call is paid for:
    the numbers are the sum over the calls. Only the numbers of the provider are used; a call
    with none adds nothing, and a prompt with no numbers at all has no usage. (The usage of
    one message is the per-field maximum of what its stream reported: invariant 6.)

    ``input`` includes the cached tokens, as LangChain counts it (``input_tokens``; the cache
    numbers are parts of it). So ``inputTokens`` is the whole prompt input, the cache numbers
    say how much of it was cached, and the total is input plus output.
    """
    totals = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0}
    for message in messages:
        if not isinstance(message, AssistantMessage):
            continue
        usage = message.usage
        totals["input"] += usage.input
        totals["output"] += usage.output
        totals["cacheRead"] += usage.cacheRead
        totals["cacheWrite"] += usage.cacheWrite
        totals["reasoning"] += usage.reasoningTokens
    if totals["input"] <= 0 and totals["output"] <= 0:
        return None
    return Usage(
        input_tokens=totals["input"],
        output_tokens=totals["output"],
        total_tokens=totals["input"] + totals["output"],
        cached_read_tokens=totals["cacheRead"] or None,
        cached_write_tokens=totals["cacheWrite"] or None,
        thought_tokens=totals["reasoning"] or None,
    )


def _provider_tokens(message: object) -> int:
    """The tokens that a provider reported with an assistant message, or 0 when there are none."""
    if not isinstance(message, AssistantMessage) or message.stopReason in _NO_NUMBER:
        return 0
    return calculate_context_tokens(message.usage)


def turn_context_tokens(message: object, tool_results: Sequence[Any] = ()) -> int | None:
    """The tokens in the context at the end of one turn, or ``None`` when there is no number.

    ``message`` is the assistant message of the turn. The provider counted everything that it
    was sent, and the answer too. The tool results of the turn are not in that count yet: the
    next request carries them. They are added as an estimate.
    """
    reported = _provider_tokens(message)
    if reported <= 0:
        return None
    return reported + sum(estimate_message_tokens(result) for result in tool_results)


def estimated_context_tokens(messages: Sequence[Any]) -> int:
    """An estimate of the tokens in ``messages``, with no number of a provider.

    It is for the context after a compaction. The kept messages still carry the usage of the
    time before the compaction, and that usage counts a context that no longer exists.
    """
    return sum(estimate_message_tokens(message) for message in messages)


def stored_context_tokens(entries: Sequence[SessionTreeEntry]) -> int | None:
    """The tokens in the context of a saved session, or ``None`` when there is no number.

    ``entries`` are the entries of the branch, from the root to the leaf. This is for
    ``session/load`` and ``session/resume``.

    The number of a provider is true for the context that existed when the provider gave it. A
    compaction ends that context. So a number counts only when an assistant message that carries
    one comes after the last compaction. When there is none, there is nothing to say yet, and
    the next turn gives the number.
    """
    entries = list(entries)
    start = 0
    for index, entry in enumerate(entries):
        if isinstance(entry, CompactionEntry):
            start = index + 1
    after_last_compaction = build_session_context(entries[start:]).messages
    if not any(_provider_tokens(message) > 0 for message in after_last_compaction):
        return None
    return estimate_context_tokens(build_session_context(entries).messages)


# ── The context breakdown: ``pi/session/context`` (ACP extension register X13) ──────────────
#
# What a client shows when the user opens the context number: how many tokens each part of the
# context takes. Every number here is an estimate (4 characters for 1 token, the estimate that
# compaction uses), because no provider counts the parts of a request. The record is
# ``docs/specs/2026-12-12-context-breakdown.md``. ``crates/zycode-acp/src/context_usage.rs`` has
# the same code for pi-rust: keep the two the same.

CONTEXT_BREAKDOWN_METHOD = "pi/session/context"
ESTIMATOR = "chars/4"

#: The parts, in the order a client shows them. The first four are the stable prefix of each
#: request: the part that a provider's prompt cache can reuse while they do not change.
CONTEXT_PARTS = (
    "system_prompt",
    "context_files",
    "skills",
    "tool_definitions",
    "user_messages",
    "assistant_text",
    "reasoning",
    "tool_calls",
    "tool_results",
    "summaries",
)
PREFIX_PARTS = CONTEXT_PARTS[:4]
#: The parts that also give a count (files, skills, tools, messages, calls, results, summaries).
_COUNTED = frozenset(
    {
        "context_files",
        "skills",
        "tool_definitions",
        "user_messages",
        "tool_calls",
        "tool_results",
        "summaries",
    }
)

_PROJECT_CONTEXT = ("<project_context>", "</project_context>")
_SKILLS = ("<available_skills>", "</available_skills>")
#: The lines that ``format_skills_for_system_prompt`` writes before ``<available_skills>``.
_SKILLS_PREAMBLE = "The following skills provide specialized instructions for specific tasks."


def _cut_section(text: str, start: str, end: str, preamble: str | None = None) -> tuple[str, str]:
    """Take the first ``start`` … ``end`` section out of ``text``: ``(section, rest)``.

    A ``preamble`` that comes before ``start`` belongs to the section. With no complete
    section, the section is empty and ``text`` stays as it is.
    """
    begin = text.find(start)
    if begin < 0:
        return "", text
    finish = text.find(end, begin)
    if finish < 0:
        return "", text
    finish += len(end)
    if preamble is not None:
        lead = text.rfind(preamble, 0, begin)
        if lead >= 0:
            begin = lead
    return text[begin:finish], text[:begin] + text[finish:]


def split_system_prompt(system_prompt: str) -> dict[str, tuple[str, int]]:
    """The system prompt in three parts: ``{part: (text, count)}``.

    The agent writes the project instructions (``AGENTS.md``, ``CLAUDE.md``) in one
    ``<project_context>`` block and the skills in one ``<available_skills>`` block. The rest is
    the system prompt itself. A prompt with no such block (a custom prompt) is all
    ``system_prompt``.
    """
    files, rest = _cut_section(system_prompt, *_PROJECT_CONTEXT)
    skills, rest = _cut_section(rest, *_SKILLS, preamble=_SKILLS_PREAMBLE)
    return {
        "system_prompt": (rest, 0),
        "context_files": (files, files.count("<project_instructions ")),
        "skills": (skills, skills.count("<skill>")),
    }


def tool_definition_tokens(tool: Any) -> int:
    """The estimate of one tool definition: its name, its description and its JSON schema."""
    # Imported here: the module loads LangChain, and the agent defers it until a model call
    # (test_startup_imports.py).
    from pi_agent_core.adapters.langchain_convert import agent_tool_to_lc_schema

    schema = agent_tool_to_lc_schema(tool)
    return (
        estimate_tokens(str(getattr(tool, "name", "")))
        + estimate_tokens(str(getattr(tool, "description", "")))
        + estimate_tokens(json.dumps(schema, sort_keys=True) if schema else "")
    )


def _assistant_parts(message: AssistantMessage) -> tuple[int, int, int, int]:
    """``(text, reasoning, tool_calls, calls)`` tokens of an assistant message."""
    text = reasoning = calls_tokens = calls = 0
    for block in message.content:
        kind = block.get("type")
        if kind == "text":
            text += estimate_tokens(str(block.get("text", "")))
        elif kind == "thinking":
            reasoning += estimate_tokens(str(block.get("thinking", "")))
        elif kind == "toolCall":
            calls += 1
            calls_tokens += estimate_tokens(str(block.get("name", "")))
            calls_tokens += estimate_tokens(json.dumps(block.get("arguments", {}), sort_keys=True))
    return text, reasoning, calls_tokens, calls


def context_breakdown(
    system_prompt: str, tools: Sequence[Any], messages: Sequence[Any]
) -> dict[str, tuple[int, int]]:
    """The tokens of each part of one request: ``{part: (tokens, count)}``, in ``CONTEXT_PARTS``.

    ``system_prompt``, ``tools`` and ``messages`` are what the next model call carries
    (``AgentHarness.snapshot_request_context``). A user message, a ``!`` command and a message of
    an extension are ``user_messages``. ``reasoning`` is the thinking that the session keeps; a
    provider that does not take it back gets less. This is a pure function, so a benchmark can
    run it on a saved session too (plan ``2026-12-12-inference-observability-plan.md``, 4.5).
    """
    out = {part: [0, 0] for part in CONTEXT_PARTS}
    for part, (text, count) in split_system_prompt(system_prompt).items():
        out[part] = [estimate_tokens(text), count]
    for tool in tools:
        out["tool_definitions"][0] += tool_definition_tokens(tool)
        out["tool_definitions"][1] += 1
    for message in messages:
        if isinstance(message, AssistantMessage):
            text, reasoning, calls_tokens, calls = _assistant_parts(message)
            out["assistant_text"][0] += text
            out["reasoning"][0] += reasoning
            out["tool_calls"][0] += calls_tokens
            out["tool_calls"][1] += calls
            continue
        if isinstance(message, ToolResultMessage):
            part = "tool_results"
        elif isinstance(message, BranchSummaryMessage | CompactionSummaryMessage):
            part = "summaries"
        else:
            part = "user_messages"
        out[part][0] += estimate_message_tokens(message)
        out[part][1] += 1
    return {part: (tokens, count) for part, (tokens, count) in out.items()}


def context_breakdown_result(
    session_id: str,
    parts: dict[str, tuple[int, int]],
    *,
    used: int | None,
    size: int | None,
) -> dict[str, Any]:
    """The result of ``pi/session/context``.

    ``used`` is the last count that the agent sent in ``usage_update`` (from the provider), and
    ``size`` the window that the user wrote. Each is left out when the agent has none.
    ``estimatedTokens`` is the sum of the parts, ``prefixTokens`` the sum of ``PREFIX_PARTS``.
    """
    rows: list[dict[str, Any]] = []
    for part in CONTEXT_PARTS:
        tokens, count = parts.get(part, (0, 0))
        row: dict[str, Any] = {"kind": part, "tokens": tokens}
        if part in _COUNTED:
            row["count"] = count
        rows.append(row)
    result: dict[str, Any] = {
        "sessionId": session_id,
        "estimator": ESTIMATOR,
        "parts": rows,
        "estimatedTokens": sum(row["tokens"] for row in rows),
        "prefixTokens": sum(parts.get(part, (0, 0))[0] for part in PREFIX_PARTS),
    }
    if used is not None:
        result["used"] = used
    if size is not None:
        result["size"] = size
    return result
