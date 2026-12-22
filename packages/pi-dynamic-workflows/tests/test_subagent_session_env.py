"""The ``bash`` calls of a workflow sub-agent get the variables that the session adds to its
own (``AgentHarness.bash_session_env``: the PDD Kit environment of the CLI)."""

from __future__ import annotations

import shutil
import sys
from pathlib import Path
from typing import Any

import pytest
from pi_dynamic_workflows.subagent import HarnessSubagentExecutor

from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import AssistantMessage, Usage
from pi_agent_core.tests.mock_stream import mock_text_stream
from pi_agent_core.types import DoneEvent, Model, StartEvent

pytestmark = pytest.mark.skipif(
    sys.platform == "win32" or shutil.which("bash") is None,
    reason="the command is written for a POSIX shell",
)


def _one_bash_call(command: str, results: list[str]):
    async def stream_fn(model: Any, context: Any, options: Any = None):
        done = [m for m in context.messages if getattr(m, "role", None) == "toolResult"]
        if done:
            results.extend(
                "".join(block.get("text", "") for block in m.content)
                if isinstance(m.content, list)
                else str(m.content)
                for m in done
            )
            return await mock_text_stream(model, context, options)
        stream = AssistantMessageEventStream()
        partial = AssistantMessage(
            content=[
                {
                    "type": "toolCall",
                    "id": "call_1",
                    "name": "bash",
                    "arguments": {"command": command},
                }
            ],
            api=model.api,
            provider=model.provider,
            model=model.model_id,
            usage=Usage(),
            stopReason="toolUse",
        )
        stream.push(StartEvent(partial=partial.model_copy(deep=True)))
        stream.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
        stream.set_final_message(partial)
        stream.end()
        return stream

    return stream_fn


@pytest.mark.parametrize("with_env", [True, False])
async def test_a_sub_agent_bash_call_gets_the_session_env(tmp_path: Path, with_env: bool):
    results: list[str] = []
    asked: list[bool] = []

    def session_env() -> dict[str, str]:
        asked.append(True)
        return {"PDD_KIT_TEST_VALUE": "from-the-session"}

    executor = HarnessSubagentExecutor(
        stream_fn=_one_bash_call('echo "value=[$PDD_KIT_TEST_VALUE]"', results),
        parent_model=Model(provider="mock", model_id="m1"),
        cwd=str(tmp_path),
        bash_session_env=session_env if with_env else None,
    )

    await executor.run_agent("check it")

    (text,) = results
    if with_env:
        assert "value=[from-the-session]" in text
        assert asked
    else:
        assert "value=[]" in text
