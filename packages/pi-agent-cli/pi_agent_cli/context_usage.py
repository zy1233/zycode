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

import asyncio
import json
from collections.abc import Sequence
from dataclasses import dataclass, field
from typing import Any

from acp.schema import Usage, UsageUpdate

from pi_agent_cli.token_count import (
    COUNT_LOCAL,
    COUNT_PROVIDER,
    METHOD_ESTIMATE,
    METHOD_PROVIDER,
    METHOD_TOKENIZER,
    NOTE_NO_TOKENIZER,
    NOTE_PROVIDER_FAILED,
    NOTE_PROVIDER_UNSUPPORTED,
    AnthropicCounter,
    TokenizerStore,
    tokenizer_for_model,
)
from pi_agent_core.messages import AssistantMessage, ToolResultMessage, UserMessage
from pi_agent_harness.compaction import (
    calculate_context_tokens,
    estimate_context_tokens,
    estimate_message_tokens,
    estimate_tokens,
)
from pi_agent_harness.compaction.utils import IMAGE_TOKEN_ESTIMATE
from pi_agent_harness.messages import (
    BashExecutionMessage,
    BranchSummaryMessage,
    CompactionSummaryMessage,
    CustomMessage,
)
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
# context takes. The default count is an estimate (4 characters for 1 token, the estimate that
# compaction uses). ``count_context`` counts the same texts with the tokenizer of the model or,
# when the client asks, with the provider (``token_count``). The record is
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


#: ``[prompt] context_files_hint_bytes``: above this many bytes of project instruction files
#: together, ``/context`` shows ``contextFilesHint`` (Zycode rule U3). ``0`` turns the hint off.
CONTEXT_FILES_HINT_BYTES = 8192
_INSTRUCTIONS_OPEN = '<project_instructions path="'
_INSTRUCTIONS_CLOSE = "\n</project_instructions>"


def _xml_unescape_attr(value: str) -> str:
    return (
        value.replace("&quot;", '"').replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
    )


def context_file_sizes(system_prompt: str) -> list[dict[str, Any]]:
    """The project instruction files of the prompt, in order: ``[{"path", "bytes"}]``.

    ``bytes`` is the UTF-8 size of the text that the model gets (the file as the agent read it,
    ``\r\n`` as ``\n``), from the ``<project_instructions>`` blocks of ``<project_context>``.
    """
    files, _ = _cut_section(system_prompt, *_PROJECT_CONTEXT)
    out: list[dict[str, Any]] = []
    at = 0
    while (start := files.find(_INSTRUCTIONS_OPEN, at)) >= 0:
        path_end = files.find('">\n', start)
        if path_end < 0:
            break
        body = path_end + 3
        end = files.find(_INSTRUCTIONS_CLOSE, body)
        if end < 0:
            break
        path = _xml_unescape_attr(files[start + len(_INSTRUCTIONS_OPEN) : path_end])
        out.append({"path": path, "bytes": len(files[body:end].encode("utf-8"))})
        at = end + len(_INSTRUCTIONS_CLOSE)
    return out


def context_files_hint(total: int, limit: int) -> str | None:
    """The line for project instructions over ``limit`` bytes, or ``None`` (rule U3)."""
    if limit <= 0 or total <= limit:
        return None
    return (
        f"The project instruction files are {total} bytes together, more than {limit}. "
        "Rules that a tool can check work better as a lint rule or a test."
    )


def add_context_files(
    result: dict[str, Any], system_prompt: str, hint_bytes: int = CONTEXT_FILES_HINT_BYTES
) -> dict[str, Any]:
    """Add ``contextFiles`` (and ``contextFilesHint``) to a ``pi/session/context`` result.

    Both are left out when the prompt has no project instruction files.
    """
    files = context_file_sizes(system_prompt)
    if files:
        result["contextFiles"] = files
        hint = context_files_hint(sum(item["bytes"] for item in files), hint_bytes)
        if hint is not None:
            result["contextFilesHint"] = hint
    return result


def _tool_schema_text(tool: Any) -> str:
    """The JSON schema of a tool as the estimate reads it (sorted keys, ASCII)."""
    # Imported here: the module loads LangChain, and the agent defers it until a model call
    # (test_startup_imports.py).
    from pi_agent_core.adapters.langchain_convert import agent_tool_to_lc_schema

    schema = agent_tool_to_lc_schema(tool)
    return json.dumps(schema, sort_keys=True) if schema else ""


def _tool_texts(tool: Any) -> list[str]:
    """The texts of one tool definition: its name, its description and its JSON schema."""
    return [
        str(getattr(tool, "name", "")),
        str(getattr(tool, "description", "")),
        _tool_schema_text(tool),
    ]


def tool_definition_tokens(tool: Any) -> int:
    """The estimate of one tool definition: its name, its description and its JSON schema."""
    return sum(estimate_tokens(text) for text in _tool_texts(tool))


@dataclass
class PartTexts:
    """The text of one part of the context, as pieces, and what the text cannot hold.

    ``images`` is the number of images (each one is estimated: ``IMAGE_TOKEN_ESTIMATE``),
    ``count`` the files, skills, tools, messages, calls, results or summaries of the part.
    """

    texts: list[str] = field(default_factory=list)
    images: int = 0
    count: int = 0

    def add(self, text: str) -> None:
        if text:
            self.texts.append(text)


def _content_texts(content: Any, part: PartTexts) -> None:
    """The texts and images of message content (``_estimate_content_tokens`` of compaction)."""
    if isinstance(content, str):
        part.add(content)
    elif isinstance(content, list):
        for block in content:
            if block.get("type") == "text":
                part.add(str(block.get("text", "")))
            elif block.get("type") == "image":
                part.images += 1
    else:
        part.add(str(content))


def _message_texts(message: Any, part: PartTexts) -> None:
    """The texts of a message that is not an assistant message, as
    ``estimate_message_tokens`` reads it: the sum of the estimates of these texts and images is
    that estimate."""
    if isinstance(message, UserMessage | ToolResultMessage | CustomMessage):
        _content_texts(message.content, part)
    elif isinstance(message, BashExecutionMessage):
        part.add(message.command)
        part.add(message.output)
    elif isinstance(message, BranchSummaryMessage | CompactionSummaryMessage):
        part.add(message.summary)
    elif isinstance(message, dict):
        _content_texts(message.get("content", ""), part)
        part.add(str(message.get("summary", "")))
    else:
        part.add(str(getattr(message, "role", None) or message))


def context_texts(
    system_prompt: str, tools: Sequence[Any], messages: Sequence[Any]
) -> dict[str, PartTexts]:
    """The text of each part of one request, in ``CONTEXT_PARTS`` order.

    ``system_prompt``, ``tools`` and ``messages`` are what the next model call carries
    (``AgentHarness.snapshot_request_context``). A user message, a ``!`` command and a message of
    an extension are ``user_messages``. ``reasoning`` is the thinking that the session keeps; a
    provider that does not take it back gets less. A tool call is its name and its arguments as
    JSON with sorted keys; a tool definition its name, its description and its schema.
    """
    out = {part: PartTexts() for part in CONTEXT_PARTS}
    for part, (text, count) in split_system_prompt(system_prompt).items():
        out[part].add(text)
        out[part].count = count
    for tool in tools:
        for text in _tool_texts(tool):
            out["tool_definitions"].add(text)
        out["tool_definitions"].count += 1
    for message in messages:
        if isinstance(message, AssistantMessage):
            for block in message.content:
                kind = block.get("type")
                if kind == "text":
                    out["assistant_text"].add(str(block.get("text", "")))
                elif kind == "thinking":
                    out["reasoning"].add(str(block.get("thinking", "")))
                elif kind == "toolCall":
                    calls = out["tool_calls"]
                    calls.count += 1
                    calls.add(str(block.get("name", "")))
                    calls.add(json.dumps(block.get("arguments", {}), sort_keys=True))
            continue
        if isinstance(message, ToolResultMessage):
            part = "tool_results"
        elif isinstance(message, BranchSummaryMessage | CompactionSummaryMessage):
            part = "summaries"
        else:
            part = "user_messages"
        _message_texts(message, out[part])
        out[part].count += 1
    return out


def estimate_parts(texts: dict[str, PartTexts]) -> dict[str, tuple[int, int]]:
    """The estimate of each part: 4 characters for 1 token for each text, and
    ``IMAGE_TOKEN_ESTIMATE`` for each image."""
    return {
        part: (
            sum(estimate_tokens(text) for text in item.texts) + item.images * IMAGE_TOKEN_ESTIMATE,
            item.count,
        )
        for part, item in texts.items()
    }


def context_breakdown(
    system_prompt: str, tools: Sequence[Any], messages: Sequence[Any]
) -> dict[str, tuple[int, int]]:
    """The estimated tokens of each part of one request: ``{part: (tokens, count)}``.

    This is a pure function, so a benchmark can run it on a saved session too (plan
    ``2026-12-12-inference-observability-plan.md``, 4.5). ``count_context`` counts the same
    texts with a tokenizer or the provider.
    """
    return estimate_parts(context_texts(system_prompt, tools, messages))


def anthropic_tools(tools: Sequence[Any]) -> list[dict[str, Any]]:
    """The tool definitions as the Anthropic API takes them, for the count of the provider."""
    from pi_agent_core.adapters.langchain_convert import agent_tool_to_lc_schema

    return [
        {
            "name": str(getattr(tool, "name", "")),
            "description": str(getattr(tool, "description", "")),
            "input_schema": agent_tool_to_lc_schema(tool) or {"type": "object"},
        }
        for tool in tools
    ]


@dataclass
class CountedContext:
    """The parts of ``count_context``: ``{part: (tokens, count)}``, how each part was counted,
    and the ``counter`` object of the result."""

    parts: dict[str, tuple[int, int]]
    methods: dict[str, str]
    counter: dict[str, Any]


def _method(item: PartTexts, method: str) -> str:
    """A part with an image is an estimate in part, so it says ``estimate``."""
    return METHOD_ESTIMATE if item.images else method


async def count_context(
    texts: dict[str, PartTexts],
    *,
    mode: str = COUNT_LOCAL,
    model_id: str = "",
    tokenizer: str | None = None,
    store: TokenizerStore | None = None,
    provider: AnthropicCounter | None = None,
    tools: Sequence[dict[str, Any]] = (),
) -> CountedContext:
    """Count ``texts`` (``context_texts``) as well as the agent can.

    ``mode`` ``provider`` asks the provider (``provider``, an Anthropic counter; ``None`` when the
    provider of the model has no count endpoint). ``tools`` are the tool definitions in the form
    of that provider. ``local``, and a provider count that fails, use the tokenizer of the model
    (``tokenizer`` is the name in the config, or ``None`` for the manifest's choice). With no
    tokenizer the parts stay estimates. ``counter.note`` says why a count is less than asked.
    """
    estimate = estimate_parts(texts)
    note: str | None = None
    detail: str | None = None
    if mode == COUNT_PROVIDER:
        if provider is None:
            note = NOTE_PROVIDER_UNSUPPORTED
        else:
            try:
                names = [part for part in CONTEXT_PARTS if part != "tool_definitions"]
                counts = await provider.count_texts(["\n\n".join(texts[p].texts) for p in names])
                by_part = dict(zip(names, counts, strict=True))
                by_part["tool_definitions"] = await provider.count_tools(tools)
            except Exception as exc:  # reported to the client, then local
                note, detail = NOTE_PROVIDER_FAILED, str(exc)[:300] or type(exc).__name__
            else:
                return CountedContext(
                    parts={
                        part: (
                            by_part[part] + texts[part].images * IMAGE_TOKEN_ESTIMATE,
                            texts[part].count,
                        )
                        for part in CONTEXT_PARTS
                    },
                    methods={part: _method(texts[part], METHOD_PROVIDER) for part in CONTEXT_PARTS},
                    counter={"method": METHOD_PROVIDER},
                )
    estimated = CountedContext(
        parts=estimate,
        methods=dict.fromkeys(CONTEXT_PARTS, METHOD_ESTIMATE),
        counter={"method": METHOD_ESTIMATE},
    )

    def _with_note(
        counted: CountedContext, own: str | None, own_detail: str | None
    ) -> CountedContext:
        first = note or own
        if first is not None:
            counted.counter["note"] = first
        text = detail if note is not None else own_detail
        if text:
            counted.counter["detail"] = text
        return counted

    name = tokenizer_for_model(model_id, tokenizer, store.table if store is not None else None)
    if name is None or store is None:
        return _with_note(estimated, NOTE_NO_TOKENIZER, None)
    estimated.counter["tokenizer"] = name
    loaded = await store.get(name)
    if loaded.counter is None:
        return _with_note(estimated, loaded.note, loaded.detail)
    flat = [(part, text) for part in CONTEXT_PARTS for text in texts[part].texts]
    counts = await asyncio.to_thread(loaded.counter.count, [text for _, text in flat])
    totals = dict.fromkeys(CONTEXT_PARTS, 0)
    for (part, _), tokens in zip(flat, counts, strict=True):
        totals[part] += tokens
    counted = CountedContext(
        parts={
            part: (totals[part] + texts[part].images * IMAGE_TOKEN_ESTIMATE, texts[part].count)
            for part in CONTEXT_PARTS
        },
        methods={part: _method(texts[part], METHOD_TOKENIZER) for part in CONTEXT_PARTS},
        counter={"method": METHOD_TOKENIZER, "tokenizer": name},
    )
    return _with_note(counted, None, None)


def context_breakdown_result(
    session_id: str,
    parts: dict[str, tuple[int, int]],
    *,
    used: int | None,
    size: int | None,
    methods: dict[str, str] | None = None,
    counter: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """The result of ``pi/session/context``.

    ``used`` is the last count that the agent sent in ``usage_update`` (from the provider), and
    ``size`` the window that the user wrote. Each is left out when the agent has none.
    ``estimatedTokens`` is the sum of the parts (whatever counted them; the name is older than
    the counts), ``prefixTokens`` the sum of ``PREFIX_PARTS``. Each part says how it was counted
    (``method``), and ``counter`` says what counted the whole (``count_context``).
    """
    methods = methods or {}
    rows: list[dict[str, Any]] = []
    for part in CONTEXT_PARTS:
        tokens, count = parts.get(part, (0, 0))
        row: dict[str, Any] = {
            "kind": part,
            "tokens": tokens,
            "method": methods.get(part, METHOD_ESTIMATE),
        }
        if part in _COUNTED:
            row["count"] = count
        rows.append(row)
    result: dict[str, Any] = {
        "sessionId": session_id,
        "estimator": ESTIMATOR,
        "counter": dict(counter) if counter else {"method": METHOD_ESTIMATE},
        "parts": rows,
        "estimatedTokens": sum(row["tokens"] for row in rows),
        "prefixTokens": sum(parts.get(part, (0, 0))[0] for part in PREFIX_PARTS),
    }
    if used is not None:
        result["used"] = used
    if size is not None:
        result["size"] = size
    return result
