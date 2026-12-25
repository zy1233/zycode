"""Plan mode: the model plans first, the user approves the plan, then the model writes code
(design: Claude Doc "Plan 模式设计", 2026-12-23; the user reversed decision D10 of
``docs/specs/2026-11-02-auto-mode-design.md`` on that day).

Plan mode sits on top of the permission mode of the session (its *base*: ``ask``, ``auto`` or
``always-approve``). While it is on, :func:`decide` answers before the base mode does, so
``always-approve`` does not skip it. The base mode is back when the user approves the plan or
leaves Plan mode.

* Plain Plan mode: ``edit`` and ``write`` are refused. The model gives the plan as text.
* PDD Plan mode (the PDD Kit environment is loaded): the plan is a file in ``plans/``, and the
  model may write contracts in source files after the user said yes, once for each file.

It is not a sandbox: a ``bash`` command that the user allows can still write files.

``crates/zycode-acp/src/plan.rs`` is the same module in ``pi-rust``: the rules and the texts here
and there are the same (``test_plan_mode.py``, ``tests/conformance/plan_mode/rules.json``).
"""

from __future__ import annotations

import difflib
import os
from collections.abc import Awaitable, Callable, Iterable, Mapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Literal

from pydantic import BaseModel, Field

from pi_agent_cli.config import PermissionMode
from pi_agent_core.coding_tools._base import CodingTool
from pi_agent_core.coding_tools.path_utils import resolve_to_cwd
from pi_agent_core.types import AgentToolResult, ToolAnnotations

# The value of the ``mode`` option and the ``modeId`` of Plan mode.
MODE_ID = "plan"
MODE_NAME = "Plan"
MODE_DESCRIPTION = "Plan first. Write code only after you approve the plan."
# The ``modeId`` that leaves Plan mode and keeps the base mode (the pager's "Plan off").
LEAVE_MODE_ID = "default"

# The custom entry that keeps Plan mode in the session file: ``{"on": bool}``.
ENTRY_TYPE = "plan_state"

COMMAND = "plan"
COMMAND_DESCRIPTION = "Plan first, write code after you approve the plan: /plan <task>, or on | off"
COMMAND_HINT = "<task> | on | off"
COMMAND_USAGE = (
    "Usage: /plan <task> plans that task. /plan on and /plan off turn Plan mode on and off for "
    "this session."
)
COMMAND_ON = (
    "Plan mode is on. The agent reads and plans; it writes no code until you approve the plan. "
    "Shell commands can still ask you, and a command that you allow can write files. /plan off "
    "leaves Plan mode."
)
COMMAND_OFF = "Plan mode is off. No plan was approved."

ENTER_NAME = "enter_plan"
ENTER_SNIPPET = "Turn on Plan mode: plan first, write code after the user approves"
ENTER_DESCRIPTION = (
    "Turn on Plan mode for this session. In Plan mode you read, ask and plan, and you write no "
    "code until the user approves the plan that you give with `submit_plan`."
)
ENTER_GUIDELINE = (
    "Call `enter_plan` before you write code when the task changes several files in ways that "
    "depend on each other, when the request leaves an important choice open, or when the change "
    "is hard to undo. Do not call it for a small change, a question, or when the user told you "
    "to go ahead."
)
ENTER_REASON = "Why a plan comes first, in one short sentence for the user."
SUBMIT_NAME = "submit_plan"
SUBMIT_SNIPPET = "Give the user the plan to approve (only in Plan mode)"
SUBMIT_DESCRIPTION = (
    "Give the user the finished plan to approve. Works only in Plan mode. Pass `plan` with the "
    "whole plan as Markdown, or, for a PDD Kit plan, `path` with the plan file in `plans/`. When "
    "the user approves, Plan mode ends and you can write code."
)
SUBMIT_PLAN = (
    "The whole plan as Markdown: what changes, in which files, in what order, and how you will "
    "check it."
)
SUBMIT_PATH = "Only with PDD Kit: the plan file, for example `plans/refunds/issue_refund.md`."

# The line of the system prompt while Plan mode is on.
MODE_GUIDELINE = (
    "Plan mode is on. Read, search and ask, then call `submit_plan` with a short plan: what "
    "changes, in which files, in what order, and how you will check it. Do not write code before "
    "the user approves the plan; do not write files with `bash` either."
)
# The line after it when the PDD Kit environment is loaded.
MODE_GUIDELINE_PDD = (
    "PDD Kit is on. For work that `pdd-kit-manual` sends to `pdd-plan`, follow that skill: write "
    "`plans/` and `research/`, and in source files write only signatures, contracts, specs and "
    "planning stubs, no implementation. Then call `submit_plan` with the `path` of the plan file. "
    "For small work, call `submit_plan` with `plan`."
)

REFUSED_EDIT = (
    "Plan mode is on, so no file was changed. Finish the plan and call `submit_plan`; you can "
    "write files after the user approves it."
)
REFUSED_SUBAGENT_EDIT = (
    "Plan mode is on, so a sub-agent cannot change files. Give the text back to the main agent."
)
REFUSED_SWARM = (
    "Plan mode is on, and `swarm` writes code. Finish the plan and call `submit_plan` first."
)
REFUSED_REMEMBER = (
    "Plan mode is on, so no note was saved. Call `remember` after the user approves the plan."
)
NOT_ON = (
    "Plan mode is not on, so there is no plan to approve. Go on with the work, or call "
    "`enter_plan` first."
)
ALREADY_ON = "Plan mode is on already. Go on with the plan."
USER_LEFT = "The user turned Plan mode off in this turn. Do not turn it on again; go on without it."
ENTERED = (
    "Plan mode is on. Read, search and ask what you need; write no code. When the plan is ready, "
    "call `submit_plan`."
)
NOT_APPROVED = (
    "The user did not approve the plan, so write no code for it. Stop now and wait for the user's "
    "next message; it says what to change."
)
NOT_APPROVED_LEFT = (
    "The user did not approve the plan and turned Plan mode off. Stop now and wait for the "
    "user's next message."
)

# The notes in the title of a question that Plan mode asks.
NOTE = "Plan mode"
NOTE_CONTRACT = "Plan mode: first change of this file"
NOTE_OUTSIDE = "Plan mode: outside the project"

# The option ids of the two questions. A yes counts only with an id of the question itself: a
# client can add options of its own (``zypi`` adds ``enable-always-approve``).
OPTION_APPROVE = "approve-plan"
OPTION_APPROVE_AUTO = "approve-plan-auto"
OPTION_KEEP_PLANNING = "reject-plan"
OPTION_ALLOW_FILE = "allow-file-in-plan"
OPTION_ALLOW_FILE_NAME = "Allow this file until the plan is approved"

MAX_PLAN_CHARS = 200_000
MAX_REASON_CHARS = 200
_MAX_OPEN_QUESTIONS = 20
# The folders of a PDD Kit project that a plan writes without a question.
_PDD_FOLDERS = ("plans", "research", ".pdd-kit")
_PLAN_FOLDER = "plans"

# --------------------------------------------------------------------------- the rules


@dataclass(frozen=True)
class PlanCall:
    """One tool call for the rules. *harmless*: the tool declares itself so (Invariant 8)."""

    name: str
    args: Mapping[str, Any]
    harmless: bool = False
    subagent: bool = False


@dataclass(frozen=True)
class PlanContext:
    """What the rules know of the session.

    *pdd*: the PDD Kit environment is loaded. *allowed*: the files (real paths) that the user
    allowed until the plan is approved.
    """

    cwd: str
    pdd: bool
    base: PermissionMode
    allowed: frozenset[str] = frozenset()


@dataclass(frozen=True)
class PlanVerdict:
    """``run``: with no question. ``base``: the base mode decides, as if Plan mode were off.
    ``read_only_shell``: run it when the Auto rules (not the model) show that the command only
    reads, else ask. ``ask``: with the note; with a *file*, the user can allow it until the plan
    is approved. ``refuse``: with this text for the model."""

    kind: Literal["run", "base", "read_only_shell", "ask", "refuse"]
    note: str = NOTE
    file: str | None = None
    text: str = ""


_RUN = PlanVerdict("run")
_BASE = PlanVerdict("base")
_ASK = PlanVerdict("ask")


def _refuse(text: str) -> PlanVerdict:
    return PlanVerdict("refuse", text=text)


def decide(call: PlanCall, context: PlanContext) -> PlanVerdict:
    """Plan mode's answer for one call. Anything that it does not know is asked about."""
    if call.name in ("edit", "write"):
        return _decide_edit(call, context)
    if call.name == "swarm":
        return _refuse(REFUSED_SWARM)
    if call.name == "remember":
        return _refuse(REFUSED_REMEMBER)
    if call.harmless:
        return _RUN
    if call.name == "bash":
        command = call.args.get("command")
        if context.pdd and isinstance(command, str) and is_pdd_check(command):
            return _BASE
        return _ASK if context.base == "ask" else PlanVerdict("read_only_shell")
    # Each call inside them comes back here.
    if call.name in ("task", "workflow", "codemode", "advisor"):
        return _BASE
    return _ASK


def _decide_edit(call: PlanCall, context: PlanContext) -> PlanVerdict:
    if call.subagent:
        return _refuse(REFUSED_SUBAGENT_EDIT)
    if not context.pdd:
        return _refuse(REFUSED_EDIT)
    real = real_target(call.args.get("path"), context.cwd)
    if real is None:
        return _ASK
    root = os.path.realpath(context.cwd)
    if any(_is_below(real, os.path.join(root, folder)) for folder in _PDD_FOLDERS):
        return _RUN
    if not _is_below(real, root):
        return PlanVerdict("ask", note=NOTE_OUTSIDE)
    if real in context.allowed:
        return _RUN
    return PlanVerdict("ask", note=NOTE_CONTRACT, file=real)


def _is_below(path: str, folder: str) -> bool:
    folder_path = Path(folder)
    return folder_path in Path(path).parents


def real_target(path: object, cwd: str) -> str | None:
    """The real file (links followed, also for a part that does not exist yet) that ``edit`` or
    ``write`` changes for *path*; ``None`` for no usable path."""
    if not isinstance(path, str) or not path.strip() or "\0" in path:
        return None
    try:
        return os.path.realpath(resolve_to_cwd(path, cwd))
    except (OSError, ValueError):
        return None


_SHELL_CHARS = frozenset(";|&<>`$(){}\n\r\\#!\"'~")


def is_pdd_check(command: str) -> bool:
    """Whether a command is one PDD Kit check with nothing else: ``pdd-kit tool ...`` (not an
    install or an update), ``cargo verus ...`` or ``cargo-verus ...``. A character that the
    shell gives a meaning makes it something else."""
    if any(char in _SHELL_CHARS for char in command):
        return False
    words = command.split()
    if words[:2] == ["pdd-kit", "tool"]:
        rest = words[2:]
        return bool(rest) and not any(word in ("install", "update") for word in rest)
    return words[:2] == ["cargo", "verus"] or words[:1] == ["cargo-verus"]


# --------------------------------------------------------------------------- the state


@dataclass(frozen=True)
class Change:
    path: str
    added: int
    removed: int


class PlanState:
    """Plan mode of one session."""

    def __init__(self, on: bool = False) -> None:
        self._on = on
        # Plan mode was on when the session opened, so the list of changes starts there.
        self.was_restored = on
        # The user left Plan mode since their last message: the model may not enter it again.
        self.left_by_user = False
        self._allowed: set[str] = set()
        # The text of each file before its first change in Plan mode; ``None``: no file then.
        self._originals: dict[str, str | None] = {}
        # The lines of the system prompt while Plan mode is on. The list object is the
        # ``prompt_guidelines`` of the ``submit_plan`` tool, so a change shows in the next prompt.
        self.guidelines: list[str] = []
        self._pdd = False
        self._set_guidelines()

    @classmethod
    def restored(cls, entries: Iterable[Any]) -> PlanState:
        """Plan mode when a session opens: the last ``plan_state`` entry of the file. A session
        that was planning goes on planning: else its start mode could let code through that no
        user approved."""
        on = False
        for entry in entries:
            if getattr(entry, "customType", None) == ENTRY_TYPE:
                data = getattr(entry, "data", None)
                on = isinstance(data, Mapping) and data.get("on") is True
        return cls(on)

    @property
    def on(self) -> bool:
        return self._on

    @property
    def pdd(self) -> bool:
        """The PDD Kit environment is loaded (set when the session is built)."""
        return self._pdd

    @pdd.setter
    def pdd(self, value: bool) -> None:
        self._pdd = value
        self._set_guidelines()

    def _set_guidelines(self) -> None:
        lines = [MODE_GUIDELINE] if self._on else []
        if self._on and self._pdd:
            lines.append(MODE_GUIDELINE_PDD)
        self.guidelines[:] = lines

    def set(self, on: bool) -> bool:
        """Turn Plan mode on or off; ``True`` when that changed it. What it knew of the files
        goes."""
        if self._on == on:
            return False
        self._on = on
        self.was_restored = False
        self._allowed.clear()
        self._originals.clear()
        self._set_guidelines()
        return True

    @property
    def allowed(self) -> frozenset[str]:
        return frozenset(self._allowed)

    def allow_file(self, file: str) -> None:
        self._allowed.add(file)

    def note_change(self, file: str) -> None:
        """Keep the text of a file before its first change in Plan mode."""
        if file not in self._originals:
            self._originals[file] = _read_lossy(file)

    def changes(self, cwd: str) -> list[Change]:
        """The files that ``edit`` and ``write`` changed in Plan mode, with the lines added and
        removed."""
        root = os.path.realpath(cwd)
        changes: list[Change] = []
        for file, before in sorted(self._originals.items()):
            now = _read_lossy(file)
            if now == before:
                continue
            added, removed = _line_counts(before or "", now or "")
            shown = os.path.relpath(file, root) if _is_below(file, root) else file
            changes.append(Change(shown.replace("\\", "/"), added, removed))
        return changes


def entry_data(on: bool) -> dict[str, bool]:
    """The data of a ``plan_state`` entry."""
    return {"on": on}


def _read_lossy(path: str) -> str | None:
    try:
        return Path(path).read_bytes().decode("utf-8", errors="replace")
    except OSError:
        return None


def _line_counts(before: str, after: str) -> tuple[int, int]:
    diff = difflib.unified_diff(
        before.splitlines(keepends=True), after.splitlines(keepends=True), n=0
    )
    added = removed = 0
    # The first two lines are the file headers.
    for i, line in enumerate(diff):
        if i < 2:
            continue
        added += line.startswith("+")
        removed += line.startswith("-")
    return added, removed


# --------------------------------------------------------------------------- the plan

# How ready a plan is (``planStatus`` of PDD Kit): the first line of a PDD plan says it.
# ``plain``: text with no PDD status line.
PlanStatus = Literal["plain", "draft", "ready"]


def _lines(text: str) -> list[str]:
    return [line.removesuffix("\r") for line in text.split("\n")]


def plan_status(markdown: str) -> PlanStatus:
    first = _lines(markdown.lstrip())[0]
    if first[:7].lower() != "status:":
        return "plain"
    value = first[7:].strip(" \t").removesuffix(".").lower()
    if value == "draft":
        return "draft"
    return "ready" if value == "ready to prove" else "plain"


def open_questions(markdown: str) -> list[str]:
    """The questions of ``## Decisions`` that nobody answered: each top-level item of the list
    with a question mark and no ``**Answer:**``, on one line."""
    items: list[str] = []
    current: list[str] = []
    inside = False

    def close() -> None:
        if current:
            items.append(" ".join(current))
            current.clear()

    for line in _lines(markdown):
        if line.startswith(("# ", "## ")):
            close()
            inside = line.rstrip() == "## Decisions"
        elif not inside:
            continue
        elif line.startswith(("- ", "* ")):
            close()
            current.append(line[2:].strip())
        elif line.startswith((" ", "\t")) and line.strip():
            if current:
                current.append(line.strip())
        else:
            close()
    close()
    unanswered = [item for item in items if "?" in item and "**Answer:**" not in item]
    return unanswered[:_MAX_OPEN_QUESTIONS]


@dataclass(frozen=True)
class Submitted:
    """A plan that the model gave: the text the user sees is the text that was read.
    *pdd_path*: the PDD plan file, relative to the project (``plans/<key>.md``)."""

    text: str
    pdd_path: str | None
    status: PlanStatus


def read_submission(plan: str, path: str, cwd: str, pdd: bool) -> Submitted:
    """The arguments of ``submit_plan``: exactly one of *plan* and *path*. The file is read from
    disk. ``ValueError`` (its text is for the model) for anything else."""
    pdd_path: str | None = None
    if plan.strip() and path.strip():
        raise ValueError("Give `plan` or `path`, not both.")
    if plan.strip():
        text = plan
    elif not path.strip():
        raise ValueError(
            "Give `plan` with the plan as Markdown, or `path` with a PDD Kit plan file."
        )
    else:
        if not pdd:
            raise ValueError(
                "`path` is for a PDD Kit plan, and PDD Kit is not on in this session. Give the "
                "plan as text in `plan`."
            )
        root = os.path.realpath(cwd)
        real = real_target(path, cwd)
        if (
            real is None
            or not _is_below(real, os.path.join(root, _PLAN_FOLDER))
            or Path(real).suffix != ".md"
        ):
            raise ValueError("`path` must be a `.md` file in the `plans/` folder of the project.")
        try:
            text = Path(real).read_bytes().decode("utf-8")
        except (OSError, ValueError):
            raise ValueError(f"The plan file could not be read: {path}") from None
        if not text.strip():
            raise ValueError(f"The plan file is empty: {path}")
        pdd_path = os.path.relpath(real, root).replace("\\", "/")
    if len(text) > MAX_PLAN_CHARS:
        raise ValueError(f"The plan is too long. The limit is {MAX_PLAN_CHARS} characters.")
    # Only a file of ``plans/`` can be a plan to prove: text in the call has passed no check.
    status: PlanStatus = "plain"
    if pdd_path is not None:
        status = plan_status(text)
        if status == "plain":
            status = "draft"
    return Submitted(text, pdd_path, status)


def save_plan(home: Path, session_id: str, text: str) -> Path | None:
    """Save the text of a plain plan in ``<home>/plans/``; ``None`` when that failed."""
    folder = home / _PLAN_FOLDER
    try:
        folder.mkdir(parents=True, exist_ok=True)
        for n in range(1, 1000):
            path = folder / f"{session_id}-{n}.md"
            try:
                with path.open("x", encoding="utf-8", newline="") as file:
                    file.write(text)
            except FileExistsError:
                continue
            return path
    except (OSError, ValueError):
        return None
    return None


@dataclass(frozen=True)
class Question:
    """The question about a plan, for ``session/request_permission``.

    *offer_auto*: offer "and use Auto", only when the base mode is ``ask``. *markdown*: the
    plan, then the open questions and the changed files.
    """

    title: str
    approve: str
    offer_auto: bool
    markdown: str
    raw_input: dict[str, str] = field(default_factory=dict)


_TITLES: dict[PlanStatus, str] = {
    "ready": "Plan ready to prove",
    "draft": "Plan (draft: not reviewed or not checked)",
    "plain": "Plan ready",
}


def question(
    submitted: Submitted,
    path: str | None,
    pdd: bool,
    base: PermissionMode,
    changes: Iterable[Change] = (),
    partial: bool = False,
) -> Question:
    """Build the question. *path* is what the user can open: the PDD plan or the saved copy."""
    open_items = open_questions(submitted.text) if submitted.pdd_path is not None else []
    if submitted.status == "ready":
        approve = "Prove it with these assumptions" if open_items else "Prove this plan"
    elif submitted.status == "draft":
        approve = "Implement it, do not prove it"
    else:
        approve = "Implement it, then check it with PDD Kit" if pdd else "Start implementing"
    markdown = submitted.text.rstrip()
    if open_items:
        markdown += "\n\n---\n\n**Open questions (the plan assumes an answer):**\n"
        markdown += "".join(f"\n- {item}" for item in open_items)
    changes = list(changes)
    if changes:
        since = " since this session was opened" if partial else ""
        markdown += f"\n\n---\n\n**Files changed in Plan mode{since}:**\n"
        markdown += "".join(f"\n- `{c.path}` +{c.added} -{c.removed}" for c in changes)
    raw_input = {"path": path} if path is not None else {}
    return Question(
        title=_TITLES[submitted.status],
        approve=approve,
        offer_auto=base == "ask",
        markdown=markdown,
        raw_input={**raw_input, "plan": markdown},
    )


OptionKind = Literal["allow_once", "allow_always", "reject_once"]


def question_options(asked: Question) -> list[tuple[str, str, OptionKind]]:
    """The options (id, name, kind) of the question. Exactly one is ``allow_once``: a client with
    one "Allow" button takes that one, and it never changes the base mode."""
    options: list[tuple[str, str, OptionKind]] = [(OPTION_APPROVE, asked.approve, "allow_once")]
    if asked.offer_auto:
        options.append((OPTION_APPROVE_AUTO, f"{asked.approve}, and use Auto", "allow_always"))
    options.append((OPTION_KEEP_PLANNING, "Keep planning", "reject_once"))
    return options


def approved_text(submitted: Submitted, path: str | None, pdd: bool) -> str:
    """The result for the model when the user approved the plan."""
    if submitted.pdd_path is not None and submitted.status == "ready":
        return (
            f"The user asked to prove `{submitted.pdd_path}` under its recorded assumptions. Plan "
            "mode is off. Record `approved` for this plan with `pdd-kit tool progress record`, "
            "then go on with the `pdd-prove` skill."
        )
    if submitted.pdd_path is not None:
        return (
            f"The user approved implementing `{submitted.pdd_path}`. This is not a request to "
            "prove it: its status is not `ready to prove`, so do not record `approved` and do not "
            "call anything proven. Plan mode is off. Implement the plan, run the tests and the "
            "checks, and say which guarantees are only tested."
        )
    text = "The user approved the plan. Plan mode is off. Implement it now."
    if path is not None:
        text += f" The plan is saved in {path}."
    if pdd:
        text += (
            " After that, check the code with PDD Kit: start with the `pdd-kit-manual` skill, run "
            "its tests and checks, and say what is proven and what is only tested."
        )
    return text


# --------------------------------------------------------------------------- the command


def parse_command(args: str) -> tuple[Literal["usage", "on", "off", "task"], str]:
    """What ``/plan <args>`` asks for, and the task."""
    args = args.strip()
    match args.lower():
        case "":
            return "usage", ""
        case "on":
            return "on", ""
        case "off":
            return "off", ""
    return "task", args


def command_prompt(task: str) -> str:
    """The user's message for ``/plan <task>``."""
    return f"Plan this task. Do not implement it before I approve the plan.\n\n{task}"


# --------------------------------------------------------------------------- the tools


class EnterPlanParams(BaseModel):
    reason: str = Field(max_length=MAX_REASON_CHARS, description=ENTER_REASON)


class SubmitPlanParams(BaseModel):
    plan: str = Field(default="", description=SUBMIT_PLAN)
    path: str = Field(default="", description=SUBMIT_PATH)


@dataclass(frozen=True)
class PlanHost:
    """What the two tools need of the session. *enter* gives the text for the model; *submit*
    puts a plan to the user. Both raise ``ValueError`` with a text for the model."""

    state: PlanState
    enter: Callable[[str], Awaitable[str]]
    submit: Callable[[str, SubmitPlanParams], Awaitable[AgentToolResult]]


# They change only the agent's own state. ``submit_plan``: its question is the approval itself.
_OWN_STATE: ToolAnnotations = {"destructiveHint": False, "openWorldHint": False}


def create_plan_tools(host: PlanHost) -> list[CodingTool]:
    """``enter_plan`` and ``submit_plan`` of one session."""

    async def enter(
        tool_call_id: str, params: EnterPlanParams, signal: Any = None, on_update: Any = None
    ) -> AgentToolResult:
        text = await host.enter(params.reason)
        return AgentToolResult(content=[{"type": "text", "text": text}], details=None)

    async def submit(
        tool_call_id: str, params: SubmitPlanParams, signal: Any = None, on_update: Any = None
    ) -> AgentToolResult:
        return await host.submit(tool_call_id, params)

    # Sequential: the calls after them in the same message are judged in the new mode.
    return [
        CodingTool(
            name=ENTER_NAME,
            description=ENTER_DESCRIPTION,
            label="Enter Plan mode",
            parameters=EnterPlanParams,
            execute_fn=enter,
            execution_mode="sequential",
            prompt_snippet=ENTER_SNIPPET,
            prompt_guidelines=[ENTER_GUIDELINE],
            annotations=_OWN_STATE,
        ),
        CodingTool(
            name=SUBMIT_NAME,
            description=SUBMIT_DESCRIPTION,
            label="Submit the plan",
            parameters=SubmitPlanParams,
            execute_fn=submit,
            execution_mode="sequential",
            prompt_snippet=SUBMIT_SNIPPET,
            prompt_guidelines=host.state.guidelines,
            annotations=_OWN_STATE,
        ),
    ]
