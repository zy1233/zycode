"""A command that starts a model turn of its own (``CommandPrompt``) and a tool that only such a
turn has (``ToolDefinition.command_only``): what ``/swarm <job>`` of ``pi-dynamic-workflows``
uses (``docs/specs/2026-12-21-swarm-v1-design.md`` section 5).

Expected: the model gets the command's text, not the ``/command`` line; the tools that the
command names are offered in that turn only, and the system prompt of that turn lists them;
the next turn has neither; a ``command_only`` tool is not active, and the model's side
(``activate_tools``, ``invoke_tool``) cannot turn it on or call it; its extension can turn it on
for the session (``activate_tools(..., command_only=True)``), and it then stays on until the
extension turns it off.
"""

from __future__ import annotations

from typing import Any

import pytest
from pydantic import BaseModel

from pi_agent_core.extensions import CommandPrompt, ExtensionAPI, ToolDefinition
from pi_agent_core.messages import UserMessage
from pi_agent_core.tests.mock_stream import mock_text_stream
from pi_agent_core.types import AgentToolResult, LlmContext, Model, StreamOptions
from pi_agent_harness import AgentHarness, MemorySessionStorage, Session


class _Params(BaseModel):
    goal: str


def _text(message: Any) -> str:
    content = message.content
    if isinstance(content, str):
        return content
    return "".join(block.get("text", "") for block in content if block.get("type") == "text")


class _Recorder:
    def __init__(self) -> None:
        self.tools: list[list[str]] = []
        self.users: list[str] = []
        self.prompt_tools: list[list[str]] = []

    async def stream(self, model: Model, context: LlmContext, options: StreamOptions) -> Any:
        self.tools.append([tool.name for tool in context.tools])
        users = [m for m in context.messages if isinstance(m, UserMessage)]
        self.users.append(_text(users[-1]))
        return await mock_text_stream(model, context, options)

    def system_prompt(self, ctx: dict[str, Any]) -> str:
        self.prompt_tools.append([tool.name for tool in ctx.get("active_tools") or []])
        return "sys"


def _extension(pi: ExtensionAPI) -> None:
    async def run(_id: str, params: _Params, _sig: Any, _upd: Any) -> AgentToolResult:
        return AgentToolResult(content=[{"type": "text", "text": params.goal}], details={})

    pi.register_tool(
        ToolDefinition(
            name="team",
            description="Runs a team",
            parameters=_Params,
            execute=run,
            command_only=True,
        )
    )

    def handler(args: str) -> CommandPrompt | None:
        if not args.strip():
            pi.send_message("Usage: /team <job>")
            return None
        pi.send_message("dropped")
        return CommandPrompt(text=f"Use the team for: {args.strip()}", tools=("team", "nope"))

    pi.register_command("team", description="Run one job with a team", handler=handler)


async def _harness(recorder: _Recorder) -> AgentHarness:
    harness = AgentHarness(
        session=Session(await MemorySessionStorage.create(session_id="command-prompt")),
        model=Model(provider="mock", model_id="m1"),
        stream_fn=recorder.stream,
        system_prompt=recorder.system_prompt,
    )
    harness.load_extension(_extension, name="team-ext")
    await harness.load_extensions()
    return harness


@pytest.mark.asyncio
async def test_the_command_turn_has_the_tool_and_the_next_turn_does_not() -> None:
    recorder = _Recorder()
    harness = await _harness(recorder)
    active_before = list(harness.active_tool_names)
    assert "team" not in active_before

    await harness.prompt("hello")
    await harness.prompt("/team add a CLI\nand its tests")
    await harness.prompt("thanks")

    assert ["team" in names for names in recorder.tools] == [False, True, False]
    # The system prompt is built again inside a turn; the command turn's lists the tool.
    assert "team" not in recorder.prompt_tools[0]
    assert any("team" in names for names in recorder.prompt_tools[1:-1])
    assert "team" not in recorder.prompt_tools[-1]
    # The model reads the command's text, and the session keeps it as the user message.
    assert recorder.users[1] == "Use the team for: add a CLI\nand its tests"
    assert harness.active_tool_names == active_before


@pytest.mark.asyncio
async def test_without_a_job_the_command_answers_with_no_model_call() -> None:
    recorder = _Recorder()
    harness = await _harness(recorder)
    message = await harness.prompt("/team")
    assert _text(message) == "Usage: /team <job>"
    assert recorder.tools == []


@pytest.mark.asyncio
async def test_dispatch_returns_the_command_prompt() -> None:
    harness = await _harness(_Recorder())
    result = await harness.dispatch_command("team", "a job")
    assert result == CommandPrompt(text="Use the team for: a job", tools=("team", "nope"))
    # What the handler sent with send_message is dropped, not left for the next turn.
    assert harness.steer_queue == []


@pytest.mark.asyncio
async def test_a_command_only_tool_cannot_be_activated_or_invoked() -> None:
    harness = await _harness(_Recorder())
    assert harness.activate_tools(["team"]) == []
    harness._set_active_tools_sync([*harness.active_tool_names, "team"])
    assert "team" not in harness.active_tool_names
    assert "team" not in harness.deferred_tool_names
    with pytest.raises(PermissionError, match="disabled"):
        await harness.invoke_tool("t-1", "team", {"goal": "x"})


@pytest.mark.asyncio
async def test_the_extension_can_turn_a_command_only_tool_on_for_the_session() -> None:
    recorder = _Recorder()
    harness = await _harness(recorder)
    assert harness.activate_tools(["team"], command_only=True) == ["team"]
    await harness.prompt("one")
    await harness.prompt("two")
    assert ["team" in names for names in recorder.tools] == [True, True]
    # An extension that sets the whole list keeps it on; it can turn it off.
    harness._set_active_tools_sync(list(harness.active_tool_names))
    assert "team" in harness.active_tool_names
    result = await harness.invoke_tool("t-1", "team", {"goal": "x"})
    assert result.content[0]["text"] == "x"
    assert harness.deactivate_tools(["team"]) == ["team"]
    await harness.prompt("three")
    assert "team" not in recorder.tools[-1]
