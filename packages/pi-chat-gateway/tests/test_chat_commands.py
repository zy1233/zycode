"""The commands of the chat gateway: the command table, the help card and its buttons, the
project commands (list, pick, make, forget) and the session commands (list, resume).

A typed command is finished when ``FakePlatform.say`` returns, so a test reads what the gateway
posted right after it. A tap on a help button runs its command in the background: the test waits.
The project commands start no agent. The session commands run against the real agent (mock LLM).
"""

from __future__ import annotations

import asyncio
import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import replace
from pathlib import Path

import pytest
from gateway_support import (
    OWNER,
    TENANT,
    T,
    make_config,
    mock_agent_command,
    running_gateway,
    tool_agent_command,
)

from pi_chat_gateway.commands import (
    BUTTON_COMMANDS,
    COMMANDS,
    GATEWAY_COMMANDS,
    Command,
    native_command,
    parse_command,
)
from pi_chat_gateway.config import ChannelConfig, ProjectConfig
from pi_chat_gateway.platforms.base import ActionReply, Chat, InboundAction, InboundMessage
from pi_chat_gateway.platforms.fake import FakePlatform
from pi_chat_gateway.render.cards import help_card
from pi_chat_gateway.render.text import Redactor
from pi_chat_gateway.store import BindingKey
from pi_chat_gateway.texts import Texts

MOCK = {"PI_USE_MOCK": "1"}
MEMBER = "ou_member"  # a member of the group: allowed to talk there, not the owner
GROUP = "oc_group"
DM = BindingKey("fake", "oc_dm", "")


async def say(platform: FakePlatform, text: str, **kwargs) -> str:
    """Send *text*, and return the text of what the gateway posted before ``say`` came back."""
    before = len(platform.sent)
    await platform.say(text, **kwargs)
    return "\n".join(s.text for s in platform.sent[before:])


async def eventually(check, seconds: float = 10.0) -> None:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + seconds
    while not check():
        if loop.time() > deadline:
            raise TimeoutError("what the test waited for did not happen")
        await asyncio.sleep(0.02)


def audit(gateway) -> list[dict]:
    path = gateway.audit.path
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text("utf-8").splitlines()]


async def turns_done(platform: FakePlatform, gateway, count: int) -> None:
    """Wait until *count* turns are over and no runner is busy: the next command is not refused."""

    def over() -> bool:
        done = sum(1 for s in platform.sent if s.live and s.card.title.endswith(T("status_done")))
        return done == count and not any(r.busy for r in gateway.runners.values())

    await platform.wait_for(over, 120)


def group_config(home: Path, project: Path, **overrides):
    channel = ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER}))
    return make_config(home, project, channels=(channel,), **overrides)


@pytest.fixture
def root(tmp_path: Path) -> Path:
    """The ``projects_root``: an existing folder, as ``config.py`` hands it to the gateway."""
    path = tmp_path / "projects-root"
    path.mkdir()
    return path.resolve()


@pytest.fixture
def other(tmp_path: Path) -> Path:
    """A second project of chat.toml."""
    path = tmp_path / "other"
    path.mkdir()
    return path


def two_projects(home: Path, project: Path, other: Path, **overrides):
    projects = (ProjectConfig("demo", project), ProjectConfig("other", other))
    return make_config(home, project, projects=projects, **overrides)


# -- the command table --------------------------------------------------------------------------


def test_the_command_table_is_the_one_list():
    names = [spec.name for spec in COMMANDS]
    assert len(names) == len(set(names)), "a name twice"
    assert tuple(names) == GATEWAY_COMMANDS
    assert all(re.fullmatch(r"[a-z]+", name) for name in names)
    # The summary is the description that Slack shows beside the command: one line of English.
    assert all(spec.summary.isascii() and 0 < len(spec.summary) <= 100 for spec in COMMANDS)
    assert set(BUTTON_COMMANDS) <= set(names) and "pair" not in BUTTON_COMMANDS
    # A button is the whole command: it may not need an argument (``[value]`` is optional).
    for spec in COMMANDS:
        if spec.name in BUTTON_COMMANDS:
            assert spec.usage == "" or spec.usage.startswith("["), spec.name


def test_a_typed_command_has_its_argument_and_any_case():
    assert parse_command("/Project new alpha") == Command("project", "new alpha")
    assert parse_command("  /sessions  ") == Command("sessions", "")
    assert parse_command("/resume 2") == Command("resume", "2")
    for text in ("/unknown", "sessions", "hello /new", "/zycode-new", ""):
        assert parse_command(text) is None, text


@pytest.mark.parametrize(
    ("typed", "name"),
    [
        ("/zycode-new", "new"),
        ("/ZYCODE-Sessions", "sessions"),
        ("zycode-status", "status"),
        (" /zycode-help ", "help"),
        ("/new", "new"),  # a workspace may register the names without the prefix
    ],
)
def test_a_native_command_is_the_gateway_command_with_a_prefix(typed: str, name: str):
    assert native_command(typed) == name


@pytest.mark.parametrize(
    "typed", ["", "/", "/zycode-", "/zycode-nope", "/zycode-zycode-new", "/status2", "/skill:x"]
)
def test_a_command_that_is_not_ours_is_none(typed: str):
    assert native_command(typed) is None


@pytest.mark.parametrize("language", ["zh", "en"])
def test_the_help_text_names_every_command_that_a_person_types(language: str):
    t = Texts(language)
    for spec in COMMANDS:
        if spec.name not in ("pair", "help"):  # one is sent from a terminal, one is this text
            assert f"/{spec.name}" in t("help"), spec.name


# -- the help card ------------------------------------------------------------------------------


@pytest.mark.parametrize("language", ["zh", "en"])
def test_the_help_card_has_a_button_for_each_command_without_an_argument(language: str):
    t = Texts(language)
    card = help_card(t, chat_id="oc_dm", thread_key="", is_dm=True)
    assert [b.value["n"] for b in card.buttons] == list(BUTTON_COMMANDS)
    assert [b.label for b in card.buttons] == [t(f"btn_cmd_{n}") for n in BUTTON_COMMANDS]
    assert all(len(b.label) <= 10 for b in card.buttons), "WeCom: 10 characters at most"
    for button in card.buttons:
        assert set(button.value) == {"a", "n", "c", "k", "d"}
        assert all(isinstance(v, str) for v in button.value.values())
    assert {b.value["a"] for b in card.buttons} == {"cmd"}
    assert {(b.value["c"], b.value["k"], b.value["d"]) for b in card.buttons} == {
        ("oc_dm", "", "1")
    }
    thread = help_card(t, chat_id="oc_g", thread_key="om_t", is_dm=False)
    assert {(b.value["c"], b.value["k"], b.value["d"]) for b in thread.buttons} == {
        ("oc_g", "om_t", "0")
    }


def test_the_help_card_shows_the_commands_of_the_agent_as_text_that_is_cleaned():
    secret = "SECRET-VALUE-0123456789"
    card = help_card(
        Texts("en"),
        chat_id="c",
        thread_key="",
        is_dm=True,
        agent_commands=("skill:review", f"x{secret}", "<@U1>"),
        redact=Redactor([secret]),
    )
    text = "\n".join(card.blocks)
    assert "/skill:review" in text and secret not in text
    assert "<@U1>" not in text, "a mention is shown as text, not made"


async def test_help_is_a_card_with_buttons_even_before_a_project_is_chosen(
    home: Path, project: Path, other: Path
):
    config = two_projects(home, project, other)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/help")
        card = platform.sent[-1].card
        assert card.title.endswith(T("help_title"))
        assert len(card.buttons) == len(BUTTON_COMMANDS)
        assert gateway.runners == {} and gateway.pool.running("demo") is None


# -- a tap on a help button ---------------------------------------------------------------------


async def test_a_tap_on_a_help_button_runs_the_command(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/help")
        card = platform.sent[-1]
        assert [b.label for b in card.card.buttons] == [T(f"btn_cmd_{n}") for n in BUTTON_COMMANDS]

        before = len(platform.sent)
        reply = await platform.tap(card.message_id, T("btn_cmd_status"))
        assert (reply.toast, reply.level) == (T("tap_command_ok"), "success")
        await platform.wait_for(lambda: len(platform.sent) > before, 30)
        state = T(
            "status_line",
            project="demo",
            session=T("session_none"),
            mode="ask",
            state=T("state_idle"),
        )
        assert state in platform.sent[-1].text

        before = len(platform.sent)
        await platform.tap(card.message_id, T("btn_cmd_projects"))
        await platform.wait_for(lambda: len(platform.sent) > before, 30)
        listing = T("projects_list", lines=f"- demo {T('project_mark_current')}")
        assert listing in platform.sent[-1].text

        # The card still works after a tap, and a command that starts the agent works too.
        before = len(platform.sent)
        await platform.tap(card.message_id, T("btn_cmd_new"))
        await platform.wait_for(lambda: len(platform.sent) > before, 60)
        assert T("new_session", project="demo") in platform.sent[-1].text
        assert gateway.pool.running("demo") is not None


def _tap_of(card, name: str = "new", **overrides) -> InboundAction:
    """A tap on the button *name* of *card*, as the platform would send it."""
    button = next(b for b in card.card.buttons if b.value["n"] == name)
    fields = {
        "platform": "fake",
        "tenant": TENANT,
        "actor_id": OWNER,
        "value": dict(button.value),
        "message_id": card.message_id,
        "event_id": "tap-1",
    }
    return InboundAction(**{**fields, **overrides})


async def test_a_tap_from_a_stranger_or_another_tenant_runs_nothing(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/help")
        card = platform.sent[-1]
        posted = len(platform.sent)
        reply = await platform.tap(card.message_id, T("btn_cmd_new"), user="ou_stranger")
        assert (reply.toast, reply.level) == (T("approval_forbidden"), "error")
        reply = await gateway.on_action(_tap_of(card, tenant="tenant-2", event_id="tap-2"))
        assert (reply.toast, reply.level) == (T("approval_forbidden"), "error")
        await asyncio.sleep(0.2)  # a command would have started by now
        assert len(platform.sent) == posted and gateway.pool.running("demo") is None


async def test_a_tap_that_comes_twice_runs_once(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/help")
        card = platform.sent[-1]
        posted = len(platform.sent)
        first = await gateway.on_action(_tap_of(card, "status"))
        again = await gateway.on_action(_tap_of(card, "status"))
        assert first.toast == T("tap_command_ok") and again == ActionReply()
        await platform.wait_for(lambda: len(platform.sent) > posted, 30)
        await asyncio.sleep(0.2)
        assert len(platform.sent) == posted + 1


@pytest.mark.parametrize(
    "forged",
    [
        {"n": "pair"},  # a command that has no button
        {"n": "project"},
        {"n": "mode"},
        {"n": "btw"},
        {"n": "help"},
        {"n": "resume"},
        {"n": ""},
        {"n": ["new"]},  # not a string
        {"n": "NEW"},
        {"c": ""},  # no chat
        {"c": 5},
    ],
)
async def test_a_forged_tap_runs_no_command(home: Path, project: Path, forged: dict):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/help")
        card = platform.sent[-1]
        posted = len(platform.sent)
        tap = _tap_of(card)
        tap = replace(tap, value={**tap.value, **forged})
        assert await gateway.on_action(tap) == ActionReply()
        await asyncio.sleep(0.2)
        assert len(platform.sent) == posted and gateway.pool.running("demo") is None


async def test_a_group_member_cannot_use_a_button_for_an_owner_command(home: Path, project: Path):
    config = group_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/help", user=MEMBER, chat_id=GROUP, is_dm=False, thread_id="om_t1")
        card = platform.sent[-1]
        assert {(b.value["d"], b.value["k"]) for b in card.card.buttons} == {("0", "om_t1")}

        # The tap is taken, and the command is judged as if the member had typed it.
        reply = await platform.tap(card.message_id, T("btn_cmd_new"), user=MEMBER)
        assert reply.toast == T("tap_command_ok")
        await eventually(lambda: any(e["event"] == "refused" for e in audit(gateway)))
        (refused,) = [e for e in audit(gateway) if e["event"] == "refused"]
        assert (refused["command"], refused["user"]) == ("new", MEMBER)
        assert gateway.pool.running("demo") is None and len(platform.sent) == 1

        # A command that a member may use lands in the thread of the card.
        await platform.tap(card.message_id, T("btn_cmd_status"), user=MEMBER)
        await platform.wait_for(lambda: len(platform.sent) == 2, 30)
        assert platform.sent[-1].chat.thread_id == "om_t1" and len(gateway.runners) == 1


async def test_a_stranger_in_a_group_gets_no_command_from_a_button(home: Path, project: Path):
    config = group_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        await platform.say("/help", user=OWNER, chat_id=GROUP, is_dm=False, thread_id="om_t1")
        card = platform.sent[-1]
        reply = await platform.tap(card.message_id, T("btn_cmd_status"), user="ou_stranger")
        assert (reply.toast, reply.level) == (T("approval_forbidden"), "error")
        await asyncio.sleep(0.2)
        assert len(platform.sent) == 1


# -- the projects -------------------------------------------------------------------------------


async def test_projects_lists_every_project_and_marks_the_current_one(
    home: Path, project: Path, other: Path, root: Path
):
    config = two_projects(home, project, other, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        text = await say(platform, "/projects")
        assert "- demo\n" in text and "- other\n" in text, "none is current yet"
        assert T("project_mark_current") not in text
        assert T("project_usage") in text
        assert await say(platform, "/project") == text, "/project alone is the same list"
        assert T("project_set", name="other") in await say(platform, "/project other")
        assert f"- other {T('project_mark_current')}" in await say(platform, "/projects")
        await say(platform, "/project new alpha")
        text = await say(platform, "/projects")
        assert f"- alpha {T('project_mark_current')} {T('project_mark_chat')}" in text
        assert "- demo\n" in text, "no mark for a project of chat.toml that is not current"


async def test_project_new_is_off_unless_the_owner_set_a_root(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        assert T("project_new_off") in await say(platform, "/project new alpha")
        assert gateway.store.chat_projects() == []
        assert "alpha" not in await say(platform, "/projects")


async def test_project_new_makes_a_folder_that_the_chat_then_works_in(
    home: Path, project: Path, root: Path
):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        text = await say(platform, "/project new alpha")
        assert T("project_created", name="alpha") in text
        assert T("project_set", name="alpha") in text, "the chat moves into the new project"
        assert [p.name for p in root.iterdir()] == ["alpha"]
        (made,) = [e for e in audit(gateway) if e["event"] == "project_created"]
        assert (made["project"], made["created"], made["user"]) == ("alpha", True, OWNER)

        await platform.say("hello")
        await turns_done(platform, gateway, 1)
        (runner,) = gateway.runners.values()
        assert runner.project.name == "alpha" and runner.project.path == root / "alpha"
        assert gateway.pool.running("alpha") is not None and gateway.pool.running("demo") is None

        # ``#name`` picks it too (the name ignores case), and a chat.toml project is still there.
        assert T("project_set", name="demo") in await say(platform, "/project demo")
        await platform.say("#ALPHA hello again")
        await turns_done(platform, gateway, 2)
        (runner,) = gateway.runners.values()
        assert runner.project.name == "alpha"

    # A new process: the registration is in the state file, and it is still a project.
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        # (A new fake platform counts its message ids from one again: the state file knows those.)
        text = await say(platform, "/projects", message_id="om_after_the_restart")
        assert f"- alpha {T('project_mark_current')} {T('project_mark_chat')}" in text


@pytest.mark.parametrize(
    "name", ["a", "A1", "my-project", "my_project", "9lives", "x" * 40, "Alpha-2_b"]
)
async def test_project_new_takes_a_plain_name(home: Path, project: Path, root: Path, name: str):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        assert T("project_created", name=name) in await say(platform, f"/project new {name}")
    assert (root / name).is_dir()


@pytest.mark.parametrize(
    "name",
    [
        "../escape",
        "..\\escape",
        "a/b",
        "a\\b",
        "..",
        ".",
        "C:evil",
        "-dash",
        "_under",
        "a b",
        "a\nb",
        "x" * 41,
        "名字",
        "x\u200b",
        "x.",
        "x:y",
        "con",
        "LPT1",
        "nul",
        "new",
        "Remove",
        "rm",
    ],
)
async def test_project_new_refuses_a_name_that_is_not_plain(
    home: Path, project: Path, root: Path, tmp_path: Path, name: str
):
    config = make_config(home, project, projects_root=root)
    before = sorted(p.name for p in tmp_path.iterdir())
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        assert T("project_name_bad") in await say(platform, f"/project new {name}")
        assert list(root.iterdir()) == [] and gateway.store.chat_projects() == []
    assert sorted(p.name for p in tmp_path.iterdir()) == before, "nothing outside the root"


async def test_project_new_and_remove_without_a_name_say_how(home: Path, project: Path, root: Path):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        assert T("project_usage") in await say(platform, "/project new")
        assert T("project_usage") in await say(platform, "/project remove")
        assert list(root.iterdir()) == []


async def test_a_name_that_is_taken_is_refused_whatever_its_case(
    home: Path, project: Path, root: Path
):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await say(platform, "/project new alpha")
        for name in ("alpha", "ALPHA", "Alpha", "demo", "DEMO"):
            assert T("project_exists", name=name) in await say(platform, f"/project new {name}")
        assert [p.name for p in root.iterdir()] == ["alpha"]
        assert [name for name, _ in gateway.store.chat_projects()] == ["alpha"]


async def test_project_new_takes_a_folder_that_is_there_and_keeps_its_files(
    home: Path, project: Path, root: Path
):
    (root / "beta").mkdir()
    (root / "beta" / "notes.txt").write_text("keep me", encoding="utf-8")
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        assert T("project_adopted", name="beta") in await say(platform, "/project new beta")
        (made,) = [e for e in audit(gateway) if e["event"] == "project_created"]
        assert made["created"] is False
    assert (root / "beta" / "notes.txt").read_text("utf-8") == "keep me"


async def test_project_new_refuses_a_name_that_is_a_file(home: Path, project: Path, root: Path):
    (root / "file").write_text("not a folder", encoding="utf-8")
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        assert T("project_path_bad", name="file") in await say(platform, "/project new file")
        assert gateway.store.chat_projects() == []
    assert (root / "file").read_text("utf-8") == "not a folder"


def _link(link: Path, target: Path) -> None:
    """A link to a folder, as the system makes it; the test is skipped where it cannot."""
    try:
        os.symlink(target, link, target_is_directory=True)
    except (OSError, NotImplementedError):
        pytest.skip("this system does not let the test make a symbolic link")


async def test_project_new_refuses_a_link_and_leaves_what_it_points_to(
    home: Path, project: Path, root: Path, tmp_path: Path
):
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    (elsewhere / "secret.txt").write_text("outside", encoding="utf-8")
    _link(root / "link", elsewhere)
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        assert T("project_path_bad", name="link") in await say(platform, "/project new link")
        assert gateway.store.chat_projects() == []
    assert (elsewhere / "secret.txt").read_text("utf-8") == "outside"
    assert (root / "link").is_symlink(), "the link is not ours to take away"


async def test_project_new_refuses_a_link_even_when_it_points_into_the_root(
    home: Path, project: Path, root: Path
):
    """A link is never a project, also when what it points to is a folder of the root."""
    (root / "real").mkdir()
    _link(root / "alias", root / "real")
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        assert T("project_path_bad", name="alias") in await say(platform, "/project new alias")
        assert gateway.store.chat_projects() == []


@pytest.mark.skipif(sys.platform != "win32", reason="a junction is a Windows thing")
async def test_project_new_refuses_a_junction(
    home: Path, project: Path, root: Path, tmp_path: Path
):
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    done = subprocess.run(
        ["cmd", "/c", "mklink", "/J", str(root / "junction"), str(elsewhere)],
        capture_output=True,
        check=False,
    )
    if done.returncode != 0:
        pytest.skip("the test could not make a junction")
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        said = await say(platform, "/project new junction")
        assert T("project_path_bad", name="junction") in said
        assert gateway.store.chat_projects() == []


async def test_a_project_whose_folder_is_gone_is_not_listed_and_its_name_can_be_made_again(
    home: Path, project: Path, root: Path
):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await say(platform, "/project new alpha")
        shutil.rmtree(root / "alpha")
        assert "alpha" not in await say(platform, "/projects")
        unknown = T("unknown_project", name="alpha", names="demo")
        assert unknown in await say(platform, "/project alpha")
        assert T("project_created", name="alpha") in await say(platform, "/project new alpha")
        assert [name for name, _ in gateway.store.chat_projects()] == ["alpha"]


async def test_a_link_in_the_place_of_a_project_folder_is_not_a_project(
    home: Path, project: Path, root: Path, tmp_path: Path
):
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        await say(platform, "/project new alpha")
        shutil.rmtree(root / "alpha")
        _link(root / "alpha", elsewhere)
        assert "alpha" not in await say(platform, "/projects")
        unknown = T("unknown_project", name="alpha", names="demo")
        assert unknown in await say(platform, "/project alpha")


async def test_a_group_cannot_make_or_pick_a_project(home: Path, project: Path, root: Path):
    config = group_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        texts = ("/project new alpha", "/project remove alpha", "/project demo", "/projects")
        for who in (OWNER, MEMBER):
            for text in texts:
                said = await say(platform, text, user=who, chat_id=GROUP, is_dm=False)
                assert T("project_fixed", name="demo") in said, (who, text)
        assert list(root.iterdir()) == [] and gateway.store.chat_projects() == []


async def test_only_the_owner_makes_or_forgets_a_project(home: Path, project: Path, root: Path):
    """The gate lets only the owner talk in a direct chat; the commands check it again."""
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await say(platform, "/project new alpha")
        someone = InboundMessage(
            platform="fake",
            tenant=TENANT,
            chat=Chat("fake", "oc_dm", True),
            message_id="om_x",
            sender_id="ou_someone",
            text="",
            event_id="ev_x",
            mentions_bot=True,
        )
        posted = len(platform.sent)
        await gateway._new_project(platform, someone, DM, "beta")
        await gateway._remove_project(platform, someone, "alpha")
        assert len(platform.sent) == posted
        refused = [e["command"] for e in audit(gateway) if e["event"] == "refused"]
        assert refused == ["project new", "project remove"]
        assert [p.name for p in root.iterdir()] == ["alpha"]
        assert [name for name, _ in gateway.store.chat_projects()] == ["alpha"]


async def test_project_remove_forgets_the_project_and_keeps_the_folder(
    home: Path, project: Path, root: Path
):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await say(platform, "/project new alpha")
        await platform.say("hello")
        await turns_done(platform, gateway, 1)
        (root / "alpha" / "work.txt").write_text("my work", encoding="utf-8")
        assert gateway.pool.running("alpha") is not None
        assert gateway.store.binding(DM) is not None and len(gateway.runners) == 1

        assert T("project_removed", name="alpha") in await say(platform, "/project remove Alpha")
        assert (root / "alpha" / "work.txt").read_text("utf-8") == "my work"
        assert gateway.store.chat_projects() == []
        assert gateway.pool.running("alpha") is None, "its agent is stopped"
        assert gateway.runners == {} and gateway.store.binding(DM) is None
        removed = [e["project"] for e in audit(gateway) if e["event"] == "project_removed"]
        assert removed == ["alpha"]
        text = await say(platform, "/projects")
        assert "alpha" not in text and f"- demo {T('project_mark_current')}" in text

        # Make it again: the folder is there, and so is its work.
        assert T("project_adopted", name="alpha") in await say(platform, "/project new alpha")
        assert (root / "alpha" / "work.txt").exists()


async def test_project_remove_has_other_names_too(home: Path, project: Path, root: Path):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await say(platform, "/project new one")
        await say(platform, "/project new two")
        assert T("project_removed", name="one") in await say(platform, "/project rm one")
        assert T("project_removed", name="two") in await say(platform, "/project delete two")
        assert gateway.store.chat_projects() == []


async def test_project_remove_refuses_what_it_must(home: Path, project: Path, root: Path):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        unknown = T("project_remove_unknown", name="nothing")
        assert unknown in await say(platform, "/project remove nothing")
        # A project of chat.toml is not the chat's to remove.
        for name in ("demo", "DEMO"):
            said = await say(platform, f"/project remove {name}")
            assert T("project_remove_config", name=name) in said

        # A project in which a task runs stays.
        await say(platform, "/project new alpha")
        await say(platform, "/status")
        (runner,) = gateway.runners.values()
        runner.busy = True
        try:
            assert T("project_in_use", name="alpha") in await say(platform, "/project remove alpha")
            assert [name for name, _ in gateway.store.chat_projects()] == ["alpha"]
            assert len(gateway.runners) == 1
        finally:
            runner.busy = False
        assert T("project_removed", name="alpha") in await say(platform, "/project remove alpha")


async def test_a_project_that_is_named_new_is_still_picked_by_its_name(
    home: Path, project: Path, other: Path, root: Path
):
    projects = (ProjectConfig("demo", project), ProjectConfig("new", other))
    config = make_config(home, project, projects=projects, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        assert T("project_set", name="new") in await say(platform, "/project new")
        assert T("project_created", name="alpha") in await say(platform, "/project new alpha")


async def test_a_choice_that_is_gone_falls_back_to_the_project_there_is(
    home: Path, project: Path, root: Path
):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await say(platform, "/project new alpha")
        assert "alpha" in await say(platform, "/status")
        gateway.store.remove_chat_project("alpha")  # forgotten some other way
        status = T(
            "status_line",
            project="demo",
            session=T("session_none"),
            mode="ask",
            state=T("state_idle"),
        )
        assert status in await say(platform, "/status")


# -- the sessions -------------------------------------------------------------------------------


async def test_sessions_lists_them_and_a_number_or_a_button_resumes_one(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        assert T("resume_none") in await say(platform, "/sessions")
        await platform.say("first question")
        await turns_done(platform, gateway, 1)
        assert T("new_session", project="demo") in await say(platform, "/new")
        await platform.say("second question")
        await turns_done(platform, gateway, 2)

        await platform.say("/sessions")
        listing = platform.sent[-1]
        assert listing.card.title.endswith(T("resume_title"))
        newest, oldest = listing.card.blocks[0].split("\n")
        assert newest.startswith("1. second question") and T("resume_current") in newest
        assert oldest.startswith("2. first question") and T("resume_current") not in oldest
        assert [b.label for b in listing.card.buttons] == [
            f"{T('resume_button')} 1",
            f"{T('resume_button')} 2",
        ]

        # A number: the session that has it on the list.
        assert T("resume_done", title="first question") in await say(platform, "/resume 2")
        (runner,) = gateway.runners.values()
        assert runner.session_id == listing.card.buttons[1].value["s"]
        await platform.say("third question")
        await turns_done(platform, gateway, 3)
        files = [p.read_text("utf-8") for p in (home / "sessions").glob("*.jsonl")]
        assert len(files) == 2, "no third session"
        (first,) = [text for text in files if "first question" in text]
        assert "third question" in first and "second question" not in first

        # A button: the same, from the list that is on the screen.
        await platform.say("/sessions")
        listing = platform.sent[-1]
        before = len(platform.sent)
        reply = await platform.tap(listing.message_id, f"{T('resume_button')} 1")
        assert reply.toast == T("approval_ok")
        await platform.wait_for(lambda: len(platform.sent) > before, 60)
        assert T("resume_done", title="second question") in platform.sent[-1].text
        assert runner.session_id == listing.card.buttons[0].value["s"]


async def test_resume_needs_the_list_and_a_number_that_is_on_it(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        assert T("resume_no_list") in await say(platform, "/resume 1")
        await platform.say("hello")
        await turns_done(platform, gateway, 1)
        await platform.say("/sessions")
        # "²" and the Arabic-Indic three are digits to ``str.isdigit`` and not to ``int``.
        for bad in ("0", "2", "-1", "x", "1.5", "²", "٣", "99999999999999999999"):
            said = await say(platform, f"/resume {bad}")
            assert T("resume_bad_number", number=bad, count=1) in said, bad
        (runner,) = gateway.runners.values()
        current = runner.session_id
        assert T("resume_done", title="hello") in await say(platform, "/resume 1")
        assert runner.session_id == current


async def test_the_list_does_not_outlive_a_change_of_project(home: Path, project: Path, root: Path):
    config = make_config(home, project, projects_root=root)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello")
        await turns_done(platform, gateway, 1)
        await platform.say("/sessions")
        await say(platform, "/project new beta")
        await say(platform, "/project demo")
        assert T("resume_no_list") in await say(platform, "/resume 1"), "a number of the old list"


async def test_a_group_member_cannot_list_or_resume_sessions(home: Path, project: Path):
    config = group_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        for text in ("/sessions", "/resume", "/resume 1", "/new"):
            await platform.say(text, user=MEMBER, chat_id=GROUP, is_dm=False)
        assert platform.sent == [] and gateway.pool.running("demo") is None
        refused = [e["command"] for e in audit(gateway) if e["event"] == "refused"]
        assert refused == ["sessions", "resume", "resume", "new"]


async def test_one_session_is_bound_to_one_chat_and_a_group_sees_its_own(home: Path, project: Path):
    """Review of PR 158, item 11."""
    config = group_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("private question")
        await turns_done(platform, gateway, 1)
        dm_session = gateway.store.binding(DM).session_id
        await platform.say("group question", chat_id=GROUP, is_dm=False, thread_id="t1")
        await turns_done(platform, gateway, 2)
        group_key = BindingKey("fake", GROUP, "t1")
        group_session = gateway.store.binding(group_key).session_id

        # The group's list has the group's session only: not the title of the private one.
        listed = await say(platform, "/sessions", chat_id=GROUP, is_dm=False, thread_id="t1")
        assert "group question" in listed and "private question" not in listed

        # The direct chat lists both, but it cannot take the session that the group has.
        await say(platform, "/sessions")
        group_runner = gateway.runners[group_key]
        dm_runner = gateway.runners[DM]
        number = 1 + [s for s, _ in dm_runner.listed].index(group_session)
        said = await say(platform, f"/resume {number}")
        assert T("resume_in_other_chat") in said
        assert gateway.store.binding(DM).session_id == dm_session
        assert dm_runner.session_id == dm_session
        assert group_runner.session_id == group_session

        # A tap may name only a session of the list that the chat was shown.
        listing = platform.sent[-2]  # the DM's /sessions card
        assert listing.card.buttons
        forged = dict(listing.card.buttons[0].value, s="not-on-the-list")
        reply = await platform.sink.on_action(
            InboundAction(
                platform="fake",
                tenant=platform.tenant,
                actor_id=OWNER,
                value=forged,
                message_id=listing.message_id,
                event_id="tap_forged",
            )
        )
        assert reply.toast == T("approval_gone")
        assert dm_runner.session_id == dm_session


async def test_a_group_turn_card_hides_the_command_of_a_tool(home: Path, project: Path):
    """Review of PR 158, item 14: with approvals in the owner's DM (the default), the group's
    turn card names the tool only."""
    call = {"name": "write", "arguments": {"path": "secret-plan.txt", "content": "x"}}
    env = {"PI_TEST_TOOL_CALL": json.dumps(call), "PI_TEST_PERMISSION": "ask"}
    config = group_config(home, project)
    async with running_gateway(config, command=tool_agent_command(), agent_env=env) as (
        _,
        platform,
    ):
        await platform.say("write it", chat_id=GROUP, is_dm=False, thread_id="t1")
        await platform.wait_for(
            lambda: any(s.chat is None and s.card.buttons for s in platform.sent), 120
        )
        approval = next(s for s in platform.sent if s.chat is None and s.card.buttons)
        assert "secret-plan.txt" in approval.text  # the owner's DM shows it in full
        await platform.tap(approval.message_id, T("btn_allow_once"))
        await platform.wait_for(
            lambda: any(s.live and s.card.title.endswith(T("status_done")) for s in platform.sent),
            120,
        )
        group_posts = "\n".join(
            "\n".join(c.title + "\n" + "\n".join(c.blocks) for c in s.cards)
            for s in platform.sent
            if s.chat is not None and s.chat.chat_id == GROUP
        )
        assert "`write`" in group_posts
        assert "secret-plan.txt" not in group_posts
