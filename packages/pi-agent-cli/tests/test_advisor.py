"""The ``advisor`` tool (spec ``docs/specs/2026-12-18-multi-agent-design.md``, M2, section 6.6).

The expected behaviour comes from the spec and the review of PR #222: the tool is off unless
``[advisor] model`` names a configured model (R3); it declares no annotations; one call has no
tools and sends the converted snapshot plus the question; the limit per turn works; thinking
parameters go out only when the advisor model can reason and its level is not ``off``; the
advisor writes nothing to the session file except its tool result, and its usage stays in
``details`` (R6).
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli.advisor import (
    ADVISOR_INSTRUCTION,
    AdvisorParams,
    AdvisorSettings,
    AdvisorTool,
    build_advisor_context,
)
from pi_agent_cli.config import load_config
from pi_agent_cli.factory import create_session_harness
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import AssistantMessage, Usage, UserMessage
from pi_agent_core.tests.mock_stream import _base_partial
from pi_agent_core.types import DoneEvent, Model, StartEvent
from pi_agent_harness import BtwContextSnapshot, JsonlSessionRepo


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


class _Llm:
    """The session model ``main`` asks the advisor once, then answers. The advisor model
    ``wise`` answers ``advice``. Each call is recorded."""

    def __init__(self, advice: str = "Use the second approach.") -> None:
        self.advice = advice
        self.calls: list[tuple[str, Any, Any]] = []

    async def __call__(self, model: Any, context: Any, options: Any = None) -> Any:
        self.calls.append((model.model_id, context, options))
        if model.model_id == "wise":
            text = {"type": "text", "text": self.advice}
            return _message_stream(model, [text], stop="stop", usage=Usage(input=100, output=20))
        if not any(getattr(m, "role", None) == "toolResult" for m in context.messages):
            call = {
                "type": "toolCall",
                "id": "call_1",
                "name": "advisor",
                "arguments": {"question": "Which approach is safer?"},
            }
            return _message_stream(model, [call], stop="toolUse", usage=Usage(input=10, output=5))
        text = {"type": "text", "text": "Done."}
        return _message_stream(model, [text], stop="stop", usage=Usage(input=30, output=3))


_TOML = """
[model]
provider = "mock"
id = "main"

[[models]]
id = "wise"
"""


async def _harness(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, toml: str, llm: Any):
    monkeypatch.setenv("PI_HOME", str(tmp_path / "home"))
    (tmp_path / "agent.toml").write_text(toml, encoding="utf-8")
    config = load_config(tmp_path)
    session = await JsonlSessionRepo(tmp_path / "sessions").create({"cwd": str(tmp_path)})
    harness = await create_session_harness(
        session=session, cwd=tmp_path, config=config, stream_fn=llm, home=tmp_path / "home"
    )
    return config, harness, session


# ---------------------------------------------------------------------------
# Off unless configured (R3)
# ---------------------------------------------------------------------------


async def test_without_advisor_config_there_is_no_tool(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _, harness, _ = await _harness(tmp_path, monkeypatch, _TOML, _Llm())

    assert "advisor" not in harness.active_tool_names


async def test_a_model_that_is_not_configured_is_refused_with_a_note(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    toml = _TOML + '\n[advisor]\nmodel = "other/unknown"\n'
    config, harness, _ = await _harness(tmp_path, monkeypatch, toml, _Llm())

    assert "advisor" not in harness.active_tool_names
    assert config.advisor_choice() is None
    assert any("[advisor]" in note and "off" in note for note in config.auto.notes)


def test_bad_advisor_values_fall_back_with_notes(tmp_path: Path) -> None:
    (tmp_path / "agent.toml").write_text(
        _TOML
        + '\n[advisor]\nmodel = "wise"\nthinking = "huge"\nmax_calls_per_turn = 0\n'
        + "timeout_seconds = 1\nextra = 1\n",
        encoding="utf-8",
    )
    config = load_config(tmp_path)

    assert config.advisor_choice() is not None
    assert config.advisor.thinking == "off"
    assert config.advisor.max_calls_per_turn == 3
    assert config.advisor.timeout_seconds == 120.0
    assert len(config.advisor.notes) == 4


async def test_a_configured_advisor_is_a_tool_with_no_annotations(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    toml = _TOML + '\n[advisor]\nmodel = "wise"\n'
    _, harness, _ = await _harness(tmp_path, monkeypatch, toml, _Llm())

    assert "advisor" in harness.active_tool_names
    info = {t.name: t for t in harness._create_bridge().get_all_tool_info()}["advisor"]
    assert info.annotations is None  # ask mode asks before each call


# ---------------------------------------------------------------------------
# One call, end to end
# ---------------------------------------------------------------------------


async def test_the_advisor_call_has_no_tools_and_sends_the_work_and_the_question(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    llm = _Llm()
    toml = _TOML + '\n[advisor]\nmodel = "wise"\n'
    _, harness, _ = await _harness(tmp_path, monkeypatch, toml, llm)

    await harness.prompt("Fix the parser bug.")

    ((_, context, options),) = [c for c in llm.calls if c[0] == "wise"]
    assert not context.tools
    assert context.system_prompt.startswith(ADVISOR_INSTRUCTION)
    assert "<agent_system_prompt>" in context.system_prompt
    text = json.dumps([m.model_dump() for m in context.messages], default=str)
    assert "Fix the parser bug." in text
    # The advisor call that runs now is not in its own context: with it, the advisor model
    # saw a call "still running" and told the agent to wait (real test, 2026-12-19).
    assert "[Tool call: advisor(" not in text
    assert "still running" not in text
    assert "<advisor_question>\\nWhich approach is safer?" in text
    assert options.reasoning is None  # thinking "off" by default


async def test_the_advisor_writes_only_its_tool_result_and_keeps_its_usage_apart(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    llm = _Llm(advice="Use the second approach.")
    toml = _TOML + '\n[advisor]\nmodel = "wise"\n'
    _, harness, session = await _harness(tmp_path, monkeypatch, toml, llm)

    await harness.prompt("Fix the parser bug.")

    context = await session.build_context()
    roles = [getattr(m, "role", None) for m in context.messages]
    assert roles == ["user", "assistant", "toolResult", "assistant"]
    result = context.messages[2]
    assert result.toolName == "advisor"
    assert result.content[0]["text"] == "Use the second approach."
    assert result.details["model"] == "mock/wise"
    assert (result.details["usage"]["input"], result.details["usage"]["output"]) == (100, 20)
    # R6: the parent messages keep their own usage only.
    usages = [(m.usage.input, m.usage.output) for m in context.messages if m.role == "assistant"]
    assert usages == [(10, 5), (30, 3)]


# ---------------------------------------------------------------------------
# The tool on its own
# ---------------------------------------------------------------------------


def _snapshot() -> BtwContextSnapshot:
    model = Model(provider="mock", model_id="main")
    return BtwContextSnapshot(
        system_prompt="You are the agent.",
        messages=[UserMessage(content=[{"type": "text", "text": "Hello"}])],
        model=model,
        thinking_level="off",
    )


def _tool(llm: Any, *, reasoning: bool = False, level: Any = "off", limit: int = 3):
    async def snapshot() -> BtwContextSnapshot:
        return _snapshot()

    return AdvisorTool(
        AdvisorSettings(
            model=Model(provider="mock", model_id="wise", reasoning=reasoning),
            get_api_key=None,
            thinking_level=level,
            max_calls_per_turn=limit,
        ),
        stream_fn=llm,
        snapshot=snapshot,
    )


async def test_the_limit_per_turn_works_and_a_new_turn_starts_it_again() -> None:
    llm = _Llm()
    tool = _tool(llm, limit=1)

    first = await tool.execute("a", AdvisorParams(question="one?"))
    second = await tool.execute("b", AdvisorParams(question="two?"))

    assert first.content[0]["text"] == llm.advice
    assert second.details["refused"] is True
    assert "max_calls_per_turn" in second.content[0]["text"]
    assert len(llm.calls) == 1

    class _AgentStart:
        type = "agent_start"

    tool.listener(_AgentStart())
    third = await tool.execute("c", AdvisorParams(question="three?"))
    assert third.content[0]["text"] == llm.advice
    assert third.details["callsThisTurn"] == 1


@pytest.mark.parametrize(
    ("reasoning", "level", "sent"),
    [(False, "high", None), (True, "off", None), (True, "high", "high")],
)
async def test_thinking_goes_out_only_for_a_reasoning_model_and_a_level(
    reasoning: bool, level: str, sent: Any
) -> None:
    llm = _Llm()

    await _tool(llm, reasoning=reasoning, level=level).execute("a", AdvisorParams(question="q"))

    assert llm.calls[0][2].reasoning == sent


async def test_a_failing_model_gives_an_error_result_not_an_exception() -> None:
    async def broken(model: Any, context: Any, options: Any = None) -> Any:
        raise RuntimeError("no connection")

    result = await _tool(broken).execute("a", AdvisorParams(question="q"))

    assert "no connection" in result.content[0]["text"]
    assert result.details["error"] == "no connection"


def test_the_context_converts_tool_history_to_text() -> None:
    model = Model(provider="mock", model_id="wise")
    snapshot = _snapshot()
    snapshot.messages.append(
        AssistantMessage(
            content=[{"type": "toolCall", "id": "c1", "name": "read", "arguments": {"path": "a"}}],
            api=model.api,
            provider="mock",
            model="main",
            usage=Usage(),
            stopReason="toolUse",
        )
    )

    context = build_advisor_context(snapshot, "Is it right?", model=model)

    blocks = json.dumps([m.model_dump() for m in context.messages], default=str)
    assert '"toolCall"' not in blocks
    assert "[Tool call: read(" in blocks
    assert context.tools == []


def _assistant(model: Model, content: list[Any]) -> AssistantMessage:
    return AssistantMessage(
        content=content,
        api=model.api,
        provider="mock",
        model="main",
        usage=Usage(),
        stopReason="toolUse",
    )


def _context_text(context: Any) -> str:
    return "\n".join(
        block.get("text", "")
        for message in context.messages
        for block in (message.content if isinstance(message.content, list) else [])
        if isinstance(block, dict)
    )


def test_the_running_advisor_call_is_left_out_and_other_running_calls_stay() -> None:
    """The snapshot of a running advisor call holds that call with no result. The context
    leaves out that call; a parallel call that still runs stays, marked "running"."""
    model = Model(provider="mock", model_id="wise")
    snapshot = _snapshot()
    snapshot.messages.append(
        _assistant(
            model,
            [
                {"type": "text", "text": "I will check the file and ask."},
                {"type": "toolCall", "id": "c1", "name": "read", "arguments": {"path": "a"}},
                {
                    "type": "toolCall",
                    "id": "c2",
                    "name": "advisor",
                    "arguments": {"question": "Is it right?"},
                },
            ],
        )
    )
    before = snapshot.messages[-1].model_dump()

    context = build_advisor_context(snapshot, "Is it right?", model=model, tool_call_id="c2")

    text = _context_text(context)
    assert "I will check the file and ask." in text
    assert '[Tool call: read({"path":"a"})]' in text
    assert "[Tool result: read (running)]" in text
    assert "[Tool call: advisor(" not in text
    assert "[Tool result: advisor" not in text
    assert text.endswith("<advisor_question>\nIs it right?\n</advisor_question>")
    assert snapshot.messages[-1].model_dump() == before  # the snapshot is not changed


def test_a_message_with_only_the_advisor_call_is_left_out() -> None:
    model = Model(provider="mock", model_id="wise")
    snapshot = _snapshot()
    call = {"type": "toolCall", "id": "c9", "name": "advisor", "arguments": {"question": "q"}}
    snapshot.messages.append(_assistant(model, [call]))

    context = build_advisor_context(snapshot, "q", model=model, tool_call_id="c9")

    # The user's message, then the question: no assistant message is left of that call.
    assert [m.role for m in context.messages] == ["user", "user"]
    assert _context_text(context) == "Hello\n<advisor_question>\nq\n</advisor_question>"


async def test_execute_leaves_out_its_own_call() -> None:
    """``execute`` gives its ``tool_call_id`` to the context, so its own call is left out."""
    llm = _Llm()
    model = Model(provider="mock", model_id="main")

    async def snapshot() -> BtwContextSnapshot:
        snap = _snapshot()
        call = {"type": "toolCall", "id": "own", "name": "advisor", "arguments": {"question": "q"}}
        snap.messages.append(_assistant(model, [{"type": "text", "text": "Asking."}, call]))
        return snap

    tool = AdvisorTool(
        AdvisorSettings(model=Model(provider="mock", model_id="wise"), get_api_key=None),
        stream_fn=llm,
        snapshot=snapshot,
    )

    await tool.execute("own", AdvisorParams(question="q"))

    text = _context_text(llm.calls[0][1])
    assert "Asking." in text
    assert "advisor(" not in text
    assert "still running" not in text
