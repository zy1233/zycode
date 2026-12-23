"""Plan mode through the ACP agent: what a client sees, what the model gets, and which files are
written. ``crates/zycode-acp/tests/plan_mode.rs`` has the same scenarios for ``pi-rust``."""

from __future__ import annotations

import asyncio
import sys
from collections.abc import Callable
from pathlib import Path
from typing import Any

import pytest
from acp import RequestError, text_block
from acp.schema import (
    AllowedOutcome,
    DeniedOutcome,
    Implementation,
    RequestPermissionResponse,
)

from pi_agent_cli.agent import PiAcpAgent
from pi_agent_cli.config import CliConfig
from pi_agent_cli.pdd_kit import PddKitConfig
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import ToolCallContent
from pi_agent_core.tests.mock_stream import _base_partial, mock_text_stream
from pi_agent_core.types import DoneEvent, StartEvent

PLAN = "# The plan\n\nWrite a.txt."
Call = tuple[str, dict[str, Any]]


def _write(path: str, content: str = "code\n") -> Call:
    return "write", {"path": path, "content": content}


def _submit() -> Call:
    return "submit_plan", {"plan": PLAN}


class _Model:
    """Each model call takes the next step: a tool call, or ``None`` for text."""

    def __init__(self, steps: list[Call | None]) -> None:
        self.steps = list(steps)
        self.contexts: list[tuple[str, list[Any], list[str]]] = []

    async def __call__(self, model: Any, context: Any, options: Any = None) -> Any:
        self.contexts.append(
            (
                context.system_prompt or "",
                list(context.messages),
                [tool.name for tool in context.tools or []],
            )
        )
        step = self.steps.pop(0) if self.steps else None
        if step is None:
            return await mock_text_stream(model, context, options)
        name, arguments = step
        call: ToolCallContent = {
            "type": "toolCall",
            "id": f"call_{len(self.contexts)}",
            "name": name,
            "arguments": arguments,
        }
        partial = _base_partial(model, [call])
        partial.stopReason = "toolUse"
        events = AssistantMessageEventStream()
        events.push(StartEvent(partial=partial.model_copy(deep=True)))
        events.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
        events.set_final_message(partial)
        events.end()
        return events

    def last_text(self, call: int) -> str:
        """The text of the last message that model call *call* got."""
        return str(self.contexts[call][1][-1].content)


class _Client:
    def __init__(self) -> None:
        self.updates: list[Any] = []
        self.questions: list[tuple[Any, list[Any]]] = []
        self.answers: list[str | None] = []
        self.answer: str | None = None  # ``None``: the question is closed
        self.before_answer: Callable[[], Any] | None = None

    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        self.updates.append(update)

    async def request_permission(
        self, session_id: str, tool_call: Any, options: list[Any], **kwargs: Any
    ) -> RequestPermissionResponse:
        self.questions.append((tool_call, options))
        if self.before_answer is not None:
            await self.before_answer()
        answer = self.answers.pop(0) if self.answers else self.answer
        if answer is None:
            return RequestPermissionResponse(outcome=DeniedOutcome(outcome="cancelled"))
        return RequestPermissionResponse(
            outcome=AllowedOutcome(outcome="selected", option_id=answer)
        )

    def of(self, kind: str) -> list[Any]:
        return [u for u in self.updates if getattr(u, "session_update", None) == kind]

    def modes(self) -> list[str]:
        """The modes that the client was told, in order."""
        return [u.current_mode_id for u in self.of("current_mode_update")]

    def mode_option(self) -> str:
        """The value of the ``mode`` option that the client was told last."""
        options = self.of("config_option_update")[-1].config_options
        return next(o.current_value for o in options if o.id == "mode")


class _Run:
    def __init__(self, tmp_path: Path, steps: list[Call | None], permission: str, **config: Any):
        self.home = tmp_path / "home"
        self.work = tmp_path / "work"
        self.work.mkdir(exist_ok=True)
        self.model = _Model(steps)
        self.config = CliConfig(
            permission=permission,  # type: ignore[arg-type]
            provider="mock",
            model_id="mock",
            **config,
        )
        self.client = _Client()
        self.agent = self.new_agent(self.client)
        self.session = ""

    def new_agent(self, client: _Client) -> PiAcpAgent:
        agent = PiAcpAgent(stream_fn=self.model, home=self.home, config=self.config)
        agent.on_connect(client)  # type: ignore[arg-type]
        return agent

    async def open(self, name: str = "zypi") -> _Run:
        await self.agent.initialize(1, client_info=Implementation(name=name, version="1"))
        self.session = (await self.agent.new_session(cwd=str(self.work))).session_id
        return self

    async def mode(self, mode: str) -> None:
        await self.agent.set_session_mode(session_id=self.session, mode_id=mode)

    async def prompt(self, text: str) -> str:
        answer = await self.agent.prompt(session_id=self.session, prompt=[text_block(text)])
        return answer.stop_reason


async def test_always_approve_writes_no_code_before_the_plan_is_approved(tmp_path: Path):
    steps = [_write("a.txt"), _submit(), _write("a.txt"), None]
    run = await _Run(tmp_path, steps, "always-approve").open()
    await run.mode("plan")
    assert run.client.mode_option() == "plan"

    async def not_yet() -> None:
        assert not (run.work / "a.txt").exists()

    run.client.answer = "approve-plan"
    run.client.before_answer = not_yet
    assert await run.prompt("make a.txt") == "end_turn"

    assert "no file was changed" in run.model.last_text(1)
    ((call, options),) = run.client.questions  # only the plan is asked about
    assert call.kind == "switch_mode"
    assert call.field_meta["pi/toolName"] == "submit_plan"
    shown = call.content[0].content.text
    assert shown.startswith("# The plan") and call.raw_input["plan"] == shown
    assert [o.kind for o in options] == ["allow_once", "reject_once"]
    # The copy of the plan is in the home, not in the project.
    saved = Path(call.raw_input["path"])
    assert saved.parent == run.home / "plans" and saved.read_text(encoding="utf-8") == PLAN
    assert run.client.modes() == ["plan", "always-approve"]
    assert "The user approved the plan" in run.model.last_text(2)
    assert (run.work / "a.txt").read_text(encoding="utf-8") == "code\n"


@pytest.mark.parametrize(
    ("option", "after"), [("approve-plan-auto", "auto"), ("approve-plan", "ask")]
)
async def test_the_plan_can_be_approved_with_auto_only_under_ask(
    tmp_path: Path, option: str, after: str
):
    run = await _Run(tmp_path, [_submit(), None], "ask").open()
    await run.mode("plan")
    run.client.answer = option
    await run.prompt("go")
    assert run.client.questions[0][1][1].option_id == "approve-plan-auto"
    assert run.client.modes() == ["plan", after]
    assert run.agent._session_mode(run.session) == after
    # The notice of Auto does not run into the text of the model.
    texts = [u.content.text for u in run.client.of("agent_message_chunk")]
    assert ("\n\n" in texts) == (after == "auto")


@pytest.mark.parametrize("answer", ["reject-plan", "enable-always-approve", "allow-once", None])
async def test_only_the_options_of_the_question_approve_a_plan(tmp_path: Path, answer: str | None):
    run = await _Run(tmp_path, [_submit(), None], "always-approve").open()
    await run.mode("plan")
    run.client.answer = answer
    assert await run.prompt("go") == "end_turn"
    assert len(run.model.contexts) == 1  # the turn stops
    assert run.client.modes() == ["plan"]


async def test_the_command_plans_a_task_and_turns_plan_mode_off(tmp_path: Path):
    run = await _Run(tmp_path, [], "ask").open()
    await run.prompt("/plan add a cache")
    assert run.client.modes() == ["plan"]
    system, _, tools = run.model.contexts[0]
    assert "add a cache" in run.model.last_text(0) and "/plan" not in run.model.last_text(0)
    assert "Plan mode is on." in system and "PDD Kit is on" not in system
    assert {"enter_plan", "submit_plan"} <= set(tools)
    await run.prompt("/plan off")
    assert len(run.model.contexts) == 1  # no model call
    assert run.client.modes() == ["plan", "ask"]
    await run.prompt("hi")
    assert "Plan mode is on." not in run.model.contexts[1][0]
    (commands, *_) = run.client.of("available_commands_update")
    assert "plan" in [c.name for c in commands.available_commands]


async def test_the_model_can_enter_plan_mode(tmp_path: Path):
    enter = ("enter_plan", {"reason": "Three files change together"})
    run = await _Run(tmp_path, [enter, _write("a.txt"), None], "always-approve").open()
    await run.prompt("refactor")
    assert run.client.questions == []
    assert run.client.modes() == ["plan"]
    assert not (run.work / "a.txt").exists()
    assert run.client.of("tool_call")[0].title == "Plan mode: Three files change together"


async def test_leaving_plan_mode_with_an_open_question_is_no_approval(tmp_path: Path):
    again = ("enter_plan", {"reason": "again"})
    run = await _Run(tmp_path, [_submit(), again, None, again, None], "ask").open()
    await run.mode("plan")

    async def leave() -> None:
        await run.mode("ask")

    run.client.answer = "approve-plan"
    run.client.before_answer = leave
    await run.prompt("go")
    # Neither the late yes nor the model brings the plan back in this turn.
    assert "The user turned Plan mode off" in run.model.last_text(1)
    assert "The user turned Plan mode off" in run.model.last_text(2)
    assert run.client.modes() == ["plan", "ask"]
    await run.prompt("next")
    assert run.client.modes() == ["plan", "ask", "plan"]


async def test_a_no_after_the_user_left_plan_mode_ends_the_turn(tmp_path: Path):
    run = await _Run(tmp_path, [_submit(), None], "ask").open()
    await run.mode("plan")

    async def leave() -> None:
        await run.mode("default")

    run.client.answer = "reject-plan"
    run.client.before_answer = leave
    assert await run.prompt("go") == "end_turn"
    assert len(run.model.contexts) == 1
    assert run.client.modes() == ["plan", "ask"]


async def test_plan_mode_is_on_after_the_session_is_opened_again(tmp_path: Path):
    run = await _Run(tmp_path, [], "always-approve").open()
    await run.mode("plan")
    await run.prompt("hi")
    client = _Client()
    again = run.new_agent(client)
    loaded = await again.load_session(cwd=str(run.work), session_id=run.session)
    assert loaded is not None and loaded.modes.current_mode_id == "plan"
    # ``default`` leaves Plan mode and keeps the mode under it.
    await asyncio.gather(*again._background_tasks)
    assert client.modes() == ["plan"]
    await again.set_session_mode(session_id=run.session, mode_id="default")
    assert client.modes() == ["plan", "always-approve"]


async def test_the_mode_notification_does_not_end_plan_mode(tmp_path: Path):
    run = await _Run(tmp_path, [_write("a.txt"), None], "ask").open()
    await run.mode("plan")
    await run.agent.ext_notification("pi/yolo_mode_changed", {"permission_mode": "always-approve"})
    await run.prompt("go")
    assert not (run.work / "a.txt").exists()
    assert run.client.mode_option() == "plan"
    await run.mode("default")
    assert run.client.mode_option() == "always-approve"


async def test_the_chat_gateway_has_no_plan_mode(tmp_path: Path):
    run = await _Run(tmp_path, [], "ask").open("zycode-chat")
    with pytest.raises(RequestError):
        await run.mode("plan")
    await run.prompt("/plan a thing")
    tools = run.model.contexts[0][2]
    assert "write" in tools and not [t for t in tools if t.endswith("_plan")]


async def test_a_session_that_is_opened_without_plan_mode_has_none(tmp_path: Path):
    """``_meta.planMode: false`` (register item X7), whatever the client."""
    run = await _Run(tmp_path, [], "ask").open()
    new = await run.agent.new_session(cwd=str(run.work), planMode=False)
    assert "plan" not in [m.id for m in new.modes.available_modes]
    run.session = new.session_id
    with pytest.raises(RequestError):
        await run.mode("plan")
    await run.prompt("/plan a thing")
    assert not [t for t in run.model.contexts[0][2] if t.endswith("_plan")]


@pytest.mark.skipif(sys.platform == "win32", reason="the shell of Windows is another one")
async def test_a_shell_command_that_can_write_is_asked_about(tmp_path: Path):
    steps = [("bash", {"command": "ls"}), ("bash", {"command": "touch a.txt"}), None]
    run = await _Run(tmp_path, steps, "always-approve").open()
    await run.mode("plan")
    run.client.answer = "reject-once"
    await run.prompt("go")
    ((call, _),) = run.client.questions
    assert call.title == "bash (Plan mode)"
    assert call.raw_input["command"] == "touch a.txt"
    assert not (run.work / "a.txt").exists()


@pytest.mark.parametrize("name", ["edit", "write", "swarm"])
async def test_a_subagent_writes_nothing_in_plan_mode(tmp_path: Path, name: str):
    run = await _Run(tmp_path, [], "always-approve").open()
    await run.mode("plan")
    harness = run.agent._harnesses[run.session]
    origin = {"kind": "subagent", "cwd": str(run.work)}
    answer = await harness.check_tool_call("subagent-1:c", name, {"path": "a.txt"}, origin=origin)
    assert answer is not None and answer["block"] and "Plan mode is on" in answer["reason"]
    assert run.client.questions == []


@pytest.mark.skipif(sys.platform == "win32", reason="the PDD Kit bridge is off on Windows")
async def test_a_pdd_plan_writes_contracts_after_one_question_for_each_file(tmp_path: Path):
    program = tmp_path / "pdd-kit"
    program.write_text(f"""#!/bin/sh\necho "export PATH='{tmp_path}':\\"\\$PATH\\""\n""")
    program.chmod(0o755)
    plan = "Status: ready to prove\n\n# A\n\n## Decisions\n\n- Round up? Assumes no.\n"
    steps: list[Call | None] = [
        _write("plans/a.md", plan),
        _write("src/a.rs", "one\n"),
        _write("src/a.rs", "one\ntwo\n"),
        ("submit_plan", {"path": "plans/a.md"}),
        None,
    ]
    config = PddKitConfig(enabled=True, command=str(program))
    run = await _Run(tmp_path, steps, "always-approve", pdd_kit=config).open()
    await run.mode("plan")
    run.client.answers = ["allow-file-in-plan", "approve-plan"]
    await run.prompt("go")
    (first, first_options), (asked, options) = run.client.questions
    assert first.title == "write (Plan mode: first change of this file)"
    assert first_options[1].kind == "allow_always"
    shown = asked.raw_input["plan"]
    assert "- `src/a.rs` +2 -0" in shown
    assert "assumes an answer):**\n\n- Round up? Assumes no." in shown
    assert options[0].name == "Prove it with these assumptions"
    assert "PDD Kit is on." in run.model.contexts[0][0]
    assert "asked to prove `plans/a.md`" in run.model.last_text(4)
