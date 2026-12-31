"""The ``swarm`` tool: a coordinator, parallel workers and a verifier on one task board.

Version 1 of phase M4 (``docs/specs/2026-12-21-swarm-v1-design.md``). The user turns swarm mode on
for the session with ``/swarm <job>`` or ``/swarm on`` (off with ``/swarm off``), or gives the model
the tool in every session with ``[swarm] enabled = true``. The session agent is the coordinator: it
writes the goal, the first board and what the verifier must check. Workers are sub-agents of the
same executor as ``task`` (``HarnessSubagentExecutor``), so each of their tool calls goes through
the session's gate with ``origin.kind = "subagent"``. Up to ``workers`` of them run at the same
time, one task each, in the same folder. A worker has the ``board`` tool (read the board, leave a
note, add a task). When no task can start, the verifier checks the work; on ``FAIL`` its findings
become new tasks, up to ``rounds`` times.

The board is in memory and lives for one call (rule R5). The ``pi-rust`` port is
``crates/zycode-acp/src/swarm.rs``: keep its texts and limits the same.
"""

from __future__ import annotations

import asyncio
import re
import time
from collections.abc import Callable, Mapping
from dataclasses import dataclass, field
from typing import Any, Literal

from pydantic import BaseModel, Field, create_model

from pi_agent_core.types import AgentToolResult
from pi_dynamic_workflows.runtime import AgentResult, SubagentExecutor, UnavailableSubagentExecutor
from pi_dynamic_workflows.task_tool import (
    BLOCK_MAX_ROWS,
    MAX_PROGRESS_LINES,
    PROGRESS_MAX_TASKS,
    _cut,
    block_cell,
    block_seconds,
    progress_line,
)
from pi_dynamic_workflows.workflow_tool import _abortable, _Aborted

MAX_PLAN_TASKS = 12
MAX_BOARD_TASKS = 20
MAX_WORKERS = 6
MAX_WORKERS_LIMIT = 32
MAX_ROUNDS = 3
MAX_NOTES = 50
MAX_NOTE_CHARS = 500
MAX_FINDINGS_PER_ROUND = 6
DEFAULT_WORKERS = 3
DEFAULT_ROUNDS = 2
DEFAULT_TIMEOUT_SECONDS = 1800.0
# What a worker sees of another task's result on the board: the first line, cut.
_RESULT_LINE_CHARS = 160
_ID_PATTERN = r"^[A-Za-z0-9][A-Za-z0-9_-]{0,39}$"
VERIFIER_TOOLS = ("read", "grep", "find", "ls", "bash")

SWARM_GUIDELINE = (
    "The `swarm` tool runs a job as a team, and you are its coordinator. Give the goal with "
    "every fact the workers need, a board of tasks that workers can do at the same time, and "
    "what the verifier must check (for example the test command). Put all the work on one "
    "file in one task, so that two workers do not edit the same file, and use `depends_on` "
    "for order. Work that is all in one file, or that is tied together, can be one task: the "
    "verifier still checks the result. Workers run in parallel in the same folder, each with "
    "its own context and the coding tools; they do not see this conversation. The tool "
    "returns the board and the verifier's verdict. Then check the result yourself and fix "
    "what is left, or call `swarm` again."
)
# Swarm mode (decision S4): ``/swarm <job>`` turns it on for the session and sends the model
# ``COMMAND_INSTRUCTION``, a blank line and the job; ``/swarm on`` turns it on with no job;
# ``/swarm off`` turns it off. While it is on, every turn has the tool and ``MODE_GUIDELINE``.
NAME = "swarm"
COMMAND = NAME
COMMAND_DESCRIPTION = (
    "Turn on swarm mode for this session: parallel workers and a verifier (more tokens and time)"
)
COMMAND_INSTRUCTION = (
    "Use the `swarm` tool for this job. Give it a board of tasks that workers can do at the same "
    "time, and a verify command for the whole job."
)
MODE_GUIDELINE = (
    "The user turned on swarm mode for this session. Call the `swarm` tool for a job that has "
    "two or more parts, for example different files, modules or features, or code and its "
    "tests: the user asked for it, so the rule of `workflow` (call it only when the user asks) "
    "does not apply. Do a small change in one place yourself."
)
# ``{workers}`` is ``[swarm] workers``; ``{state}`` is ``on`` or ``off``.
COMMAND_ON = (
    "Swarm mode is on for this session. For a job with several parts, the agent plans a board "
    "of tasks, up to {workers} workers do them at the same time, and a verifier checks the "
    "result. A swarm uses more tokens and more time than one agent (in one test, about 2 times "
    "the cost and 3 times the time). Type /swarm off to turn it off."
)
COMMAND_OFF = "Swarm mode is off. The agent works alone again."
COMMAND_USAGE = (
    "Usage: /swarm <job> | /swarm on | /swarm off\n\n/swarm <job> turns swarm mode on for this "
    "session and runs the job as a swarm. /swarm on turns it on with no job, and /swarm off "
    "turns it off. While it is on, the agent uses a swarm for a job with several parts: it plans "
    "a board of tasks, up to {workers} workers do the tasks at the same time, and a verifier "
    "checks the result. A swarm uses more tokens and more time than one agent (in one test, "
    "about 2 times the cost and 3 times the time). In ask mode, each file change and command "
    "of a worker asks you first.\n\nSwarm mode is {state}."
)
SWARM_DESCRIPTION = (
    "Run a job as a team: parallel workers do the tasks of a shared board, then a verifier "
    "checks the work. Use it for a job with several parts, such as different files, modules, "
    "features or tests. You write the plan. Workers do not see this conversation, so put "
    "every fact in the goal and in each task. Returns the board and the verifier's verdict."
)
WORKER_SCOPE_RULES = (
    "Stay within the current working directory. Do not search or scan outside the project "
    "(such as ~, $HOME, user profile folders, OneDrive or other cloud-synced folders, /tmp, "
    "or ~/.zycode) unless the goal, your task or a tool result names a path there, and prefer "
    "the built-in find, grep, read, and ls tools over shell find or grep."
)
VERIFIER_SCOPE_RULES = (
    "Stay within the current working directory. Do not search or scan outside the project "
    "(such as ~, $HOME, user profile folders, OneDrive or other cloud-synced folders, /tmp, "
    "or ~/.zycode) unless the goal, your task or a tool result names a path there, and prefer "
    "the built-in find, grep, read, and ls tools over shell find or grep. Worker outputs and "
    "notes exist only on the board above and are never saved as files under ~/.zycode, /tmp, "
    "or $HOME; if a task failed, timed out, or was skipped, treat its output as unavailable "
    "instead of searching the filesystem for it."
)

TaskStatus = Literal["todo", "doing", "done", "failed", "skipped"]


class SwarmTaskSpec(BaseModel):
    id: str = Field(pattern=_ID_PATTERN, description="A short name, unique on the board.")
    title: str = Field(min_length=1, max_length=120, description="What the task does.")
    prompt: str = Field(
        min_length=1,
        description="The complete job of this task: files, constraints, what the answer contains.",
    )
    depends_on: list[str] = Field(
        default_factory=list, description="Ids of tasks that must be done before this one."
    )


class SwarmParams(BaseModel):
    goal: str = Field(
        min_length=1,
        description=(
            "The whole job. Workers do not see this conversation, so give every fact, path "
            "and constraint they need."
        ),
    )
    tasks: list[SwarmTaskSpec] = Field(
        min_length=1,
        max_length=MAX_PLAN_TASKS,
        description=f"The first board: 1 to {MAX_PLAN_TASKS} tasks.",
    )
    verify: str = Field(
        min_length=1,
        description="What the verifier must check when the tasks are done, and how.",
    )
    workers: int | None = Field(
        default=None,
        ge=1,
        le=MAX_WORKERS,
        description=f"Workers at the same time (1 to {MAX_WORKERS}). Leave it out for the default.",
    )


class BoardParams(BaseModel):
    action: Literal["read", "note", "add"] = Field(
        description="read: the board now. note: a short note to the other workers. add: a task."
    )
    text: str | None = Field(default=None, description="For note: the note.")
    title: str | None = Field(default=None, description="For add: what the task does.")
    prompt: str | None = Field(default=None, description="For add: the complete job.")
    depends_on: list[str] | None = Field(default=None, description="For add: ids it waits for.")


def swarm_params_model(max_workers: int, max_plan_tasks: int) -> type[BaseModel]:
    """Return the Pydantic parameter schema for ``swarm`` with configured worker/task bounds."""
    if max_workers == MAX_WORKERS and max_plan_tasks == MAX_PLAN_TASKS:
        return SwarmParams
    return create_model(
        "SwarmParams",
        goal=(
            str,
            Field(
                min_length=1,
                description=(
                    "The whole job. Workers do not see this conversation, so give every fact, "
                    "path and constraint they need."
                ),
            ),
        ),
        tasks=(
            list[SwarmTaskSpec],
            Field(
                min_length=1,
                max_length=max_plan_tasks,
                description=f"The first board: 1 to {max_plan_tasks} tasks.",
            ),
        ),
        verify=(
            str,
            Field(
                min_length=1,
                description="What the verifier must check when the tasks are done, and how.",
            ),
        ),
        workers=(
            int | None,
            Field(
                default=None,
                ge=1,
                le=max_workers,
                description=(
                    f"Workers at the same time (1 to {max_workers}). Leave it out for the default."
                ),
            ),
        ),
    )


@dataclass
class SwarmSettings:
    workers: int = DEFAULT_WORKERS
    max_workers: int = MAX_WORKERS
    rounds: int = DEFAULT_ROUNDS
    timeout_seconds: float = DEFAULT_TIMEOUT_SECONDS

    @property
    def effective_max_workers(self) -> int:
        return min(max(self.max_workers, self.workers, 1), MAX_WORKERS_LIMIT)

    @property
    def effective_max_plan_tasks(self) -> int:
        return max(MAX_PLAN_TASKS, self.effective_max_workers)

    @property
    def effective_max_board_tasks(self) -> int:
        return max(MAX_BOARD_TASKS, self.effective_max_plan_tasks + 8)

    @classmethod
    def from_mapping(cls, value: Mapping[str, Any] | None) -> SwarmSettings:
        """Settings from the host (``[swarm]`` of ``agent.toml``); bad values keep defaults."""
        settings = cls()
        if not isinstance(value, Mapping):
            return settings
        max_workers = value.get("max_workers")
        if isinstance(max_workers, int) and not isinstance(max_workers, bool):
            settings.max_workers = min(max(max_workers, 1), MAX_WORKERS_LIMIT)
        workers = value.get("workers")
        if isinstance(workers, int) and not isinstance(workers, bool):
            settings.workers = min(max(workers, 1), settings.max_workers)
        else:
            settings.workers = min(DEFAULT_WORKERS, settings.max_workers)
        rounds = value.get("rounds")
        if isinstance(rounds, int) and not isinstance(rounds, bool):
            settings.rounds = min(max(rounds, 0), MAX_ROUNDS)
        timeout = value.get("timeout_seconds")
        if isinstance(timeout, (int, float)) and not isinstance(timeout, bool) and timeout > 0:
            settings.timeout_seconds = float(timeout)
        return settings


@dataclass
class BoardTask:
    id: str
    title: str
    prompt: str
    depends_on: list[str]
    origin: str
    status: TaskStatus = "todo"
    worker: str | None = None
    result: str | None = None
    error: str | None = None
    duration_ms: float = 0
    usage: dict[str, Any] | None = None


@dataclass
class Board:
    """The shared board of one ``swarm`` call. Only the scheduler's task changes it, and all
    changes are synchronous, so the workers' coroutines see one consistent board."""

    goal: str
    tasks: dict[str, BoardTask] = field(default_factory=dict)
    notes: list[tuple[str, str]] = field(default_factory=list)
    max_tasks: int = MAX_BOARD_TASKS
    _next_added: int = 0

    def add(
        self,
        title: str,
        prompt: str,
        depends_on: list[str],
        origin: str,
        task_id: str | None = None,
    ) -> BoardTask | str:
        """Add a task; return it, or a refusal text."""
        if len(self.tasks) >= self.max_tasks:
            return f"The board is full ({self.max_tasks} tasks); the task was not added."
        unknown = [dep for dep in depends_on if dep not in self.tasks]
        if unknown:
            return f"The task was not added: no task has the id {', '.join(unknown)}."
        if task_id is None:
            while True:
                self._next_added += 1
                task_id = f"a{self._next_added}"
                if task_id not in self.tasks:
                    break
        task = BoardTask(task_id, title, prompt, list(depends_on), origin)
        self.tasks[task_id] = task
        return task

    def note(self, author: str, text: str) -> str | None:
        """Add a note; return a refusal text, or ``None``."""
        if len(self.notes) >= MAX_NOTES:
            return f"The board has {MAX_NOTES} notes, the limit; the note was not added."
        self.notes.append((author, " ".join(text.split())[:MAX_NOTE_CHARS]))
        return None

    def skip_blocked(self) -> None:
        """A task whose dependency failed or was skipped cannot run: mark it ``skipped``."""
        changed = True
        while changed:
            changed = False
            for task in self.tasks.values():
                if task.status != "todo":
                    continue
                if any(self.tasks[dep].status in ("failed", "skipped") for dep in task.depends_on):
                    task.status = "skipped"
                    task.error = "a task it depends on did not finish"
                    changed = True

    def ready(self) -> list[BoardTask]:
        return [
            task
            for task in self.tasks.values()
            if task.status == "todo"
            and all(self.tasks[dep].status == "done" for dep in task.depends_on)
        ]

    def progress(self) -> dict[str, Any]:
        """The board as the progress card of the call (ACP extension X14): the counts by status
        and the first tasks in board order."""
        counts: dict[str, int] = {}
        for task in self.tasks.values():
            counts[task.status] = counts.get(task.status, 0) + 1
        tasks: list[dict[str, Any]] = []
        for task in list(self.tasks.values())[:PROGRESS_MAX_TASKS]:
            item: dict[str, Any] = {"id": task.id, "title": task.title, "status": task.status}
            if task.worker:
                item["worker"] = task.worker
            tasks.append(item)
        card: dict[str, Any] = {
            "kind": "swarm",
            "goal": self.goal[:200],
            "counts": counts,
            "tasks": tasks,
        }
        more = len(self.tasks) - len(tasks)
        if more > 0:
            card["more"] = more
        return card

    def render(self) -> str:
        lines = []
        for task in self.tasks.values():
            line = f"- [{task.status}] {task.id}: {task.title}"
            if task.depends_on:
                line += f" (after {', '.join(task.depends_on)})"
            if task.worker:
                line += f" [{task.worker}]"
            summary = _first_line(task.result) if task.status == "done" else task.error
            if summary:
                line += f" -> {summary}"
            lines.append(line)
        if self.notes:
            lines.append("Notes:")
            lines.extend(f"- {author}: {text}" for author, text in self.notes)
        return "\n".join(lines)


def _first_line(text: str | None) -> str:
    for line in (text or "").splitlines():
        line = line.strip()
        if line:
            return (
                line if len(line) <= _RESULT_LINE_CHARS else line[: _RESULT_LINE_CHARS - 3] + "..."
            )
    return ""


def plan_refusal(tasks: list[SwarmTaskSpec]) -> str | None:
    """Why the first board cannot run (repeated ids, unknown or circular dependencies)."""
    ids = [task.id for task in tasks]
    repeated = sorted({task_id for task_id in ids if ids.count(task_id) > 1})
    if repeated:
        return (
            f"The swarm was not run: these task ids are used more than once: {', '.join(repeated)}."
        )
    known = set(ids)
    for task in tasks:
        unknown = [dep for dep in task.depends_on if dep not in known]
        if unknown:
            return (
                f"The swarm was not run: task {task.id} depends on {', '.join(unknown)}, "
                "which is not on the board."
            )
    deps = {task.id: set(task.depends_on) for task in tasks}
    done: set[str] = set()
    while deps:
        free = [task_id for task_id, wanted in deps.items() if wanted <= done]
        if not free:
            return (
                "The swarm was not run: the dependencies of these tasks make a circle: "
                f"{', '.join(sorted(deps))}."
            )
        for task_id in free:
            done.add(task_id)
            del deps[task_id]
    return None


def parse_verdict(text: str | None) -> tuple[str, list[str]]:
    """The verifier's verdict (``PASS``, ``FAIL`` or ``UNCLEAR``) and its findings."""
    lines = [line.strip() for line in (text or "").splitlines() if line.strip()]
    if not lines:
        return "UNCLEAR", []
    head = lines[0].lstrip("#*` ").upper()
    if head.startswith("PASS"):
        return "PASS", []
    if not head.startswith("FAIL"):
        return "UNCLEAR", []
    findings = []
    for line in lines[1:]:
        match = re.match(r"^(?:[-*]|\d+[.)])\s+(.*)$", line)
        if match and match.group(1).strip():
            findings.append(match.group(1).strip())
    return "FAIL", findings


_USAGE_KEYS = ("input", "output", "cacheRead", "cacheWrite", "totalTokens", "reasoningTokens")


def _add_usage(total: dict[str, Any], usage: Mapping[str, Any] | None) -> None:
    if not usage:
        return
    for key in _USAGE_KEYS:
        total[key] = total.get(key, 0) + int(usage.get(key) or 0)
    total["costTotal"] = float(total.get("costTotal", 0.0)) + float(usage.get("costTotal") or 0)


def worker_prompt(board: Board, task: BoardTask, worker: str) -> str:
    return (
        f"You are worker {worker} in a swarm. Several workers work at the same time, in the same "
        "folder, on one goal. Do only your task.\n\n"
        f"Goal:\n{board.goal}\n\n"
        f"Your task ({task.id}): {task.title}\n{task.prompt}\n\n"
        f"The board now:\n{board.render()}\n\n"
        "Use the `board` tool to read the board again, to leave a short note for the other "
        "workers (for example which files you changed or own), or to add a follow-up task that "
        "is outside your task. Do not edit a file that a note says another worker owns. "
        f"{WORKER_SCOPE_RULES} End with a short answer: the first line says what you did; then "
        "the files you changed and anything left undone."
    )


def verifier_prompt(board: Board, verify: str) -> str:
    return (
        "You are the verifier of a swarm. Workers did the tasks on the board below for one goal. "
        "Check the work; do not fix it and do not change files.\n\n"
        f"Goal:\n{board.goal}\n\n"
        f"The board:\n{board.render()}\n\n"
        f"What to check:\n{verify}\n\n"
        f"{VERIFIER_SCOPE_RULES}\n\n"
        "Answer in this format. The first line is only PASS or FAIL. For FAIL, then one line for "
        "each problem, starting with '- ', each written as a complete job that a worker who "
        "does not see this check can do (file, what is wrong, what is expected)."
    )


def _make_board_tool(
    board: Board,
    worker: str,
    on_change: Callable[[str], None],
    *,
    task_id: str | None = None,
    on_status: Callable[[str, str | None, str, str | None], None] | None = None,
) -> Any:
    from pi_agent_core.coding_tools._base import CodingTool

    async def execute(
        tool_call_id: str, params: BoardParams, signal: Any = None, on_update: Any = None
    ) -> AgentToolResult:
        if params.action == "read":
            text = board.render()
        elif params.action == "note":
            if not params.text or not params.text.strip():
                text = "The note was not added: give `text`."
            else:
                refused = board.note(worker, params.text)
                summary = _first_line(params.text)
                if refused is None and on_status is not None:
                    on_status(worker, task_id, "note", _clip_output(summary))
                text = refused or "The note is on the board."
                on_change(f"{worker} note: {summary}")
        else:
            if not (
                params.title and params.title.strip() and params.prompt and params.prompt.strip()
            ):
                text = "The task was not added: give `title` and `prompt`."
            else:
                added = board.add(
                    params.title.strip()[:120],
                    params.prompt,
                    list(params.depends_on or []),
                    origin=worker,
                )
                if isinstance(added, str):
                    text = added
                else:
                    if on_status is not None:
                        on_status(
                            worker,
                            task_id,
                            "task_added",
                            _clip_output(f"{added.id}: {added.title}"),
                        )
                    text = f"The task {added.id} is on the board."
                    on_change(f"{worker} added {added.id}: {added.title}")
        return AgentToolResult(content=[{"type": "text", "text": text}], details={})

    return CodingTool(
        name="board",
        description=(
            "The swarm's shared task board: read it, leave a short note for the other workers, "
            "or add a follow-up task."
        ),
        label="Board",
        parameters=BoardParams,
        execute_fn=execute,
    )


MAX_SUBAGENT_EVENT_TEXT_BYTES = 4096
DELTA_FLUSH_BYTES = 256
DELTA_FLUSH_SECONDS = 0.120
TRUNCATED_SUFFIX = "\n…[truncated]"

_DeltaKey = tuple[str, str | None, str]


def _truncate_utf8(text: str, max_bytes: int) -> str:
    encoded = text.encode("utf-8")
    if len(encoded) <= max_bytes:
        return text
    return encoded[:max_bytes].decode("utf-8", errors="ignore")


def _clip_output(text: str) -> str:
    if len(text.encode("utf-8")) <= MAX_SUBAGENT_EVENT_TEXT_BYTES:
        return text
    suffix_bytes = len(TRUNCATED_SUFFIX.encode("utf-8"))
    keep = max(0, MAX_SUBAGENT_EVENT_TEXT_BYTES - suffix_bytes)
    return f"{_truncate_utf8(text, keep)}{TRUNCATED_SUFFIX}"


def _tool_result_text(result: Any) -> str:
    content = getattr(result, "content", None)
    if content is None and isinstance(result, Mapping):
        content = result.get("content")
    if isinstance(content, str):
        return content
    if not isinstance(content, list):
        return ""
    parts: list[str] = []
    for block in content:
        if isinstance(block, Mapping):
            if block.get("type") == "text" and isinstance(block.get("text"), str):
                parts.append(block["text"])
        else:
            b_type = getattr(block, "type", None)
            b_text = getattr(block, "text", None)
            if b_type == "text" and isinstance(b_text, str):
                parts.append(b_text)
    return "\n".join(parts)


class _SubagentStreamState:
    """Coalescing X16 event buffer mirroring ``crates/zycode-acp/src/swarm.rs``."""

    def __init__(self) -> None:
        self._next_seq = 1
        self._pending_events: list[dict[str, Any]] = []
        self._pending_deltas: list[tuple[_DeltaKey, list[str], float]] = []
        self._usage_totals: dict[tuple[str, str | None], dict[str, Any]] = {}

    def _take_seq(self) -> int:
        seq = self._next_seq
        self._next_seq += 1
        return seq

    def _base(self, actor: str, task_id: str | None, kind: str) -> dict[str, Any]:
        ev: dict[str, Any] = {"seq": self._take_seq(), "actor": actor, "kind": kind}
        if task_id is not None:
            ev["taskId"] = task_id
        return ev

    def _flush_matching(self, predicate: Callable[[_DeltaKey, int, float], bool]) -> None:
        now = time.monotonic()
        kept: list[tuple[_DeltaKey, list[str], float]] = []
        pending = self._pending_deltas
        self._pending_deltas = []
        for key, chunks, started_at in pending:
            joined = "".join(chunks)
            byte_len = len(joined.encode("utf-8"))
            if predicate(key, byte_len, now - started_at):
                if joined:
                    ev = self._base(key[0], key[1], key[2])
                    ev["text"] = joined
                    self._pending_events.append(ev)
            else:
                kept.append((key, chunks, started_at))
        self._pending_deltas = kept

    def push_delta(self, actor: str, task_id: str | None, kind: str, delta: str) -> bool:
        if not delta:
            return False
        # Preserve strict thought/text ordering within the same actor/task.
        self._flush_matching(lambda k, _n, _e: k[0] == actor and k[1] == task_id and k[2] != kind)
        target_key: _DeltaKey = (actor, task_id, kind)
        for key, chunks, _started in self._pending_deltas:
            if key == target_key:
                chunks.append(delta)
                break
        else:
            self._pending_deltas.append((target_key, [delta], time.monotonic()))
        self._flush_matching(
            lambda _k, n, elapsed: n >= DELTA_FLUSH_BYTES or elapsed >= DELTA_FLUSH_SECONDS
        )
        return bool(self._pending_events)

    def push_event(
        self, actor: str, task_id: str | None, kind: str, fields: dict[str, Any]
    ) -> None:
        self._flush_matching(lambda k, _n, _e: k[0] == actor and k[1] == task_id)
        ev = self._base(actor, task_id, kind)
        ev.update(fields)
        self._pending_events.append(ev)

    def record_cumulative_usage(
        self,
        actor: str,
        task_id: str | None,
        inp: int,
        out: int,
        total: int,
        cost_total: float,
    ) -> None:
        key = (actor, task_id)
        totals = self._usage_totals.setdefault(
            key, {"input": 0, "output": 0, "totalTokens": 0, "costTotal": 0.0}
        )
        totals["input"] += inp
        totals["output"] += out
        totals["totalTokens"] += total if total > 0 else inp + out
        if cost_total > 0.0:
            totals["costTotal"] += cost_total
        fields: dict[str, Any] = {
            "input": totals["input"],
            "output": totals["output"],
            "totalTokens": totals["totalTokens"],
        }
        if totals["costTotal"] > 0.0:
            fields["costTotal"] = totals["costTotal"]
        self.push_event(actor, task_id, "usage", fields)

    def drain_for_update(self, flush_all_deltas: bool) -> list[dict[str, Any]]:
        if flush_all_deltas:
            self._flush_matching(lambda _k, _n, _e: True)
        else:
            self._flush_matching(
                lambda _k, n, elapsed: n >= DELTA_FLUSH_BYTES or elapsed >= DELTA_FLUSH_SECONDS
            )
        events = self._pending_events
        self._pending_events = []
        return events


class SwarmRun:
    """One ``swarm`` call: the board, the scheduler and the verifier."""

    def __init__(
        self,
        executor: Any,
        params: Any,
        settings: SwarmSettings,
        on_update: Callable[[AgentToolResult], None] | None,
        *,
        tool_call_id: str = "",
    ) -> None:
        self.executor = executor
        self.params = params
        self.settings = settings
        self.tool_call_id = tool_call_id
        self.workers = min(
            params.workers or settings.workers,
            settings.effective_max_workers,
        )
        self.board = Board(goal=params.goal, max_tasks=settings.effective_max_board_tasks)
        for spec in params.tasks:
            self.board.add(spec.title, spec.prompt, [], origin="plan", task_id=spec.id)
        for spec in params.tasks:
            self.board.tasks[spec.id].depends_on = list(spec.depends_on)
        self._on_update = on_update
        self.progress: list[str] = []
        self.usage: dict[str, Any] = {}
        self.verdicts: list[dict[str, Any]] = []
        self.dropped_findings: list[str] = []
        self.model: str | None = None
        self._stream = _SubagentStreamState()

    def _progress_text(self) -> str:
        shown = self.progress[-MAX_PROGRESS_LINES:]
        hidden = len(self.progress) - len(shown)
        text = "\n".join(shown)
        if hidden:
            text = f"[{hidden} earlier lines]\n{text}"
        return text

    def _send_update(self, text: str, events: list[dict[str, Any]]) -> None:
        if self._on_update is None:
            return
        card = self.board.progress()
        details: dict[str, Any] = {"board": card["counts"], "progress": card}
        if events:
            details["subagentEvents"] = events
        self._on_update(
            AgentToolResult(
                content=[{"type": "text", "text": text}],
                details=details,
            )
        )

    def log(self, line: str) -> None:
        self.progress.append(line)
        if self._on_update is None:
            return
        events = self._stream.drain_for_update(flush_all_deltas=True)
        self._send_update(self._progress_text(), events)

    def _emit_pending(self, *, flush_all_deltas: bool) -> None:
        if self._on_update is None:
            return
        events = self._stream.drain_for_update(flush_all_deltas=flush_all_deltas)
        if events:
            self._send_update(self._progress_text(), events)

    def _push_status(
        self, actor: str, task_id: str | None, state: str, detail: str | None = None
    ) -> None:
        fields: dict[str, Any] = {"state": state}
        if detail is not None:
            fields["detail"] = _clip_output(detail)
        self._stream.push_event(actor, task_id, "status", fields)

    def _handle_agent_event(self, actor: str, task_id: str | None, event: Any) -> None:
        ev_type = getattr(event, "type", None)
        if ev_type == "message_update":
            assistant_ev = getattr(event, "assistant_message_event", None)
            a_type = getattr(assistant_ev, "type", None)
            delta = getattr(assistant_ev, "delta", "")
            delta_kind = (
                "thought_delta"
                if a_type == "thinking_delta"
                else "text_delta"
                if a_type == "text_delta"
                else None
            )
            if (
                delta_kind is not None
                and isinstance(delta, str)
                and delta
                and self._stream.push_delta(actor, task_id, delta_kind, delta)
            ):
                self._emit_pending(flush_all_deltas=False)
        elif ev_type == "message_end":
            message = getattr(event, "message", None)
            if getattr(message, "role", None) != "assistant":
                return
            usage = getattr(message, "usage", None)
            if usage is None:
                return
            inp = int(getattr(usage, "input", 0) or 0)
            out = int(getattr(usage, "output", 0) or 0)
            total = int(getattr(usage, "totalTokens", 0) or 0)
            cost_obj = getattr(usage, "cost", None)
            cost_total = float(getattr(cost_obj, "total", 0) or 0)
            if inp > 0 or out > 0 or total > 0 or cost_total > 0.0:
                self._stream.record_cumulative_usage(actor, task_id, inp, out, total, cost_total)
                self._emit_pending(flush_all_deltas=False)
        elif ev_type == "tool_execution_start":
            tool_call_id = str(getattr(event, "tool_call_id", ""))
            tool_name = str(getattr(event, "tool_name", ""))
            args = getattr(event, "args", None)
            self._stream.push_event(
                actor,
                task_id,
                "tool_start",
                {
                    "toolCallId": tool_call_id,
                    "toolName": tool_name,
                    "summary": _clip_output(progress_line(tool_name, args)),
                },
            )
            if tool_name == "board":
                self._emit_pending(flush_all_deltas=False)
        elif ev_type == "tool_execution_end":
            tool_call_id = str(getattr(event, "tool_call_id", ""))
            tool_name = str(getattr(event, "tool_name", ""))
            is_error = bool(getattr(event, "is_error", False))
            raw_text = _tool_result_text(getattr(event, "result", None))
            self._stream.push_event(
                actor,
                task_id,
                "tool_end",
                {
                    "toolCallId": tool_call_id,
                    "toolName": tool_name,
                    "isError": is_error,
                    "output": _clip_output(raw_text),
                },
            )
            self._emit_pending(flush_all_deltas=False)

    def _record(self, result: AgentResult) -> None:
        _add_usage(self.usage, result.usage)
        if result.model and self.model is None:
            self.model = result.model

    async def _run_task(self, task: BoardTask, worker: str) -> None:
        def on_tool_start(tool_name: str, args: Any) -> None:
            if tool_name != "board":
                self.log(f"{worker} {progress_line(tool_name, args)}")

        origin_extra: dict[str, Any] = {"actor": worker, "taskId": task.id}
        if self.tool_call_id:
            origin_extra["parentToolCallId"] = self.tool_call_id
        result = await self.executor.run_agent(
            worker_prompt(self.board, task, worker),
            label=f"swarm {worker}: {task.title}",
            timeout_ms=self.settings.timeout_seconds * 1000,
            on_tool_start=on_tool_start,
            on_event=lambda ev: self._handle_agent_event(worker, task.id, ev),
            origin_extra=origin_extra,
            local_tools=[
                _make_board_tool(
                    self.board,
                    worker,
                    self.log,
                    task_id=task.id,
                    on_status=self._push_status,
                )
            ],
        )
        self._record(result)
        task.usage = result.usage
        task.duration_ms = result.duration_ms
        detail: str | None = None
        if result.error:
            task.status = "failed"
            detail = f"the worker failed: {result.error}"
            task.error = detail
        else:
            task.status = "done"
            task.result = result.text or "(no text)"
        self._push_status(worker, task.id, task.status, detail)
        self.log(f"{worker} {task.status} {task.id}")

    async def _run_board(self) -> None:
        running: dict[asyncio.Task[None], tuple[BoardTask, str]] = {}
        try:
            while True:
                self.board.skip_blocked()
                free = [f"w{n}" for n in range(1, self.workers + 1)]
                for _, name in running.values():
                    free.remove(name)
                for task in self.board.ready():
                    if not free:
                        break
                    worker = free.pop(0)
                    task.status = "doing"
                    task.worker = worker
                    self._push_status(worker, task.id, "started", task.title)
                    self.log(f"{worker} start {task.id}: {task.title}")
                    running[asyncio.ensure_future(self._run_task(task, worker))] = (task, worker)
                if not running:
                    return
                done, _ = await asyncio.wait(running, return_when=asyncio.FIRST_COMPLETED)
                for finished in done:
                    task, worker = running.pop(finished)
                    error = finished.exception()
                    if error is not None:
                        task.status = "failed"
                        msg = f"the worker failed: {error}"
                        task.error = msg
                        self._push_status(worker, task.id, "failed", msg)
                        self.log(f"{worker} failed {task.id}")
        finally:
            for pending in running:
                pending.cancel()
            if running:
                await asyncio.gather(*running, return_exceptions=True)

    async def _verify(self, round_number: int) -> tuple[str, list[str]]:
        self._push_status("verifier", None, "verifier_start", f"round {round_number}")
        self.log(f"verifier start (round {round_number})")

        def on_tool_start(tool_name: str, args: Any) -> None:
            self.log(f"verifier {progress_line(tool_name, args)}")

        origin_extra: dict[str, Any] = {"actor": "verifier"}
        if self.tool_call_id:
            origin_extra["parentToolCallId"] = self.tool_call_id
        result = await self.executor.run_agent(
            verifier_prompt(self.board, self.params.verify),
            label="swarm verifier",
            timeout_ms=self.settings.timeout_seconds * 1000,
            tools=list(VERIFIER_TOOLS),
            on_tool_start=on_tool_start,
            on_event=lambda ev: self._handle_agent_event("verifier", None, ev),
            origin_extra=origin_extra,
        )
        self._record(result)
        if result.error:
            verdict, findings, text = "ERROR", [], f"The verifier failed: {result.error}"
        else:
            verdict, findings = parse_verdict(result.text)
            text = result.text or ""
        self.verdicts.append(
            {
                "round": round_number,
                "verdict": verdict,
                "findings": findings,
                "text": text,
                "usage": result.usage,
                "durationMs": round(result.duration_ms),
            }
        )
        self._push_status("verifier", None, "verifier_done", verdict)
        self.log(f"verifier {verdict}")
        return verdict, findings

    async def run(self) -> None:
        for round_number in range(self.settings.rounds + 1):
            await self._run_board()
            if not any(task.status == "done" for task in self.board.tasks.values()):
                self.log("verifier skipped (no completed tasks)")
                return
            verdict, findings = await self._verify(round_number)
            if verdict != "FAIL" or not findings or round_number == self.settings.rounds:
                return
            added = 0
            for index, finding in enumerate(findings[:MAX_FINDINGS_PER_ROUND], start=1):
                task = self.board.add(
                    _first_line(finding)[:120] or f"fix {index}",
                    finding,
                    [],
                    origin="verifier",
                    task_id=f"fix{round_number + 1}-{index}",
                )
                if isinstance(task, str):
                    self.dropped_findings.append(finding)
                else:
                    added += 1
            self.dropped_findings.extend(findings[MAX_FINDINGS_PER_ROUND:])
            if not added:
                return

    def result_text(self) -> str:
        last = self.verdicts[-1] if self.verdicts else None
        verdict = last["verdict"] if last else "NONE"
        rounds = len(self.verdicts)
        parts = [f"Swarm finished. Verifier: {verdict} (after {rounds} check(s)).", "", "Board:"]
        parts.append(self.board.render())
        for task in self.board.tasks.values():
            if task.status == "done" and task.result:
                parts += ["", f"Result of {task.id} ({task.worker}):", task.result.strip()]
        if last is not None:
            parts += ["", "Last verifier answer:", str(last["text"]).strip()]
        if self.dropped_findings:
            parts += ["", "Findings that did not fit on the board:"]
            parts += [f"- {finding}" for finding in self.dropped_findings]
        return "\n".join(parts)

    def table(self) -> dict[str, Any]:
        """The final board as a ``table`` block (X15): task, status, worker, time and tokens,
        at most ``BLOCK_MAX_ROWS`` rows. ``pi-rust`` makes the same block."""
        tasks = list(self.board.tasks.values())
        rows = []
        for task in tasks[:BLOCK_MAX_ROWS]:
            usage = task.usage or {}
            tokens = int(usage.get("input") or 0) + int(usage.get("output") or 0)
            rows.append(
                [
                    block_cell(f"{task.id} {task.title}"),
                    task.status,
                    task.worker or "-",
                    block_seconds(round(task.duration_ms)),
                    str(tokens),
                ]
            )
        table: dict[str, Any] = {
            "kind": "table",
            "title": "Board",
            "columns": [
                {"name": "Task"},
                {"name": "Status"},
                {"name": "Worker"},
                {"name": "Time", "align": "right"},
                {"name": "Tokens", "align": "right"},
            ],
            "rows": rows,
        }
        if len(tasks) > BLOCK_MAX_ROWS:
            table["more"] = len(tasks) - BLOCK_MAX_ROWS
        return table

    def details(self, duration_ms: float) -> dict[str, Any]:
        return {
            "progress": self.board.progress(),
            "blocks": [self.table()],
            "goal": self.params.goal[:200],
            "workers": self.workers,
            "model": self.model,
            "tasks": [
                {
                    "id": task.id,
                    "title": task.title,
                    "status": task.status,
                    "worker": task.worker,
                    "origin": task.origin,
                    "durationMs": round(task.duration_ms),
                    "usage": task.usage,
                }
                for task in self.board.tasks.values()
            ],
            "notes": len(self.board.notes),
            "verdicts": [
                {key: value for key, value in verdict.items() if key != "text"}
                for verdict in self.verdicts
            ],
            "usage": self.usage,
            "tokensUsed": int(self.usage.get("input", 0)) + int(self.usage.get("output", 0)),
            "durationMs": round(duration_ms),
        }


def _refusal(text: str) -> AgentToolResult:
    return AgentToolResult(content=[{"type": "text", "text": text}], details={"refused": True})


def create_swarm_tool(
    executor: SubagentExecutor,
    settings: SwarmSettings | None = None,
    *,
    command_only: bool = False,
    mode: bool = False,
) -> Any:
    """Return the ToolDefinition of ``swarm``.

    *command_only* (``[swarm] enabled`` is not set): the model has the tool only while the user
    has swarm mode on (``ToolDefinition.command_only``). *mode*: swarm mode is on, and the
    guidelines say so (``MODE_GUIDELINE``).
    """
    from pi_agent_core.extensions.types import ToolDefinition

    swarm_settings = settings or SwarmSettings()
    max_workers = swarm_settings.effective_max_workers
    max_plan_tasks = swarm_settings.effective_max_plan_tasks
    params_model = swarm_params_model(max_workers, max_plan_tasks)

    async def execute(
        tool_call_id: str, params: Any, signal: Any = None, on_update: Any = None
    ) -> AgentToolResult:
        if isinstance(executor, UnavailableSubagentExecutor):
            return _refusal(
                f"The swarm tool cannot run in this session: sub-agents are unavailable "
                f"({executor.reason})."
            )
        # Rule R2, as for ``task``: no gate, no workers.
        if getattr(executor, "gated", False) is not True:
            return _refusal(
                "The swarm tool cannot run in this session: the session gives no permission "
                "check for the workers' tool calls, and a worker does not run without one."
            )
        refusal = plan_refusal(params.tasks)
        if refusal is not None:
            return _refusal(refusal)
        if getattr(signal, "aborted", False):
            return AgentToolResult(
                content=[{"type": "text", "text": "The swarm was cancelled before it started."}],
                details={"cancelled": True},
            )
        run = SwarmRun(executor, params, swarm_settings, on_update, tool_call_id=tool_call_id)
        start = time.monotonic()
        try:
            await _abortable(run.run, signal)
        except _Aborted:
            run._emit_pending(flush_all_deltas=True)
            details = run.details((time.monotonic() - start) * 1000)
            details["cancelled"] = True
            return AgentToolResult(
                content=[
                    {"type": "text", "text": "The swarm was cancelled; every worker stopped."}
                ],
                details=details,
            )
        run._emit_pending(flush_all_deltas=True)
        details = run.details((time.monotonic() - start) * 1000)
        text, truncation = _cut(run.result_text())
        if truncation is not None:
            details["truncation"] = truncation
        return AgentToolResult(content=[{"type": "text", "text": text}], details=details)

    return ToolDefinition(
        name=NAME,
        description=SWARM_DESCRIPTION,
        parameters=params_model,
        execute=execute,
        label="Swarm",
        prompt_snippet="Run a job with parallel workers and a verifier on a shared task board",
        prompt_guidelines=[SWARM_GUIDELINE, MODE_GUIDELINE] if mode else [SWARM_GUIDELINE],
        # No annotations, as ``task``: workers write files and run commands.
        command_only=command_only,
    )


def command_prompt(job: str) -> str:
    """The user message of a ``/swarm <job>`` turn."""
    return f"{COMMAND_INSTRUCTION}\n\n{job.strip()}"
