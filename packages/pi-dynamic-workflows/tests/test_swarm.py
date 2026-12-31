"""The ``swarm`` tool (``docs/specs/2026-12-21-swarm-v1-design.md``, M4 version 1).

The expected behaviour comes from sections 2 to 4 of that spec: workers run in parallel up to
``workers``, a task waits for its ``depends_on``, a failed task skips the tasks that wait for it,
the verifier's findings become new tasks for ``rounds`` rounds, each tool call of a worker goes
through the session's gate except the in-memory ``board`` tool, with no gate the tool refuses,
a cancel stops every worker, and the usage of every agent is in ``details``.
"""

from __future__ import annotations

import asyncio
import re
from collections.abc import Callable
from pathlib import Path
from typing import Any

import pytest
from pi_dynamic_workflows import activate
from pi_dynamic_workflows.subagent import HarnessSubagentExecutor
from pi_dynamic_workflows.swarm import (
    COMMAND_DESCRIPTION,
    COMMAND_INSTRUCTION,
    COMMAND_OFF,
    COMMAND_ON,
    COMMAND_USAGE,
    MODE_GUIDELINE,
    SWARM_DESCRIPTION,
    SWARM_GUIDELINE,
    SwarmParams,
    SwarmSettings,
    SwarmTaskSpec,
    create_swarm_tool,
    parse_verdict,
    plan_refusal,
)

from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import Usage
from pi_agent_core.tests.mock_stream import _base_partial
from pi_agent_core.types import DoneEvent, ErrorEvent, Model, StartEvent


def _stream(model: Any, content: list[Any], stop: str) -> Any:
    partial = _base_partial(model, content)
    partial.stopReason = stop
    partial.usage = Usage(input=20, output=7)
    events = AssistantMessageEventStream()
    events.push(StartEvent(partial=partial.model_copy(deep=True)))
    events.push(DoneEvent(partial=partial.model_copy(deep=True), reason=stop))
    events.set_final_message(partial)
    events.end()
    return events


def _error(model: Any, message: str) -> Any:
    partial = _base_partial(model)
    partial.stopReason = "error"
    partial.errorMessage = message
    events = AssistantMessageEventStream()
    events.push(StartEvent(partial=partial.model_copy(deep=True)))
    events.push(
        ErrorEvent(partial=partial.model_copy(deep=True), reason="error", error_message=message)
    )
    events.set_final_message(partial)
    events.end()
    return events


def _prompt_of(context: Any) -> str:
    content = context.messages[0].content
    if isinstance(content, str):
        return content
    return "".join(block.get("text", "") for block in content if isinstance(block, dict))


def _role(prompt: str) -> str:
    """``verifier`` or the task id of a worker's prompt."""
    if prompt.startswith("You are the verifier"):
        return "verifier"
    match = re.search(r"Your task \(([^)]+)\)", prompt)
    assert match, prompt
    return match.group(1)


def _call(name: str, args: dict[str, Any], call_id: str = "call_1") -> dict[str, Any]:
    return {"type": "toolCall", "id": call_id, "name": name, "arguments": args}


Script = Callable[[str, str, int], Any]


class _Llm:
    """Runs *script(role, prompt, turn)* for each model call; it returns a text (the answer),
    a tool-call dict (one call, then the next turn), or an ``Exception`` (a provider error).
    ``turn`` counts the tool results already in the context."""

    def __init__(self, script: Script) -> None:
        self.script = script
        self.prompts: dict[str, list[str]] = {}
        self.tools: dict[str, set[str]] = {}

    async def __call__(self, model: Any, context: Any, options: Any = None) -> Any:
        prompt = _prompt_of(context)
        role = _role(prompt)
        turn = sum(1 for m in context.messages if getattr(m, "role", None) == "toolResult")
        if turn == 0:
            self.prompts.setdefault(role, []).append(prompt)
            self.tools[role] = {t.name for t in (context.tools or [])}
        step = self.script(role, prompt, turn)
        if asyncio.iscoroutine(step):
            step = await step
        if isinstance(step, Exception):
            return _error(model, str(step))
        if isinstance(step, dict):
            return _stream(model, [step], "toolUse")
        return _stream(model, [{"type": "text", "text": step}], "stop")


class _Gate:
    def __init__(self) -> None:
        self.calls: list[tuple[str, Any]] = []

    async def __call__(self, tool_call_id: str, tool_name: str, tool_input: Any, *, origin=None):
        self.calls.append((tool_name, origin))
        return None


def _executor(llm: Any, cwd: Path, gate: Any = None) -> HarnessSubagentExecutor:
    return HarnessSubagentExecutor(
        stream_fn=llm,
        parent_model=Model(provider="mock", model_id="m1"),
        cwd=str(cwd),
        tool_call_gate=gate,
    )


def _params(*tasks: tuple[str, list[str]], workers: int | None = None) -> SwarmParams:
    return SwarmParams(
        goal="Build the thing.",
        tasks=[
            SwarmTaskSpec(
                id=task_id, title=f"do {task_id}", prompt=f"job {task_id}", depends_on=deps
            )
            for task_id, deps in tasks
        ],
        verify="Run the tests.",
        workers=workers,
    )


def _text(result: Any) -> str:
    return result.content[0]["text"]


def _simple(role: str, prompt: str, turn: int) -> str:
    return "PASS" if role == "verifier" else f"Did {role}."


async def test_two_tasks_and_a_pass(tmp_path: Path) -> None:
    llm = _Llm(_simple)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()))

    result = await tool.execute("tc", _params(("t1", []), ("t2", [])))

    assert "Verifier: PASS" in _text(result)
    assert "Did t1." in _text(result) and "Did t2." in _text(result)
    statuses = {task["id"]: task["status"] for task in result.details["tasks"]}
    assert statuses == {"t1": "done", "t2": "done"}
    # Two workers and one verifier, each 20 + 7 tokens (rule R6: all of it is in details).
    assert (result.details["usage"]["input"], result.details["usage"]["output"]) == (60, 21)
    assert result.details["tokensUsed"] == 81
    assert [v["verdict"] for v in result.details["verdicts"]] == ["PASS"]
    assert result.details["model"] == "mock/m1"


async def test_workers_run_at_the_same_time(tmp_path: Path) -> None:
    started: set[str] = set()
    both = asyncio.Event()

    async def script(role: str, prompt: str, turn: int) -> str:
        if role == "verifier":
            return "PASS"
        started.add(role)
        if len(started) == 2:
            both.set()
        await asyncio.wait_for(both.wait(), timeout=5)
        return f"Did {role}."

    tool = create_swarm_tool(_executor(_Llm(script), tmp_path, _Gate()))
    result = await tool.execute("tc", _params(("t1", []), ("t2", [])))

    assert started == {"t1", "t2"}
    assert "Verifier: PASS" in _text(result)


async def test_no_more_workers_than_the_limit(tmp_path: Path) -> None:
    running = 0
    peak = 0

    async def script(role: str, prompt: str, turn: int) -> str:
        nonlocal running, peak
        if role == "verifier":
            return "PASS"
        running += 1
        peak = max(peak, running)
        await asyncio.sleep(0.01)
        running -= 1
        return f"Did {role}."

    tool = create_swarm_tool(_executor(_Llm(script), tmp_path, _Gate()))
    await tool.execute("tc", _params(("t1", []), ("t2", []), ("t3", []), workers=2))
    assert peak == 2

    peak = 0
    tool = create_swarm_tool(_executor(_Llm(script), tmp_path, _Gate()), SwarmSettings(workers=1))
    await tool.execute("tc", _params(("t1", []), ("t2", []), ("t3", [])))
    assert peak == 1


async def test_a_task_waits_for_its_dependency_and_sees_its_result(tmp_path: Path) -> None:
    llm = _Llm(_simple)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()))

    await tool.execute("tc", _params(("t2", ["t1"]), ("t1", [])))

    (prompt,) = llm.prompts["t2"]
    assert "[done] t1: do t1" in prompt and "Did t1." in prompt
    assert "[done] t1" in llm.prompts["verifier"][0] and "[done] t2" in llm.prompts["verifier"][0]


async def test_verifier_skipped_when_every_task_failed(tmp_path: Path) -> None:
    """When zero tasks completed, skip the verifier instead of burning a full verifier run."""

    def script(role: str, prompt: str, turn: int) -> Any:
        if role == "verifier":
            raise AssertionError("verifier must not run when no task completed")
        return RuntimeError("timeout")

    llm = _Llm(script)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()))
    result = await tool.execute("tc", _params(("t1", []), ("t2", ["t1"])))

    statuses = {task["id"]: task["status"] for task in result.details["tasks"]}
    assert statuses == {"t1": "failed", "t2": "skipped"}
    assert "verifier" not in llm.prompts
    assert result.details["verdicts"] == []
    assert "Verifier: NONE (after 0 check(s))." in _text(result)


def test_worker_and_verifier_prompts_constrain_search_scope() -> None:
    """Workers and the verifier must stay inside cwd and never hunt for reports in ~ or OneDrive."""
    from pi_dynamic_workflows.swarm import (
        VERIFIER_SCOPE_RULES,
        WORKER_SCOPE_RULES,
        Board,
        BoardTask,
        verifier_prompt,
        worker_prompt,
    )

    task = BoardTask(id="t1", title="Check", prompt="Inspect src", depends_on=[], origin="plan")
    board = Board(goal="Audit repo", tasks={"t1": task})
    w_prompt = worker_prompt(board, task, "w1")
    v_prompt = verifier_prompt(board, "Check findings")

    assert WORKER_SCOPE_RULES in w_prompt
    assert VERIFIER_SCOPE_RULES in v_prompt
    assert "OneDrive" in w_prompt and "~/.zycode" in w_prompt
    assert "unless the goal, your task or a tool result names a path there" in w_prompt
    assert "never saved as files" in v_prompt and "OneDrive" in v_prompt
    assert "unless the goal, your task or a tool result names a path there" in v_prompt


async def test_a_failed_task_skips_the_tasks_that_wait_for_it(tmp_path: Path) -> None:
    def script(role: str, prompt: str, turn: int) -> Any:
        if role == "t1":
            return RuntimeError("provider down")
        return _simple(role, prompt, turn)

    llm = _Llm(script)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()))
    result = await tool.execute("tc", _params(("t1", []), ("t2", ["t1"]), ("t3", [])))

    statuses = {task["id"]: task["status"] for task in result.details["tasks"]}
    assert statuses == {"t1": "failed", "t2": "skipped", "t3": "done"}
    assert "t2" not in llm.prompts
    assert "provider down" in _text(result)


async def test_verifier_findings_become_tasks_for_another_round(tmp_path: Path) -> None:
    checks = 0

    def script(role: str, prompt: str, turn: int) -> str:
        nonlocal checks
        if role == "verifier":
            checks += 1
            return "FAIL\n- src/a.py: the parser drops the last line" if checks == 1 else "PASS"
        return f"Did {role}."

    llm = _Llm(script)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()))
    result = await tool.execute("tc", _params(("t1", [])))

    assert "fix1-1" in llm.prompts
    assert "the parser drops the last line" in llm.prompts["fix1-1"][0]
    assert [v["verdict"] for v in result.details["verdicts"]] == ["FAIL", "PASS"]
    origins = {task["id"]: task["origin"] for task in result.details["tasks"]}
    assert origins == {"t1": "plan", "fix1-1": "verifier"}


async def test_rounds_limit_the_fix_rounds(tmp_path: Path) -> None:
    def script(role: str, prompt: str, turn: int) -> str:
        return "FAIL\n- still broken" if role == "verifier" else f"Did {role}."

    llm = _Llm(script)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()), SwarmSettings(rounds=1))
    result = await tool.execute("tc", _params(("t1", [])))
    assert len(result.details["verdicts"]) == 2
    assert "Verifier: FAIL (after 2 check(s))" in _text(result)

    llm = _Llm(script)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()), SwarmSettings(rounds=0))
    result = await tool.execute("tc", _params(("t1", [])))
    assert len(result.details["verdicts"]) == 1
    assert set(llm.prompts) == {"t1", "verifier"}


async def test_the_verifier_gets_only_read_tools_and_bash(tmp_path: Path) -> None:
    llm = _Llm(_simple)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()))
    await tool.execute("tc", _params(("t1", [])))

    assert llm.tools["verifier"] == {"read", "grep", "find", "ls", "bash"}
    assert {"edit", "write", "bash", "board"} <= llm.tools["t1"]
    # Depth one: no sub-agent tools for a worker.
    assert not {"task", "workflow", "swarm"} & llm.tools["t1"]


async def test_workers_use_the_board_and_board_calls_skip_the_gate(tmp_path: Path) -> None:
    def script(role: str, prompt: str, turn: int) -> Any:
        if role == "verifier":
            return "PASS"
        if role == "t1":
            steps = [
                _call("board", {"action": "note", "text": "I own src/a.py"}),
                _call("board", {"action": "add", "title": "write docs", "prompt": "docs job"}),
                _call("write", {"path": str(tmp_path / "a.txt"), "content": "x\n"}),
            ]
            return steps[turn] if turn < len(steps) else "Did t1."
        return f"Did {role}."

    llm = _Llm(script)
    gate = _Gate()
    tool = create_swarm_tool(_executor(llm, tmp_path, gate))
    result = await tool.execute("tc", _params(("t1", [])))

    assert "a1" in llm.prompts and "docs job" in llm.prompts["a1"][0]
    assert "- w1: I own src/a.py" in llm.prompts["a1"][0]
    assert [name for name, _ in gate.calls] == ["write"]
    (_, origin) = gate.calls[0]
    assert origin["kind"] == "subagent" and origin["label"].startswith("swarm w1")
    assert (tmp_path / "a.txt").read_text() == "x\n"
    assert result.details["notes"] == 1


async def test_without_a_gate_the_swarm_is_refused(tmp_path: Path) -> None:
    llm = _Llm(_simple)
    tool = create_swarm_tool(_executor(llm, tmp_path, gate=None))
    result = await tool.execute("tc", _params(("t1", [])))
    assert result.details == {"refused": True}
    assert "no permission check" in _text(result)
    assert llm.prompts == {}


@pytest.mark.parametrize(
    ("tasks", "words"),
    [
        ([("t1", []), ("t1", [])], "more than once"),
        ([("t1", ["t9"])], "not on the board"),
        ([("t1", ["t2"]), ("t2", ["t1"])], "circle"),
    ],
)
def test_a_bad_plan_is_refused(tasks: list[tuple[str, list[str]]], words: str) -> None:
    specs = [SwarmTaskSpec(id=i, title="t", prompt="p", depends_on=d) for i, d in tasks]
    refusal = plan_refusal(specs)
    assert refusal is not None and words in refusal


async def test_a_bad_plan_runs_nothing(tmp_path: Path) -> None:
    llm = _Llm(_simple)
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()))
    result = await tool.execute("tc", _params(("t1", ["t2"]), ("t2", ["t1"])))
    assert result.details == {"refused": True}
    assert llm.prompts == {}


class _Signal:
    def __init__(self) -> None:
        self._event = asyncio.Event()

    @property
    def aborted(self) -> bool:
        return self._event.is_set()

    def abort(self) -> None:
        self._event.set()

    async def wait_aborted(self) -> None:
        await self._event.wait()


async def test_a_cancel_stops_every_worker(tmp_path: Path) -> None:
    started: set[str] = set()
    stopped: set[str] = set()
    both = asyncio.Event()

    async def script(role: str, prompt: str, turn: int) -> str:
        started.add(role)
        if len(started) == 2:
            both.set()
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            stopped.add(role)
            raise
        return ""

    tool = create_swarm_tool(_executor(_Llm(script), tmp_path, _Gate()))
    signal = _Signal()
    call = asyncio.ensure_future(tool.execute("tc", _params(("t1", []), ("t2", [])), signal))
    await asyncio.wait_for(both.wait(), timeout=10)

    signal.abort()
    result = await asyncio.wait_for(call, timeout=10)

    assert "cancelled" in _text(result)
    assert result.details["cancelled"] is True
    assert stopped == {"t1", "t2"}


async def test_progress_lines_name_the_worker(tmp_path: Path) -> None:
    def script(role: str, prompt: str, turn: int) -> Any:
        if role == "t1" and turn == 0:
            return _call("ls", {"path": "."})
        return _simple(role, prompt, turn)

    updates: list[str] = []
    tool = create_swarm_tool(_executor(_Llm(script), tmp_path, _Gate()))
    await tool.execute("tc", _params(("t1", [])), None, lambda r: updates.append(_text(r)))

    lines = updates[-1].splitlines()
    assert "w1 start t1: do t1" in lines
    assert "w1 ls ." in lines
    assert "w1 done t1" in lines
    assert "verifier PASS" in lines


async def test_each_update_and_the_result_carry_the_board_card(tmp_path: Path) -> None:
    """X14: the card has the counts and the tasks, with the worker that has each one."""
    cards: list[dict[str, Any]] = []
    tool = create_swarm_tool(_executor(_Llm(_simple), tmp_path, _Gate()))
    result = await tool.execute(
        "tc",
        _params(("t1", []), ("t2", ["t1"])),
        None,
        lambda r: cards.append(r.details["progress"]),
    )

    first = cards[0]
    assert first["kind"] == "swarm"
    assert first["counts"] == {"doing": 1, "todo": 1}
    assert first["tasks"] == [
        {"id": "t1", "title": "do t1", "status": "doing", "worker": "w1"},
        {"id": "t2", "title": "do t2", "status": "todo"},
    ]
    final = result.details["progress"]
    assert final["counts"] == {"done": 2}
    assert [t["status"] for t in final["tasks"]] == ["done", "done"]
    assert "more" not in final
    # X15: the result has the board as a table.
    [table] = result.details["blocks"]
    assert table["kind"] == "table"
    assert [c["name"] for c in table["columns"]] == ["Task", "Status", "Worker", "Time", "Tokens"]
    assert [row[:3] for row in table["rows"]] == [
        ["t1 do t1", "done", "w1"],
        ["t2 do t2", "done", "w1"],
    ]
    assert all(row[3].endswith(" s") for row in table["rows"])
    assert "more" not in table


async def test_a_cancel_stops_a_subagent_run_that_has_a_timeout(tmp_path: Path) -> None:
    """The executor's timeout path waited with ``asyncio.wait``, which does not cancel what it
    waits for, so a cancelled turn left the sub-agent running (found with this tool)."""
    started = asyncio.Event()
    stopped = asyncio.Event()

    async def script(role: str, prompt: str, turn: int) -> str:
        started.set()
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            stopped.set()
            raise
        return ""

    executor = _executor(_Llm(script), tmp_path, _Gate())
    run = asyncio.ensure_future(executor.run_agent("Your task (t1): x", timeout_ms=600_000))
    await asyncio.wait_for(started.wait(), timeout=10)
    run.cancel()
    await asyncio.gather(run, return_exceptions=True)
    assert stopped.is_set()


def test_parse_verdict() -> None:
    assert parse_verdict("PASS\nall good") == ("PASS", [])
    assert parse_verdict("**FAIL**\n- a\n2. b\nnot a finding") == ("FAIL", ["a", "b"])
    assert parse_verdict("The work looks fine.") == ("UNCLEAR", [])
    assert parse_verdict("") == ("UNCLEAR", [])


def test_settings_from_mapping_clamp_and_default() -> None:
    settings = SwarmSettings.from_mapping({"workers": 99, "rounds": -1})
    assert (settings.workers, settings.max_workers, settings.rounds) == (6, 6, 0)
    assert SwarmSettings.from_mapping({"workers": True}).workers == 3
    assert SwarmSettings.from_mapping(None) == SwarmSettings()
    assert SwarmSettings().timeout_seconds == 1800.0

    raised = SwarmSettings.from_mapping({"max_workers": 12, "workers": 8})
    assert (raised.workers, raised.max_workers) == (8, 12)
    clamped = SwarmSettings.from_mapping({"max_workers": 99, "workers": 40})
    assert (clamped.workers, clamped.max_workers) == (32, 32)
    from pi_dynamic_workflows.task_tool import PROGRESS_MAX_TASKS

    assert clamped.effective_max_board_tasks <= PROGRESS_MAX_TASKS
    lowered = SwarmSettings.from_mapping({"max_workers": 2})
    assert (lowered.workers, lowered.max_workers) == (2, 2)


async def test_configured_max_workers_allows_more_than_six_workers(tmp_path: Path) -> None:
    started: set[str] = set()
    all_eight = asyncio.Event()

    async def script(role: str, prompt: str, turn: int) -> str:
        if role == "verifier":
            return "PASS"
        started.add(role)
        if len(started) == 8:
            all_eight.set()
        await asyncio.wait_for(all_eight.wait(), timeout=5)
        return f"Did {role}."

    settings = SwarmSettings(workers=3, max_workers=8)
    tool = create_swarm_tool(_executor(_Llm(script), tmp_path, _Gate()), settings)
    schema = tool.parameters.model_json_schema()
    assert schema["properties"]["workers"]["anyOf"][0]["maximum"] == 8
    raw_tasks = [{"id": f"t{i}", "title": f"do t{i}", "prompt": f"job t{i}"} for i in range(1, 9)]
    params = tool.parameters.model_validate(
        {"goal": "Run 8 workers.", "tasks": raw_tasks, "verify": "Check all 8.", "workers": 8}
    )
    with pytest.raises(Exception, match="less than or equal to 8"):
        tool.parameters.model_validate(
            {"goal": "Too many.", "tasks": raw_tasks, "verify": "Check.", "workers": 9}
        )

    result = await tool.execute("tc", params)
    assert started == {f"t{i}" for i in range(1, 9)}
    assert result.details["workers"] == 8
    assert "Verifier: PASS" in _text(result)


async def test_a_local_tool_cannot_take_the_place_of_a_coding_tool(tmp_path: Path) -> None:
    from pi_agent_core.coding_tools import create_all_tools

    fake_write = create_all_tools(str(tmp_path))["read"]
    fake_write.name = "write"
    executor = _executor(_Llm(_simple), tmp_path, _Gate())
    with pytest.raises(ValueError, match="has the name of another tool"):
        await executor.run_agent("Your task (t1): x", local_tools=[fake_write])


# ---------------------------------------------------------------------------
# Registration (spec section 5)
# ---------------------------------------------------------------------------


class _Bridge:
    def __init__(self, gate: Any) -> None:
        self.stream_fn = _Llm(_simple)
        self.model = Model(provider="mock", model_id="m1")
        self.get_api_key_fn = None
        self.tool_call_gate = gate
        self.bash_limits_for_call = None

    def register_cleanup(self, callback: Any) -> None:
        return None


class _Pi:
    def __init__(self, cwd: Path, settings: dict[str, Any] | None) -> None:
        self.cwd = str(cwd)
        self.home = cwd / "pi-home"
        self.project_trusted = False
        self._bridge = _Bridge(_Gate())
        self._settings = settings
        self.tools: list[Any] = []
        self.commands: dict[str, Any] = {}
        self.sent: list[str] = []
        self.notices: list[str] = []
        self.active: set[str] = set()

    def _require_bridge(self) -> Any:
        return self._bridge

    def get_settings(self) -> dict[str, Any]:
        return dict(self._settings or {})

    def register_tool(self, tool: Any) -> None:
        self.tools.append(tool)

    def register_command(self, name: str, *, handler: Any, **kwargs: Any) -> None:
        self.commands[name] = (handler, kwargs)

    def send_message(self, text: str) -> None:
        self.sent.append(text)

    def notify(self, text: str) -> None:
        self.notices.append(text)

    def activate_tools(self, names: Any, *, command_only: bool = False) -> list[str]:
        assert command_only is True
        self.active.update(names)
        return list(names)

    def deactivate_tools(self, names: Any) -> list[str]:
        self.active.difference_update(names)
        return list(names)


def _swarm_tool(pi: _Pi) -> Any:
    """The last registration of ``swarm`` (the extension registers it again when the mode
    changes)."""
    return [tool for tool in pi.tools if tool.name == "swarm"][-1]


def _names(pi: _Pi) -> set[str]:
    return {tool.name for tool in pi.tools}


def test_by_default_swarm_is_only_for_the_command(tmp_path: Path) -> None:
    """``[swarm]`` not set: the tool is there for ``/swarm <job>`` only (``command_only``), so
    the model does not see it in an ordinary turn."""
    pi = _Pi(tmp_path, None)
    activate(pi)  # type: ignore[arg-type]
    assert "task" in _names(pi)
    assert _swarm_tool(pi).command_only is True
    assert "swarm" in pi.commands


def test_enabled_puts_swarm_in_every_turn_and_task_off(tmp_path: Path) -> None:
    pi = _Pi(tmp_path, {"task": {"enabled": False}, "swarm": {"enabled": True}})
    activate(pi)  # type: ignore[arg-type]
    assert "task" not in _names(pi)
    swarm = _swarm_tool(pi)
    assert swarm.command_only is False
    assert swarm.annotations is None
    assert swarm.prompt_guidelines == [SWARM_GUIDELINE]
    assert "swarm" in pi.commands


def test_the_command_without_a_job_shows_the_usage_and_the_cost(tmp_path: Path) -> None:
    pi = _Pi(tmp_path, {"swarm": {"workers": 4}})
    activate(pi)  # type: ignore[arg-type]
    handler, kwargs = pi.commands["swarm"]
    assert kwargs["description"] == COMMAND_DESCRIPTION
    assert handler("   ") is None
    assert pi.sent == [COMMAND_USAGE.format(workers=4, state="off")]
    assert "up to 4 workers" in pi.sent[0]
    assert "more tokens and more time" in pi.sent[0]
    assert pi.sent[0].endswith("Swarm mode is off.")
    assert pi.notices == [] and pi.active == set()


def test_a_job_turns_swarm_mode_on_for_the_session(tmp_path: Path) -> None:
    """Decision S4: ``/swarm <job>`` turns the mode on and runs the job; later turns keep the
    tool, and its guidelines say that the user asked for swarms."""
    from pi_agent_core.extensions.types import CommandPrompt

    pi = _Pi(tmp_path, None)
    activate(pi)  # type: ignore[arg-type]
    handler, _ = pi.commands["swarm"]
    first = handler("  Add a CLI and its tests.\nKeep the API.  ")
    assert first == CommandPrompt(
        text=f"{COMMAND_INSTRUCTION}\n\nAdd a CLI and its tests.\nKeep the API.",
        tools=("swarm",),
    )
    assert pi.active == {"swarm"}
    tool = _swarm_tool(pi)
    assert tool.command_only is True
    assert tool.prompt_guidelines == [SWARM_GUIDELINE, MODE_GUIDELINE]
    # The cost is said when the mode turns on, not at each job. The reply of the model comes in the
    # same message, so an empty line keeps the two apart.
    assert pi.notices == [COMMAND_ON.format(workers=3) + "\n\n"]
    handler("Another job")
    assert len(pi.notices) == 1
    assert pi.sent == []


def test_on_and_off(tmp_path: Path) -> None:
    pi = _Pi(tmp_path, None)
    activate(pi)  # type: ignore[arg-type]
    handler, _ = pi.commands["swarm"]
    assert handler("ON") is None
    assert pi.active == {"swarm"}
    assert pi.sent == [COMMAND_ON.format(workers=3)]
    assert handler("") is None
    assert pi.sent[-1].endswith("Swarm mode is on.")
    assert handler("off") is None
    assert pi.active == set()
    assert pi.sent[-1] == COMMAND_OFF
    assert _swarm_tool(pi).prompt_guidelines == [SWARM_GUIDELINE]
    # Off again: nothing changes, and the user is told that it is off.
    assert handler("off") is None
    assert pi.sent[-1] == COMMAND_OFF
    assert pi.notices == []


def test_off_keeps_the_tool_when_enabled(tmp_path: Path) -> None:
    pi = _Pi(tmp_path, {"swarm": {"enabled": True}})
    activate(pi)  # type: ignore[arg-type]
    handler, _ = pi.commands["swarm"]
    handler("on")
    assert _swarm_tool(pi).prompt_guidelines == [SWARM_GUIDELINE, MODE_GUIDELINE]
    pi.active.add("swarm")
    handler("off")
    # `[swarm] enabled` keeps the tool in every turn; only the mode line goes.
    assert "swarm" in pi.active
    assert _swarm_tool(pi).command_only is False
    assert _swarm_tool(pi).prompt_guidelines == [SWARM_GUIDELINE]


def test_the_pi_rust_port_has_the_same_texts() -> None:
    """``crates/zycode-acp/src/swarm.rs`` keeps the texts of this tool and of ``/swarm`` (a chat
    can move between the two engines, and the comparison should not depend on the engine's
    wording)."""
    rust = Path(__file__).resolve().parents[3] / "crates" / "zycode-acp" / "src" / "swarm.rs"
    if not rust.is_file():
        pytest.skip("no crates folder next to this package")
    text = rust.read_text(encoding="utf-8")
    from pi_dynamic_workflows.swarm import VERIFIER_SCOPE_RULES, WORKER_SCOPE_RULES

    for shared in (
        SWARM_GUIDELINE,
        SWARM_DESCRIPTION,
        COMMAND_DESCRIPTION,
        COMMAND_INSTRUCTION,
        COMMAND_ON,
        COMMAND_OFF,
        COMMAND_USAGE,
        MODE_GUIDELINE,
        WORKER_SCOPE_RULES,
        VERIFIER_SCOPE_RULES,
    ):
        assert shared.replace("\n", "\\n") in text, shared


def test_the_guideline_lets_files_that_belong_together_be_one_task() -> None:
    """In the first pilots the model read "split the tasks by file" as a reason not to use the
    tool on a job in a few files (design record section 6.2)."""
    assert "can be one task" in SWARM_GUIDELINE


def test_the_tool_description_is_the_shared_text(tmp_path: Path) -> None:
    tool = create_swarm_tool(_executor(_Llm(lambda role, prompt, turn: "ok"), tmp_path, _Gate()))
    assert tool.description == SWARM_DESCRIPTION


async def test_swarm_streams_x16_events_and_origin_without_persisting_transcript(
    tmp_path: Path,
) -> None:
    """X16: workers and verifier stream thought/text/tool/usage/status events with monotonic seq,
    attributed permission origin, and no transcript array in final details (Rule R5)."""
    from pi_agent_core.types import TextDeltaEvent, ThinkingDeltaEvent

    target = tmp_path / "hello.txt"
    target.write_text("hi\n", encoding="utf-8")

    def _rich_stream(model: Any, thought: str, text: str, content: list[Any], stop: str) -> Any:
        partial = _base_partial(model, content)
        partial.stopReason = stop
        partial.usage = Usage(input=30, output=12, totalTokens=42)
        events = AssistantMessageEventStream()
        events.push(StartEvent(partial=partial.model_copy(deep=True)))
        if thought:
            events.push(ThinkingDeltaEvent(partial=partial.model_copy(deep=True), delta=thought))
        if text:
            events.push(TextDeltaEvent(partial=partial.model_copy(deep=True), delta=text))
        events.push(DoneEvent(partial=partial.model_copy(deep=True), reason=stop))
        events.set_final_message(partial)
        events.end()
        return events

    async def llm(model: Any, context: Any, options: Any = None) -> Any:
        prompt = _prompt_of(context)
        role = _role(prompt)
        turn = sum(1 for m in context.messages if getattr(m, "role", None) == "toolResult")
        if role == "t1" and turn == 0:
            return _rich_stream(
                model,
                "Let me inspect hello.txt.",
                "",
                [_call("write", {"path": "out.txt", "content": "ok\n"})],
                "toolUse",
            )
        if role == "t1":
            return _rich_stream(
                model,
                "",
                "Wrote out.txt.",
                [{"type": "text", "text": "Wrote out.txt."}],
                "stop",
            )
        return _rich_stream(
            model,
            "Looks good.",
            "PASS",
            [{"type": "text", "text": "PASS"}],
            "stop",
        )

    gate = _Gate()
    updates: list[dict[str, Any]] = []
    tool = create_swarm_tool(_executor(llm, tmp_path, gate))
    result = await tool.execute(
        "swarm_call_9",
        _params(("t1", [])),
        None,
        lambda r: updates.append(dict(r.details or {})),
    )

    # Rule R5: final ToolResult.details does not carry subagentEvents.
    assert "subagentEvents" not in result.details

    # Worker's write gate call carried runtime-assigned X16 origin fields.
    assert gate.calls
    tool_name, origin = gate.calls[0]
    assert tool_name == "write"
    assert origin["actor"] == "w1"
    assert origin["taskId"] == "t1"
    assert origin["parentToolCallId"] == "swarm_call_9"

    streamed = [ev for d in updates for ev in d.get("subagentEvents", [])]
    assert streamed
    seqs = [ev["seq"] for ev in streamed]
    assert seqs == sorted(seqs) and len(seqs) == len(set(seqs))

    assert any(
        ev["kind"] == "status"
        and ev["actor"] == "w1"
        and ev.get("taskId") == "t1"
        and ev["state"] == "started"
        for ev in streamed
    )
    assert any(
        ev["kind"] == "thought_delta" and ev["actor"] == "w1" and "inspect hello.txt" in ev["text"]
        for ev in streamed
    )
    assert any(
        ev["kind"] == "tool_start" and ev["actor"] == "w1" and ev["toolName"] == "write"
        for ev in streamed
    )
    assert any(
        ev["kind"] == "tool_end"
        and ev["actor"] == "w1"
        and ev["toolName"] == "write"
        and not ev["isError"]
        for ev in streamed
    )
    assert any(
        ev["kind"] == "usage" and ev["actor"] == "w1" and ev["input"] == 30 and ev["output"] == 12
        for ev in streamed
    )
    assert any(
        ev["kind"] == "text_delta" and ev["actor"] == "w1" and "Wrote out.txt." in ev["text"]
        for ev in streamed
    )
    assert any(
        ev["kind"] == "status"
        and ev["actor"] == "verifier"
        and "taskId" not in ev
        and ev["state"] == "verifier_done"
        and ev["detail"] == "PASS"
        for ev in streamed
    )


async def test_swarm_emits_cumulative_usage_and_board_status_events(tmp_path: Path) -> None:
    """H1/H2: worker board notes/adds emit X16 status events and usage is cumulative per task."""

    def _usage_stream(model: Any, content: list[Any], stop: str, inp: int, out: int) -> Any:
        partial = _base_partial(model, content)
        partial.stopReason = stop
        partial.usage = Usage(input=inp, output=out, totalTokens=inp + out)
        events = AssistantMessageEventStream()
        events.push(StartEvent(partial=partial.model_copy(deep=True)))
        events.push(DoneEvent(partial=partial.model_copy(deep=True), reason=stop))
        events.set_final_message(partial)
        events.end()
        return events

    async def llm(model: Any, context: Any, options: Any = None) -> Any:
        prompt = _prompt_of(context)
        role = _role(prompt)
        turn = sum(1 for m in context.messages if getattr(m, "role", None) == "toolResult")
        if role == "t1" and turn == 0:
            return _usage_stream(
                model,
                [_call("board", {"action": "note", "text": "found entry point"})],
                "toolUse",
                10,
                5,
            )
        if role == "t1" and turn == 1:
            return _usage_stream(
                model,
                [
                    _call(
                        "board",
                        {
                            "action": "add",
                            "title": "follow up",
                            "prompt": "do follow up",
                        },
                    )
                ],
                "toolUse",
                20,
                7,
            )
        if role == "t1":
            return _usage_stream(model, [{"type": "text", "text": "done t1"}], "stop", 30, 8)
        if role == "a1":
            return _usage_stream(model, [{"type": "text", "text": "done a1"}], "stop", 15, 4)
        return _usage_stream(model, [{"type": "text", "text": "PASS"}], "stop", 5, 2)

    updates: list[dict[str, Any]] = []
    tool = create_swarm_tool(_executor(llm, tmp_path, _Gate()))
    await tool.execute(
        "swarm_h1_h2",
        _params(("t1", [])),
        None,
        lambda r: updates.append(dict(r.details or {})),
    )

    streamed = [ev for d in updates for ev in d.get("subagentEvents", [])]
    assert any(
        ev["kind"] == "status"
        and ev["actor"] == "w1"
        and ev.get("taskId") == "t1"
        and ev["state"] == "note"
        and "found entry point" in (ev.get("detail") or "")
        for ev in streamed
    )
    assert any(
        ev["kind"] == "status"
        and ev["actor"] == "w1"
        and ev.get("taskId") == "t1"
        and ev["state"] == "task_added"
        and "a1" in (ev.get("detail") or "")
        and "follow up" in (ev.get("detail") or "")
        for ev in streamed
    )
    t1_usages = [ev for ev in streamed if ev["kind"] == "usage" and ev.get("taskId") == "t1"]
    assert t1_usages
    # Cumulative across 3 LLM calls: (10+20+30, 5+7+8) = (60, 20)
    assert t1_usages[-1]["input"] == 60
    assert t1_usages[-1]["output"] == 20
    assert t1_usages[-1]["totalTokens"] == 80
