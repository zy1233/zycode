"""The context breakdown: ACP extension X13, ``pi/session/context``.

Record: ``docs/specs/2026-12-12-context-breakdown.md``. The rules under test:

* Every part comes back, in one fixed order, with a count where the part has one. The numbers
  are estimates (4 characters for 1 token), and the result says so.
* The project instructions and the skills are cut out of the system prompt; a prompt with no
  such block is all ``system_prompt``.
* ``prefixTokens`` is the sum of the first four parts (the stable prefix of each request).
* ``used`` is the last count of ``usage_update``, ``size`` the declared window; each is left out
  when the agent has none.
* The request reads only: it writes nothing to the session.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any

import pytest
from acp import RequestError
from pydantic import BaseModel
from test_context_usage import Script, Step, make_agent, make_config, say, settle

from pi_agent_cli.context_usage import (
    CONTEXT_PARTS,
    PREFIX_PARTS,
    add_context_files,
    context_breakdown,
    context_breakdown_result,
    context_file_sizes,
    context_files_hint,
    split_system_prompt,
    tool_definition_tokens,
)
from pi_agent_core.messages import AssistantMessage, ToolResultMessage, Usage, UserMessage
from pi_agent_harness.compaction import estimate_tokens
from pi_agent_harness.messages import CompactionSummaryMessage
from pi_agent_harness.skills import format_skills_for_system_prompt
from pi_agent_harness.types import Skill

PROJECT = (
    "\n\n<project_context>\n\nProject-specific instructions and guidelines:\n\n"
    '<project_instructions path="/r/AGENTS.md">\nbe kind\n</project_instructions>\n\n'
    '<project_instructions path="/r/CLAUDE.md">\nbe brief\n</project_instructions>\n\n'
    "</project_context>"
)


def _skills() -> str:
    skills = [
        Skill(name=name, description="does a thing", content="", filePath=f"/s/{name}/SKILL.md")
        for name in ("alpha", "beta", "gamma")
    ]
    return format_skills_for_system_prompt(skills)


def test_the_system_prompt_is_cut_into_its_three_parts():
    base = "You are an expert coding assistant." + "x" * 80
    prompt = base + PROJECT + "\n\nGit status here" + _skills() + "\nCurrent working directory: /r"

    parts = split_system_prompt(prompt)

    files, files_count = parts["context_files"]
    skills, skills_count = parts["skills"]
    rest, _ = parts["system_prompt"]
    assert files.startswith("<project_context>") and files.endswith("</project_context>")
    assert files_count == 2
    assert skills.startswith("The following skills") and skills.endswith("</available_skills>")
    assert skills_count == 3
    assert "be kind" not in rest and "<skill>" not in rest
    assert rest.startswith(base) and "Git status here" in rest and "Current working" in rest
    # Nothing is lost and nothing is counted twice.
    assert len(rest) + len(files) + len(skills) == len(prompt)


def test_a_prompt_with_no_blocks_is_all_system_prompt():
    parts = split_system_prompt("You are a helpful assistant.")
    assert parts["system_prompt"] == ("You are a helpful assistant.", 0)
    assert parts["context_files"] == ("", 0)
    assert parts["skills"] == ("", 0)


def test_a_block_that_is_not_closed_stays_in_the_system_prompt():
    prompt = "base <project_context> never closed"
    assert split_system_prompt(prompt)["system_prompt"] == (prompt, 0)


class _Args(BaseModel):
    path: str


@dataclass
class _Tool:
    """The fields of an ``AgentTool`` that a definition sends."""

    name: str
    parameters: Any
    description: str = "Read a file"


def test_a_tool_counts_its_name_its_description_and_its_schema():
    as_dict = _Tool("read", {"type": "object", "properties": {"path": {"type": "string"}}})
    as_model = _Tool("read", _Args)
    assert tool_definition_tokens(as_dict) == (
        estimate_tokens("read")
        + estimate_tokens("Read a file")
        + estimate_tokens('{"properties": {"path": {"type": "string"}}, "type": "object"}')
    )
    assert tool_definition_tokens(as_model) > estimate_tokens("read") + estimate_tokens(
        "Read a file"
    )


def _messages() -> list[Any]:
    assistant = AssistantMessage(
        content=[
            {"type": "thinking", "thinking": "t" * 40},
            {"type": "text", "text": "a" * 20},
            {"type": "toolCall", "id": "c1", "name": "read", "arguments": {"path": "x"}},
            {"type": "toolCall", "id": "c2", "name": "read", "arguments": {"path": "y"}},
        ],
        usage=Usage(input=10, totalTokens=10),
        stopReason="toolUse",
        timestamp=1,
    )
    results = [
        ToolResultMessage(
            toolCallId=f"c{i}",
            toolName="read",
            content=[{"type": "text", "text": "r" * 400}],
            timestamp=1,
        )
        for i in (1, 2)
    ]
    summary = CompactionSummaryMessage(summary="s" * 80, tokensBefore=1, timestamp=1)
    return [summary, UserMessage(content="u" * 8, timestamp=1), assistant, *results]


SCHEMA = {"type": "object", "properties": {"path": {"type": "string"}}}


def test_the_messages_go_to_their_parts():
    # pi-rust has the same case with the same numbers (``the_messages_go_to_their_parts`` in
    # ``crates/zycode-acp/src/context_usage.rs``).
    parts = context_breakdown("p" * 40, [_Tool("read", SCHEMA)], _messages())

    assert list(parts) == list(CONTEXT_PARTS)
    assert parts["system_prompt"] == (10, 0)
    assert parts["context_files"] == (0, 0)
    assert parts["tool_definitions"] == (20, 1)
    assert parts["summaries"] == (20, 1)
    assert parts["user_messages"] == (2, 1)
    assert parts["reasoning"] == (10, 0)
    assert parts["assistant_text"] == (5, 0)
    calls = 2 * (estimate_tokens("read") + estimate_tokens('{"path": "x"}'))
    assert parts["tool_calls"] == (calls, 2)
    assert parts["tool_results"] == (200, 2)
    result = context_breakdown_result("s1", parts, used=None, size=None)
    assert (result["estimatedTokens"], result["prefixTokens"]) == (277, 30)


def test_the_result_has_every_part_the_sums_and_the_estimator():
    parts = context_breakdown("p" * 40 + PROJECT, [_Tool("read", _Args)], _messages())

    result = context_breakdown_result("s1", parts, used=1234, size=200_000)

    assert result["sessionId"] == "s1"
    assert result["estimator"] == "chars/4"
    assert [row["kind"] for row in result["parts"]] == list(CONTEXT_PARTS)
    counted = {row["kind"] for row in result["parts"] if "count" in row}
    assert counted == {
        "context_files",
        "skills",
        "tool_definitions",
        "user_messages",
        "tool_calls",
        "tool_results",
        "summaries",
    }
    assert result["estimatedTokens"] == sum(tokens for tokens, _ in parts.values())
    assert result["prefixTokens"] == sum(parts[p][0] for p in PREFIX_PARTS)
    assert (result["used"], result["size"]) == (1234, 200_000)


def test_used_and_size_are_left_out_when_the_agent_has_none():
    result = context_breakdown_result("s1", context_breakdown("", [], []), used=None, size=None)
    assert "used" not in result and "size" not in result
    assert result["estimatedTokens"] == 0


# --- Over the agent ------------------------------------------------------------------------


async def _breakdown(agent: Any, session_id: str) -> dict[str, Any]:
    return await agent.ext_method("pi/session/context", {"sessionId": session_id})


def test_each_project_file_has_its_size_in_bytes():
    """Rule U3: the UTF-8 size of the text that the model gets, in the order of the prompt."""
    prompt = "base" + PROJECT.replace("be brief", "naïve") + _skills()
    assert context_file_sizes(prompt) == [
        {"path": "/r/AGENTS.md", "bytes": 7},
        {"path": "/r/CLAUDE.md", "bytes": 6},
    ]
    escaped = '<project_context>\n<project_instructions path="/a/&quot;b&quot; &amp; c.md">\n\n'
    assert context_file_sizes(escaped + "</project_instructions>\n</project_context>") == [
        {"path": '/a/"b" & c.md', "bytes": 0}
    ]
    assert context_file_sizes("base" + _skills()) == []


def test_the_hint_comes_only_above_the_limit():
    assert context_files_hint(8192, 8192) is None
    assert context_files_hint(9000, 0) is None
    assert context_files_hint(8193, 8192) == (
        "The project instruction files are 8193 bytes together, more than 8192. "
        "Rules that a tool can check work better as a lint rule or a test."
    )
    result: dict[str, Any] = {}
    assert add_context_files(result, "base") == {}
    add_context_files(result, "base" + PROJECT, hint_bytes=10)
    assert result["contextFiles"] == [
        {"path": "/r/AGENTS.md", "bytes": 7},
        {"path": "/r/CLAUDE.md", "bytes": 8},
    ]
    assert "15 bytes together, more than 10" in result["contextFilesHint"]
    assert "contextFilesHint" not in add_context_files({}, "base" + PROJECT)


@pytest.mark.asyncio
async def test_the_agent_announces_the_capability(tmp_path):
    agent, _ = make_agent(tmp_path, Script())
    response = await agent.initialize(protocol_version=1)
    assert response.field_meta["pi/capabilities"]["contextBreakdown"] is True


@pytest.mark.asyncio
async def test_a_new_session_has_a_prefix_and_no_messages(tmp_path):
    (tmp_path / "AGENTS.md").write_text("be kind " * 50, encoding="utf-8")
    agent, _ = make_agent(tmp_path, Script())
    session_id = (await agent.new_session(cwd=str(tmp_path))).session_id
    await settle(agent)

    result = await _breakdown(agent, session_id)

    parts = {row["kind"]: row for row in result["parts"]}
    assert parts["system_prompt"]["tokens"] > 0
    assert parts["tool_definitions"]["count"] >= 7  # the built-in coding tools
    assert parts["tool_definitions"]["tokens"] > 0
    assert parts["user_messages"]["count"] == 0
    assert result["prefixTokens"] == result["estimatedTokens"]
    assert "used" not in result  # nothing counted yet
    assert result["size"] == 200_000
    agents = [f for f in result["contextFiles"] if f["path"].endswith("AGENTS.md")]
    assert agents == [{"path": str(tmp_path / "AGENTS.md"), "bytes": 400}]
    assert "contextFilesHint" not in result


@pytest.mark.asyncio
async def test_large_project_files_bring_the_hint(tmp_path):
    (tmp_path / "AGENTS.md").write_text("x" * 300, encoding="utf-8")
    agent, _ = make_agent(tmp_path, Script(), make_config(context_files_hint_bytes=200))
    session_id = (await agent.new_session(cwd=str(tmp_path))).session_id
    await settle(agent)

    result = await _breakdown(agent, session_id)

    assert "more than 200" in result["contextFilesHint"]


@pytest.mark.asyncio
async def test_after_a_turn_the_messages_and_the_count_come_back(tmp_path):
    agent, client = make_agent(tmp_path, Script(Step(total=12_000, text="b" * 400)))
    session_id = (await agent.new_session(cwd=str(tmp_path))).session_id
    await say(agent, session_id, "q" * 40)
    sent = len(client.updates)

    result = await _breakdown(agent, session_id)

    parts = {row["kind"]: row for row in result["parts"]}
    estimate = {"method": "estimate"}
    assert parts["user_messages"] == {"kind": "user_messages", "tokens": 10, "count": 1, **estimate}
    assert parts["assistant_text"] == {"kind": "assistant_text", "tokens": 100, **estimate}
    # The scripted model has no tokenizer: every part is an estimate, and the result says why.
    assert result["counter"] == {"method": "estimate", "note": "no_tokenizer"}
    assert result["used"] == 12_000
    assert len(client.updates) == sent  # the request sends nothing and writes nothing


@pytest.mark.asyncio
async def test_a_model_with_no_window_has_no_size(tmp_path):
    agent, _ = make_agent(tmp_path, Script(), make_config(window=None))
    session_id = (await agent.new_session(cwd=str(tmp_path))).session_id
    assert "size" not in await _breakdown(agent, session_id)


@pytest.mark.asyncio
async def test_a_request_with_no_session_or_an_unknown_session_is_refused(tmp_path):
    agent, _ = make_agent(tmp_path, Script())
    with pytest.raises(RequestError):
        await agent.ext_method("pi/session/context", {})
    with pytest.raises(RequestError):
        await _breakdown(agent, "no-such-session")
