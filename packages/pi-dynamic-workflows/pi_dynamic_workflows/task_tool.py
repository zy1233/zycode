"""The ``task`` tool: give one job to one sub-agent and get one answer back.

Phase M1 of ``docs/specs/2026-12-18-multi-agent-design.md``. It uses the same sub-agent
executor as ``workflow`` (``HarnessSubagentExecutor``), so the rules of that executor apply as
they are: each tool call of the sub-agent goes through the session's gate with
``origin.kind = "subagent"``, tier routing uses only the user's providers, and ``isolation``
needs a trusted project.

``agent`` names a sub-agent definition (``agents.py``, spec section 5.3). While the sub-agent
runs, the tool sends one short line for each of its tool calls as a partial result, which the
ACP layer sends as standard ``tool_call_update`` content (section 5.5).

The ``pi-rust`` port is ``crates/zycode-acp/src/task.rs``: keep its texts and limits the same,
but for the two places that name ``workflow``. ``pi-rust`` has no such tool, so it leaves them out.
"""

from __future__ import annotations

import contextlib
import json
from collections.abc import Mapping
from typing import Any, Literal

from pydantic import BaseModel, Field

from pi_agent_core.coding_tools.truncate import (
    DEFAULT_MAX_BYTES,
    DEFAULT_MAX_LINES,
    format_size,
    truncate_head,
)
from pi_agent_core.types import AgentToolResult
from pi_dynamic_workflows.agents import BUILTIN_AGENTS, AgentDefinition
from pi_dynamic_workflows.runtime import SubagentExecutor, UnavailableSubagentExecutor
from pi_dynamic_workflows.workflow_tool import _abortable, _Aborted

TASK_GUIDELINE = (
    "The `task` tool gives one self-contained job to one sub-agent, which has its own "
    "context and the coding tools, and returns only its final answer. Use it when the "
    "job needs many reads or searches whose output you do not need to keep (for example "
    "'find every place that writes the session file and list them'). The sub-agent does "
    "not see this conversation: put every fact it needs in `prompt`, and say what its "
    "answer must contain. Do not use it for one read or one search; do those yourself. "
    "For many jobs in parallel or in stages, the user can ask for a `workflow`."
)


class TaskParams(BaseModel):
    description: str = Field(
        min_length=1,
        max_length=120,
        description="Three to eight words that say what the sub-agent does (shown to the user).",
    )
    prompt: str = Field(
        min_length=1,
        description=(
            "The complete job for the sub-agent. It does not see this conversation, so give "
            "every fact, path and constraint it needs, and say what its answer must contain."
        ),
    )
    agent: str | None = Field(
        default=None,
        description=(
            "The name of a sub-agent definition (see the list in the guidelines). Leave it out "
            "for `general`, which has all the coding tools."
        ),
    )
    tier: Literal["small", "medium", "big"] | None = Field(
        default=None,
        description=(
            "Cost tier of the sub-agent's model, as in `workflow`. Leave it out to use the "
            "tier or model of the definition, or else the session's model."
        ),
    )
    isolation: bool = Field(
        default=False,
        description=(
            "Run the sub-agent in a temporary git worktree; its changes are applied back "
            "when it finishes. Requires a git repository and a trusted project; in a project "
            "that is not trusted the call is refused."
        ),
    )


def _refusal(text: str, **details: Any) -> AgentToolResult:
    return AgentToolResult(
        content=[{"type": "text", "text": text}],
        details={"refused": True, **details},
    )


def _isolation_refusal(executor: Any, project_trusted: bool) -> str | None:
    """Why ``isolation=True`` cannot run, or ``None`` when it can (the rule of ``workflow``)."""
    if project_trusted is not True:
        return (
            "The task was not run: `isolation` is refused because this project is not "
            "trusted. Isolation makes a git worktree, and git runs the hooks and programs "
            "that the repository names. Run the task without isolation, or ask the user to "
            "trust the project."
        )
    if not hasattr(executor, "with_worktree_manager"):
        return (
            "The task was not run: this session's sub-agent executor cannot isolate a "
            "sub-agent in a worktree. Run the task without isolation."
        )
    return None


def _cut(text: str) -> tuple[str, dict[str, Any] | None]:
    """The answer, cut to the limits of ``bash`` output (spec decision D5, proposal).

    The start is kept: a sub-agent is told to give its answer, and an answer reads from
    the top. The note says how much was left out.
    """
    cut = truncate_head(text, max_lines=DEFAULT_MAX_LINES, max_bytes=DEFAULT_MAX_BYTES)
    if not cut.truncated:
        return text, None
    note = (
        f"\n\n[The sub-agent's answer was cut: {cut.output_lines} of {cut.total_lines} "
        f"lines ({format_size(cut.output_bytes)} of {format_size(cut.total_bytes)}) are "
        "shown. Ask for a shorter answer if you need the rest.]"
    )
    return cut.content + note, {k: v for k, v in cut.to_dict().items() if k != "content"}


# The partial result shows the last lines only: a long run would otherwise send a long list
# again for each new call.
MAX_PROGRESS_LINES = 20
#: The most tasks that a ``swarm`` progress card lists (ACP extension X14).
PROGRESS_MAX_TASKS = 30
#: The most rows of a ``table`` block, and the most characters of one cell (X15).
BLOCK_MAX_ROWS = 50
BLOCK_MAX_CELL_CHARS = 80
_PROGRESS_ARG_KEYS = ("command", "path", "pattern", "file_path", "query", "url")
_MAX_PROGRESS_ARG_CHARS = 80


def block_seconds(ms: float) -> str:
    """A time for a result block: seconds with one decimal (``12.3 s``), as ``pi-rust``."""
    return f"{ms / 1000:.1f} s"


def block_cell(text: str) -> str:
    """A cell of a result block: one line of at most ``BLOCK_MAX_CELL_CHARS`` characters."""
    text = " ".join(str(text).split())
    if len(text) <= BLOCK_MAX_CELL_CHARS:
        return text
    return text[: BLOCK_MAX_CELL_CHARS - 3] + "..."


def task_facts(
    agent: str,
    model: str | None,
    tool_calls: int | None,
    usage: Mapping[str, Any] | None,
    tokens_used: int,
    duration_ms: float,
) -> dict[str, Any]:
    """The ``facts`` block of a finished ``task`` (X15): the agent, the model, the tool calls,
    the tokens, the cost (when there is one) and the time. ``pi-rust`` makes the same block."""
    items = [{"label": "Agent", "value": block_cell(agent)}]
    if model:
        items.append({"label": "Model", "value": block_cell(model)})
    if tool_calls is not None:
        items.append({"label": "Tool calls", "value": str(tool_calls)})
    items.append({"label": "Tokens", "value": str(tokens_used)})
    cost = float((usage or {}).get("costTotal") or 0)
    if cost > 0:
        items.append({"label": "Cost", "value": f"${cost:.4f}"})
    items.append({"label": "Time", "value": block_seconds(round(duration_ms))})
    return {"kind": "facts", "title": "Sub-agent", "items": items}


def progress_line(tool_name: str, args: Any) -> str:
    """One short line for one tool call of a sub-agent: its name and its main argument."""
    summary = ""
    if isinstance(args, Mapping):
        for key in _PROGRESS_ARG_KEYS:
            value = args.get(key)
            if isinstance(value, str) and value.strip():
                summary = value.strip()
                break
        else:
            with contextlib.suppress(TypeError, ValueError):
                summary = json.dumps(dict(args), ensure_ascii=False, default=str)
    summary = " ".join(summary.split())
    if len(summary) > _MAX_PROGRESS_ARG_CHARS:
        summary = summary[: _MAX_PROGRESS_ARG_CHARS - 3] + "..."
    return f"{tool_name} {summary}".rstrip()


def _model_refusal(model: str, executor: Any) -> str | None:
    """Rule R3: a definition's ``model`` may name only the session's provider (or no provider).

    Tiers are resolved with the rules of ``workflow``. A ``model`` in a definition file is text
    that the user or a project wrote, and the executor would send another provider the
    session's credentials, so a provider other than the session's is refused.
    """
    provider, sep, _ = model.partition("/")
    if not sep:
        return None
    parent = getattr(executor, "parent_provider", None)
    if isinstance(parent, str) and provider.casefold() == parent.casefold():
        return None
    return (
        f"The task was not run: the sub-agent definition names the model {model!r}, whose "
        f"provider is not the session's provider ({parent or 'unknown'}). A sub-agent uses only "
        "the session's provider; give a model id without a provider, or a tier."
    )


def _agents_guideline(definitions: Mapping[str, AgentDefinition]) -> str:
    lines = ["Sub-agent definitions for the `agent` parameter of `task`:"]
    for definition in sorted(definitions.values(), key=lambda d: d.name):
        description = " ".join(definition.description.split())[:200]
        lines.append(f"- {definition.name}: {description}".rstrip(": "))
    return "\n".join(lines)


def _make_task_execute(
    executor: SubagentExecutor,
    *,
    cwd: str,
    project_trusted: bool,
    definitions: Mapping[str, AgentDefinition],
) -> Any:
    async def task_execute(
        tool_call_id: str,
        params: TaskParams,
        signal: Any = None,
        on_update: Any = None,
    ) -> AgentToolResult:
        if isinstance(executor, UnavailableSubagentExecutor):
            return _refusal(
                f"The task tool cannot run in this session: sub-agents are unavailable "
                f"({executor.reason})."
            )
        # Rule R2 of the spec: with no gate, a sub-agent's writes and commands would run
        # outside the session's permission policy. ``workflow`` only warns; ``task`` refuses.
        if getattr(executor, "gated", False) is not True:
            return _refusal(
                "The task tool cannot run in this session: the session gives no permission "
                "check for the sub-agent's tool calls, and a sub-agent does not run without one."
            )

        agent_name = params.agent or "general"
        definition = definitions.get(agent_name)
        if definition is None:
            names = ", ".join(sorted(definitions))
            return _refusal(
                f"The task was not run: there is no sub-agent definition {agent_name!r}. "
                f"The definitions are: {names}.",
                agent=agent_name,
            )
        tier = params.tier or (None if definition.model else definition.tier)
        model = None if params.tier else definition.model
        if model is not None:
            refusal = _model_refusal(model, executor)
            if refusal is not None:
                return _refusal(refusal, agent=agent_name)

        run_options: dict[str, Any] = {"tier": tier, "label": params.description}
        if model is not None:
            run_options["model"] = model
        if definition.tools is not None:
            run_options["tools"] = definition.tools
        if definition.system_prompt is not None:
            run_options["system_prompt"] = definition.system_prompt
        progress: list[str] = []
        if on_update is not None:

            def on_tool_start(tool_name: str, args: Any) -> None:
                progress.append(progress_line(tool_name, args))
                shown = progress[-MAX_PROGRESS_LINES:]
                hidden = len(progress) - len(shown)
                text = "\n".join(shown)
                if hidden:
                    text = f"[{hidden} earlier tool calls]\n{text}"
                # X14: the card of the call, beside the text lines.
                card = {
                    "kind": "task",
                    "description": params.description,
                    "toolCalls": len(progress),
                    "last": progress[-1],
                }
                on_update(
                    AgentToolResult(
                        content=[{"type": "text", "text": text}],
                        details={
                            "description": params.description,
                            "toolCalls": len(progress),
                            "progress": card,
                        },
                    )
                )

            run_options["on_tool_start"] = on_tool_start

        run_executor: Any = executor
        worktrees = None
        if params.isolation:
            refusal = _isolation_refusal(executor, project_trusted)
            if refusal is not None:
                return _refusal(refusal)
            from pi_dynamic_workflows.worktree import WorktreeManager

            worktrees = WorktreeManager(cwd, project_trusted=True)
            run_executor = executor.with_worktree_manager(worktrees)  # type: ignore[attr-defined]

        if getattr(signal, "aborted", False):  # cancelled before it began: start nothing
            return AgentToolResult(
                content=[{"type": "text", "text": "The task was cancelled before it started."}],
                details={"cancelled": True, "description": params.description},
            )

        try:
            result = await _abortable(
                lambda: run_executor.run_agent(params.prompt, **run_options),
                signal,
            )
        except _Aborted:
            return AgentToolResult(
                content=[
                    {"type": "text", "text": "The task was cancelled; the sub-agent stopped."}
                ],
                details={"cancelled": True, "description": params.description},
            )
        finally:
            if worktrees is not None:
                # The executor removes the worktree of its run; this is the backstop.
                with contextlib.suppress(Exception):
                    await worktrees.cleanup_all()

        details: dict[str, Any] = {
            "description": params.description,
            "agent": agent_name,
            "tier": tier,
            "model": result.model,
            "toolCalls": len(progress) if on_update is not None else None,
            "usage": result.usage,
            "tokensUsed": result.tokens_used,
            "durationMs": round(result.duration_ms),
            "error": result.error,
        }
        details["blocks"] = [
            task_facts(
                agent_name,
                result.model,
                details["toolCalls"],
                result.usage,
                result.tokens_used,
                result.duration_ms,
            )
        ]
        if result.error:
            return AgentToolResult(
                content=[{"type": "text", "text": f"The sub-agent failed: {result.error}"}],
                details=details,
            )
        text, truncation = _cut(result.text or "")
        if truncation is not None:
            details["truncation"] = truncation
        if not text:
            text = "The sub-agent finished with no text in its answer."
        return AgentToolResult(content=[{"type": "text", "text": text}], details=details)

    return task_execute


def create_task_tool(
    executor: SubagentExecutor,
    cwd: str = ".",
    *,
    project_trusted: bool = False,
    definitions: Mapping[str, AgentDefinition] | None = None,
) -> Any:
    """Return the ToolDefinition of ``task``.

    ``project_trusted`` must be ``True`` for ``isolation``; any other value refuses it.
    *definitions* are the sub-agent definitions (``agents.load_agent_definitions``); without
    them, only the built-in ones.
    """
    from pi_agent_core.extensions.types import ToolDefinition

    agents = dict(definitions) if definitions is not None else dict(BUILTIN_AGENTS)

    return ToolDefinition(
        name="task",
        description=(
            "Give one self-contained job to a sub-agent with its own context and the coding "
            "tools. Returns the sub-agent's final answer."
        ),
        parameters=TaskParams,
        execute=_make_task_execute(
            executor, cwd=cwd, project_trusted=project_trusted is True, definitions=agents
        ),
        label="Task",
        prompt_snippet="Give one self-contained job to a sub-agent and get its answer back",
        prompt_guidelines=[TASK_GUIDELINE, _agents_guideline(agents)],
        # No ``annotations`` (option (b) of spec decision D2, which the user has not made):
        # the sub-agent can write files and run commands, so in ``ask`` mode the user is
        # asked before each ``task`` call, and Auto asks too (an undeclared tool). Each
        # tool call inside the sub-agent also goes through the gate.
    )
