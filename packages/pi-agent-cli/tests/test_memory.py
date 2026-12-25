"""``/remember`` and the ``remember`` tool (design
``docs/specs/2026-12-25-memory-and-session-search.md``): no change without the user's yes to the
exact text, only the section changes, no secrets, and who has the command and the tool.
"""

from __future__ import annotations

import asyncio
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli import memory, plan_mode
from pi_agent_cli.ask_user_question import QUESTIONS_META, NotShownError
from pi_agent_cli.config import CliConfig, MemoryConfig, load_config
from pi_agent_cli.memory import Memory, MemoryFiles, NoteError, RememberParams
from pi_agent_cli.secret_text import hide_secrets, holds_secret

REPO = Path(__file__).resolve().parents[3]
VECTORS = REPO / "tests" / "conformance" / "memory"
EDITS = json.loads((VECTORS / "edits.json").read_text(encoding="utf-8"))
SECRETS = json.loads((VECTORS / "secrets.json").read_text(encoding="utf-8"))
TODAY = EDITS["today"]
ERRORS = {
    "full": memory.FULL,
    "changed": memory.CHANGED_MEANWHILE,
    "empty": memory.EMPTY,
    "too_long": memory.TOO_LONG,
    "hidden": memory.HIDDEN,
    "secret": memory.SECRET,
}


class _World:
    """A zycode home and a project with a client that answers the forms with *answers*."""

    def __init__(self, tmp_path: Path, *answers: Any) -> None:
        self.home = tmp_path / "home"
        self.project = tmp_path / "project"
        (self.project / ".git").mkdir(parents=True)
        self.answers = list(answers)
        self.asked: list[dict[str, Any]] = []
        self.memory = Memory(
            files=MemoryFiles.of(self.home, self.project),
            session_id="s1",
            elicit=self._elicit,
            today=lambda: TODAY,
        )

    @property
    def everywhere(self) -> Path:
        return self.home / "agent" / "AGENTS.md"

    @property
    def here(self) -> Path:
        return self.project / "AGENTS.md"

    async def _elicit(self, request: dict[str, Any]) -> Any:
        self.asked.append(request)
        answer = self.answers.pop(0)
        if isinstance(answer, Exception):
            raise answer
        if isinstance(answer, str):
            return {"action": "accept", "content": {"q1": answer}}
        return answer

    async def tool(self, **params: Any) -> str:
        text, _ = await self.memory.call(RememberParams(**params), "c1")
        return text


@pytest.mark.parametrize("case", EDITS["edits"], ids=lambda c: c["name"])
def test_a_change_touches_only_its_line(case: dict[str, Any]) -> None:
    def change() -> str:
        if case["op"] == "add":
            return memory.add_note(case["before"], case["note"], TODAY)
        return memory.replace_note(case["before"], case["old"], case.get("note"), TODAY)

    if "error" in case:
        with pytest.raises(NoteError) as error:
            change()
        assert str(error.value) == ERRORS[case["error"]]
    else:
        assert change() == case["after"]


@pytest.mark.parametrize(
    ("before", "after"),
    [
        (
            "# A\n\n```sh\nmake\n",
            "# A\n\n```sh\nmake\n```\n\n## Remembered\n\n- n (2026-12-25)\n",
        ),
        ("~~~~\n~~~\nx", "~~~~\n~~~\nx\n~~~~\n\n## Remembered\n\n- n (2026-12-25)\n"),
        (
            "```\r\nx\r\n",
            "```\r\nx\r\n```\r\n\r\n## Remembered\r\n\r\n- n (2026-12-25)\r\n",
        ),
    ],
)
def test_a_code_block_that_is_never_closed_does_not_hold_the_section(
    before: str, after: str
) -> None:
    """The same pairs as in crates/zycode-acp/src/memory.rs. In the block, the note was not found
    again: it was saved twice, and no one could change or delete it."""
    with_note = memory.add_note(before, "n", TODAY)
    assert with_note == after
    assert memory.saved_notes(with_note) == ["n"]


@pytest.mark.parametrize("case", EDITS["notes"], ids=lambda c: ascii(c["text"][:30]))
def test_which_texts_are_saved(case: dict[str, Any]) -> None:
    if "error" in case:
        with pytest.raises(NoteError) as error:
            memory.clean_note(case["text"])
        assert str(error.value) == ERRORS[case["error"]]
    else:
        assert memory.clean_note(case["text"]) == case["note"]


@pytest.mark.parametrize("case", SECRETS["cases"], ids=lambda c: c["text"][:20])
def test_secrets_are_hidden(case: dict[str, Any]) -> None:
    assert hide_secrets(case["text"]) == case["shown"]
    assert holds_secret(case["text"]) == (case["shown"] != case["text"])


async def test_the_form_shows_the_exact_text_and_the_yes_saves_it(tmp_path: Path) -> None:
    world = _World(tmp_path, memory.THIS_PROJECT)
    text = await world.tool(text="Run  the tests before a commit")
    (request,) = world.asked
    question = request["_meta"][QUESTIONS_META][0]
    assert '"Run the tests before a commit"' in question["question"]
    assert [o["label"] for o in question["options"]] == [
        "All projects",
        "This project",
        "Do not save",
    ]
    assert request["toolCallId"] == "c1"
    assert world.here.read_text() == (
        f"## Remembered\n\n- Run the tests before a commit ({TODAY})\n"
    )
    assert not world.everywhere.exists()
    assert str(world.here) in text


async def test_all_projects_is_the_file_in_the_home(tmp_path: Path) -> None:
    world = _World(tmp_path, memory.ALL_PROJECTS)
    await world.tool(text="Answer in Chinese")
    assert "- Answer in Chinese" in world.everywhere.read_text()
    assert not world.here.exists()


@pytest.mark.parametrize(
    "answer",
    [memory.DO_NOT_SAVE, {"action": "cancel"}, {"action": "decline"}, {"action": "accept"}],
)
async def test_without_a_yes_nothing_changes(tmp_path: Path, answer: Any) -> None:
    world = _World(tmp_path, answer)
    assert await world.tool(text="a rule") == memory.NOT_AGREED
    # The model tries again: the user is not asked a second time.
    assert await world.tool(text="a  rule") == memory.NOT_AGREED
    assert len(world.asked) == 1
    assert not world.here.exists() and not world.everywhere.exists()


async def test_a_client_that_cannot_show_the_form_saves_nothing(tmp_path: Path) -> None:
    world = _World(tmp_path, RuntimeError("the client is gone"), NotShownError())
    assert await world.tool(text="a rule") == memory.NOT_SHOWN
    assert await world.memory.command("a rule") == memory.COMMAND_NOT_HERE
    assert not world.here.exists() and not world.everywhere.exists()


async def test_a_text_that_the_user_types_is_shown_again_before_it_is_saved(
    tmp_path: Path,
) -> None:
    world = _World(tmp_path, "use pnpm, not npm", memory.THIS_PROJECT)
    await world.tool(text="use npm")
    assert '"use pnpm, not npm"' in world.asked[1]["message"]
    assert memory.saved_notes(world.here.read_text()) == ["use pnpm, not npm"]


async def test_the_command_saves_the_words_of_the_user(tmp_path: Path) -> None:
    world = _World(tmp_path, memory.THIS_PROJECT)
    answer = await world.memory.command(" 提交前先跑测试 ")
    assert "toolCallId" not in world.asked[0]
    assert memory.saved_notes(world.here.read_text(encoding="utf-8")) == ["提交前先跑测试"]
    assert str(world.here) in answer
    assert await world.memory.command("  ") == memory.COMMAND_USAGE


async def test_a_secret_is_refused_before_the_question(tmp_path: Path) -> None:
    world = _World(tmp_path)
    with pytest.raises(ValueError, match="never saved"):
        await world.tool(text="token: abcdefgh12345678")
    assert memory.SECRET in await world.memory.command("password=hunter2hunter2")
    assert world.asked == []


async def test_replace_and_delete_show_the_note_and_ask(tmp_path: Path) -> None:
    world = _World(tmp_path, memory.KEEP, memory.REPLACE, {"action": "cancel"}, memory.DELETE)
    start = "# Rules\n\n## Remembered\n\n- use npm (2026-01-02)\n- keep me\n"
    world.here.write_text(start)
    await world.tool(action="replace", old_text="use npm", text="use pnpm!")
    assert world.here.read_text() == start
    # The model may copy the whole line.
    await world.tool(action="replace", old_text="- use npm (2026-01-02)", text="use pnpm")
    assert '"use npm"' in world.asked[1]["message"] and '"use pnpm"' in world.asked[1]["message"]
    replaced = start.replace("use npm (2026-01-02)", f"use pnpm ({TODAY})")
    assert world.here.read_text() == replaced
    await world.tool(action="delete", old_text="keep me")
    assert world.here.read_text() == replaced
    world.memory._declined.clear()
    await world.tool(action="delete", old_text="keep me")
    assert world.here.read_text() == replaced.replace("- keep me\n", "")
    with pytest.raises(ValueError, match="old_text"):
        await world.tool(action="delete", old_text="Rules")


async def test_a_saved_note_is_not_asked_about_again(tmp_path: Path) -> None:
    world = _World(tmp_path, memory.THIS_PROJECT)
    await world.tool(text="a rule")
    before = world.here.read_text()
    assert "saved already" in await world.tool(text="a rule")
    assert len(world.asked) == 1 and world.here.read_text() == before


async def test_a_change_in_the_file_while_the_question_is_open_stays(tmp_path: Path) -> None:
    world = _World(tmp_path)
    world.here.write_text("old\n")

    async def elicit(request: dict[str, Any]) -> Any:
        world.here.write_text("edited by the user\n")
        return {"action": "accept", "content": {"q1": memory.THIS_PROJECT}}

    world.memory._elicit = elicit
    await world.tool(text="a rule")
    assert world.here.read_text().startswith("edited by the user\n\n## Remembered\n")


@pytest.mark.skipif(sys.platform == "win32", reason="symbolic links need a privilege on Windows")
async def test_a_link_is_followed_but_not_out_of_the_project(tmp_path: Path) -> None:
    world = _World(tmp_path, memory.THIS_PROJECT, memory.THIS_PROJECT)
    outside = tmp_path / "bashrc"
    outside.write_text("x\n")
    world.here.symlink_to(outside)
    with pytest.raises(ValueError, match="outside the project"):
        await world.tool(text="a rule")
    assert outside.read_text() == "x\n"
    world.here.unlink()
    (world.project / "CLAUDE.md").write_text("x\n")
    world.here.symlink_to("CLAUDE.md")
    await world.tool(text="a rule")
    assert world.here.is_symlink()
    assert "- a rule" in (world.project / "CLAUDE.md").read_text()


async def test_a_file_that_is_not_utf8_is_left_alone(tmp_path: Path) -> None:
    world = _World(tmp_path, memory.THIS_PROJECT)
    world.here.write_bytes(b"\xff\xfe rules")
    with pytest.raises(ValueError, match="UTF-8"):
        await world.tool(text="a rule")
    assert world.here.read_bytes() == b"\xff\xfe rules"


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX modes")
async def test_the_mode_of_the_file_stays_and_no_temp_file_is_left(tmp_path: Path) -> None:
    world = _World(tmp_path, memory.THIS_PROJECT)
    world.here.write_text("x\n")
    os.chmod(world.here, 0o600)
    await world.tool(text="a rule")
    assert world.here.stat().st_mode & 0o777 == 0o600
    assert sorted(p.name for p in world.project.iterdir()) == [".git", "AGENTS.md"]


_WRITER = """
import asyncio, sys
from functools import partial
from pathlib import Path
from pi_agent_cli.memory import MemoryFiles, add_note
async def main():
    files = MemoryFiles.of(Path(sys.argv[1]), sys.argv[2])
    print("ready", flush=True)
    sys.stdin.readline()
    for i in range(10):
        note = f"{sys.argv[3]} {i}"
        await files.change("project", partial(add_note, note=note, today="2026-12-25"))
asyncio.run(main())
"""


async def test_two_processes_and_two_sessions_keep_each_others_notes(tmp_path: Path) -> None:
    world = _World(tmp_path)
    # A long file makes the time between the read and the write long: without the lock, notes go.
    world.here.write_text(("y" * 79 + "\n") * 40_000)
    args = [sys.executable, "-c", _WRITER, str(world.home), str(world.project)]
    others = [
        subprocess.Popen([*args, name], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        for name in ("a", "b")
    ]
    for process in others:
        assert process.stdout is not None
        await asyncio.to_thread(process.stdout.readline)
    for process in others:
        assert process.stdin is not None
        process.stdin.write(b"go\n")
        process.stdin.close()
    files = MemoryFiles.of(world.home, world.project)

    async def write(name: str) -> None:
        for i in range(10):
            note = f"{name} {i}"
            await files.change("project", lambda c, n=note: memory.add_note(c, n, TODAY))

    await asyncio.gather(write("c"), write("d"))
    assert [await asyncio.to_thread(p.wait, 60) for p in others] == [0, 0]
    notes = memory.saved_notes(world.here.read_text())
    assert sorted(notes) == sorted(f"{n} {i}" for n in "abcd" for i in range(10))


def test_plan_mode_refuses_the_tool() -> None:
    for base in ("ask", "auto", "always-approve"):
        verdict = plan_mode.decide(
            plan_mode.PlanCall("remember", {"text": "x"}, harmless=True),
            plan_mode.PlanContext(cwd="/p", pdd=False, base=base),  # type: ignore[arg-type]
        )
        assert (verdict.kind, verdict.text) == ("refuse", plan_mode.REFUSED_REMEMBER)


def test_the_configuration(tmp_path: Path) -> None:
    assert CliConfig().memory == MemoryConfig(remember=True, search_sessions=False)
    (tmp_path / "agent.toml").write_text(
        '[memory]\nremember = false\nsearch_sessions = "yes"\nother = 1\n'
    )
    config = load_config(tmp_path)
    assert (config.memory.remember, config.memory.search_sessions) == (False, False)
    assert config.memory.notes == (
        'The key "other" in [memory] is not known, and it is ignored.',
        "search_sessions in [memory] must be true or false. It stays off.",
    )
    assert set(config.memory.notes) <= set(config.auto.notes)


def test_the_pi_rust_port_has_the_same_texts() -> None:
    source = REPO / "crates" / "zycode-acp" / "src" / "memory.rs"
    if not source.is_file():
        pytest.skip("no crates folder next to this package")
    rust = source.read_text(encoding="utf-8")
    names = (
        "SNIPPET DESCRIPTION GUIDELINE ACTION_TEXT TEXT_TEXT OLD_TEXT_TEXT ALL_PROJECTS "
        "ALL_PROJECTS_ABOUT THIS_PROJECT THIS_PROJECT_ABOUT DO_NOT_SAVE REPLACE DELETE KEEP "
        "NOTHING_CHANGES COMMAND_DESCRIPTION COMMAND_USAGE COMMAND_NOT_HERE NOT_AGREED NOT_SHOWN "
        "CANCELLED FOLLOW COMMAND_FOLLOW EMPTY TOO_LONG HIDDEN SECRET FULL NO_OLD_TEXT "
        "CHANGED_MEANWHILE NOT_UTF8 OUTSIDE"
    )
    for name in names.split():
        text = getattr(memory, name)
        assert f'"{text}"'.replace('"', '\\"')[2:-2] in rust, name
    plan = (REPO / "crates" / "zycode-acp" / "src" / "plan.rs").read_text(encoding="utf-8")
    assert plan_mode.REFUSED_REMEMBER in plan
