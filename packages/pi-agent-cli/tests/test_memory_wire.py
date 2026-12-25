"""``/remember``, ``remember``, ``search_sessions`` and ``read_session`` through the ACP agent:
which sessions have them, and what the user sees. ``crates/zycode-acp/tests/memory.rs`` has the
same scenarios for ``pi-rust``."""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import pytest
from acp import text_block
from acp.schema import ClientCapabilities, Implementation

from pi_agent_cli import headless, memory
from pi_agent_cli.agent import PiAcpAgent
from pi_agent_cli.config import CliConfig, MemoryConfig
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import ToolCallContent
from pi_agent_core.tests.mock_stream import _base_partial, mock_text_stream
from pi_agent_core.types import DoneEvent, StartEvent

Call = tuple[str, dict[str, Any]]
SEARCH_ON = MemoryConfig(search_sessions=True)
TOOLS = {"remember", "search_sessions", "read_session"}


class _Model:
    """Each model call takes the next step: a tool call, or text."""

    def __init__(self, steps: list[Call | None]) -> None:
        self.steps = list(steps)
        self.contexts: list[tuple[str, list[Any], set[str]]] = []

    async def __call__(self, model: Any, context: Any, options: Any = None) -> Any:
        names = {tool.name for tool in context.tools or []}
        self.contexts.append((context.system_prompt or "", list(context.messages), names))
        step = self.steps.pop(0) if self.steps else None
        if step is None:
            return await mock_text_stream(model, context, options)
        call: ToolCallContent = {
            "type": "toolCall",
            "id": f"call_{len(self.contexts)}",
            "name": step[0],
            "arguments": step[1],
        }
        partial = _base_partial(model, [call])
        partial.stopReason = "toolUse"
        events = AssistantMessageEventStream()
        events.push(StartEvent(partial=partial.model_copy(deep=True)))
        events.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
        events.set_final_message(partial)
        events.end()
        return events


class _Client:
    """A client that answers a form with *answer*; ``None``: it leaves the form open."""

    def __init__(self, answer: str | None) -> None:
        self.updates: list[Any] = []
        self.forms: list[dict[str, Any]] = []
        self.permissions = 0
        self.answer = answer
        self.shown = asyncio.Event()
        self._conn = self

    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        self.updates.append(update)

    async def send_request(self, method: str, params: dict[str, Any]) -> Any:
        assert method == "elicitation/create"
        self.forms.append(params)
        self.shown.set()
        if self.answer is None:
            await asyncio.Event().wait()
        return {"action": "accept", "content": {"q1": self.answer}}

    async def request_permission(self, *args: Any, **kwargs: Any) -> Any:
        self.permissions += 1
        raise AssertionError("no permission question")

    def commands(self) -> list[str]:
        lists = [
            u.available_commands
            for u in self.updates
            if getattr(u, "session_update", None) == "available_commands_update"
        ]
        return [c.name for c in lists[-1]]

    def text(self) -> str:
        return "".join(
            u.content.text
            for u in self.updates
            if getattr(u, "session_update", None) == "agent_message_chunk"
        )


class _Run:
    def __init__(
        self,
        tmp_path: Path,
        steps: list[Call | None] | None = None,
        *,
        answer: str | None = memory.THIS_PROJECT,
        permission: str = "always-approve",
        **config: Any,
    ) -> None:
        self.home = tmp_path / "home"
        self.work = tmp_path / "work"
        (self.work / ".git").mkdir(parents=True, exist_ok=True)
        self.notes = self.work / "AGENTS.md"
        self.model = _Model(steps or [])
        self.client = _Client(answer)
        self.config = CliConfig(
            permission=permission,  # type: ignore[arg-type]
            provider="mock",
            model_id="mock",
            **config,
        )
        self.agent = PiAcpAgent(stream_fn=self.model, home=self.home, config=self.config)
        self.agent.on_connect(self.client)  # type: ignore[arg-type]
        self.session = ""

    async def open(self, name: str = "zypi", *, forms: bool = True, **meta: Any) -> _Run:
        capabilities = {"elicitation": {"form": {}}} if forms else {}
        await self.agent.initialize(
            1,
            client_info=Implementation(name=name, version="1"),
            client_capabilities=ClientCapabilities.model_validate(capabilities),
        )
        new = await self.agent.new_session(cwd=str(self.work), **meta)
        self.session = new.session_id
        return self

    async def prompt(self, text: str) -> str:
        answer = await self.agent.prompt(session_id=self.session, prompt=[text_block(text)])
        return answer.stop_reason

    async def tools(self) -> set[str]:
        await self.prompt("hi")
        return self.model.contexts[-1][2] & TOOLS


@pytest.mark.parametrize("permission", ["ask", "auto", "always-approve"])
async def test_the_tool_asks_once_with_the_form_in_every_mode(
    tmp_path: Path, permission: str
) -> None:
    step = ("remember", {"text": "Run the tests before a commit"})
    run = await _Run(tmp_path, [step, None], permission=permission).open()
    await run.prompt("from now on, run the tests before a commit")
    (form,) = run.client.forms
    assert '"Run the tests before a commit"' in form["message"]
    assert run.client.permissions == 0
    assert "- Run the tests before a commit (" in run.notes.read_text()
    assert "Saved:" in str(run.model.contexts[1][1][-1].content)


async def test_a_no_changes_nothing_in_always_approve(tmp_path: Path) -> None:
    run = await _Run(
        tmp_path, [("remember", {"text": "a rule"}), None], answer=memory.DO_NOT_SAVE
    ).open()
    await run.prompt("go")
    assert not run.notes.exists()
    assert memory.NOT_AGREED in str(run.model.contexts[1][1][-1].content)


async def test_the_command_calls_no_model_and_the_next_session_reads_the_note(
    tmp_path: Path,
) -> None:
    run = await _Run(tmp_path).open()
    await run.prompt("hi")
    before = run.model.contexts[0][0]
    assert "remember" in run.client.commands()
    assert await run.prompt("/remember 提交前先跑测试") == "end_turn"
    assert len(run.model.contexts) == 1
    assert "Saved:" in run.client.text() and str(run.notes) in run.client.text()
    # The system prompt of this session stays as it is: the cache of the provider stays warm.
    await run.prompt("hi")
    assert run.model.contexts[1][0] == before
    run.session = (await run.agent.new_session(cwd=str(run.work))).session_id
    await run.prompt("hi")
    assert "- 提交前先跑测试 (" in run.model.contexts[2][0]


async def test_cancel_closes_the_question_of_the_command(tmp_path: Path) -> None:
    run = await _Run(tmp_path, answer=None).open()
    turn = asyncio.create_task(run.prompt("/remember a rule"))
    await asyncio.wait_for(run.client.shown.wait(), 10)
    await run.agent.cancel(run.session)
    assert await asyncio.wait_for(turn, 10) == "cancelled"
    assert not run.notes.exists()


async def test_who_has_the_tools(tmp_path: Path) -> None:
    assert await (await _Run(tmp_path).open()).tools() == {"remember"}
    on = _Run(tmp_path, memory=SEARCH_ON)
    assert await (await on.open()).tools() == TOOLS
    # No form: no notes. The search needs none.
    no_forms = await _Run(tmp_path, memory=SEARCH_ON).open(forms=False)
    assert await no_forms.tools() == {"search_sessions", "read_session"}
    # A chat: other people than the owner write there.
    gateway = await _Run(tmp_path, memory=SEARCH_ON).open("zycode-chat")
    assert await gateway.tools() == set()
    remote = await _Run(tmp_path, memory=SEARCH_ON).open(planMode=False)
    assert await remote.tools() == set()
    off = await _Run(tmp_path, memory=MemoryConfig(remember=False)).open()
    assert await off.tools() == set()
    # With no context files, no session would read a note.
    no_files = await _Run(tmp_path, no_context_files=True).open()
    assert await no_files.tools() == set()


@pytest.mark.parametrize("name", ["no-forms", "zycode-chat"])
async def test_the_command_says_that_it_does_not_work_here(tmp_path: Path, name: str) -> None:
    run = await _Run(tmp_path).open(name, forms=name != "no-forms")
    assert await run.prompt("/remember a rule") == "end_turn"
    assert run.client.text() == memory.COMMAND_NOT_HERE
    assert "remember" not in run.client.commands()
    assert run.model.contexts == [] and not run.notes.exists()


async def test_print_mode_has_none_of_them(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    run = _Run(tmp_path, memory=SEARCH_ON)
    monkeypatch.setattr(headless, "load_config", lambda *a, **k: run.config)
    monkeypatch.setattr(headless, "default_stream_fn", lambda: run.model)
    await headless.run_print("hi", cwd=run.work, home=run.home)
    assert run.model.contexts[0][2] & TOOLS == set()


async def test_the_model_finds_what_an_earlier_session_said(tmp_path: Path) -> None:
    first = await _Run(tmp_path).open()
    await first.prompt("消息队列用 NATS")
    search = ("search_sessions", {"query": "队列"})
    run = await _Run(tmp_path, [search, None], permission="ask", memory=SEARCH_ON).open()
    await run.prompt("上次的队列定了什么")
    result = str(run.model.contexts[1][1][-1].content)
    assert "消息队列用 NATS" in result and first.session in result
    assert "上次的" not in result
    assert run.client.permissions == 0
