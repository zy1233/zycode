"""The ``task`` tool (spec ``docs/specs/2026-12-18-multi-agent-design.md``, M1 first part).

The expected behaviour comes from section 5 and the rules R2, R4 and R6 of the spec:
each tool call of the sub-agent goes through the session's gate (and with no gate the tool
refuses), the sub-agent has no ``task`` and no ``workflow`` tool (depth one), ``isolation``
is refused for a project that is not trusted, a cancel stops the sub-agent, and the usage
of the sub-agent is in ``details``, summed over all of its assistant messages.
"""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

from pi_dynamic_workflows import activate
from pi_dynamic_workflows.runtime import UnavailableSubagentExecutor
from pi_dynamic_workflows.subagent import HarnessSubagentExecutor
from pi_dynamic_workflows.task_tool import TaskParams, create_task_tool

from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import Usage
from pi_agent_core.tests.mock_stream import _base_partial
from pi_agent_core.types import DoneEvent, Model, StartEvent

# ---------------------------------------------------------------------------
# A sub-agent LLM: first a tool call (optional), then a text answer
# ---------------------------------------------------------------------------


def _message_stream(model: Any, content: list[Any], *, stop: str, usage: Usage) -> Any:
    partial = _base_partial(model, content)
    partial.stopReason = stop
    partial.usage = usage
    events = AssistantMessageEventStream()
    events.push(StartEvent(partial=partial.model_copy(deep=True)))
    events.push(DoneEvent(partial=partial.model_copy(deep=True), reason=stop))
    events.set_final_message(partial)
    events.end()
    return events


class _SubagentLlm:
    """Turn 1 writes *write_path* (when given), turn 2 answers *answer*.

    Each turn reports its own usage: turn 1 ``input=10, output=5``, turn 2
    ``input=20, output=7``. It records the tool names that each turn offered.
    """

    def __init__(self, answer: str = "The answer.", write_path: str | None = None) -> None:
        self.answer = answer
        self.write_path = write_path
        self.calls = 0
        self.tool_names: list[set[str]] = []

    async def __call__(self, model: Any, context: Any, options: Any = None) -> Any:
        self.calls += 1
        self.tool_names.append({t.name for t in (context.tools or [])})
        done_tool = any(getattr(m, "role", None) == "toolResult" for m in context.messages)
        if self.write_path is not None and not done_tool:
            call = {
                "type": "toolCall",
                "id": "call_1",
                "name": "write",
                "arguments": {"path": self.write_path, "content": "written\n"},
            }
            return _message_stream(model, [call], stop="toolUse", usage=Usage(input=10, output=5))
        text = {"type": "text", "text": self.answer}
        return _message_stream(model, [text], stop="stop", usage=Usage(input=20, output=7))


class _Gate:
    def __init__(self) -> None:
        self.calls: list[tuple[str, dict[str, Any], Any]] = []

    async def __call__(self, tool_call_id: str, tool_name: str, tool_input: Any, *, origin=None):
        self.calls.append((tool_name, dict(tool_input), origin))
        return None


def _executor(stream: Any, cwd: Path, gate: Any = None) -> HarnessSubagentExecutor:
    return HarnessSubagentExecutor(
        stream_fn=stream,
        parent_model=Model(provider="mock", model_id="m1"),
        cwd=str(cwd),
        tool_call_gate=gate,
    )


def _text(result: Any) -> str:
    return result.content[0]["text"]


# ---------------------------------------------------------------------------
# The executor: usage over the whole run (R6)
# ---------------------------------------------------------------------------


async def test_the_usage_of_a_subagent_is_the_sum_of_all_its_turns(tmp_path: Path) -> None:
    """Two assistant messages, 10+5 and 20+7 tokens: the run used 42, not the last 27."""
    llm = _SubagentLlm(write_path=str(tmp_path / "out.txt"))
    result = await _executor(llm, tmp_path, _Gate()).run_agent("job")

    assert result.error is None
    assert result.tokens_used == 42, result
    assert result.usage is not None
    assert (result.usage["input"], result.usage["output"]) == (30, 12)
    assert result.model == "mock/m1"


# ---------------------------------------------------------------------------
# The tool
# ---------------------------------------------------------------------------


async def test_without_a_gate_the_task_is_refused_and_nothing_runs(tmp_path: Path) -> None:
    """R2: a sub-agent never runs outside the session's permission policy."""
    target = tmp_path / "free.txt"
    llm = _SubagentLlm(write_path=str(target))
    tool = create_task_tool(_executor(llm, tmp_path), cwd=str(tmp_path))

    result = await tool.execute("tc", TaskParams(description="write a file", prompt="write"))

    assert "cannot run" in _text(result)
    assert result.details["refused"] is True
    assert llm.calls == 0
    assert not target.exists()


async def test_each_tool_call_of_the_subagent_goes_through_the_gate(tmp_path: Path) -> None:
    target = tmp_path / "out.txt"
    gate = _Gate()
    llm = _SubagentLlm(answer="Done: wrote out.txt", write_path=str(target))
    tool = create_task_tool(_executor(llm, tmp_path, gate), cwd=str(tmp_path))

    result = await tool.execute("tc", TaskParams(description="write the file", prompt="write"))

    assert _text(result) == "Done: wrote out.txt"
    ((name, tool_input, origin),) = gate.calls
    assert name == "write"
    assert tool_input["path"] == str(target)
    assert origin == {"kind": "subagent", "cwd": str(tmp_path), "label": "write the file"}
    assert target.read_text(encoding="utf-8") == "written\n"


async def test_the_details_carry_model_usage_and_duration(tmp_path: Path) -> None:
    llm = _SubagentLlm(write_path=str(tmp_path / "out.txt"))
    tool = create_task_tool(_executor(llm, tmp_path, _Gate()), cwd=str(tmp_path))

    result = await tool.execute("tc", TaskParams(description="d", prompt="p"))

    details = result.details
    assert details["model"] == "mock/m1"
    assert details["tokensUsed"] == 42
    assert (details["usage"]["input"], details["usage"]["output"]) == (30, 12)
    assert details["durationMs"] >= 0
    assert details["error"] is None
    assert "truncation" not in details


async def test_the_subagent_has_no_task_and_no_workflow_tool(tmp_path: Path) -> None:
    """Depth one (spec 5.2): a sub-agent cannot start sub-agents."""
    llm = _SubagentLlm()
    tool = create_task_tool(_executor(llm, tmp_path, _Gate()), cwd=str(tmp_path))

    await tool.execute("tc", TaskParams(description="d", prompt="p"))

    (names,) = llm.tool_names
    assert "bash" in names, names
    assert "task" not in names, names
    assert "workflow" not in names, names


async def test_a_long_answer_is_cut_to_the_bash_limit_from_the_start(tmp_path: Path) -> None:
    lines = [f"line {n}" for n in range(3000)]
    llm = _SubagentLlm(answer="\n".join(lines))
    tool = create_task_tool(_executor(llm, tmp_path, _Gate()), cwd=str(tmp_path))

    result = await tool.execute("tc", TaskParams(description="d", prompt="p"))

    text = _text(result)
    assert text.startswith("line 0\nline 1\n")
    assert "line 1999" in text
    assert "line 2000" not in text
    assert "2000 of 3000 lines" in text
    truncation = result.details["truncation"]
    assert (truncation["outputLines"], truncation["totalLines"]) == (2000, 3000)
    assert "content" not in truncation


async def test_isolation_in_an_untrusted_project_is_refused(tmp_path: Path) -> None:
    llm = _SubagentLlm()
    tool = create_task_tool(
        _executor(llm, tmp_path, _Gate()), cwd=str(tmp_path), project_trusted=False
    )

    result = await tool.execute("tc", TaskParams(description="d", prompt="p", isolation=True))

    assert "not run" in _text(result)
    assert "not trusted" in _text(result)
    assert llm.calls == 0


async def test_an_unavailable_executor_is_refused_with_its_reason(tmp_path: Path) -> None:
    tool = create_task_tool(UnavailableSubagentExecutor("no model"), cwd=str(tmp_path))

    result = await tool.execute("tc", TaskParams(description="d", prompt="p"))

    assert "no model" in _text(result)
    assert result.details["refused"] is True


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


async def test_a_cancel_stops_the_subagent(tmp_path: Path) -> None:
    started = asyncio.Event()
    stopped = asyncio.Event()

    async def never_answers(model: Any, context: Any, options: Any = None) -> Any:
        started.set()
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            stopped.set()
            raise

    tool = create_task_tool(_executor(never_answers, tmp_path, _Gate()), cwd=str(tmp_path))
    signal = _Signal()
    params = TaskParams(description="d", prompt="p")
    call = asyncio.ensure_future(tool.execute("tc", params, signal))
    await asyncio.wait_for(started.wait(), timeout=10)

    signal.abort()
    result = await asyncio.wait_for(call, timeout=10)

    assert "cancelled" in _text(result)
    assert result.details["cancelled"] is True
    assert stopped.is_set()


async def test_a_task_cancelled_before_it_starts_runs_nothing(tmp_path: Path) -> None:
    llm = _SubagentLlm()
    tool = create_task_tool(_executor(llm, tmp_path, _Gate()), cwd=str(tmp_path))
    signal = _Signal()
    signal.abort()

    result = await tool.execute("tc", TaskParams(description="d", prompt="p"), signal)

    assert result.details["cancelled"] is True
    assert llm.calls == 0


# ---------------------------------------------------------------------------
# The extension
# ---------------------------------------------------------------------------


class _Bridge:
    def __init__(self, gate: Any) -> None:
        self.stream_fn = _SubagentLlm()
        self.model = Model(provider="mock", model_id="m1")
        self.get_api_key_fn = None
        self.tool_call_gate = gate
        self.bash_limits_for_call = None

    def register_cleanup(self, callback: Any) -> None:
        return None


class _Pi:
    def __init__(self, cwd: Path, gate: Any) -> None:
        self.cwd = str(cwd)
        self.home = cwd / "pi-home"
        self.project_trusted = False
        self._bridge = _Bridge(gate)
        self.tools: list[Any] = []

    def _require_bridge(self) -> Any:
        return self._bridge

    def register_tool(self, tool: Any) -> None:
        self.tools.append(tool)

    def register_command(self, *args: Any, **kwargs: Any) -> None:
        return None


async def test_the_extension_registers_task_with_no_annotations(tmp_path: Path) -> None:
    """No annotations (option (b) of decision D2 until the user decides): ``ask`` asks."""
    pi = _Pi(tmp_path, _Gate())
    activate(pi)  # type: ignore[arg-type]

    (task,) = [t for t in pi.tools if t.name == "task"]
    assert task.annotations is None

    result = await task.execute("tc", TaskParams(description="d", prompt="p"))
    assert _text(result) == "The answer."
