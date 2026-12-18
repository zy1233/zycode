"""Post-edit checks (Zycode rule U1): `[post_edit_checks]` and the `tool_result` hook."""

from __future__ import annotations

import shutil
import sys
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli.config import CliConfig, load_config
from pi_agent_cli.extension_trust import ProjectTrust
from pi_agent_cli.factory import create_session_harness
from pi_agent_cli.post_edit_checks import (
    PostEditCheck,
    PostEditChecksConfig,
    checks_for_file,
    cut_output,
    quote_for_shell,
    run_post_edit_checks,
)
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import AssistantMessage, Usage
from pi_agent_core.tests.mock_stream import mock_text_stream
from pi_agent_core.types import DoneEvent, StartEvent
from pi_agent_harness import JsonlSessionRepo

needs_bash = pytest.mark.skipif(
    sys.platform == "win32" or shutil.which("bash") is None,
    reason="the checks run with the bash tool's shell",
)


def _write_config(home: Path, text: str) -> CliConfig:
    (home / "agent.toml").write_text(text, encoding="utf-8")
    return load_config(home)


def test_the_checks_are_off_by_default(tmp_path: Path):
    config = load_config(tmp_path)

    assert config.post_edit_checks == PostEditChecksConfig()
    assert config.post_edit_checks.active is False
    assert config.post_edit_checks.timeout_seconds == 60.0


def test_the_table_is_read_with_notes(tmp_path: Path):
    config = _write_config(
        tmp_path,
        "[post_edit_checks]\nenabled = true\ntimeout_seconds = 30\nmax_output_bytes = 1000\n"
        '[[post_edit_checks.commands]]\nfiles = "*.py"\ncommand = "ruff check {file}"\n',
    )
    checks = config.post_edit_checks

    assert checks.active is True
    assert checks.commands == (PostEditCheck(files="*.py", command="ruff check {file}"),)
    assert checks.timeout_seconds == 30.0
    assert checks.max_output_bytes == 1000
    assert checks.notes == ()

    config = _write_config(
        tmp_path,
        '[post_edit_checks]\nenabled = "yes"\ntimeout_seconds = 0\nmax_output_bytes = 10\n'
        "other = 1\n"
        '[[post_edit_checks.commands]]\nfiles = "*.py"\n'
        '[[post_edit_checks.commands]]\nfiles = "*.rs"\ncommand = "cargo check"\n',
    )
    checks = config.post_edit_checks

    assert checks.enabled is False
    assert checks.commands == (PostEditCheck(files="*.rs", command="cargo check"),)
    assert checks.timeout_seconds == 60.0
    assert checks.max_output_bytes == 4096
    assert checks.notes == (
        'The key "other" in [post_edit_checks] is not known, and it is ignored.',
        "enabled in [post_edit_checks] must be true or false. The checks are off.",
        "Entry 1 of [[post_edit_checks.commands]] needs the strings files and command, "
        "and it is ignored.",
        "timeout_seconds in [post_edit_checks] must be a number from 1 to 600. "
        "The agent uses 60 seconds.",
        "max_output_bytes in [post_edit_checks] must be a whole number from 256 to 65536. "
        "The agent uses 4096.",
    )
    # The notes reach the user with the other notes of the configuration.
    assert set(checks.notes) <= set(config.auto.notes)


def test_a_glob_works_as_in_the_find_tool():
    commands = (
        PostEditCheck(files="*.py", command="a"),
        PostEditCheck(files="src/*.py", command="b"),
        PostEditCheck(files="/top.py", command="c"),
        PostEditCheck(files="**/*.rs", command="d"),
    )

    def names(path: str) -> list[str]:
        return [check.command for check in checks_for_file(commands, path)]

    assert names("a.py") == ["a"]
    assert names("pkg/src/x.py") == ["a", "b"]
    assert names("top.py") == ["a", "c"]
    assert names("deep/top.py") == ["a"]
    assert names("crates/x/src/lib.rs") == ["d"]
    assert names("README.md") == []


def test_a_file_name_is_one_word_for_the_shell():
    assert quote_for_shell("a b.py") == "'a b.py'"
    assert quote_for_shell("it's.py") == "'it'\\''s.py'"


def test_long_output_keeps_its_start_and_the_status_line():
    text = "".join(f"line {n}\n" for n in range(1000)) + "\nCommand exited with code 1"

    cut = cut_output(text, 256)

    assert cut.startswith("line 0\nline 1\n")
    assert cut.endswith("more bytes of output]\nCommand exited with code 1")
    assert len(cut.encode("utf-8")) < 256 + 100
    assert cut_output("short\nCommand exited with code 2", 256) == (
        "short\nCommand exited with code 2"
    )
    # A character that the limit splits is left out whole (the same case as pi-rust).
    wide = cut_output("é" * 300 + "\nend", 257)
    assert wide.startswith("é" * 128 + "\n")
    assert "[... 344 more bytes of output]" in wide
    assert wide.endswith("\nend")


@needs_bash
@pytest.mark.asyncio
async def test_a_failing_check_returns_its_output_and_a_passing_one_nothing(tmp_path: Path):
    (tmp_path / "it's here.py").write_text("x = 1\n", encoding="utf-8")
    config = PostEditChecksConfig(
        enabled=True,
        commands=(
            PostEditCheck(files="*.py", command="true"),
            PostEditCheck(files="*.py", command="echo checked {file}; exit 3"),
            PostEditCheck(files="*.rs", command="echo never; exit 1"),
        ),
    )

    text = await run_post_edit_checks(config, str(tmp_path), "it's here.py")

    assert text is not None
    assert text.startswith("Post-edit check failed: echo checked 'it'\\''s here.py'; exit 3\n")
    assert "checked it's here.py" in text
    assert text.endswith("Command exited with code 3")
    assert "never" not in text

    passing = PostEditChecksConfig(
        enabled=True, commands=(PostEditCheck(files="*.py", command="true"),)
    )
    assert await run_post_edit_checks(passing, str(tmp_path), "it's here.py") is None


@needs_bash
@pytest.mark.asyncio
async def test_a_check_that_runs_too_long_is_stopped(tmp_path: Path):
    config = PostEditChecksConfig(
        enabled=True,
        commands=(PostEditCheck(files="*.py", command="sleep 30"),),
        timeout_seconds=1.0,
    )

    text = await run_post_edit_checks(config, str(tmp_path), str(tmp_path / "a.py"))

    assert text is not None
    assert "timed out" in text.lower()


@needs_bash
@pytest.mark.asyncio
async def test_a_file_outside_the_project_is_not_checked(tmp_path: Path):
    project = tmp_path / "project"
    project.mkdir()
    config = PostEditChecksConfig(
        enabled=True, commands=(PostEditCheck(files="*.py", command="exit 1"),)
    )

    assert await run_post_edit_checks(config, str(project), str(tmp_path / "a.py")) is None


async def _write_call_stream(model: Any, context: Any, options: Any = None):
    if any(getattr(m, "role", None) == "toolResult" for m in context.messages):
        return await mock_text_stream(model, context, options)
    stream = AssistantMessageEventStream()
    partial = AssistantMessage(
        content=[
            {
                "type": "toolCall",
                "id": "call_1",
                "name": "write",
                "arguments": {"path": "a.py", "content": "x = 1\n"},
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


async def _write_result_text(tmp_path: Path, config: CliConfig, trust: ProjectTrust) -> str:
    project = tmp_path / "project"
    project.mkdir(parents=True, exist_ok=True)
    repo = JsonlSessionRepo(tmp_path / "sessions")
    session = await repo.create({"cwd": str(project)})
    harness = await create_session_harness(
        session=session,
        cwd=project,
        config=config,
        stream_fn=_write_call_stream,
        home=tmp_path,
        trust=trust,
    )
    await harness.prompt("write it")
    context = await session.build_context()
    (result,) = [m for m in context.messages if getattr(m, "role", None) == "toolResult"]
    assert result.isError is False
    return "".join(block.get("text", "") for block in result.content)


CHECKED = CliConfig(
    post_edit_checks=PostEditChecksConfig(
        enabled=True,
        commands=(PostEditCheck(files="*.py", command="echo lint says no {file}; exit 1"),),
    )
)


@needs_bash
@pytest.mark.asyncio
async def test_a_write_in_a_trusted_project_gets_the_failure_of_its_check(tmp_path: Path):
    trust = ProjectTrust()
    trust.grant()

    text = await _write_result_text(tmp_path, CHECKED, trust)

    assert "Successfully wrote" in text
    assert "Post-edit check failed: echo lint says no 'a.py'; exit 1" in text
    assert "lint says no a.py" in text


@needs_bash
@pytest.mark.asyncio
async def test_no_check_runs_in_an_untrusted_project_or_when_the_checks_are_off(tmp_path: Path):
    untrusted = await _write_result_text(tmp_path / "one", CHECKED, ProjectTrust())
    trust = ProjectTrust()
    trust.grant()
    off = CliConfig(
        post_edit_checks=PostEditChecksConfig(commands=CHECKED.post_edit_checks.commands)
    )
    disabled = await _write_result_text(tmp_path / "two", off, trust)

    for text in (untrusted, disabled):
        assert "Successfully wrote" in text
        assert "Post-edit check" not in text


@needs_bash
@pytest.mark.asyncio
async def test_the_hook_skips_failed_calls_and_other_tools(tmp_path: Path):
    from types import SimpleNamespace

    from pi_agent_cli.post_edit_checks import make_post_edit_hook

    hook = make_post_edit_hook(CHECKED.post_edit_checks, str(tmp_path), lambda: True)

    def event(name: str, is_error: bool) -> Any:
        return SimpleNamespace(
            toolName=name,
            isError=is_error,
            input={"path": "a.py"},
            content=[{"type": "text", "text": "done"}],
        )

    assert await hook(event("edit", True)) is None
    assert await hook(event("read", False)) is None
    result = await hook(event("edit", False))
    assert result["content"][0] == {"type": "text", "text": "done"}
    assert "lint says no a.py" in result["content"][1]["text"]
