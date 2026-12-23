"""The gateway against real agents, over ACP stdio, with a fake chat platform.

``python -m pi_agent_cli`` answers every prompt with the mock LLM ("Hello from mock").
``_tool_agent.py`` calls one tool in its first turn (``PI_TEST_TOOL_CALL``), so the permission
path runs for real: the agent asks, the gateway posts a card, a tap answers.
"""

from __future__ import annotations

import json
import os
import sys
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace

import pytest
from gateway_support import (
    OWNER,
    SECRET,
    TENANT,
    T,
    finished_turn,
    make_config,
    notices_text,
    running_gateway,
)

from conftest import mock_agent_command, tool_agent_command
from pi_chat_gateway.backend import AgentProcess
from pi_chat_gateway.identity import Pairing
from pi_chat_gateway.platforms.base import InboundMessage
from pi_chat_gateway.platforms.fake import FakePlatform

MOCK = {"PI_USE_MOCK": "1"}


def _write_call(path: str, content: str) -> dict[str, str]:
    call = {"name": "write", "arguments": {"path": path, "content": content}}
    return {"PI_TEST_TOOL_CALL": json.dumps(call), "PI_TEST_PERMISSION": "ask"}


def _approval(platform: FakePlatform):
    """The latest approval card: a message that had buttons in any of its versions."""
    cards = [s for s in platform.sent if any(card.buttons for card in s.cards)]
    return cards[-1] if cards else None


async def test_a_message_runs_a_turn_and_the_card_shows_the_answer(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        turn = finished_turn(platform)
        assert turn.card.title.endswith(T("status_done"))
        assert "Hello from mock" in turn.text
        # The first version of the card went out before the answer, then it was updated.
        assert len(turn.cards) >= 2
        # A live card (Feishu streams it), and its last update says so exactly once.
        assert turn.live and turn.finals == 1


async def test_allow_once_runs_the_tool(home: Path, project: Path):
    config = make_config(home, project)
    env = _write_call("allowed.txt", "from the chat")
    async with running_gateway(config, command=tool_agent_command(), agent_env=env) as (
        gateway,
        platform,
    ):
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        card = _approval(platform)
        assert "allowed.txt" in card.text and "from the chat" in card.text
        reply = await platform.tap(card.message_id, T("btn_allow_once"))
        assert reply.level == "success" and reply.card is not None and not reply.card.buttons
        assert reply.card.title.endswith(T("approval_title_allowed"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert gateway.store.open_cards("fake") == []  # nothing left for a restart to close
    assert (project / "allowed.txt").read_text(encoding="utf-8") == "from the chat"
    log = (home / "chat" / "audit.log").read_text(encoding="utf-8")
    assert '"event":"approval"' in log and '"outcome":"allowed"' in log


async def test_reject_and_a_strangers_tap(home: Path, project: Path):
    config = make_config(home, project)
    env = _write_call("rejected.txt", "no")
    async with running_gateway(config, command=tool_agent_command(), agent_env=env) as (
        _,
        platform,
    ):
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        card = _approval(platform)
        stranger = await platform.tap(card.message_id, T("btn_allow_once"), user="ou_stranger")
        assert stranger.level == "error" and stranger.toast == T("approval_forbidden")
        await platform.tap(card.message_id, T("btn_reject"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        # A second tap on the closed request changes nothing.
        late = await platform.tap(card.message_id, T("btn_allow_once"))
        assert late.toast == T("approval_gone")
    assert not (project / "rejected.txt").exists()
    assert '"event":"approval_forbidden"' in (home / "chat" / "audit.log").read_text("utf-8")


async def test_an_unanswered_approval_is_rejected_in_time(home: Path, project: Path):
    config = replace(make_config(home, project), approval_timeout=1.0)
    env = _write_call("late.txt", "no")
    async with running_gateway(config, command=tool_agent_command(), agent_env=env) as (
        _,
        platform,
    ):
        await platform.say("write the file")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        card = platform.find(_approval(platform).message_id)
        assert T("approval_timeout") in card.text and not card.card.buttons
    assert not (project / "late.txt").exists()


async def test_the_trust_question_is_answered_no(home: Path, project: Path):
    extensions = project / ".pi-python" / "extensions"
    extensions.mkdir(parents=True)
    marker = project / "extension-ran"
    (extensions / "probe.py").write_text(
        "from pathlib import Path\n"
        f"Path({str(marker)!r}).write_text('ran')\n"
        "def activate(pi):\n    pass\n",
        encoding="utf-8",
    )
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        await platform.wait_for(lambda: T("trust_rejected") in notices_text(platform), 30)
        assert not platform.with_buttons(), "the trust question is never a button"
        assert "Hello from mock" in finished_turn(platform).text
    assert not marker.exists(), "the extension of an untrusted project must not run"
    trust_file = home / "agent" / "trust.json"
    assert not trust_file.exists() or "trust-project" not in trust_file.read_text("utf-8")
    assert '"event":"trust_refused"' in (home / "chat" / "audit.log").read_text("utf-8")


@pytest.mark.skipif(not sys.platform.startswith("linux"), reason="reads /proc/<pid>/environ")
async def test_no_credential_is_in_the_agents_environment(home: Path, project: Path):
    config = make_config(home, project)
    base = {**os.environ, "COPIED_SECRET": SECRET, "ZYCODE_CHAT_DEBUG": "1"}
    async with running_gateway(
        config, command=mock_agent_command(), agent_env=MOCK, base_env=base
    ) as (gateway, platform):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        agent = gateway.pool.running("demo")
        environ = Path(f"/proc/{agent.process.pid}/environ").read_bytes()
    assert SECRET.encode() not in environ
    assert b"ZYCODE_CHAT_DEBUG" not in environ
    assert f"PI_HOME={home}".encode() in environ


async def test_steer_while_a_tool_runs_then_stop(home: Path, project: Path, tmp_path: Path):
    pidfile = tmp_path / "tool.pid"
    # The tool is a bash command (``echo $$ > <file>``): Git Bash on Windows reads "C:/..."
    # but not the backslashes of "C:\\...".
    env = {"PI_TEST_PERMISSION": "ask", "PI_TEST_TOOL_PIDFILE": pidfile.as_posix()}
    config = make_config(home, project)
    async with running_gateway(config, command=tool_agent_command(), agent_env=env) as (
        _,
        platform,
    ):
        await platform.say("run the long command")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        await platform.tap(_approval(platform).message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: pidfile.exists(), 60)
        steer_id = await platform.say("and then also this")
        await platform.wait_for(lambda: (steer_id, "queued") in platform.reactions, 30)
        await platform.say("/stop")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert finished_turn(platform).card.title.endswith(T("status_cancelled"))
        # The steer never reached the model: the chat is told, the message is marked.
        await platform.wait_for(lambda: (steer_id, "failed") in platform.reactions, 30)
        assert "and then also this" in notices_text(platform)


async def test_btw_answers_beside_the_session(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        sessions = list((home / "sessions").glob("*.jsonl"))
        before = sessions[0].read_bytes()
        await platform.say("/btw what did you just say?")

        def btw_done() -> bool:
            return any(
                s.card.title == T("btw_title") and "Hello from mock" in s.text
                for s in platform.sent
            )

        await platform.wait_for(btw_done, 120)
        assert sessions[0].read_bytes() == before, "/btw is never written to the session"
        btw = next(s for s in platform.sent if s.card.title == T("btw_title"))
        await platform.wait_for(lambda: btw.finals == 1, 30)
        assert btw.live


async def test_always_approve_from_agent_toml_is_put_back_to_ask(home: Path, project: Path):
    (home / "agent.toml").write_text('permission = "always-approve"\n', encoding="utf-8")
    config = make_config(home, project)
    env = {**MOCK, **_write_call("unused.txt", "x")}
    async with running_gateway(config, command=mock_agent_command(), agent_env=env) as (
        gateway,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert T("mode_forced_back", mode="always-approve", target="ask") in notices_text(platform)
        (runner,) = gateway.runners.values()
        assert runner.mode == "ask"


async def test_a_session_that_cannot_leave_always_approve_is_never_prompted(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    """The refusal sticks: the second message checks the mode again (review of PR 158, 1)."""
    (home / "agent.toml").write_text('permission = "always-approve"\n', encoding="utf-8")

    async def fails(self, session_id: str, mode: str) -> None:
        raise RuntimeError("set_mode refused")

    monkeypatch.setattr(AgentProcess, "set_mode", fails)
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        unsafe = T("mode_unsafe", mode="always-approve", target="ask")
        for attempt in (1, 2):
            await platform.say(f"hello ({attempt})")
            await platform.wait_for(
                lambda n=attempt: notices_text(platform).count(unsafe) >= n, 120
            )
        assert finished_turn(platform) is None, "no turn ran"
        assert "Hello from mock" not in notices_text(platform)


async def test_a_mode_flip_in_a_turn_that_cannot_be_undone_stops_the_turn(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    async def fails(self, session_id: str, mode: str) -> None:
        raise RuntimeError("set_mode refused")

    config = make_config(home, project)
    env = _write_call("flipped.txt", "x")
    async with running_gateway(config, command=tool_agent_command(), agent_env=env) as (
        gateway,
        platform,
    ):
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        (runner,) = gateway.runners.values()
        monkeypatch.setattr(AgentProcess, "set_mode", fails)
        update = SimpleNamespace(session_update="current_mode_update", current_mode_id="auto")
        await runner.on_update(update)
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert finished_turn(platform).card.title.endswith(T("status_cancelled"))
        assert T("mode_unsafe", mode="auto", target="ask") in notices_text(platform)
        await platform.say("again")
        await platform.wait_for(
            lambda: notices_text(platform).count(T("mode_unsafe", mode="auto", target="ask")) >= 2,
            60,
        )
    assert not (project / "flipped.txt").exists()


async def test_plan_mode_that_the_owner_turned_on_elsewhere_stays(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    """The chat and a terminal can have the same session. Plan mode is stricter than each mode of
    the chat, so the chat does not put the session back; the mode after it is checked."""
    asked: list[str] = []

    async def set_mode(self, session_id: str, mode: str) -> None:
        asked.append(mode)

    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        (runner,) = gateway.runners.values()
        monkeypatch.setattr(AgentProcess, "set_mode", set_mode)
        for mode, wanted in (("plan", []), ("auto", ["ask"])):
            update = SimpleNamespace(session_update="current_mode_update", current_mode_id=mode)
            await runner.on_update(update)
            assert asked == wanted


async def test_strangers_are_not_heard_and_pairing_works(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(
        config, command=mock_agent_command(), agent_env=MOCK, paired=False
    ) as (gateway, platform):
        await platform.say("hello", user="ou_someone")
        assert platform.sent == []
        await platform.say("/pair AAAA-BBBB", user="ou_someone")
        assert T("pair_bad") in platform.sent[-1].text
        code = Pairing(gateway.store).create_code("fake")
        await platform.say(f"/pair {code}", user=OWNER)
        assert T("pair_ok") in platform.sent[-1].text
        assert gateway.store.owner("fake").tenant == TENANT
        await platform.say("/status", user="ou_someone")
        assert T("pair_ok") in platform.sent[-1].text, "a stranger still gets no answer"
        # Once there is an owner, /pair answers no one else (review of PR 158, item 18) ...
        count = len(platform.sent)
        await platform.say("/pair AAAA-BBBB", user="ou_someone")
        assert len(platform.sent) == count
        # ... and the owner hears "taken".
        await platform.say("/pair AAAA-BBBB", user=OWNER)
        assert T("pair_taken") in platform.sent[-1].text


async def test_pair_is_not_answered_in_a_group(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(
        config, command=mock_agent_command(), agent_env=MOCK, paired=False
    ) as (gateway, platform):
        code = Pairing(gateway.store).create_code("fake")
        await platform.say(f"/pair {code}", user=OWNER, chat_id="oc_group", is_dm=False)
        assert platform.sent == []
        assert gateway.store.owner("fake") is None
        log = (home / "chat" / "audit.log").read_text(encoding="utf-8")
        assert "ignored_not_dm" in log
        # The code was not used up: it still pairs in a direct chat.
        await platform.say(f"/pair {code}", user=OWNER)
        assert T("pair_ok") in platform.sent[-1].text


async def test_a_redelivered_event_is_handled_once(home: Path, project: Path):
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        message = InboundMessage(
            platform="fake",
            tenant=TENANT,
            chat=platform_chat(),
            message_id="om_same",
            sender_id=OWNER,
            text="hello",
            event_id="ev_same",
        )
        await gateway.on_message(message)
        await gateway.on_message(message)
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        turns = [s for s in platform.sent if s.card.title.startswith(T("title") + " · ")]
        assert len([t for t in turns if "Hello from mock" in t.text]) == 1


def platform_chat():
    from pi_chat_gateway.platforms.base import Chat

    return Chat("fake", "oc_dm", True)


async def test_a_restart_closes_the_cards_a_dead_gateway_left_open(home: Path, project: Path):
    # Live run 2026-11-29: the gateway died while a turn waited for an approval, and after
    # the restart its card still said "waiting for approval".
    from pi_chat_gateway.gateway import Gateway
    from pi_chat_gateway.platforms.base import Chat
    from pi_chat_gateway.render.cards import Card
    from pi_chat_gateway.store import Store

    config = make_config(home, project)
    platform = FakePlatform("fake", TENANT)
    dm = Chat("fake", "oc_dm", True)
    turn_id = await platform.send_card(dm, Card(title="zycode · waiting"))
    approval_id = await platform.send_card(dm, Card(title="zycode · approval"))
    store = Store(home)
    store.open_card("fake", turn_id, "turn", 1.0)
    store.open_card("fake", approval_id, "approval", 2.0)
    store.open_card("fake", "om_gone", "turn", 3.0)  # deleted in the chat: the update fails
    gateway = Gateway(
        config,
        {"fake": {"app_id": "cli_test_app", "app_secret": SECRET}},
        [platform],
        store=store,
        base_env=dict(os.environ),
        agent_command=mock_agent_command(),
    )
    await gateway.start()
    try:
        await platform.wait_for(lambda: not gateway.store.open_cards("fake"), 30)
    finally:
        await gateway.close()
    turn, approval = platform.sent[0].card, platform.sent[1].card
    assert turn.title.endswith(T("status_interrupted")) and not turn.buttons
    assert approval.title.endswith(T("approval_title_interrupted")) and not approval.buttons
    assert T("interrupted_by_restart") in turn.blocks


def _finished_turns(platform: FakePlatform) -> list:
    ends = (T("status_done"), T("status_cancelled"), T("status_error"))
    return [s for s in platform.sent if s.live and any(s.card.title.endswith(e) for e in ends)]


async def test_a_session_that_another_process_writes_is_not_written_from_the_chat(
    home: Path, project: Path
):
    # One writer at a time (X11): VS Code or zypi in a turn on the same session.
    from pi_agent_harness.session import file_lock

    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: len(_finished_turns(platform)) == 1, 120)
        (path,) = (home / "sessions").glob("*.jsonl")
        file_lock.set_holder(client="vscode-test 1.0")
        try:
            async with file_lock.hold(path, wait=0):
                await platform.say("again")
                await platform.wait_for(lambda: len(_finished_turns(platform)) == 2, 120)
        finally:
            file_lock.set_holder()
        refused = _finished_turns(platform)[1]
        who = f" (vscode-test 1.0, pid {os.getpid()})"
        assert T("session_in_use", who=who) in refused.card.blocks
        assert refused.card.title.endswith(T("status_error"))


async def test_what_another_process_wrote_is_one_line_not_part_of_the_turn(
    home: Path, project: Path
):
    from pi_agent_harness.session import JsonlSessionStorage, Session

    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: len(_finished_turns(platform)) == 1, 120)
        (path,) = (home / "sessions").glob("*.jsonl")
        elsewhere = Session(await JsonlSessionStorage.open_path(path))
        await elsewhere.append_message(
            {"role": "user", "content": "typed in the editor", "timestamp": 0}
        )
        await platform.say("again")
        await platform.wait_for(lambda: len(_finished_turns(platform)) == 2, 120)
        second = _finished_turns(platform)[1]
        # The line opens the turn card: a notice of its own landed below it (live check).
        assert second.card.blocks[0] == T("session_synced", count=1)
        line = T("session_synced", count=1)
        assert not [s for s in platform.sent if not s.live and line in s.text]
        assert "typed in the editor" not in second.text, "history is not drawn into the turn"
        assert "Hello from mock" in second.text


async def test_on_a_platform_without_threads_a_group_has_one_session(home: Path, project: Path):
    # WeCom has no threads: each mention would otherwise start a session of its own.
    from pi_chat_gateway.config import ChannelConfig
    from pi_chat_gateway.platforms.base import Capabilities

    config = make_config(home, project, channels=(ChannelConfig("fake", "oc_group", "demo"),))
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        platform.capabilities = Capabilities(threads=False, reactions=False)
        await platform.say("first", chat_id="oc_group", is_dm=False)
        await platform.wait_for(lambda: len(_finished_turns(platform)) == 1, 120)
        await platform.say("second", chat_id="oc_group", is_dm=False)
        await platform.wait_for(lambda: len(_finished_turns(platform)) == 2, 120)
        keys = [key for key in gateway.runners if key.chat_id == "oc_group"]
        assert [key.thread_key for key in keys] == [""]
        assert len(list((home / "sessions").glob("*.jsonl"))) == 1, "both turns in one session"


async def test_a_failed_mode_change_leaves_the_chat_usable(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    """The wanted mode changes only once the agent took it (second review of PR 158, N9)."""

    async def fails(self, session_id: str, mode: str) -> None:
        raise RuntimeError("set_mode refused")

    config = make_config(home, project, allow_auto=True)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        monkeypatch.setattr(AgentProcess, "set_mode", fails)
        await platform.say("/mode auto")
        failed = T("mode_change_failed", target="auto", mode="ask")
        await platform.wait_for(lambda: failed in notices_text(platform), 60)
        (runner,) = gateway.runners.values()
        assert (runner.mode, runner.desired_mode) == ("ask", "ask")
        await platform.say("hello again")
        await platform.wait_for(
            lambda: sum(1 for s in platform.sent if "Hello from mock" in s.text) >= 2, 120
        )
        assert T("mode_unsafe", mode="ask", target="auto") not in notices_text(platform)


async def test_an_image_over_the_limit_is_left_out_and_said(home: Path, project: Path):
    """Review of PR 158, item 36: the adapter gets the limit and refuses a larger image."""
    from pi_chat_gateway.platforms.base import ImageRef

    config = replace(make_config(home, project), max_image_bytes=8)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        _,
        platform,
    ):
        platform.images["big"] = (b"\x89PNG" + b"x" * 100, "image/png")
        await platform.say("look", images=(ImageRef("om_img", "big"),))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert T("image_too_large", limit=0) in notices_text(platform)


async def test_a_long_request_puts_its_full_text_above_the_card(home: Path, project: Path):
    """Review of PR 158, finding 40 (a): the card says where the full text is, and it is there."""
    content = "\n".join(f"line {n} of a long file" for n in range(3000))
    config = make_config(home, project)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call("long.txt", content)
    ) as (_, platform):
        await platform.say("write the long file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        card = _approval(platform)
        assert T("approval_full_above") in card.text
        index = platform.sent.index(card)
        parts = [
            s
            for s in platform.sent[:index]
            if T("approval_full_part", index=1, total=1)[:4] in s.card.title
        ]
        assert parts, "the full text comes before the card"
        assert not any(
            T("approval_full_part", index=1, total=1)[:4] in s.card.title
            for s in platform.sent[index + 1 :]
        )
        await platform.tap(card.message_id, T("btn_reject"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)


async def test_an_approval_card_that_cannot_be_posted_is_a_refusal_that_is_said(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    """Review of PR 158, finding 40 (b); the audit line has no credential (item 16)."""
    name = f"{SECRET}.txt"
    config = make_config(home, project)
    async with running_gateway(
        config, command=tool_agent_command(), agent_env=_write_call(name, "x")
    ) as (gateway, platform):
        send = platform.send_card

        async def failing(chat, card, *, reply_to=""):
            if card.buttons:
                raise RuntimeError("the platform said no")
            return await send(chat, card, reply_to=reply_to)

        monkeypatch.setattr(platform, "send_card", failing)
        await platform.say("write the file")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert T("approval_not_posted") in notices_text(platform)
        assert not (project / name).exists()
        log = (home / "chat" / "audit.log").read_text(encoding="utf-8")
        assert "approval_not_posted" in log and SECRET not in log
        assert not gateway.broker.open_for(next(iter(gateway.runners)))


async def test_strangers_leave_one_audit_line_an_hour_and_no_dedupe_row(home: Path, project: Path):
    """Review of PR 158, item 16."""
    config = make_config(home, project)
    async with running_gateway(config, command=mock_agent_command(), agent_env=MOCK) as (
        gateway,
        platform,
    ):
        ids = [await platform.say(f"hello {n}", user="ou_someone") for n in range(5)]
        lines = (home / "chat" / "audit.log").read_text(encoding="utf-8").splitlines()
        assert sum('"ignored"' in line for line in lines) == 1
        # The dedupe table took nothing of theirs: their event ids are still new to it.
        assert gateway.store.first_time(f"fake:ev_{ids[0]}", 0.0)


def test_the_audit_log_keeps_one_older_file(tmp_path: Path):
    from pi_chat_gateway.audit import AuditLog

    log = AuditLog(tmp_path, max_bytes=300)
    for n in range(20):
        log.write("event", n=n)
    assert log.path.stat().st_size <= 300
    older = log.path.with_name("audit.log.1")
    assert older.exists() and older.stat().st_size <= 300
    assert '"n":19' in log.path.read_text(encoding="utf-8")
