"""Tests for pi-aligned system prompt assembly."""

from __future__ import annotations

from pathlib import Path

import pytest

from pi_agent_cli.create_harness import build_coding_agent_harness_system_prompt
from pi_agent_cli.system_prompt import BuildSystemPromptOptions, build_system_prompt
from pi_agent_core.coding_tools import create_all_tools, create_coding_tools, create_read_only_tools
from pi_agent_harness.types import Skill

_CWD = "/workspace"


@pytest.mark.parametrize(
    ("factory", "name"),
    [
        (lambda: create_coding_tools(_CWD), "read"),
        (lambda: create_coding_tools(_CWD), "bash"),
        (lambda: create_coding_tools(_CWD), "edit"),
        (lambda: create_coding_tools(_CWD), "write"),
        (lambda: create_read_only_tools(_CWD), "grep"),
        (lambda: create_read_only_tools(_CWD), "find"),
        (lambda: create_read_only_tools(_CWD), "ls"),
    ],
)
def test_tool_contribution_appears_once_in_system_prompt(factory, name):
    tools = factory()
    tool = next(item for item in tools if item.name == name)
    snippet = getattr(tool, "prompt_snippet", None)
    guidelines = list(getattr(tool, "prompt_guidelines", None) or [])

    prompt = build_coding_agent_harness_system_prompt(
        cwd=_CWD,
        tools=tools,
        active_tool_names=[tool.name for tool in tools],
    )

    if snippet:
        assert prompt.count(snippet) == 1
    for guideline in guidelines:
        assert prompt.count(guideline) == 1


def test_bash_pi_guideline_absent_when_session_env_disabled():
    from pi_agent_core.coding_tools.bash import create_bash_tool

    tool = create_bash_tool(_CWD, expose_session_environment=False)
    prompt = build_coding_agent_harness_system_prompt(
        cwd=_CWD,
        tools=[tool],
        active_tool_names=["bash"],
    )
    assert "PI_* environment variables" not in prompt


def test_default_coding_tools_prompt_structure():
    tools = create_coding_tools(_CWD)
    prompt = build_coding_agent_harness_system_prompt(
        cwd=_CWD,
        tools=tools,
        active_tool_names=[tool.name for tool in tools],
    )
    assert "Available tools:" in prompt
    assert "- read: Read file contents" in prompt
    assert "- bash: Execute bash commands" in prompt
    assert "Be concise in your responses" in prompt
    assert f"Current working directory: {_CWD}" in prompt


def test_the_prompt_constrains_search_to_workspace():
    """Do not scan outside cwd (~, OneDrive, /tmp, ~/.zycode) unless explicitly requested."""
    from pi_agent_cli.system_prompt import WORKSPACE_SCOPE_GUIDELINE

    tools = create_coding_tools(_CWD)
    prompt = build_coding_agent_harness_system_prompt(
        cwd=_CWD,
        tools=tools,
        active_tool_names=[tool.name for tool in tools],
    )
    assert prompt.count(f"- {WORKSPACE_SCOPE_GUIDELINE}") == 1
    assert "or a tool result or a skill names a path there" in prompt
    no_tools = build_coding_agent_harness_system_prompt(cwd=_CWD, tools=[], active_tool_names=[])
    assert WORKSPACE_SCOPE_GUIDELINE not in no_tools


def test_the_prompt_asks_to_claim_verified_only_for_commands_that_ran():
    """Zycode rule U4 (user's decision, 2026-12-18): the last guideline, with or without tools."""
    from pi_agent_cli.system_prompt import VERIFIED_CLAIMS_GUIDELINE

    tools = create_coding_tools(_CWD)
    for active in ([tool.name for tool in tools], []):
        prompt = build_coding_agent_harness_system_prompt(
            cwd=_CWD, tools=tools, active_tool_names=active
        )
        assert prompt.count(VERIFIED_CLAIMS_GUIDELINE) == 1
        assert (
            f"- Show file paths clearly when working with files\n- {VERIFIED_CLAIMS_GUIDELINE}\n"
            in prompt
        )


def test_the_prompt_asks_for_independent_tool_calls_in_one_response():
    """Fewer model calls (user's decision, 2026-12-08: as Claude Code asks of its model)."""
    from pi_agent_cli.system_prompt import PARALLEL_TOOL_CALLS_GUIDELINE

    tools = create_coding_tools(_CWD)
    prompt = build_coding_agent_harness_system_prompt(
        cwd=_CWD,
        tools=tools,
        active_tool_names=[tool.name for tool in tools],
    )
    assert prompt.count(f"- {PARALLEL_TOOL_CALLS_GUIDELINE}") == 1
    no_tools = build_coding_agent_harness_system_prompt(cwd=_CWD, tools=[], active_tool_names=[])
    assert PARALLEL_TOOL_CALLS_GUIDELINE not in no_tools


def test_skills_appended_only_when_read_tool_active():
    skills = [
        Skill(
            name="writer",
            description="Write polished text",
            content="Body",
            filePath="/skills/writer/SKILL.md",
        )
    ]
    read_only = [tool for tool in create_read_only_tools(_CWD) if tool.name != "read"]
    prompt_without_read = build_system_prompt(
        BuildSystemPromptOptions(
            cwd=_CWD,
            selected_tools=[tool.name for tool in read_only],
            tool_snippets={
                tool.name: tool.prompt_snippet
                for tool in read_only
                if getattr(tool, "prompt_snippet", None)
            },
            skills=skills,
        )
    )
    assert "<available_skills>" not in prompt_without_read

    coding_tools = create_coding_tools(_CWD)
    prompt_with_read = build_coding_agent_harness_system_prompt(
        cwd=_CWD,
        tools=coding_tools,
        active_tool_names=[tool.name for tool in coding_tools],
        system_prompt_options=BuildSystemPromptOptions(cwd=_CWD, skills=skills),
    )
    assert "<available_skills>" in prompt_with_read
    assert "<name>writer</name>" in prompt_with_read


def test_project_context_in_custom_prompt():
    from pi_agent_cli.system_prompt import ContextFile

    prompt = build_system_prompt(
        BuildSystemPromptOptions(
            cwd=_CWD,
            custom_prompt="Custom body",
            context_files=[ContextFile(path="AGENTS.md", content="Be careful")],
        )
    )
    assert prompt.startswith("Custom body")
    assert "<project_context>" in prompt
    assert '<project_instructions path="AGENTS.md">' in prompt
    assert "Be careful" in prompt


def test_golden_default_four_tool_snapshot():
    from pi_agent_cli.system_prompt import _docs_paths

    tools = create_coding_tools(_CWD)
    prompt = build_coding_agent_harness_system_prompt(
        cwd=_CWD,
        tools=tools,
        active_tool_names=[tool.name for tool in tools],
    )
    readme_path, docs_path, _ = _docs_paths()
    normalized_prompt = (
        prompt.replace(readme_path, "<PI_DOCS>/README.md")
        .replace(docs_path, "<PI_DOCS>/docs")
        .replace("\r\n", "\n")
    )
    golden = Path(__file__).with_name("snapshots") / "default_coding_tools_prompt.txt"
    if not golden.exists():
        golden.parent.mkdir(parents=True, exist_ok=True)
        golden.write_text(normalized_prompt, encoding="utf-8")
        pytest.skip("golden snapshot created")
    expected = golden.read_text(encoding="utf-8").replace("\r\n", "\n")
    assert normalized_prompt == expected


def test_all_seven_tools_listed():
    tools = list(create_all_tools(_CWD).values())
    prompt = build_coding_agent_harness_system_prompt(
        cwd=_CWD,
        tools=tools,
        active_tool_names=[tool.name for tool in tools],
    )
    for name in ("read", "bash", "edit", "write", "grep", "find", "ls"):
        assert f"- {name}:" in prompt


def test_switching_builtin_avatars_leaves_system_prompt_byte_identical(tmp_path: Path):
    from pi_agent_cli.factory import _read_avatar_persona_block

    tools = create_coding_tools(_CWD)
    active = [tool.name for tool in tools]

    def build_for_home() -> str:
        block = _read_avatar_persona_block(tmp_path)
        options = BuildSystemPromptOptions(cwd=_CWD, append_system_prompt=block)
        return build_coding_agent_harness_system_prompt(
            cwd=_CWD,
            tools=tools,
            active_tool_names=active,
            system_prompt_options=options,
        )

    baseline = build_for_home()
    config = tmp_path / "agent.toml"

    # Switching across built-in presets, changing display name, hiding the avatar, or keeping
    # draft persona text while persona_enabled is false must leave the prompt byte-identical.
    for content in (
        '[avatar]\nenabled = true\nname = "Pipi"\n'
        'active_id = "preset:pipi"\npersona_enabled = false\n',
        '[avatar]\nenabled = true\nname = "Mochi"\n'
        'active_id = "preset:mochi"\npersona_enabled = false\n',
        '[avatar]\nenabled = true\nname = "Kuro"\n'
        'active_id = "preset:kuro"\npersona_enabled = false\n',
        '[avatar]\nenabled = false\nname = "Boba"\n'
        'active_id = "preset:kuro"\npersona_enabled = false\n'
        'persona = "Draft persona"\n',
        '[avatar]\nname = "Mochi"\npersona = "Legacy persona without opt-in flag"\n',
    ):
        config.write_text(content, encoding="utf-8")
        assert _read_avatar_persona_block(tmp_path) is None
        assert build_for_home().encode("utf-8") == baseline.encode("utf-8")


def test_avatar_persona_block_only_injected_when_opted_in_without_name(tmp_path: Path):
    from pi_agent_cli.factory import _read_avatar_persona_block

    config = tmp_path / "agent.toml"
    config.write_text(
        '[avatar]\nenabled = false\nname = "Mochi"\n'
        'persona_enabled = true\npersona = "Speak calmly and concisely."\n',
        encoding="utf-8",
    )
    block = _read_avatar_persona_block(tmp_path)
    assert block == "## Assistant Persona\nSpeak calmly and concisely."
    assert "Mochi" not in block

    # Blank persona with persona_enabled = true still produces None.
    config.write_text(
        '[avatar]\nname = "Kuro"\npersona_enabled = true\npersona = "   "\n',
        encoding="utf-8",
    )
    assert _read_avatar_persona_block(tmp_path) is None


def test_the_search_scope_stays_in_the_prompt_when_only_scripts_search():
    """``/codemode only`` defers every tool, but a script still searches files with them."""
    from pi_agent_cli.system_prompt import WORKSPACE_SCOPE_GUIDELINE

    snippets = {"codemode": "Run a script", "tool_search": "Find a deferred tool"}

    def prompt(deferred: list[str]) -> str:
        return build_system_prompt(
            BuildSystemPromptOptions(
                cwd=_CWD,
                selected_tools=list(snippets),
                tool_snippets=snippets,
                deferred_tool_names=deferred,
            )
        )

    assert WORKSPACE_SCOPE_GUIDELINE in prompt(["bash", "find", "grep", "ls", "read"])
    # Deferred tools that do not search files change nothing.
    assert WORKSPACE_SCOPE_GUIDELINE not in prompt(["mcp__docs__query"])
