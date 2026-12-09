"""``always-approve`` in the chat: the owner turns it on, a direct chat uses it, one session each.

The rules under test (design 2026-11-28, decision CG-D4, changed by the owner on 2026-12-09):

- ``allow_always_approve = true`` in ``chat.toml`` allows it; without that nothing in a chat can
  go there (``/mode``, ``start_mode``).
- Only a direct chat may use it. A group has more people than the owner who give the agent tasks,
  and their calls need the owner's approval.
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
from gateway_support import (
    T,
    finished_turn,
    make_config,
    notices_text,
    running_gateway,
)

from conftest import mock_agent_command, tool_agent_command
from pi_chat_gateway.backend import AgentProcess
from pi_chat_gateway.config import ChannelConfig, ProjectConfig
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
        await platform.say("/new")
        runner = _runner(gateway, direct=True)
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


# -- a group is not a direct chat ----------------------------------------------------------------


async def test_a_group_never_goes_into_always_approve_and_the_direct_chat_does_not_move_it(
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
        # The direct chat is in it: nothing asks.
        await platform.say("write the file")
        await platform.wait_for(lambda: len(_finished(platform)) == 1, 120)
        assert _approval(platform) is None
        assert (project / "shared.txt").exists()
        (project / "shared.txt").unlink()
        # The group, in the same agent process: its session started in ``ask`` and stays there.
        await platform.say("/mode", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        group = _runner(gateway, direct=False)
        assert group.desired_mode == "ask", "start_mode is for direct chats"
        await platform.say("write the file", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        assert (group.mode, group.desired_mode) == ("ask", "ask")
        assert not (project / "shared.txt").exists(), "a member's call waited for the owner"
        await platform.tap(_approval(platform).message_id, T("btn_reject"))
        await platform.wait_for(lambda: len(_finished(platform)) == 2, 120)
        assert (_runner(gateway, direct=True).mode) == ALWAYS
    assert not (project / "shared.txt").exists()
    assert _flagged(wire) == ["session/new"], "only the direct chat's session had the flag"
    _never_x8(wire)


async def test_a_group_refuses_the_mode_command_and_a_member_cannot_send_it(
    home: Path, project: Path
):
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo", users=frozenset({MEMBER})),),
    )
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("/mode always-approve", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        assert T("mode_refused_always_group") in notices_text(platform)
        await platform.say("/mode", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        # The whole line: a longer list of modes would hold this text as its start.
        assert T("mode_current", mode="ask", more="") in platform.sent[-1].text.splitlines()
        group = _runner(gateway, direct=False)
        assert group.desired_mode == "ask"
        # A member is heard in the group, but the mode is the owner's to change.
        before = notices_text(platform)
        await platform.say(
            "/mode always-approve", user=MEMBER, chat_id=GROUP, is_dm=False, thread_id=THREAD
        )
        assert notices_text(platform) == before, "the member got no answer at all"
        assert group.desired_mode == "ask"
    assert '"event":"refused"' in _audit(home) and '"command":"mode"' in _audit(home)
    assert '"event":"always_approve"' not in _audit(home)


async def test_a_group_session_is_not_opened_with_the_flag_even_if_the_mode_is_forced(
    home: Path, project: Path, wire
):
    # Defense in depth: no command sets this, so the test sets it. The checks of the runner stand
    # between the mode it wants and the flag.
    config = make_config(
        home,
        project,
        allow_always_approve=True,
        channels=(ChannelConfig("fake", GROUP, "demo"),),
    )
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("forced.txt")
    ) as (gateway, platform):
        await platform.say("/mode", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        group = _runner(gateway, direct=False)
        group.desired_mode = ALWAYS
        await platform.say("write the file", chat_id=GROUP, is_dm=False, thread_id=THREAD)
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        assert (group.mode, group.desired_mode) == ("ask", "ask")
        # The owner is not told that the agent "did not go into" a mode that this group never had.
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
