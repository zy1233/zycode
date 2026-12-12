"""``always-approve`` in the chat: only the owner turns it on, one session each.

The rules under test (design 2026-11-28, decision CG-D4, changed by the owner on 2026-12-09):

- ``allow_always_approve = true`` in ``chat.toml`` allows it; without that nothing in a chat can
  go there (``/mode``, ``start_mode``).
- A direct chat and a group where only the owner talks use it the same way.
- A group where other people talk too: the owner can turn it on there with ``/mode``, but then the
  chat takes the owner's messages only, the session is a new one (an older session may hold what
  they wrote), another session is not resumed, and ``start_mode`` does not apply.
- A session is opened in it with ``_meta.yoloMode`` (X7), which belongs to that session. The
  gateway never sends the notification ``pi/yolo_mode_changed`` (X8): it moves every session of
  the agent process.
- The question about project trust is not a tool call: it is still answered no.

The agents are real (``_tool_agent.py``: its first turn calls ``write``, which in ``ask`` has to
be put to the chat), and the platform is fake.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from acp.helpers import text_block
from gateway_support import (
    OWNER,
    TENANT,
    T,
    finished_turn,
    make_config,
    notices_text,
    running_gateway,
)

from conftest import mock_agent_command, tool_agent_command
from pi_chat_gateway.backend import AgentProcess
from pi_chat_gateway.config import ChannelConfig, GatewayConfig, ProjectConfig
from pi_chat_gateway.identity import Sender
from pi_chat_gateway.platforms.base import ImageRef
from pi_chat_gateway.platforms.fake import FakePlatform

MOCK = {"PI_USE_MOCK": "1"}
GROUP = "oc_group"
MEMBER = "ou_member"
THREAD = "om_t1"
ALWAYS = "always-approve"


def _write_call(path: str, content: str = "x") -> dict[str, str]:
    call = {"name": "write", "arguments": {"path": path, "content": content}}
    return {"PI_TEST_TOOL_CALL": json.dumps(call), "PI_TEST_PERMISSION": "ask"}


def _approval(platform: FakePlatform):
    """The latest approval card: a message that had buttons in any of its versions."""
    cards = [s for s in platform.sent if any(card.buttons for card in s.cards)]
    return cards[-1] if cards else None


def _finished(platform: FakePlatform) -> list:
    ends = (T("status_done"), T("status_cancelled"), T("status_error"))
    return [s for s in platform.sent if s.live and any(s.card.title.endswith(e) for e in ends)]


def _audit(home: Path) -> str:
    """The audit log; it is made with its first line, so a run with no event has none."""
    path = home / "chat" / "audit.log"
    return path.read_text(encoding="utf-8") if path.exists() else ""


def _runner(gateway, *, direct: bool):
    return next(r for r in gateway.runners.values() if r.chat.is_dm is direct)


@pytest.fixture
def wire(monkeypatch: pytest.MonkeyPatch) -> list[tuple[str, str, object]]:
    """What the gateway sends to the agents: ``(kind, method, params)``, as the ACP client puts it
    on the wire (``_meta`` is where X7 is)."""
    from acp.connection import Connection

    sent: list[tuple[str, str, object]] = []
    send_request, send_notification = Connection.send_request, Connection.send_notification

    async def request(self, method, params=None):
        sent.append(("request", method, params))
        return await send_request(self, method, params)

    async def notification(self, method, params=None):
        sent.append(("notification", method, params))
        return await send_notification(self, method, params)

    monkeypatch.setattr(Connection, "send_request", request)
    monkeypatch.setattr(Connection, "send_notification", notification)
    return sent


def _flagged(wire: list[tuple[str, str, object]]) -> list[str]:
    """The session requests that asked for ``always-approve`` (``_meta.yoloMode``)."""
    return [
        method
        for kind, method, params in wire
        if kind == "request"
        and method.startswith("session/")
        and isinstance(params, dict)
        and (params.get("_meta") or {}).get("yoloMode") is True
    ]


def _never_x8(wire: list[tuple[str, str, object]]) -> None:
    """``pi/yolo_mode_changed`` moves every session of the process (audit RM-10): never sent."""
    for kind, method, _ in wire:
        assert not (kind == "notification" and method.endswith("_mode_changed")), method


# -- the permission is the owner's ---------------------------------------------------------------


async def test_the_chat_cannot_go_into_always_approve_unless_the_config_allows_it(
    home: Path, project: Path, wire
):
    config = make_config(home, project)  # allow_always_approve is false
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("asked.txt")
    ) as (gateway, platform):
        # (The names are written out here: a test that reads the list of the code cannot tell
        # that a name was dropped from it.)
        for count, name in enumerate(
            ("always-approve", "yolo", "bypasspermissions", "Always-Approve"), start=1
        ):
            await platform.say(f"/mode {name}")
            refused = T("mode_refused_always")
            assert notices_text(platform).count(refused) == count, name
        runner = _runner(gateway, direct=True)
        assert runner.desired_mode == "ask"
        # What ``/mode`` offers: ``ask`` only. (The whole line: a longer list of modes would hold
        # this text as its start.)
        await platform.say("/mode")
        assert T("mode_current", mode="ask", more="") in platform.sent[-1].text.splitlines()
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)  # it still asks
        await platform.tap(_approval(platform).message_id, T("btn_reject"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert runner.mode == "ask"
    assert not (project / "asked.txt").exists()
    assert T("mode_forced_back", mode=ALWAYS, target="ask") not in notices_text(platform)
    assert _flagged(wire) == [], "the flag is not sent when the chat does not want the mode"
    assert '"event":"always_approve"' not in _audit(home)
    _never_x8(wire)


async def test_allowing_it_does_not_start_anyone_in_it(home: Path, project: Path, wire):
    config = make_config(home, project, allow_always_approve=True, allow_auto=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/mode")
        assert T("mode_current", mode="ask", more=", auto, always-approve") in notices_text(
            platform
        )
        await platform.say("/new")
        runner = _runner(gateway, direct=True)
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")
    assert _flagged(wire) == []
    _never_x8(wire)


async def test_start_mode_always_approve_needs_the_permission_in_the_config(
    home: Path, project: Path
):
    # The config refuses it (test_chat_units); a config object built by hand does not make a
    # session of this chat go there either.
    config = make_config(home, project, start_mode=ALWAYS)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        # No session is open yet: the runner itself starts in ``ask``, and it is not the check of
        # a session (``_enforce_mode``) that puts it back.
        await platform.say("/mode")
        runner = _runner(gateway, direct=True)
        assert (runner.mode, runner.desired_mode) == (None, "ask")
        await platform.say("/new")
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")


# -- the way in, and the way out -----------------------------------------------------------------


async def test_the_mode_command_before_a_session_opens_the_session_in_always_approve(
    home: Path, project: Path, wire
):
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("free.txt", "from the chat")
    ) as (gateway, platform):
        await platform.say("/mode always-approve")
        assert T("mode_set_always") in notices_text(platform)
        runner = _runner(gateway, direct=True)
        assert runner.session_id == "" and runner.desired_mode == ALWAYS
        assert _flagged(wire) == [], "nothing is open yet: nothing to open again"
        await platform.say("write the file")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert _approval(platform) is None, "no call asked"
        assert runner.mode == ALWAYS
        assert T("mode_always_started") in notices_text(platform)
        assert finished_turn(platform).card.title.endswith(T("status_done"))
    assert (project / "free.txt").read_text(encoding="utf-8") == "from the chat"
    assert _flagged(wire) == ["session/new"]
    log = _audit(home)
    assert '"via":"command"' in log and '"via":"new"' in log
    assert log.count('"event":"always_approve"') == 2
    _never_x8(wire)


async def test_the_mode_command_gives_a_session_with_no_message_a_new_one(
    home: Path, project: Path, wire
):
    # The session has no file: the agent would take a request to open it again as "open already,
    # nothing to do", and drop the flag. Nothing is in it, so the chat gets a new session.
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("live.txt", "now")
    ) as (gateway, platform):
        await platform.say("/new")
        runner = _runner(gateway, direct=True)
        blank = runner.session_id
        assert blank and runner.mode == "ask"
        await platform.say("/mode always-approve")
        assert T("mode_set_always") in notices_text(platform)
        assert T("mode_always_started") not in notices_text(platform), "one notice, not two"
        assert runner.session_id not in ("", blank)
        assert (runner.mode, runner.desired_mode) == (ALWAYS, ALWAYS)
        assert gateway.store.binding(runner.key).session_id == runner.session_id
        await platform.say("/status")
        status = T(
            "status_line",
            project="demo",
            session=runner.session_id,
            mode=ALWAYS,
            state=T("state_idle"),
        )
        assert any(status in s.text for s in platform.sent), "the status line names the mode"
        await platform.say("write the file")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert _approval(platform) is None, "no call asked"
    assert (project / "live.txt").read_text(encoding="utf-8") == "now"
    assert _flagged(wire) == ["session/new"], "the new session had the flag"
    assert '"via":"command"' in _audit(home)
    _never_x8(wire)


async def test_the_new_session_of_the_mode_command_keeps_the_level_that_the_owner_chose(
    home: Path, project: Path, wire
):
    # The agent holds a choice of level in memory until the first message of the session, so a
    # session with nothing in it is blank even after ``/thinking``. The new session must not lose
    # the choice.
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/thinking high")
        runner = _runner(gateway, direct=True)
        blank = runner.session_id
        assert T("option_set", label=T("label_thinking"), value="high") in notices_text(platform)
        await platform.say("/mode always-approve")
        assert T("mode_set_always") in notices_text(platform)
        assert runner.session_id not in ("", blank), "a blank session cannot take the flag"
        assert runner.mode == ALWAYS
        level = next(o for o in runner.config_options if o.category == "thought_level")
        assert level.current_value == "high", "the choice went to the new session"
        await platform.say("hello")
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        assert "Hello from mock" in _finished(platform)[0].text
    assert _flagged(wire) == ["session/new"]
    _never_x8(wire)


async def test_a_blank_session_that_a_restart_brought_back_is_not_taken_for_blank(
    home: Path, project: Path, wire
):
    # A known limit, kept as a test so that the failure stays a clear one. The gateway knows that
    # a session is blank only when it made the session itself. After a restart, the binding is a
    # session that has no file, and the gateway cannot tell: it asks the agent to open it again
    # with the flag, the agent takes that as "open already" and drops the flag. The owner is told,
    # and nothing else changes (the way out is ``/new`` first, or ``start_mode``).
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        await platform.say("/new")
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        # (A new fake platform counts its message ids from one again: the state file knows those.)
        await platform.say("/thinking high", message_id="om_after_the_restart")
        runner = _runner(gateway, direct=True)
        session = runner.session_id
        assert session and runner.mode == "ask"
        await platform.say("/mode always-approve")
        assert T("mode_always_failed", mode="ask") in notices_text(platform)
        assert T("mode_set_always") not in notices_text(platform)
        assert (runner.session_id, runner.mode, runner.desired_mode) == (session, "ask", "ask")
        # ``/new`` makes a session that the gateway knows is blank, and then the mode command works.
        await platform.say("/new")
        await platform.say("/mode always-approve")
        assert T("mode_set_always") in notices_text(platform)
        assert (runner.mode, runner.desired_mode) == (ALWAYS, ALWAYS)
    assert _flagged(wire) == ["session/resume", "session/new"]
    _never_x8(wire)


async def test_the_mode_command_opens_a_session_with_messages_again_with_the_flag(
    home: Path, project: Path, wire
):
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        runner = _runner(gateway, direct=True)
        session = runner.session_id
        assert runner.mode == "ask"
        await platform.say("/mode always-approve")
        assert T("mode_set_always") in notices_text(platform)
        assert (runner.session_id, runner.mode, runner.desired_mode) == (session, ALWAYS, ALWAYS)
        # The conversation goes on in the same session.
        await platform.say("hello again")
        await platform.wait_for(lambda: len(_finished(platform)) == 2, 120)
        assert "Hello from mock" in _finished(platform)[1].text
        assert runner.session_id == session
    assert _flagged(wire) == ["session/resume"], "the same session was opened again, with the flag"
    assert len(list((home / "sessions").glob("*.jsonl"))) == 1
    _never_x8(wire)


async def test_start_mode_opens_every_new_session_of_a_direct_chat_in_always_approve(
    home: Path, project: Path, wire
):
    config = make_config(home, project, allow_always_approve=True, start_mode=ALWAYS)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("start.txt", "go")
    ) as (gateway, platform):
        await platform.say("write the file")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert _approval(platform) is None, "no call asked"
        assert T("mode_always_started") in notices_text(platform)
        runner = _runner(gateway, direct=True)
        first = runner.session_id
        # The next session of the chat is in it too.
        (project / "start.txt").unlink()
        await platform.say("/new")
        assert runner.session_id != first and runner.mode == ALWAYS
        await platform.say("write it again")
        await platform.wait_for(lambda: len(_finished(platform)) == 2, 120)
        assert _approval(platform) is None
    assert (project / "start.txt").read_text(encoding="utf-8") == "go"
    assert _flagged(wire) == ["session/new", "session/new"]
    _never_x8(wire)


async def test_start_mode_keeps_the_session_in_always_approve_after_a_restart(
    home: Path, project: Path, wire
):
    # The binding is in the state file. A new process opens that session again, and the flag goes
    # with the request: the agent does not remember the mode of a session from one process to the
    # next.
    config = make_config(home, project, allow_always_approve=True, start_mode=ALWAYS)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        session = _runner(gateway, direct=True).session_id
    # (The agent that calls a tool does it on the first turn that has no tool result: here it is.)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("after.txt", "restarted")
    ) as (gateway, platform):
        # (A new fake platform counts its message ids from one again: the state file knows those.)
        await platform.say("write the file", message_id="om_after_the_restart")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        runner = _runner(gateway, direct=True)
        assert (runner.session_id, runner.mode) == (session, ALWAYS), "the same session"
        assert _approval(platform) is None, "no call asked"
        assert T("mode_always_failed", mode="ask") not in notices_text(platform)
    assert (project / "after.txt").read_text(encoding="utf-8") == "restarted"
    assert _flagged(wire) == ["session/new", "session/resume"]
    _never_x8(wire)


async def test_mode_ask_takes_the_session_out_of_always_approve(home: Path, project: Path, wire):
    config = make_config(home, project, allow_always_approve=True, start_mode=ALWAYS)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("back.txt")
    ) as (gateway, platform):
        await platform.say("/new")
        runner = _runner(gateway, direct=True)
        assert runner.mode == ALWAYS
        await platform.say("/mode ask")
        assert T("mode_set", mode="ask") in notices_text(platform)
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)  # it asks again
        await platform.tap(_approval(platform).message_id, T("btn_reject"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
    assert not (project / "back.txt").exists()
    _never_x8(wire)


async def test_the_mode_command_waits_for_an_idle_session(home: Path, project: Path):
    # Opening the session again replaces the agent's harness: not while a turn runs.
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("busy.txt")
    ) as (gateway, platform):
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        await platform.say("/mode always-approve")
        assert T("busy_later") in notices_text(platform)
        runner = _runner(gateway, direct=True)
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")
        await platform.tap(_approval(platform).message_id, T("btn_reject"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
    assert not (project / "busy.txt").exists()


# -- a group -------------------------------------------------------------------------------------
#
# In a group where only the owner talks, a session is like one of a direct chat. In a group whose
# ``users`` has someone else, the others give the agent tasks too, and the owner's approval of each
# call is what stands between them and the machine. The owner may turn the mode on there, and then
# nothing that they write runs with no question: the chat takes the owner's messages only, the
# session is a new one, and another session is not resumed.


def _sent_prompts(wire: list[tuple[str, str, object]]) -> list[str]:
    """The text of each ``session/prompt`` that went to an agent, in order."""
    return [
        params["prompt"][0]["text"]
        for kind, method, params in wire
        if kind == "request" and method == "session/prompt" and isinstance(params, dict)
    ]


def _session_files(home: Path) -> dict[str, str]:
    return {
        path.name: path.read_text(encoding="utf-8") for path in (home / "sessions").glob("*.jsonl")
    }


@pytest.mark.parametrize("users", [frozenset(), frozenset({OWNER})])
async def test_a_group_where_only_the_owner_talks_is_like_a_direct_chat(
    home: Path, project: Path, wire, users: frozenset[str]
):
    # An empty list, or one that names the owner only: nobody else gives the agent tasks here.
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        start_mode=ALWAYS,
        channels=(ChannelConfig("fake", GROUP, "demo", users=users),),
    )
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("group.txt", "owner only")
    ) as (gateway, platform):
        await platform.say("write the file", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        group = _runner(gateway, direct=False)
        assert not group.has_other_users and not group.owner_only
        assert _approval(platform) is None, "no call asked"
        assert (group.mode, group.desired_mode) == (ALWAYS, ALWAYS), "start_mode applies here"
    assert (project / "group.txt").read_text(encoding="utf-8") == "owner only"
    assert _flagged(wire) == ["session/new"]
    log = _audit(home)
    assert '"event":"always_approve"' in log and '"group":true' in log and '"others":false' in log
    _never_x8(wire)


async def test_start_mode_does_not_put_a_group_with_other_users_in_always_approve(
    home: Path, project: Path, wire
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        start_mode=ALWAYS,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("shared.txt")
    ) as (gateway, platform):
        # The direct chat is in the mode: nothing asks.
        await platform.say("write the file")
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        assert _approval(platform) is None
        assert (project / "shared.txt").exists()
        (project / "shared.txt").unlink()
        # The group, in the same agent process, starts in ``ask``: the owner turns the mode on
        # there with ``/mode``, on purpose.
        await platform.say("/mode", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        group = _runner(gateway, direct=False)
        assert (group.desired_mode, group.owner_only) == ("ask", False)
        await platform.say("write the file", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        assert (group.mode, group.desired_mode) == ("ask", "ask")
        assert not (project / "shared.txt").exists(), "the call waited for the owner"
        await platform.tap(_approval(platform).message_id, T("btn_reject"))
        await platform.wait_for(lambda: len(_finished(platform)) == 2, 120)
        # A member is heard there, as before.
        await platform.say(
            "a member asks", user=MEMBER, chat_id=GROUP, is_dm=False, thread_id=THREAD
        )
        await platform.wait_for(lambda: len(_finished(platform)) == 3, 120)
        assert (_runner(gateway, direct=True).mode) == ALWAYS
    assert not (project / "shared.txt").exists()
    assert _flagged(wire) == ["session/new"], "only the direct chat's session had the flag"
    _never_x8(wire)


async def test_the_owner_can_turn_it_on_in_a_group_with_other_users_and_they_are_not_heard(
    home: Path, project: Path, wire
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        # A member works in the group first.
        await platform.say("what the member wrote", user=MEMBER, **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        group = _runner(gateway, direct=False)
        older = group.session_id
        assert group.has_other_users and not group.owner_only
        # The owner turns the mode on: a new session, and only the owner is heard.
        await platform.say("/mode always-approve", **where)
        assert T("mode_set_always_shared") in notices_text(platform)
        assert T("mode_new_session_shared") in notices_text(platform)
        assert group.session_id not in ("", older), "what the member wrote is not in the session"
        assert (group.mode, group.desired_mode, group.owner_only) == (ALWAYS, ALWAYS, True)
        assert gateway.store.binding(group.key).session_id == group.session_id
        # A member writes: it does not reach the agent, and the member is told.
        await platform.say("what the member wants now", user=MEMBER, **where)
        assert T("owner_only_now") in notices_text(platform)
        assert len(_finished(platform)) == 1 and not group.busy
        # What takes no tool still answers a member.
        await platform.say("/status", user=MEMBER, **where)
        status = T(
            "status_line",
            project="demo",
            session=group.session_id,
            mode=ALWAYS,
            state=T("state_idle"),
        )
        assert any(status in s.text for s in platform.sent)
        # The owner writes: it runs, with no question.
        await platform.say("what the owner wrote", **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 2, 120)
        files = _session_files(home)
        (owner_file,) = [text for text in files.values() if "what the owner wrote" in text]
        assert "what the member wrote" not in owner_file
        assert "what the member wants now" not in "".join(files.values())
        # The way back: the others are heard again.
        await platform.say("/mode ask", **where)
        assert (group.mode, group.desired_mode, group.owner_only) == ("ask", "ask", False)
        await platform.say("the member is back", user=MEMBER, **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 3, 120)
    assert _sent_prompts(wire) == [
        "what the member wrote",
        "what the owner wrote",
        "the member is back",
    ]
    assert _flagged(wire) == ["session/new"]
    log = _audit(home)
    assert '"reason":"owner_only"' in log and f'"user":"{MEMBER}"' in log
    assert '"others":true' in log
    _never_x8(wire)


async def test_a_session_of_a_group_with_other_users_is_resumed_after_a_restart_in_ask(
    home: Path, project: Path, wire
):
    # Only a session that opens in the mode is renewed. In ``ask`` nothing changes.
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("what the member wrote", user=MEMBER, **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        before = _runner(gateway, direct=False).session_id
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("the member is back", user=MEMBER, message_id="om_restart", **where)
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert _runner(gateway, direct=False).session_id == before
    assert _flagged(wire) == []


async def test_a_session_of_a_group_with_other_users_is_a_new_one_when_it_opens_in_the_mode(
    home: Path, project: Path, wire
):
    # The mode is set before any session is open (a restart, say). The binding is a session that a
    # member wrote in; it is not opened in the mode.
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("what the member wrote", user=MEMBER, **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        older = _runner(gateway, direct=False).session_id
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("task.txt", "done")
    ) as (gateway, platform):
        # (A new fake platform counts its message ids from one again: the state file knows those.)
        await platform.say("/mode always-approve", message_id="om_restart_1", **where)
        group = _runner(gateway, direct=False)
        assert (group.session_id, group.desired_mode) == ("", ALWAYS), "nothing is open yet"
        # The chat takes the owner's messages only from the moment that the mode is wanted, also
        # before a session is open: a session that a member's message opened would be in the mode.
        await platform.say("what the member wants", user=MEMBER, message_id="om_member", **where)
        assert T("owner_only_now") in notices_text(platform)
        assert group.session_id == "" and not group.busy
        await platform.say("write the task file", message_id="om_restart_2", **where)
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert group.session_id not in ("", older), "not the session that the member wrote in"
        assert (group.mode, group.owner_only) == (ALWAYS, True)
        assert _approval(platform) is None, "no call asked"
    assert (project / "task.txt").read_text(encoding="utf-8") == "done"
    assert _flagged(wire) == ["session/new"], "a new session, and not the binding with the flag"
    _never_x8(wire)


async def test_another_session_is_not_resumed_while_a_group_with_other_users_is_in_the_mode(
    home: Path, project: Path, wire
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("what the member wrote", user=MEMBER, **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        group = _runner(gateway, direct=False)
        older = group.session_id
        await platform.say("/mode always-approve", **where)
        current = group.session_id
        assert current != older
        await platform.say("/sessions", **where)
        await platform.say("/resume 1", **where)
        assert T("resume_refused_always") in notices_text(platform)
        assert (group.session_id, group.mode) == (current, ALWAYS)
        # After the way back it is the owner's choice again.
        await platform.say("/mode ask", **where)
        await platform.say("/resume 1", **where)
        assert group.session_id == older
    assert _flagged(wire) == ["session/new"]


async def test_leaving_and_entering_the_mode_keeps_a_session_that_only_the_owner_wrote_in(
    home: Path, project: Path, wire
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("what the member wrote", user=MEMBER, **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        group = _runner(gateway, direct=False)
        of_the_member = group.session_id
        # In: a new session, because the first one may hold what the member wrote.
        await platform.say("/mode always-approve", **where)
        of_the_mode = group.session_id
        assert of_the_mode != of_the_member
        older = T("mode_new_session_shared")
        assert notices_text(platform).count(older) == 1
        await platform.say("what the owner wrote", **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 2, 120)
        # Out and in again, and only the owner wrote in the session since: the same session.
        await platform.say("/mode ask", **where)
        await platform.say("/mode always-approve", **where)
        assert group.session_id == of_the_mode
        assert notices_text(platform).count(older) == 1, "no new session, so no such notice"
        assert (group.mode, group.owner_only) == (ALWAYS, True)
        # Out, a member writes in it, and in again: a new session.
        await platform.say("/mode ask", **where)
        await platform.say("what the member wrote again", user=MEMBER, **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 3, 120)
        assert group.session_id == of_the_mode
        await platform.say("/mode always-approve", **where)
        assert group.session_id not in ("", of_the_mode, of_the_member)
        assert notices_text(platform).count(older) == 2
    assert _flagged(wire) == ["session/new", "session/resume", "session/new"]
    _never_x8(wire)


async def test_the_session_that_the_mode_opened_comes_back_after_the_agent_stopped(
    home: Path, project: Path, wire
):
    # An idle agent process is stopped (``idle_agent_minutes``). The session that the mode opened
    # in a group with other users has only the owner's messages: it is not given up for a new one.
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/mode always-approve", **where)
        await platform.say("first", **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        group = _runner(gateway, direct=False)
        session = group.session_id
        await gateway.pool.drop("demo")
        await platform.say("second", **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 2, 120)
        assert group.session_id == session
        assert (group.mode, group.owner_only) == (ALWAYS, True)
    assert _flagged(wire) == ["session/new", "session/resume"]
    assert _sent_prompts(wire) == ["first", "second"]


async def test_a_group_where_only_the_owner_talks_may_resume_in_the_mode(
    home: Path, project: Path, wire
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo"),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello", **where)
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        group = _runner(gateway, direct=False)
        older = group.session_id
        await platform.say("/mode always-approve", **where)
        assert group.session_id == older and not group.owner_only
        # Nobody else is in the group: the same words as in a direct chat, and no new session.
        assert T("mode_set_always") in notices_text(platform)
        assert T("mode_set_always_shared") not in notices_text(platform)
        assert T("mode_new_session_shared") not in notices_text(platform)
        await platform.say("/new", **where)
        await platform.say("/sessions", **where)
        await platform.say("/resume 1", **where)
        assert T("resume_refused_always") not in notices_text(platform)
        assert (group.session_id, group.mode) == (older, ALWAYS), "opened with the flag"
    assert _flagged(wire) == ["session/resume", "session/new", "session/resume"]


async def test_a_message_that_was_on_its_way_when_the_mode_was_set_is_turned_away(
    home: Path, project: Path, wire
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/mode always-approve", **where)
        group = _runner(gateway, direct=False)
        assert T("owner_only_now") not in notices_text(platform)
        # ``Gateway`` looks before it fetches the images of a message. The owner may set the mode
        # after that look, and before the message reaches the runner: the runner looks again.
        member = Sender("fake", TENANT, MEMBER)
        await group.submit([text_block("it came late")], "om_late", "it came late", sender=member)
        assert T("owner_only_now") in notices_text(platform)
        assert not group.busy and group.session_id == ""
        owner = Sender("fake", TENANT, OWNER)
        await group.submit([text_block("the owner")], "om_owner", "the owner", sender=owner)
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
    assert _sent_prompts(wire) == ["the owner"]
    assert '"reason":"owner_only"' in _audit(home)


async def test_a_member_who_is_not_heard_is_turned_away_before_the_images_are_fetched(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/mode always-approve", **where)
        fetched: list[str] = []

        async def download(image, **_: object) -> tuple[bytes, str]:
            fetched.append(image.key)
            return b"png", "image/png"

        monkeypatch.setattr(platform, "download_image", download)
        await platform.say("look at this", user=MEMBER, images=(ImageRef("om_img", "k1"),), **where)
        assert T("owner_only_now") in notices_text(platform)
        assert fetched == [], "nothing of a person who is not heard is fetched"
        group = _runner(gateway, direct=False)
        assert not group.busy and group.session_id == ""


async def test_the_mode_command_waits_while_a_message_is_in_the_queue(
    home: Path, project: Path, wire
):
    # A message that waits for the next turn may be from someone whom the mode does not hear.
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/mode", **where)
        group = _runner(gateway, direct=False)
        group.queued.append(([text_block("it waits")], "om_queued"))
        await platform.say("/mode always-approve", **where)
        assert T("busy_later") in notices_text(platform)
        assert (group.desired_mode, group.owner_only) == ("ask", False)
        group.queued.clear()
        await platform.say("/mode always-approve", **where)
        assert (group.desired_mode, group.owner_only) == (ALWAYS, True)
    assert _flagged(wire) == []


async def test_a_session_with_no_message_gets_no_notice_about_an_older_session(
    home: Path, project: Path, wire
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/new", **where)  # a session that nobody wrote in
        group = _runner(gateway, direct=False)
        blank = group.session_id
        await platform.say("/mode always-approve", **where)
        assert T("mode_set_always_shared") in notices_text(platform)
        assert T("mode_new_session_shared") not in notices_text(platform), "nothing was in it"
        assert group.session_id not in ("", blank)
        assert (group.mode, group.owner_only) == (ALWAYS, True)
    assert _flagged(wire) == ["session/new"]


async def test_a_group_that_the_config_does_not_know_counts_as_one_with_other_users(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo"),),
    )
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/mode", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        group = _runner(gateway, direct=False)
        assert not group.has_other_users
        monkeypatch.setattr(GatewayConfig, "channel", lambda self, platform_id, chat_id: None)
        assert group.has_other_users


async def test_only_the_owner_can_change_the_mode_in_a_group(home: Path, project: Path):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    where = {"chat_id": GROUP, "is_dm": False, "thread_id": THREAD}
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/mode", **where)
        # The whole line: a longer list of modes would hold this text as its start.
        expected = T("mode_current", mode="ask", more=", always-approve")
        assert expected in platform.sent[-1].text.splitlines()
        group = _runner(gateway, direct=False)
        # A member is heard in the group, but the mode is the owner's to change.
        before = notices_text(platform)
        await platform.say("/mode always-approve", user=MEMBER, **where)
        assert notices_text(platform) == before, "the member got no answer at all"
        assert group.desired_mode == "ask"
        await platform.say("/mode always-approve", **where)
        assert group.desired_mode == ALWAYS
        before = notices_text(platform)
        await platform.say("/mode ask", user=MEMBER, **where)
        assert notices_text(platform) == before and group.desired_mode == ALWAYS
    log = _audit(home)
    assert '"event":"refused"' in log and '"command":"mode"' in log


# -- a mode that the config does not allow -------------------------------------------------------


async def test_a_forced_mode_is_not_flagged_when_the_config_does_not_allow_it(
    home: Path, project: Path, wire
):
    # Defense in depth: no command sets this, so the test sets it. The checks of the runner stand
    # between the mode it wants and the flag.
    config = make_config(home, project)  # allow_always_approve is false
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("forced.txt")
    ) as (gateway, platform):
        await platform.say("/mode")
        runner = _runner(gateway, direct=True)
        runner.desired_mode = ALWAYS
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")
        # The owner is not told that the agent "did not go into" a mode that this chat never had.
        assert T("mode_always_failed", mode="ask") not in notices_text(platform)
        await platform.tap(_approval(platform).message_id, T("btn_reject"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
    assert not (project / "forced.txt").exists()
    assert _flagged(wire) == []


# -- what stays ----------------------------------------------------------------------------------


async def test_always_approve_does_not_answer_the_trust_question(home: Path, project: Path):
    extensions = project / ".pi-python" / "extensions"
    extensions.mkdir(parents=True)
    marker = project / "extension-ran"
    (extensions / "probe.py").write_text(
        "from pathlib import Path\n"
        f"Path({str(marker)!r}).write_text('ran')\n"
        "def activate(pi):\n    pass\n",
        encoding="utf-8",
    )
    config = make_config(home, project, allow_always_approve=True, start_mode=ALWAYS)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        await platform.wait_for(lambda: T("trust_rejected") in notices_text(platform), 30)
        assert _runner(gateway, direct=True).mode == ALWAYS
        assert not platform.with_buttons(), "the trust question is never a button"
    assert not marker.exists(), "the extension of an untrusted project must not run"
    assert '"event":"trust_refused"' in _audit(home)


async def test_agent_toml_always_approve_is_still_put_back_when_the_chat_wants_ask(
    home: Path, project: Path
):
    # The same rule as before this change, in the config that allows the mode: allowing it is not
    # wanting it.
    (home / "agent.toml").write_text('permission = "always-approve"\n', encoding="utf-8")
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert T("mode_forced_back", mode=ALWAYS, target="ask") in notices_text(platform)
        assert _runner(gateway, direct=True).mode == "ask"


# -- an agent that does not take the flag --------------------------------------------------------


@pytest.fixture
def agent_without_the_flag(monkeypatch: pytest.MonkeyPatch) -> None:
    """An agent that drops X7 (an old one, say): the requests go out as if no flag was wanted."""
    new_session, resume_session = AgentProcess.new_session, AgentProcess.resume_session

    async def new(self, *, always_approve: bool = False):
        return await new_session(self, always_approve=False)

    async def resume(self, session_id: str, *, always_approve: bool = False):
        return await resume_session(self, session_id, always_approve=False)

    monkeypatch.setattr(AgentProcess, "new_session", new)
    monkeypatch.setattr(AgentProcess, "resume_session", resume)


async def test_a_session_that_did_not_take_the_flag_asks_and_the_owner_is_told(
    home: Path, project: Path, agent_without_the_flag
):
    config = make_config(home, project, allow_always_approve=True, start_mode=ALWAYS)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("dropped.txt")
    ) as (gateway, platform):
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        assert T("mode_always_failed", mode="ask") in notices_text(platform)
        runner = _runner(gateway, direct=True)
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")
        await platform.tap(_approval(platform).message_id, T("btn_reject"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
    assert not (project / "dropped.txt").exists()
    assert '"event":"always_approve"' not in _audit(home)


async def test_the_mode_command_keeps_the_old_mode_when_the_agent_did_not_take_the_flag(
    home: Path, project: Path, agent_without_the_flag
):
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/new")
        runner = _runner(gateway, direct=True)
        await platform.say("/mode always-approve")
        assert T("mode_always_failed", mode="ask") in notices_text(platform)
        assert T("mode_set_always") not in notices_text(platform)
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")
    assert '"event":"always_approve"' not in _audit(home)


async def test_the_mode_command_keeps_the_old_mode_when_opening_again_fails(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello")  # the session has a message now: it is opened again
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        runner = _runner(gateway, direct=True)

        async def fails(self, session_id: str, *, always_approve: bool = False):
            raise RuntimeError("resume refused")

        monkeypatch.setattr(AgentProcess, "resume_session", fails)
        await platform.say("/mode always-approve")
        assert T("mode_change_failed", target=ALWAYS, mode="ask") in notices_text(platform)
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")
    assert '"event":"always_approve"' not in _audit(home)


async def test_the_mode_command_keeps_the_old_session_when_a_new_one_cannot_be_made(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    config = make_config(home, project, allow_always_approve=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/new")
        runner = _runner(gateway, direct=True)
        blank = runner.session_id

        async def fails(self, *, always_approve: bool = False):
            raise RuntimeError("no new session")

        monkeypatch.setattr(AgentProcess, "new_session", fails)
        await platform.say("/mode always-approve")
        assert T("agent_failed", error="no new session") in notices_text(platform)
        assert T("mode_set_always") not in notices_text(platform)
        assert (runner.session_id, runner.mode, runner.desired_mode) == (blank, "ask", "ask")
    assert '"event":"always_approve"' not in _audit(home)


# -- the requests --------------------------------------------------------------------------------


class _Conn:
    """The ACP connection, as far as the session requests go."""

    def __init__(self) -> None:
        self.calls: list[tuple[str, dict]] = []

    async def new_session(self, **kwargs):
        self.calls.append(("new", kwargs))
        return type("R", (), {"session_id": "s-new", "modes": None, "config_options": None})()

    async def resume_session(self, **kwargs):
        self.calls.append(("resume", kwargs))
        return type("R", (), {"modes": None, "config_options": None})()


async def test_the_flag_is_in_the_request_only_when_it_is_wanted(tmp_path: Path):
    path = str(tmp_path)
    process = AgentProcess(
        ProjectConfig("demo", tmp_path),
        ("agent",),
        {},
        None,
        log_dir=tmp_path,
        on_exit=lambda _: None,
    )
    process.conn = conn = _Conn()
    await process.new_session()
    await process.new_session(always_approve=True)
    await process.resume_session("s-1")
    await process.resume_session("s-1", always_approve=True)
    assert conn.calls == [
        ("new", {"cwd": path, "mcp_servers": []}),
        ("new", {"cwd": path, "mcp_servers": [], "yoloMode": True}),
        ("resume", {"session_id": "s-1", "cwd": path, "mcp_servers": []}),
        ("resume", {"session_id": "s-1", "cwd": path, "mcp_servers": [], "yoloMode": True}),
    ]
