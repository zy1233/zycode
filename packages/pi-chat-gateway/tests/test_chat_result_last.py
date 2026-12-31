"""The result of a turn is the last message of the chat, below the approvals (Feishu, Slack).

A live card changes in place. An approval, a notice or the answer to a command is a new message,
so it stands below the card, and the answer of the turn is above it: the person scrolls up for the
result (found on WeCom, 2026-12-08). The adapter says when a message came after the card
(``posted_after``); the runner then posts the whole card again at the bottom, and the old card
becomes one line that points down. WeCom does it in its own adapter (``test_chat_wecom.py``).

These tests run the real gateway and real agents behind a fake platform. The adapters of Slack
and Feishu have their own tests of the same behaviour with their fake clients
(``test_chat_slack.py``, ``test_chat_feishu.py``).
"""

from __future__ import annotations

import asyncio
import json
import logging
from pathlib import Path

import pytest
from gateway_support import (
    OWNER,
    T,
    finished_turn,
    make_config,
    mock_agent_command,
    running_gateway,
    tool_agent_command,
)

from pi_chat_gateway.config import ChannelConfig
from pi_chat_gateway.platforms.base import Chat
from pi_chat_gateway.platforms.fake import FakePlatform
from pi_chat_gateway.platforms.postlog import PostLog
from pi_chat_gateway.render.cards import Card
from pi_chat_gateway.texts import Texts

MOCK = {"PI_USE_MOCK": "1"}


def _write_call() -> dict[str, str]:
    call = {"name": "write", "arguments": {"path": "out.txt", "content": "from the chat"}}
    return {"PI_TEST_TOOL_CALL": json.dumps(call), "PI_TEST_PERMISSION": "ask"}


def _lives(platform: FakePlatform) -> list:
    return [s for s in platform.sent if s.live]


def _approval(platform: FakePlatform):
    cards = [s for s in platform.sent if any(card.buttons for card in s.cards)]
    return cards[-1] if cards else None


def _pointer(sent) -> bool:
    """The old card says that the turn went on below."""
    return sent.card.blocks == (T("stream_moved"),)


# -- the log of an adapter ----------------------------------------------------------------------

CHAT = ("oc_1", "")
THREAD = ("oc_1", "om_root")


def test_a_message_after_a_live_card_is_below_it():
    log = PostLog()
    log.began("card", CHAT, log.count(CHAT))
    assert not log.posted_after("card")
    log.posted(CHAT)
    assert log.posted_after("card")


def test_a_message_before_the_card_is_above_it():
    log = PostLog()
    log.posted(CHAT)
    log.began("card", CHAT, log.count(CHAT))
    assert not log.posted_after("card")


def test_a_message_that_lands_while_the_card_is_on_its_way_counts_as_below():
    """The count is read before the request: the order of the two is not known."""
    log = PostLog()
    before = log.count(CHAT)
    log.posted(CHAT)  # the message is taken while the live card is still on its way
    log.began("card", CHAT, before)
    assert log.posted_after("card")


def test_a_thread_and_its_chat_are_two_places():
    log = PostLog()
    log.began("card", THREAD, log.count(THREAD))
    log.posted(CHAT)
    log.posted(("oc_other", ""))
    assert not log.posted_after("card")
    log.posted(THREAD)
    assert log.posted_after("card")


def test_a_card_that_is_done_or_not_known_is_not_below_anything():
    log = PostLog()
    assert not log.posted_after("never")
    log.began("card", CHAT, 0)
    log.posted(CHAT)
    log.ended("card")
    assert not log.posted_after("card")
    log.ended("card")  # twice is fine


def test_each_live_card_has_its_own_count():
    log = PostLog()
    log.began("old", CHAT, 0)
    log.posted(CHAT)
    log.began("new", CHAT, log.count(CHAT))  # the move: a new card below the message
    assert log.posted_after("old") and not log.posted_after("new")


# -- the fake platform, which the tests of the runner use ---------------------------------------


async def test_the_fake_platform_follows_the_rule_of_the_adapters():
    platform = FakePlatform()
    dm, group = Chat("fake", "oc_dm", True), Chat("fake", "oc_g", False, "om_root")
    live = await platform.send_live_card(dm, Card(title="t"))
    assert not platform.posted_after(live.ref), "off until a test turns it on"
    platform.track_posts = True
    assert not platform.posted_after(live.ref)
    await platform.send_card(group, Card(title="elsewhere"))
    await platform.send_card_to_user("ou_owner", Card(title="to a user: no chat"))
    other = await platform.send_live_card(dm, Card(title="a second live card"))
    assert not platform.posted_after(live.ref), "a live card is no message below another"
    assert not platform.posted_after("unknown")
    await platform.send_card(dm, Card(title="a notice"))
    assert platform.posted_after(live.ref) and platform.posted_after(other.ref)


# -- the turn card in a real turn ---------------------------------------------------------------


async def test_a_turn_with_no_message_below_it_stays_in_one_card(home: Path, project: Path):
    async with running_gateway(
        make_config(home, project), command=mock_agent_command(), agent_env=MOCK
    ) as (gateway, platform):
        platform.track_posts = True
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert len(platform.sent) == 1 and platform.sent[0].live
        assert platform.sent[0].finals == 1 and "Hello from mock" in platform.sent[0].text
        assert gateway.store.open_cards("fake") == []


async def test_an_approval_puts_the_turn_card_below_it_and_the_result_is_last(
    home: Path, project: Path
):
    async with running_gateway(
        make_config(home, project), command=tool_agent_command(), agent_env=_write_call()
    ) as (gateway, platform):
        platform.track_posts = True
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        approval = _approval(platform)
        # The turn goes on below the request, so the person sees both without scrolling.
        await platform.wait_for(lambda: len(_lives(platform)) == 2, 30)
        await platform.wait_for(lambda: _pointer(platform.sent[0]), 30)
        first, second = _lives(platform)
        assert platform.sent.index(second) > platform.sent.index(approval)
        assert "Hello" not in first.text and first.finals == 1, "the old card holds the line only"
        assert set(gateway.store.open_cards("fake")) == {
            (approval.message_id, "approval"),
            (second.message_id, "turn"),
        }, "the new card is the open one: a restart marks that one"
        await platform.tap(approval.message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        turn = finished_turn(platform)
        assert turn is second and "Hello from mock" in turn.text and turn.finals == 1
        assert platform.sent[-1] is turn, "nothing stands below the result"
        assert len(_lives(platform)) == 2, "one move, not one for each update"
        assert gateway.store.open_cards("fake") == []
    assert (project / "out.txt").read_text(encoding="utf-8") == "from the chat"


async def test_in_a_thread_the_line_about_an_approval_in_the_direct_chat_does_not_bury_the_card(
    home: Path, project: Path
):
    """The approval of a group's turn goes to the owner's direct chat; a line in the thread says
    so. That line is a message below the turn card, so the turn goes on below the line."""
    config = make_config(home, project, channels=(ChannelConfig("fake", "oc_group", "demo"),))
    async with running_gateway(config, command=tool_agent_command(), agent_env=_write_call()) as (
        gateway,
        platform,
    ):
        platform.track_posts = True
        await platform.say("write the file", chat_id="oc_group", is_dm=False, thread_id="om_root")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        approval = _approval(platform)
        assert approval.chat is None and approval.user_id == OWNER, "to the owner's direct chat"
        await platform.wait_for(lambda: len(_lives(platform)) == 2, 30)
        await platform.tap(approval.message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        in_thread = [s for s in platform.sent if s.chat is not None]
        card, line, result = in_thread
        assert _pointer(card) and T("approval_sent_to_dm") in line.text
        assert result is finished_turn(platform) and "Hello from mock" in result.text
        assert card.reply_to and result.reply_to == card.reply_to, "it stays in the thread"
        assert gateway.store.open_cards("fake") == []


async def test_the_old_card_points_down_in_the_language_of_the_gateway(home: Path, project: Path):
    en = Texts("en")
    config = make_config(home, project, language="en")
    async with running_gateway(config, command=tool_agent_command(), agent_env=_write_call()) as (
        _,
        platform,
    ):
        platform.track_posts = True
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        approval = _approval(platform)
        await platform.wait_for(lambda: len(_lives(platform)) == 2, 30)
        await platform.wait_for(lambda: platform.sent[0].card.blocks == (en("stream_moved"),), 30)
        assert "the result are in the new message below" in platform.sent[0].card.blocks[0]
        await platform.tap(approval.message_id, en("btn_reject"))
        await platform.wait_for(lambda: _lives(platform)[1].finals == 1, 120)


async def test_a_refused_move_leaves_the_turn_in_the_old_card_and_the_last_update_asks_again(
    home: Path, project: Path
):
    """The platform refuses the card below once. The turn goes on where it is, with no new try
    at each update, and the last update posts the result below the approval."""
    async with running_gateway(
        make_config(home, project), command=tool_agent_command(), agent_env=_write_call()
    ) as (gateway, platform):
        platform.track_posts = True
        original = platform.send_live_card
        asked: list[str] = []

        async def refuse_the_second(chat, card, *, reply_to=""):
            asked.append(card.title)
            if len(asked) == 2:
                raise RuntimeError("the platform said no")
            return await original(chat, card, reply_to=reply_to)

        platform.send_live_card = refuse_the_second
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        approval = _approval(platform)
        await platform.wait_for(lambda: len(asked) == 2, 30)
        (runner,) = gateway.runners.values()
        await runner._update_turn_card()  # what the throttle does at each change of the turn
        await runner._update_turn_card()
        assert len(asked) == 2, "no new try for each update"
        await platform.tap(approval.message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        assert len(asked) == 2, "no new try at the end either: it posts a plain card"
        turn = finished_turn(platform)
        assert not turn.live, "the last update posts a plain card below the approval"
        assert platform.sent.index(turn) > platform.sent.index(approval)
        assert platform.sent[-1] is turn and "Hello from mock" in turn.text
        old = platform.sent[0]
        assert old.live and _pointer(old) and old.finals == 1
        assert gateway.store.open_cards("fake") == []


async def test_if_every_move_is_refused_the_answer_is_in_the_old_card(home: Path, project: Path):
    """No better than before the move existed, and the answer is not lost."""
    async with running_gateway(
        make_config(home, project), command=tool_agent_command(), agent_env=_write_call()
    ) as (gateway, platform):
        platform.track_posts = True
        original_live, original_send = platform.send_live_card, platform.send_card
        refused: list[str] = []

        async def live(chat, card, *, reply_to=""):
            if _lives(platform):
                refused.append("live")
                raise RuntimeError("no")
            return await original_live(chat, card, reply_to=reply_to)

        async def send(chat, card, *, reply_to=""):
            if card.title.endswith(T("status_done")):
                refused.append("final")
                raise RuntimeError("no")
            return await original_send(chat, card, reply_to=reply_to)

        platform.send_live_card, platform.send_card = live, send
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        approval = _approval(platform)
        await platform.wait_for(lambda: "live" in refused, 30)
        await platform.tap(approval.message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        turn = finished_turn(platform)
        assert turn is platform.sent[0] and "Hello from mock" in turn.text and turn.finals == 1
        assert refused == ["live", "final"], "one try in the turn, and one at the end"
        assert gateway.store.open_cards("fake") == []


async def test_an_old_card_that_does_not_show_the_line_stays_open_in_the_store(
    home: Path, project: Path, monkeypatch: pytest.MonkeyPatch
):
    """A card that still says "running" must be marked interrupted by the next start, as the
    card of a killed gateway is. The turn itself is not hurt by the failed line."""
    monkeypatch.setattr("pi_chat_gateway.runner.FINAL_RETRY_DELAY", 0.0)
    async with running_gateway(
        make_config(home, project), command=tool_agent_command(), agent_env=_write_call()
    ) as (gateway, platform):
        platform.track_posts = True
        original = platform.update_card
        refused: list[str] = []

        async def update(message_id, card, *, final=False):
            if card.blocks == (T("stream_moved"),):
                refused.append(message_id)
                raise RuntimeError("the platform said no")
            return await original(message_id, card, final=final)

        platform.update_card = update
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        approval = _approval(platform)
        await platform.wait_for(lambda: len(_lives(platform)) == 2, 30)
        await platform.wait_for(lambda: len(refused) == 2, 30)  # the line, tried twice
        await platform.tap(approval.message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        old, new = _lives(platform)
        assert not _pointer(old) and old.finals == 0, "it still shows the card that runs"
        assert gateway.store.open_cards("fake") == [(old.message_id, "turn")]
        assert "Hello from mock" in new.text and new.finals == 1


async def test_a_refusal_is_forgotten_at_the_start_of_the_next_turn(home: Path, project: Path):
    async with running_gateway(
        make_config(home, project), command=tool_agent_command(), agent_env=_write_call()
    ) as (gateway, platform):
        platform.track_posts = True
        original = platform.send_live_card
        asked: list[str] = []

        async def refuse_the_second(chat, card, *, reply_to=""):
            asked.append(card.title)
            if len(asked) == 2:
                raise RuntimeError("the platform said no")
            return await original(chat, card, reply_to=reply_to)

        platform.send_live_card = refuse_the_second
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        first = _approval(platform)
        await platform.wait_for(lambda: len(asked) == 2, 30)
        await platform.tap(first.message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        await platform.wait_for(lambda: not any(r.busy for r in gateway.runners.values()), 30)
        # A new session: the agent asks again in its first turn.
        await platform.say("/new")
        await platform.say("write the file again")
        await platform.wait_for(lambda: _approval(platform) is not first, 120)
        # The start of the turn card and the move below the request: two more asks.
        await platform.wait_for(lambda: len(asked) == 4, 30)
        await platform.tap(_approval(platform).message_id, T("btn_allow_once"))
        await platform.wait_for(lambda: len(_lives(platform)) == 3, 30)


async def test_a_closing_gateway_leaves_the_card_where_it_is(home: Path, project: Path):
    async with running_gateway(
        make_config(home, project), command=mock_agent_command(), agent_env=MOCK
    ) as (gateway, platform):
        platform.track_posts = True
        await platform.say("hello")
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        (runner,) = gateway.runners.values()
        runner.card_id = platform.sent[0].message_id  # as while a turn runs
        await platform.send_card(Chat("fake", "oc_dm", True), Card(title="a message below it"))
        assert runner._below_a_message(final=False) is True
        gateway.services.closing = True  # the next start marks the card; no new card now
        assert runner._below_a_message(final=False) is False
        gateway.services.closing = False


async def test_a_move_that_the_end_of_the_turn_interrupts_is_finished_first(
    home: Path, project: Path
):
    """The throttle cancels the update that runs when the turn ends. A move that is cancelled
    after the platform made the new card would leave that card "running" on the screen."""
    async with running_gateway(
        make_config(home, project), command=tool_agent_command(), agent_env=_write_call()
    ) as (gateway, platform):
        platform.track_posts = True
        original = platform.send_live_card
        gate = asyncio.Event()
        made: list[str] = []

        async def slow_second(chat, card, *, reply_to=""):
            live = await original(chat, card, reply_to=reply_to)  # the card is on the screen
            made.append(live.ref)
            if len(made) == 2:
                await gate.wait()  # and the answer is not back yet
            return live

        platform.send_live_card = slow_second
        await platform.say("write the file")
        await platform.wait_for(lambda: _approval(platform) is not None, 120)
        approval = _approval(platform)
        await platform.wait_for(lambda: len(made) == 2, 30)
        runner = next(iter(gateway.runners.values()))
        await platform.tap(approval.message_id, T("btn_allow_once"))
        # The turn ends while the move is on its way: the throttle was closed, and the final
        # update waits for the move.
        await platform.wait_for(lambda: runner.busy and runner.throttle is None, 120)
        gate.set()
        await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        await platform.wait_for(lambda: not runner.busy, 30)
        assert len(made) == 2, "the end of the turn did not move the card a second time"
        first, second = _lives(platform)
        assert [first.finals, second.finals] == [1, 1], "no card is left that says it runs"
        assert _pointer(first) and finished_turn(platform) is second
        assert platform.sent[-1] is second and "Hello from mock" in second.text
        assert gateway.store.open_cards("fake") == []


async def test_an_adapter_that_cannot_say_where_the_card_stands_does_not_stop_the_turn(
    home: Path, project: Path, caplog
):
    async with running_gateway(
        make_config(home, project), command=mock_agent_command(), agent_env=MOCK
    ) as (_, platform):

        def broken(ref: str) -> bool:
            raise RuntimeError("broken")

        platform.posted_after = broken
        with caplog.at_level(logging.WARNING):
            await platform.say("hello")
            await platform.wait_for(lambda: finished_turn(platform) is not None, 120)
        turn = finished_turn(platform)
        assert turn is platform.sent[0] and "Hello from mock" in turn.text
    assert any("where the turn card stands" in r.getMessage() for r in caplog.records)
