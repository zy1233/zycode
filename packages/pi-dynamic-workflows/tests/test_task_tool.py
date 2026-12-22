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
from pi_agent_core.types import DoneEvent, ErrorEvent, Model, StartEvent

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
        self.system_prompts: list[str] = []
        self.models: list[str] = []

    async def __call__(self, model: Any, context: Any, options: Any = None) -> Any:
        self.calls += 1
        self.tool_names.append({t.name for t in (context.tools or [])})
        self.system_prompts.append(context.system_prompt or "")
        self.models.append(f"{model.provider}/{model.model_id}")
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


# ---------------------------------------------------------------------------
# Sub-agent definitions (spec section 5.3)
# ---------------------------------------------------------------------------


def _write_agent(directory: Path, name: str, text: str) -> None:
    directory.mkdir(parents=True, exist_ok=True)
    (directory / f"{name}.md").write_text(text, encoding="utf-8")


async def test_the_explore_agent_gets_only_the_read_tools_and_its_prompt(tmp_path: Path) -> None:
    llm = _SubagentLlm(answer="Found it.")
    tool = create_task_tool(_executor(llm, tmp_path, _Gate()), cwd=str(tmp_path))

    result = await tool.execute(
        "tc", TaskParams(description="find X", prompt="find X", agent="explore")
    )

    assert _text(result) == "Found it."
    assert llm.tool_names == [{"read", "grep", "find", "ls"}]
    assert "You can only read" in llm.system_prompts[0]
    assert result.details["agent"] == "explore"


async def test_without_agent_the_general_definition_keeps_every_coding_tool(
    tmp_path: Path,
) -> None:
    llm = _SubagentLlm()
    tool = create_task_tool(_executor(llm, tmp_path, _Gate()), cwd=str(tmp_path))

    result = await tool.execute("tc", TaskParams(description="job", prompt="job"))

    assert result.details["agent"] == "general"
    assert {"read", "write", "edit", "bash"} <= llm.tool_names[0]


async def test_an_unknown_agent_is_refused_and_nothing_runs(tmp_path: Path) -> None:
    llm = _SubagentLlm()
    tool = create_task_tool(_executor(llm, tmp_path, _Gate()), cwd=str(tmp_path))

    result = await tool.execute(
        "tc", TaskParams(description="job", prompt="job", agent="no-such-agent")
    )

    assert result.details["refused"] is True
    assert "explore" in _text(result) and "general" in _text(result)
    assert llm.calls == 0


def test_project_definitions_load_only_for_a_trusted_project(tmp_path: Path) -> None:
    """R4: a repository's definitions are its own text; they need the user's trust."""
    from pi_dynamic_workflows.agents import load_agent_definitions

    home = tmp_path / "home"
    project = tmp_path / "project"
    _write_agent(home / "agents", "reviewer", "---\ndescription: user one\n---\nUser prompt.")
    _write_agent(
        project / ".pi-python" / "agents",
        "reviewer",
        "---\ndescription: project one\ntools: [read]\n---\nProject prompt.",
    )
    _write_agent(project / ".pi-python" / "agents", "planner", "---\ndescription: p\n---\nPlan.")

    untrusted = load_agent_definitions(str(project), pi_home=home, include_project=False)
    assert untrusted["reviewer"].description == "user one"
    assert untrusted["reviewer"].source == "user"
    assert "planner" not in untrusted
    assert {"general", "explore"} <= set(untrusted)

    trusted = load_agent_definitions(str(project), pi_home=home, include_project=True)
    assert trusted["reviewer"].source == "project"
    assert trusted["reviewer"].tools == ("read",)
    assert trusted["reviewer"].system_prompt == "Project prompt."
    assert "planner" in trusted


def test_a_bad_definition_is_skipped_and_bad_fields_are_dropped(tmp_path: Path) -> None:
    from pi_dynamic_workflows.agents import load_agent_definitions

    home = tmp_path / "home"
    _write_agent(home / "agents", "Bad Name", "---\nname: Bad Name\n---\nx")
    _write_agent(home / "agents", "broken", "---\nname: [unclosed\n---\nx")
    _write_agent(home / "agents", "odd", "---\ntier: huge\nmodel: 3\n---\nOdd.")

    found = load_agent_definitions(str(tmp_path), pi_home=home)

    assert "Bad Name" not in found and "broken" not in found
    assert found["odd"].tier is None and found["odd"].model is None
    assert found["odd"].notes


async def test_a_tools_list_can_only_remove_tools(tmp_path: Path) -> None:
    """A definition cannot give a sub-agent `task` or `workflow` (depth one), or a new tool."""
    from pi_dynamic_workflows.agents import load_agent_definitions

    home = tmp_path / "home"
    _write_agent(
        home / "agents", "runner", "---\ntools: [bash, task, workflow, web_fetch]\n---\nRun."
    )
    definitions = load_agent_definitions(str(tmp_path), pi_home=home)
    llm = _SubagentLlm()
    tool = create_task_tool(
        _executor(llm, tmp_path, _Gate()), cwd=str(tmp_path), definitions=definitions
    )

    await tool.execute("tc", TaskParams(description="run", prompt="run", agent="runner"))

    assert llm.tool_names == [{"bash"}]
    assert llm.system_prompts[0].startswith("Run.")


async def test_a_definition_model_of_another_provider_is_refused(tmp_path: Path) -> None:
    """R3: no provider that the user did not configure for the session."""
    from pi_dynamic_workflows.agents import AgentDefinition

    definitions = {
        "elsewhere": AgentDefinition(
            name="elsewhere", description="", source="user", model="other/big-model"
        ),
        "same": AgentDefinition(name="same", description="", source="user", model="m2"),
    }
    llm = _SubagentLlm()
    tool = create_task_tool(
        _executor(llm, tmp_path, _Gate()), cwd=str(tmp_path), definitions=definitions
    )

    refused = await tool.execute(
        "tc", TaskParams(description="job", prompt="job", agent="elsewhere")
    )
    assert refused.details["refused"] is True
    assert "provider" in _text(refused)
    assert llm.calls == 0

    await tool.execute("tc", TaskParams(description="job", prompt="job", agent="same"))
    assert llm.models == ["mock/m2"]


def test_the_guidelines_list_the_definitions(tmp_path: Path) -> None:
    tool = create_task_tool(_executor(_SubagentLlm(), tmp_path, _Gate()), cwd=str(tmp_path))

    text = "\n".join(tool.prompt_guidelines)

    assert "- explore: Only read" in text
    assert "- general: All the coding tools" in text


# ---------------------------------------------------------------------------
# Progress (spec section 5.5)
# ---------------------------------------------------------------------------


async def test_each_tool_call_of_the_subagent_sends_one_progress_line(tmp_path: Path) -> None:
    target = tmp_path / "out.txt"
    llm = _SubagentLlm(write_path=str(target))
    tool = create_task_tool(_executor(llm, tmp_path, _Gate()), cwd=str(tmp_path))
    updates: list[Any] = []

    result = await tool.execute(
        "tc", TaskParams(description="write", prompt="write"), None, updates.append
    )

    from pi_dynamic_workflows.task_tool import progress_line

    # The temporary path is long on macOS, so the line can be cut.
    assert [_text(u) for u in updates] == [progress_line("write", {"path": str(target)})]
    assert _text(updates[0]).startswith("write ")
    assert result.details["toolCalls"] == 1
    # X14: the update carries the card of the call.
    assert updates[0].details["progress"] == {
        "kind": "task",
        "description": "write",
        "toolCalls": 1,
        "last": progress_line("write", {"path": str(target)}),
    }
    # X15: the result has the facts of the run.
    [facts] = result.details["blocks"]
    assert facts["kind"] == "facts"
    assert facts["title"] == "Sub-agent"
    labels = [item["label"] for item in facts["items"]]
    assert labels[0] == "Agent"
    assert "Tool calls" in labels and "Tokens" in labels
    assert labels[-1] == "Time"


def test_the_task_facts_block() -> None:
    """X15: the same items as ``pi-rust``; the cost only when there is one."""
    from pi_dynamic_workflows.task_tool import task_facts

    facts = task_facts("general", "p/m", 3, {"costTotal": 0.01234}, 1500, 12345)
    assert facts["items"] == [
        {"label": "Agent", "value": "general"},
        {"label": "Model", "value": "p/m"},
        {"label": "Tool calls", "value": "3"},
        {"label": "Tokens", "value": "1500"},
        {"label": "Cost", "value": "$0.0123"},
        {"label": "Time", "value": "12.3 s"},
    ]
    bare = task_facts("explore", None, None, None, 0, 0)
    assert [item["label"] for item in bare["items"]] == ["Agent", "Tokens", "Time"]


def test_a_progress_line_is_short_and_on_one_line() -> None:
    from pi_dynamic_workflows.task_tool import progress_line

    assert progress_line("bash", {"command": "ls\n  -la"}) == "bash ls -la"
    long = progress_line("grep", {"pattern": "x" * 200})
    assert len(long) == len("grep ") + 80 and long.endswith("...")
    assert progress_line("ls", {}) == "ls {}"


async def test_two_tasks_run_at_the_same_time(tmp_path: Path) -> None:
    """Invariant 2: two `task` calls of one message are independent; neither waits."""
    started: list[str] = []
    release = asyncio.Event()

    class _SlowLlm(_SubagentLlm):
        async def __call__(self, model: Any, context: Any, options: Any = None) -> Any:
            started.append(context.messages[0].content[0]["text"])
            if len(started) == 2:
                release.set()
            await asyncio.wait_for(release.wait(), timeout=5)
            return await super().__call__(model, context, options)

    tool = create_task_tool(_executor(_SlowLlm(), tmp_path, _Gate()), cwd=str(tmp_path))

    first, second = await asyncio.gather(
        tool.execute("a", TaskParams(description="one", prompt="job one")),
        tool.execute("b", TaskParams(description="two", prompt="job two")),
    )

    assert sorted(started) == ["job one", "job two"]
    assert first.details["error"] is None and second.details["error"] is None


# ---------------------------------------------------------------------------
# A failed model call is an error, not an empty answer (StreamFn invariant 4)
# ---------------------------------------------------------------------------


def _error_stream(model: Any, message: str | None, *, reason: str = "error") -> Any:
    """What a ``StreamFn`` gives for a provider failure: an error event, no exception."""
    partial = _base_partial(model)
    partial.stopReason = reason
    partial.errorMessage = message
    events = AssistantMessageEventStream()
    events.push(StartEvent(partial=partial.model_copy(deep=True)))
    events.push(
        ErrorEvent(partial=partial.model_copy(deep=True), reason=reason, error_message=message)
    )
    events.set_final_message(partial)
    events.end()
    return events


class _FailingLlm(_SubagentLlm):
    """Like ``_SubagentLlm``, but the model call after the tool call (or the first one,
    without *write_path*) fails with *message*."""

    def __init__(
        self, message: str | None, *, reason: str = "error", write_path: str | None = None
    ) -> None:
        super().__init__(write_path=write_path)
        self.message = message
        self.reason = reason

    async def __call__(self, model: Any, context: Any, options: Any = None) -> Any:
        done_tool = any(getattr(m, "role", None) == "toolResult" for m in context.messages)
        if self.write_path is not None and not done_tool:
            return await super().__call__(model, context, options)
        self.calls += 1
        return _error_stream(model, self.message, reason=self.reason)


async def test_a_provider_error_is_the_error_of_the_run(tmp_path: Path) -> None:
    llm = _FailingLlm("provider timeout after 120 s")
    result = await _executor(llm, tmp_path, _Gate()).run_agent("job")

    assert result.error == "provider timeout after 120 s"
    assert not result.text
    assert result.model == "mock/m1"


async def test_a_provider_error_with_no_message_still_is_an_error(tmp_path: Path) -> None:
    result = await _executor(_FailingLlm(None), tmp_path, _Gate()).run_agent("job")

    assert result.error == "the model call failed"


async def test_an_aborted_model_call_is_an_error(tmp_path: Path) -> None:
    llm = _FailingLlm(None, reason="aborted")
    result = await _executor(llm, tmp_path, _Gate()).run_agent("job")

    assert result.error == "the model call was aborted"


async def test_a_stream_fn_that_raises_is_an_error(tmp_path: Path) -> None:
    """The harness turns the exception into an error message; the run reports it."""

    async def exploding(model: Any, context: Any, options: Any = None) -> Any:
        raise RuntimeError("connection reset")

    result = await _executor(exploding, tmp_path, _Gate()).run_agent("job")

    assert result.error is not None
    assert "connection reset" in result.error


async def test_an_error_after_a_tool_call_keeps_the_usage_of_the_finished_turn(
    tmp_path: Path,
) -> None:
    target = tmp_path / "out.txt"
    llm = _FailingLlm("rate limited", write_path=str(target))
    result = await _executor(llm, tmp_path, _Gate()).run_agent("job")

    assert result.error == "rate limited"
    assert result.usage is not None
    assert (result.usage["input"], result.usage["output"]) == (10, 5)
    assert target.read_text(encoding="utf-8") == "written\n"


async def test_the_task_tool_reports_a_provider_error(tmp_path: Path) -> None:
    """The real-model test saw "finished with no text" with ``error: null`` here."""
    tool = create_task_tool(
        _executor(_FailingLlm("provider timeout"), tmp_path, _Gate()), cwd=str(tmp_path)
    )

    result = await tool.execute("tc", TaskParams(description="d", prompt="p"))

    assert _text(result) == "The sub-agent failed: provider timeout"
    assert result.details["error"] == "provider timeout"


class _RecordingWorktrees:
    """A worktree manager that records what the executor asks of it."""

    def __init__(self, path: Path) -> None:
        self.path = path
        self.applied: list[str] = []
        self.removed: list[str] = []

    async def create(self) -> str:
        self.path.mkdir()
        return str(self.path)

    async def apply_changes(self, wt_path: str) -> None:
        self.applied.append(wt_path)

    async def cleanup(self, wt_path: str) -> None:
        self.removed.append(wt_path)


async def test_the_changes_of_a_failed_run_are_not_applied(tmp_path: Path) -> None:
    project = tmp_path / "project"
    project.mkdir()
    worktrees = _RecordingWorktrees(tmp_path / "wt")
    llm = _FailingLlm("provider timeout", write_path=str(worktrees.path / "out.txt"))
    executor = _executor(llm, project, _Gate()).with_worktree_manager(worktrees)

    result = await executor.run_agent("job")

    assert result.error == "provider timeout"
    assert worktrees.applied == []
    assert worktrees.removed == [str(worktrees.path)]


async def test_the_changes_of_an_answer_are_applied(tmp_path: Path) -> None:
    project = tmp_path / "project"
    project.mkdir()
    worktrees = _RecordingWorktrees(tmp_path / "wt")
    executor = _executor(_SubagentLlm(), project, _Gate()).with_worktree_manager(worktrees)

    result = await executor.run_agent("job")

    assert result.error is None
    assert worktrees.applied == [str(worktrees.path)]
