"""The WeCom adapter, with callback frames built by hand and a fake SDK client: no network.

What these tests cannot show: that a live tenant takes the stream and card bodies as the
docs describe them, that the button styles look right, and how the clients show Markdown.
They also cannot show where the WeCom client puts a message: the tests of the order check the
order of the calls of the fake client, and the stream id of each frame (a new id is a new
message). The fake client also cannot show what the real SDK does when a connection ends: that
is ``test_chat_wecom_server.py``, which runs the SDK against a fake server on this machine.
"""

from __future__ import annotations

import asyncio
import json
import logging
import os
from dataclasses import replace
from pathlib import Path

import pytest
from gateway_support import SECRET, T, make_config

pytest.importorskip("aibot")

from conftest import tool_agent_command
from pi_chat_gateway.config import PlatformConfig
from pi_chat_gateway.gateway import Gateway
from pi_chat_gateway.platforms import wecom
from pi_chat_gateway.platforms.base import ActionReply, Chat, ImageRef
from pi_chat_gateway.platforms.wecom import (
    LIVE_INTERVAL,
    REPLY_WINDOW,
    STREAM_SECONDS,
    SdkLogger,
    WeComAdapter,
    _Link,
    markdown_of,
    parse_card_event,
    parse_message,
    template_card,
)
from pi_chat_gateway.render.cards import Button, Card, help_card
from pi_chat_gateway.store import Owner, Store
from pi_chat_gateway.texts import Texts


def _frame(body: dict, req_id: str = "req1") -> dict:
    return {
        "cmd": "aibot_msg_callback",
        "headers": {"req_id": req_id},
        "body": {"msgid": "m1", "aibotid": "bot1", "from": {"userid": "zhang"}, **body},
    }


def test_a_direct_message_and_a_group_mention():
    dm = parse_message(
        _frame({"chattype": "single", "msgtype": "text", "text": {"content": "hi"}}),
        platform_id="w",
    )
    assert dm.chat == Chat("w", "zhang", True, "") and dm.text == "hi"
    assert (dm.tenant, dm.message_id, dm.sender_id) == ("bot1", "m1", "zhang")
    group = parse_message(
        _frame(
            {
                "chattype": "group",
                "chatid": "g1",
                "msgtype": "text",
                "text": {"content": "@zycode 跑一下测试"},
            }
        ),
        platform_id="w",
    )
    assert group.chat == Chat("w", "g1", False, "") and group.text == "跑一下测试"
    assert group.mentions_bot


def test_mixed_messages_voice_and_files():
    mixed = parse_message(
        _frame(
            {
                "chattype": "single",
                "msgtype": "mixed",
                "mixed": {
                    "msg_item": [
                        {"msgtype": "text", "text": {"content": "看图"}},
                        {"msgtype": "image", "image": {"url": "https://x/1", "aeskey": "k"}},
                    ]
                },
            }
        ),
        platform_id="w",
    )
    assert mixed.text == "看图"
    assert json.loads(mixed.images[0].key) == {"url": "https://x/1", "aeskey": "k"}
    voice = parse_message(
        _frame({"chattype": "single", "msgtype": "voice", "voice": {"content": "你好"}}),
        platform_id="w",
    )
    assert voice.text == "你好"
    file = parse_message(
        _frame({"chattype": "single", "msgtype": "file", "file": {"url": "u"}}), platform_id="w"
    )
    assert file.has_files


def test_a_button_tap():
    frame = {
        "cmd": "aibot_event_callback",
        "headers": {"req_id": "req9"},
        "body": {
            "msgid": "e1",
            "aibotid": "bot1",
            "chattype": "single",
            "from": {"userid": "zhang"},
            "event": {
                "eventtype": "template_card_event",
                "template_card_event": {"event_key": '{"a":"approve","r":"r1"}', "task_id": "zy1"},
            },
        },
    }
    action = parse_card_event(frame, platform_id="w")
    assert (action.actor_id, action.message_id, action.chat_id) == ("zhang", "zy1", "zhang")
    assert dict(action.value) == {"a": "approve", "r": "r1"}


def test_the_template_card_fits_the_platforms_limits():
    card = Card(
        title="zycode · 需要审批，一个很长很长很长很长很长很长的标题",
        blocks=("**bash**\n```bash\n" + "x" * 300 + "\n```",),
        buttons=(
            Button("允许一次", {"a": "approve", "o": "allow-once"}, "primary"),
            Button("拒绝", {"a": "approve", "o": "reject-once"}, "danger"),
        ),
    )
    body = template_card(card, "zy1")
    assert body["card_type"] == "button_interaction" and body["task_id"] == "zy1"
    assert len(body["main_title"]["title"]) <= 26 and len(body["sub_title_text"]) <= 112
    assert [b["style"] for b in body["button_list"]] == [1, 3]
    assert json.loads(body["button_list"][0]["key"]) == {"a": "approve", "o": "allow-once"}
    closed = template_card(Card(title="zycode · 审批：已允许"), "zy1")
    assert closed["main_title"]["title"] == "审批：已允许"
    assert [b["text"] for b in closed["button_list"]] == ["已处理"]


def test_markdown_keeps_the_end_of_a_long_answer():
    text = markdown_of(Card(title="t", blocks=("a" * 30_000 + "THE END",)))
    assert len(text.encode()) <= 20_000 and text.endswith("THE END")


# -- the adapter with a fake client -------------------------------------------------------------


class _Client:
    """A fake SDK client. As the SDK does, it signs in while it connects, and it emits the
    events that the SDK emits; ``outcome`` says how the attempt goes:

    - ``up``: the platform accepts the sign-in;
    - ``down``: no connection (an ``error`` for the cause, one more for "gave up": what the SDK
      does with ``max_reconnect_attempts=0``);
    - ``reset``: as ``down``, but the cause is a ``ConnectionResetError`` with no text, as when
      a proxy resets the connection (seen on the real platform, 2026-12-08);
    - ``refused``: the platform refuses the Secret (an ``error``; the socket stays open, as the
      real platform does: probed 2026-12-03);
    - ``silent``: the socket is open and nothing answers the sign-in.
    """

    def __init__(self, outcome: str = "up") -> None:
        self.calls: list[tuple] = []
        self.handlers: dict[str, object] = {}
        self.outcome = outcome
        self.is_connected = False

    def on(self, event, handler):
        self.handlers[event] = handler

    def emit(self, event, *args):
        """As ``pyee`` does it: an ``error`` event that nobody listens to raises."""
        handler = self.handlers.get(event)
        if handler is None:
            if event == "error":
                raise args[0]
            return
        handler(*args)

    async def connect(self):
        if self.outcome == "up":
            self.is_connected = True
            self.emit("authenticated")
        elif self.outcome == "refused":
            self.is_connected = True
            self.emit(
                "error",
                Exception("Authentication failed: invalid bot_id or secret (code: 853000)"),
            )
        elif self.outcome == "silent":
            self.is_connected = True
        elif self.outcome == "reset":
            self.emit("error", ConnectionResetError())
            self.emit("error", Exception("Max reconnect attempts exceeded"))
        else:
            self.emit("error", OSError("connection refused"))
            self.emit("error", Exception("Max reconnect attempts exceeded"))
        return self

    def disconnect(self):
        self.is_connected = False
        self.calls.append(("disconnect",))

    async def reply(self, frame, body, cmd=None):
        self.calls.append(("reply", frame["headers"]["req_id"], body))

    async def reply_stream(self, frame, stream_id, content, finish=False):
        self.calls.append(("stream", frame["headers"]["req_id"], stream_id, content, finish))

    async def update_template_card(self, frame, card, userids=None):
        self.calls.append(("update", frame["headers"]["req_id"], card))

    async def send_message(self, chatid, body):
        self.calls.append(("send", chatid, body))

    async def download_file(self, url, aes_key=None):
        self.calls.append(("download", url, aes_key))
        return b"\x89PNG\r\n\x1a\nxx", None


class _Clock:
    def __init__(self) -> None:
        self.now = 1000.0

    def __call__(self) -> float:
        return self.now


class _Factory:
    """What the adapter calls for each connection after the first: one fake client per call,
    with the outcomes in the order given (the last one stays)."""

    def __init__(self, *outcomes: str) -> None:
        self.outcomes = list(outcomes) or ["up"]
        self.clients: list[_Client] = []

    def __call__(self) -> _Client:
        outcome = self.outcomes.pop(0) if len(self.outcomes) > 1 else self.outcomes[0]
        self.clients.append(_Client(outcome))
        return self.clients[-1]


_started: list[WeComAdapter] = []


@pytest.fixture(autouse=True)
async def _stop_adapters():
    yield
    while _started:
        await _started.pop().stop()


@pytest.fixture(autouse=True)
def _fast_connection(monkeypatch):
    """Waits of a few milliseconds, so that a test of the connection takes no time."""
    for name, value in (
        ("RECONNECT_FIRST", 0.01),
        ("RECONNECT_MAX", 0.04),
        ("REFUSED_WAIT", 0.05),
        ("WATCH_SECONDS", 0.01),
        ("SIGN_IN_SECONDS", 0.2),
        ("START_SECONDS", 2.0),
    ):
        monkeypatch.setattr(wecom, name, value)


async def _until(condition, seconds: float = 3.0) -> None:
    loop = asyncio.get_running_loop()
    end = loop.time() + seconds
    while not condition():
        assert loop.time() < end, "timed out"
        await asyncio.sleep(0.005)


async def _adapter(sink=None, *, first="up", factory=None, sleeper=None):
    """A started adapter. *first* is the outcome of its first connection; *factory* makes the
    clients of the later ones (by default fake ones that come up, never the real SDK)."""
    client, clock = _Client(first), _Clock()
    adapter = WeComAdapter(
        PlatformConfig(id="w", type="wecom", domain=""),
        {"bot_id": "bot1", "secret": "s"},
        client=client,
        make_client=factory or _Factory("up"),
        clock=clock,
    )
    if sleeper is not None:
        adapter._sleep = sleeper
    _started.append(adapter)

    class Sink:
        def __init__(self) -> None:
            self.messages: list = []

        async def on_message(self, message):
            self.messages.append(message)

        async def on_action(self, action):
            return ActionReply(card=Card(title="zycode · 审批：已允许", blocks=("ok",)))

    sink = sink or Sink()
    await adapter.start(sink)
    return adapter, client, clock, sink


async def _say(client, text="hi", req_id="req1"):
    await client.handlers["message"](
        _frame({"chattype": "single", "msgtype": "text", "text": {"content": text}}, req_id)
    )


async def test_replies_go_to_the_last_message_of_the_chat_and_later_ones_are_sent():
    adapter, client, clock, sink = await _adapter()
    await _say(client)
    assert sink.messages[-1].text == "hi"
    dm = Chat("w", "zhang", True)
    await adapter.send_card(dm, Card(title="t", blocks=("b",)))
    assert client.calls[-1][:2] == ("reply", "req1")
    assert client.calls[-1][2]["msgtype"] == "markdown"
    clock.now += REPLY_WINDOW + 1  # too old to reply to: sent proactively
    await adapter.send_card(dm, Card(title="t", blocks=("b",)))
    assert client.calls[-1][:2] == ("send", "zhang")


async def test_another_bots_frames_are_ignored():
    _, client, _, sink = await _adapter()
    frame = _frame({"chattype": "single", "msgtype": "text", "text": {"content": "x"}})
    frame["body"]["aibotid"] = "bot2"
    await client.handlers["message"](frame)
    assert sink.messages == []


async def test_a_turn_streams_and_a_long_turn_goes_on_in_a_new_stream():
    adapter, client, clock, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(Chat("w", "zhang", True), Card(title="t", blocks=("…",)))
    assert live.interval == LIVE_INTERVAL
    first = client.calls[-1]
    assert first[0] == "stream" and first[1] == "req1" and first[4] is False
    await adapter.update_card(live.ref, Card(title="t", blocks=("hello",)))
    assert client.calls[-1][2] == first[2] and "hello" in client.calls[-1][3]
    clock.now += STREAM_SECONDS + 1
    await adapter.update_card(live.ref, Card(title="t", blocks=("hello world",)))
    closed, opened = client.calls[-2:]
    assert closed[2] == first[2] and closed[4] is True, "the old stream ends"
    assert opened[2] != first[2] and opened[4] is False
    await adapter.update_card(live.ref, Card(title="t", blocks=("done",)), final=True)
    assert client.calls[-1][4] is True and client.calls[-1][2] == opened[2]


async def test_an_approval_is_the_request_then_a_card_and_a_tap_changes_it_in_time():
    adapter, client, _, _ = await _adapter()
    await _say(client)
    card = Card(
        title="zycode · 需要审批",
        blocks=("**bash**\n```bash\nrm -rf build\n```",),
        buttons=(Button("允许一次", {"a": "approve", "r": "r1"}, "primary"),),
    )
    task_id = await adapter.send_card_to_user("zhang", card)
    text, buttons = client.calls[-2:]
    assert text[2]["msgtype"] == "markdown" and "rm -rf build" in text[2]["markdown"]["content"]
    assert buttons[2]["template_card"]["task_id"] == task_id
    await client.handlers["event.template_card_event"](
        {
            "headers": {"req_id": "ev1"},
            "body": {
                "msgid": "e1",
                "aibotid": "bot1",
                "chattype": "single",
                "from": {"userid": "zhang"},
                "event": {
                    "template_card_event": {
                        "event_key": json.dumps({"a": "approve", "r": "r1"}),
                        "task_id": task_id,
                    }
                },
            },
        }
    )
    name, req_id, updated = client.calls[-1]
    assert (name, req_id, updated["task_id"]) == ("update", "ev1", task_id)
    assert updated["main_title"]["title"] == "审批：已允许"
    before = len(client.calls)
    await adapter.update_card(task_id, Card(title="zycode · 审批：已允许"))
    assert len(client.calls) == before, "the tap changed the card already"


async def test_an_approval_closed_without_a_tap_gets_a_line():
    adapter, client, _, _ = await _adapter()
    await _say(client)
    card = Card(
        title="zycode · 需要审批", blocks=("x",), buttons=(Button("允许一次", {"a": "approve"}),)
    )
    task_id = await adapter.send_card(Chat("w", "zhang", True), card)
    await adapter.update_card(
        task_id, Card(title="zycode · 审批：已超时", blocks=("x", "**已超时，已拒绝**"))
    )
    name, _, body = client.calls[-1]
    assert name == "reply" and body["msgtype"] == "markdown"
    assert "已超时" in body["markdown"]["content"]


# -- the result is the last message of a turn ---------------------------------------------------
#
# A stream changes its own message in place. A message that the adapter sends after the stream
# began (an approval, a notice) stands below it. These tests say what the adapter then does: the
# order of the calls of the fake client is the order of the messages in the chat, and a stream id
# that shows up for the first time is a new message.

_ASK = Card(
    title="zycode · 需要审批",
    blocks=("**bash**\n```bash\nmake\n```",),
    buttons=(Button("允许一次", {"a": "approve", "r": "r1"}, "primary"),),
)
_DM = Chat("w", "zhang", True)


def _stream_ids(client: _Client) -> list[str]:
    """The ids of the streams, in the order of their first frame."""
    ids: list[str] = []
    for call in client.calls:
        if call[0] == "stream" and call[2] not in ids:
            ids.append(call[2])
    return ids


async def test_a_turn_card_goes_on_below_an_approval_and_the_old_one_points_down():
    adapter, client, _, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    first = client.calls[-1]
    await adapter.update_card(live.ref, Card(title="t", blocks=("step 1",)))
    assert client.calls[-1][2] == first[2], "no approval yet: the card changes in place"
    await adapter.send_card(_DM, _ASK)  # a message and a card, both below the stream
    await adapter.update_card(live.ref, Card(title="t", blocks=("step 2",)))
    opened, pointer = client.calls[-2:]
    assert opened[0] == "stream" and opened[2] != first[2] and opened[4] is False
    assert "step 2" in opened[3], "the new message has the whole card, not a part of it"
    assert pointer[:3] == ("stream", "req1", first[2]) and pointer[4] is True
    assert pointer[3] == f"> {T('stream_moved')}" and "step" not in pointer[3]
    await adapter.update_card(live.ref, Card(title="t", blocks=("step 3",)))
    assert client.calls[-1][2] == opened[2], "below the approval it changes in place again"
    await adapter.update_card(live.ref, Card(title="t", blocks=("the result",)), final=True)
    last = client.calls[-1]
    assert last[2] == opened[2] and last[4] is True and "the result" in last[3]
    assert _stream_ids(client) == [first[2], opened[2]], "two messages in all"
    approval_at = next(
        i for i, c in enumerate(client.calls) if c[0] == "reply" and "template_card" in c[2]
    )
    assert client.calls.index(opened) > approval_at, "the message with the result is the last"


async def test_every_message_of_the_adapter_moves_the_turn_card_down():
    """A notice, an approval, the line of a closed approval, a message that goes to the DM."""
    adapter, client, _, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))

    async def update(text: str) -> str:
        await adapter.update_card(live.ref, Card(title="t", blocks=(text,)))
        return next(c for c in reversed(client.calls) if c[0] == "stream" and c[4] is False)[2]

    ids = [_stream_ids(client)[0]]
    task_id = ""

    async def notice() -> None:
        await adapter.send_card(_DM, Card(title="zycode · 通知", blocks=("queued",)))

    async def approval() -> None:
        nonlocal task_id
        task_id = await adapter.send_card(_DM, _ASK)

    async def closed_line() -> None:
        await adapter.update_card(
            task_id, Card(title="zycode · 审批：已超时", blocks=("x", "**已超时，已拒绝**"))
        )

    async def to_the_owner() -> None:
        await adapter.send_card_to_user("zhang", _ASK)

    for index, post in enumerate((notice, approval, closed_line, to_the_owner)):
        await post()
        ids.append(await update(f"step {index}"))
        assert ids[-1] != ids[-2], f"{post.__name__}: the turn card stays above it"
        assert await update("again") == ids[-1], f"{post.__name__}: it moves once, not twice"
    assert len(set(ids)) == len(ids)


async def test_the_runner_is_told_to_leave_the_move_to_the_adapter():
    """Feishu and Slack let the runner post the card again below a message; a stream is tied to
    a callback, so this adapter does it itself. If it said ``True``, a turn would move twice."""
    adapter, client, _, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    await adapter.send_card(_DM, _ASK)
    assert adapter.posted_after(live.ref) is False
    assert adapter.posted_after("unknown") is False


async def test_a_message_in_another_chat_does_not_move_the_turn_card():
    adapter, client, _, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    first = client.calls[-1]
    await adapter.send_card(Chat("w", "someone-else", True), _ASK)
    await adapter.update_card(live.ref, Card(title="t", blocks=("step",)))
    assert client.calls[-1][2] == first[2]
    assert _stream_ids(client) == [first[2]]


async def test_two_live_cards_in_one_chat_do_not_move_each_other_for_ever():
    """A turn and a ``/btw`` both stream in the chat. After an approval each goes below it once.
    A stream that opens or moves is no message that buries the other."""
    adapter, client, _, _ = await _adapter()
    await _say(client)
    turn = await adapter.send_live_card(_DM, Card(title="turn", blocks=("start",)))
    side = await adapter.send_live_card(_DM, Card(title="btw", blocks=("start",)))
    assert len(_stream_ids(client)) == 2
    await adapter.send_card(_DM, _ASK)
    for round_ in range(4):
        await adapter.update_card(turn.ref, Card(title="turn", blocks=(f"turn {round_}",)))
        await adapter.update_card(side.ref, Card(title="btw", blocks=(f"btw {round_}",)))
    assert len(_stream_ids(client)) == 4, "each moved once: two new messages, no more"
    await adapter.update_card(turn.ref, Card(title="turn", blocks=("end",)), final=True)
    await adapter.update_card(side.ref, Card(title="btw", blocks=("end",)), final=True)
    assert len(_stream_ids(client)) == 4


async def test_the_moved_card_replies_to_the_newest_callback_and_the_old_one_to_its_own():
    """The client sends the replies to one callback in order. The approval answers the newest
    callback of the chat, so the new message must too, or it could come before the approval."""
    adapter, client, _, _ = await _adapter()
    await _say(client, "start", "req1")
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    await _say(client, "more", "req2")
    await adapter.send_card(_DM, _ASK)
    assert [c[1] for c in client.calls[-2:]] == ["req2", "req2"]
    await adapter.update_card(live.ref, Card(title="t", blocks=("step",)))
    opened, pointer = client.calls[-2:]
    assert opened[1] == "req2", "the new message answers the newest callback"
    assert pointer[1] == "req1", "the old message belongs to the callback that began it"
    await adapter.update_card(live.ref, Card(title="t", blocks=("end",)), final=True)
    assert client.calls[-1][1] == "req2"


async def test_the_pointer_has_the_language_of_the_gateway():
    class English:
        t = Texts("en")

        async def on_message(self, message): ...

        async def on_action(self, action):
            return ActionReply()

    adapter, client, _, _ = await _adapter(English())
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    await adapter.send_card(_DM, _ASK)
    await adapter.update_card(live.ref, Card(title="t", blocks=("step",)))
    assert client.calls[-1][3] == f"> {Texts('en')('stream_moved')}"
    assert Texts("en")("stream_moved") != Texts("zh")("stream_moved")


async def test_the_turn_goes_on_when_the_old_message_cannot_be_changed():
    adapter, client, _, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    first = client.calls[-1]
    record = client.reply_stream

    async def refuse_the_old_one(frame, stream_id, content, finish=False):
        if stream_id == first[2] and finish:
            raise TimeoutError("ack timeout")  # what the SDK raises when the platform is silent
        await record(frame, stream_id, content, finish)

    client.reply_stream = refuse_the_old_one
    await adapter.send_card(_DM, _ASK)
    await adapter.update_card(live.ref, Card(title="t", blocks=("step",)))  # raises nothing
    assert client.calls[-1][2] != first[2] and "step" in client.calls[-1][3]
    await adapter.update_card(live.ref, Card(title="t", blocks=("the result",)), final=True)
    assert client.calls[-1][2] == _stream_ids(client)[-1] != first[2]
    assert client.calls[-1][4] is True


async def test_when_no_new_message_can_be_opened_the_answer_shows_in_the_old_one(caplog):
    """The platform may refuse a second stream for one callback (the SDK raises an error for
    an ack that says so). Then the turn must go on as before the change: the answer shows in the
    old message, above the approvals, and not nowhere."""
    adapter, client, _, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    first = client.calls[-1]
    record = client.reply_stream
    refused: list[str] = []

    async def refuse_new_ones(frame, stream_id, content, finish=False):
        if stream_id != first[2]:
            refused.append(stream_id)
            raise RuntimeError("Reply ack error: errcode=40008, errmsg=invalid")
        await record(frame, stream_id, content, finish)

    client.reply_stream = refuse_new_ones
    await adapter.send_card(_DM, _ASK)
    with caplog.at_level(logging.WARNING):
        await adapter.update_card(live.ref, Card(title="t", blocks=("step",)))  # raises nothing
    assert "stays where it is" in caplog.text
    assert client.calls[-1][2] == first[2] and "step" in client.calls[-1][3]
    assert len(refused) == 1
    await adapter.update_card(live.ref, Card(title="t", blocks=("more",)))
    assert len(refused) == 1, "no new try with each update"
    assert client.calls[-1][2] == first[2] and "more" in client.calls[-1][3]
    await adapter.update_card(live.ref, Card(title="t", blocks=("the result",)), final=True)
    assert len(refused) == 2, "the last update tries once more"
    last = client.calls[-1]
    assert last[2] == first[2] and last[4] is True and "the result" in last[3]
    assert _stream_ids(client) == [first[2]]


async def test_a_move_that_failed_once_is_tried_again_by_the_last_update():
    adapter, client, _, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    first = client.calls[-1]
    record = client.reply_stream
    refused: list[str] = []

    async def refuse_once(frame, stream_id, content, finish=False):
        if stream_id != first[2] and not refused:
            refused.append(stream_id)
            raise TimeoutError("ack timeout")
        await record(frame, stream_id, content, finish)

    client.reply_stream = refuse_once
    await adapter.send_card(_DM, _ASK)
    await adapter.update_card(live.ref, Card(title="t", blocks=("step",)))
    assert client.calls[-1][2] == first[2], "the card stays where it is for now"
    await adapter.update_card(live.ref, Card(title="t", blocks=("the result",)), final=True)
    opened, pointer = client.calls[-2:]
    assert opened[2] not in (first[2], refused[0]) and opened[4] is True
    assert "the result" in opened[3], "the answer is in a message below the approval"
    assert pointer[2] == first[2] and pointer[4] is True


async def test_a_move_that_failed_is_tried_again_after_the_next_message():
    adapter, client, _, _ = await _adapter()
    await _say(client)
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    first = client.calls[-1]
    record = client.reply_stream
    refused: list[str] = []

    async def refuse_once(frame, stream_id, content, finish=False):
        if stream_id != first[2] and not refused:
            refused.append(stream_id)
            raise TimeoutError("ack timeout")
        await record(frame, stream_id, content, finish)

    client.reply_stream = refuse_once
    await adapter.send_card(_DM, _ASK)
    await adapter.update_card(live.ref, Card(title="t", blocks=("step",)))
    assert client.calls[-1][2] == first[2]
    await adapter.send_card(_DM, Card(title="zycode · 通知", blocks=("queued",)))
    await adapter.update_card(live.ref, Card(title="t", blocks=("step 2",)))
    opened, pointer = client.calls[-2:]
    assert opened[2] not in (first[2], refused[0]) and opened[4] is False
    assert pointer[2] == first[2]
    await adapter.update_card(live.ref, Card(title="t", blocks=("the result",)), final=True)
    assert client.calls[-1][2] == opened[2] and client.calls[-1][4] is True


async def test_a_turn_with_no_callback_to_reply_to_still_ends_below_the_approval():
    """No stream (nothing to reply to): a card now and a card at the end, so the end is below."""
    adapter, client, _, _ = await _adapter()
    live = await adapter.send_live_card(_DM, Card(title="t", blocks=("start",)))
    await adapter.send_card(_DM, _ASK)
    await adapter.update_card(live.ref, Card(title="t", blocks=("step",)))
    await adapter.update_card(live.ref, Card(title="t", blocks=("the result",)), final=True)
    assert [c[0] for c in client.calls] == ["send"] * 4
    assert "the result" in client.calls[-1][2]["markdown"]["content"]


async def test_in_a_real_turn_with_an_approval_the_result_is_the_last_message(
    home: Path, project: Path
):
    """The gateway, a real agent that asks to write a file, and this adapter with a fake client.

    The agent asks while the turn card is on the screen. The tap allows it, and the agent
    answers. The message with the answer must be below the approval, and the message that
    began the turn must say that the turn went on below.
    """
    call = {"name": "write", "arguments": {"path": "out.txt", "content": "from the chat"}}
    credentials = {"bot_id": "bot1", "secret": SECRET}
    config = replace(
        make_config(home, project),
        platforms=(PlatformConfig(id="w", type="wecom", domain=""),),
        agent_env={"PI_TEST_TOOL_CALL": json.dumps(call), "PI_TEST_PERMISSION": "ask"},
    )
    client = _Client("up")
    adapter = WeComAdapter(
        config.platforms[0], credentials, client=client, make_client=_Factory("up")
    )
    store = Store(home)
    store.set_owner(Owner("w", "zhang", "bot1", "zhang", 0.0))
    gateway = Gateway(
        config,
        {"w": credentials},
        [adapter],
        store=store,
        base_env=dict(os.environ),
        agent_command=tool_agent_command(),
    )
    await gateway.start()
    try:
        await _say(client, "write the file")

        def cards():
            return [c for c in client.calls if c[0] == "reply" and "template_card" in c[2]]

        await _until(cards, 120)
        ask = cards()[0]
        asked_at = client.calls.index(ask)
        card = ask[2]["template_card"]
        key = next(b["key"] for b in card["button_list"] if b["text"] == T("btn_allow_once"))
        await client.handlers["event.template_card_event"](
            {
                "headers": {"req_id": "ev1"},
                "body": {
                    "msgid": "e1",
                    "aibotid": "bot1",
                    "chattype": "single",
                    "from": {"userid": "zhang"},
                    "event": {
                        "template_card_event": {"event_key": key, "task_id": card["task_id"]}
                    },
                },
            }
        )

        def answered():
            return [
                c for c in client.calls if c[0] == "stream" and c[4] and "Hello from mock" in c[3]
            ]

        await _until(answered, 120)
    finally:
        await gateway.close()
    assert (project / "out.txt").read_text(encoding="utf-8") == "from the chat"
    answer = answered()[0]
    ids = _stream_ids(client)
    began = next(c for c in client.calls if c[0] == "stream")
    assert client.calls.index(began) < asked_at, "the turn card was on the screen when it asked"
    first_frame = client.calls.index(
        next(c for c in client.calls if c[0] == "stream" and c[2] == answer[2])
    )
    assert first_frame > asked_at, "the message with the answer is below the approval"
    assert answer[2] != began[2]
    pointers = [c for c in client.calls if c[0] == "stream" and c[3] == f"> {T('stream_moved')}"]
    assert [(c[2], c[4]) for c in pointers] == [(began[2], True)]
    assert ids == [began[2], answer[2]], "two messages for the turn, no more"


async def test_no_reactions_and_images_are_decrypted_by_the_sdk():
    adapter, client, _, _ = await _adapter()
    with pytest.raises(NotImplementedError):
        await adapter.react("m1", "queued")
    _, mime = await adapter.download_image(
        ImageRef("m1", json.dumps({"url": "https://x/1", "aeskey": "k"}))
    )
    assert mime == "image/png" and client.calls[-1] == ("download", "https://x/1", "k")
    assert not adapter.capabilities.threads and not adapter.capabilities.reactions


def test_the_sdk_prints_nothing_and_keeps_frames_out_of_the_log(capsys, caplog):
    """The SDK's own logger prints every frame to stderr (review of PR 158, finding 5)."""
    import logging

    adapter = WeComAdapter(PlatformConfig(id="w", type="wecom"), {"bot_id": "b", "secret": "s"})
    client = adapter._make_client()
    with caplog.at_level(logging.DEBUG, logger="aibot"):
        client._logger.debug("Received push message: %s", '{"aeskey": "SECRETAESKEY=="}')
        client._logger.info("Authenticated")
    assert capsys.readouterr().err == ""
    assert "SECRETAESKEY" not in caplog.text and "Authenticated" in caplog.text


async def test_a_takeover_by_another_connection_is_not_fought():
    factory = _Factory("up")
    adapter, client, _, sink = await _adapter(factory=factory)
    await client.handlers["event.disconnected_event"]({"body": {}})
    assert client.calls[-1] == ("disconnect",)
    await _say(client, "after")
    assert sink.messages == [], "this gateway gave way"
    await asyncio.sleep(0.1)  # time for many attempts, if the adapter made any
    assert factory.clients == [] and not adapter.connected, "and it does not connect again"


# -- the connection -----------------------------------------------------------------------------
#
# What the SDK does (1.0.2, on Windows, 2026-12-03): after an abrupt end it reports the end with
# the events ``disconnected`` and ``error``; after a normal close (code 1000 or 1001) it reports
# nothing and stays down; an ``error`` event that nobody listens to raises in its receive loop,
# and ends that loop. The adapter keeps the connection itself; these tests use the fake client.


def _close_quietly(client: _Client) -> None:
    client.is_connected = False  # a normal close: no event


def _drop_abruptly(client: _Client) -> None:
    client.is_connected = False
    client.emit("disconnected", "code: 1006")
    client.emit("error", Exception("Max reconnect attempts exceeded"))


def _waits() -> tuple[list[float], object]:
    """The waits that the adapter asks for between attempts, and a ``_sleep`` that takes none."""
    asked: list[float] = []

    async def sleeper(seconds: float) -> None:
        asked.append(seconds)
        await asyncio.sleep(0)

    return asked, sleeper


async def test_every_sdk_event_has_a_listener():
    _, client, _, _ = await _adapter()
    assert {
        "message",
        "event.template_card_event",
        "event.disconnected_event",
        "authenticated",
        "disconnected",
        "error",
    } <= set(client.handlers)


async def test_a_late_take_over_word_from_a_closed_connection_is_not_a_take_over():
    """The platform tells the older connection of a bot when a newer one signs in. If that older
    one is ours, which we closed, the word is no reason to stop."""
    factory = _Factory("up")
    adapter, first, _, sink = await _adapter(factory=factory)
    _close_quietly(first)
    await _until(lambda: factory.clients and adapter.connected)
    await first.handlers["event.disconnected_event"]({"body": {}})
    assert adapter._running and adapter.connected
    await _say(factory.clients[0], "still here")
    assert sink.messages[-1].text == "still here"


async def test_a_frame_that_cannot_be_handled_is_logged_and_raises_nothing(caplog):
    """An exception out of a handler would be an ``error`` event of the SDK client, and the
    adapter takes an ``error`` event for the end of the connection."""
    _, client, _, sink = await _adapter()
    odd = _frame({"chattype": "single", "msgtype": "text", "text": {"content": "x"}, "from": "?"})
    with caplog.at_level(logging.ERROR, logger=wecom.logger.name):
        await client.handlers["message"](odd)
        await client.handlers["event.template_card_event"]({"body": {"event": "?"}})
    assert caplog.text.count("handling a frame failed") == 2 and sink.messages == []
    await _say(client, "after")  # and the next frame is handled
    assert sink.messages[-1].text == "after"


async def test_start_returns_as_soon_as_the_platform_accepts_the_sign_in(caplog):
    with caplog.at_level(logging.INFO, logger=wecom.logger.name):
        adapter, _, _, _ = await _adapter()  # ``start`` waits for START_SECONDS, if it must
    assert adapter.connected
    assert "not connected to WeCom yet" not in caplog.text


def test_an_error_event_does_not_raise_in_the_real_sdk():
    """``pyee`` raises an ``error`` event that nobody listens to, inside the SDK's receive loop."""
    adapter = WeComAdapter(PlatformConfig(id="w", type="wecom"), {"bot_id": "b", "secret": "s"})
    client = adapter._make_client()
    with pytest.raises(Exception, match="boom"):
        client.emit("error", Exception("boom"))
    adapter._wire(client, _Link(client=client))
    client.emit("error", Exception("boom"))
    client.emit("error", Exception("Authentication failed: invalid bot_id (code: 853000)"))


async def test_a_normal_close_is_followed_by_a_new_connection(caplog):
    factory = _Factory("up")
    with caplog.at_level(logging.INFO, logger=wecom.logger.name):
        adapter, first, _, sink = await _adapter(factory=factory)
        assert adapter.connected
        _close_quietly(first)
        await _until(lambda: factory.clients and adapter.connected)
    second = factory.clients[0]
    assert first.calls[-1] == ("disconnect",), "the client that went down is closed"
    await _say(second, "after")
    assert sink.messages[-1].text == "after"
    await adapter.send_card(Chat("w", "zhang", True), Card(title="t", blocks=("b",)))
    assert second.calls[-1][0] == "reply", "the reply goes through the new client"
    assert not [call for call in first.calls if call[0] == "reply"]
    assert "connected to WeCom again" in caplog.text and "connecting again" in caplog.text


async def test_an_abrupt_loss_is_followed_by_a_new_connection():
    factory = _Factory("up")
    adapter, first, _, _ = await _adapter(factory=factory)
    _drop_abruptly(first)  # the events of the SDK; the SDK itself does not reconnect
    await _until(lambda: factory.clients and adapter.connected)
    assert first.calls[-1] == ("disconnect",)
    assert len(factory.clients) == 1, "one new connection, not one for each event"


async def test_failed_attempts_are_repeated_and_the_wait_doubles_up_to_a_limit():
    asked, sleeper = _waits()
    factory = _Factory("down", "down", "down", "down", "up")
    adapter, _, _, _ = await _adapter(first="down", factory=factory, sleeper=sleeper)
    await _until(lambda: adapter.connected)
    first, limit = wecom.RECONNECT_FIRST, wecom.RECONNECT_MAX
    assert asked == [first, first * 2, first * 4, limit, limit] and first * 4 == limit
    assert len(factory.clients) == 5
    assert all(client.calls[-1] == ("disconnect",) for client in factory.clients[:-1])


def test_the_wait_doubles_to_the_limit_and_stays_there(monkeypatch):
    monkeypatch.setattr(wecom, "RECONNECT_MAX", 30.0)  # the real values
    wait, seen = 1.0, []
    for _ in range(8):
        seen.append(wait)
        wait = wecom._next_wait(wait)
    assert seen == [1.0, 2.0, 4.0, 8.0, 16.0, 30.0, 30.0, 30.0]


async def test_the_wait_starts_again_after_a_connection_that_held():
    asked, sleeper = _waits()
    factory = _Factory("up", "up")
    adapter, first, clock, _ = await _adapter(factory=factory, sleeper=sleeper)
    _close_quietly(first)  # lost at once: the next wait is the first, the one after it doubles
    await _until(lambda: len(factory.clients) == 1 and adapter.connected)
    clock.now += wecom.RECONNECT_STABLE  # the second connection holds for a long time
    _close_quietly(factory.clients[0])
    await _until(lambda: len(factory.clients) == 2 and adapter.connected)
    assert asked == [wecom.RECONNECT_FIRST, wecom.RECONNECT_FIRST]


async def test_a_refused_secret_is_an_error_with_a_hint_and_a_long_wait(caplog):
    asked, sleeper = _waits()
    with caplog.at_level(logging.INFO, logger=wecom.logger.name):
        adapter, refused, _, _ = await _adapter(first="refused", sleeper=sleeper)
        await _until(lambda: adapter.connected)  # the next attempt: as if it had been transient
    errors = [r.getMessage() for r in caplog.records if r.levelno == logging.ERROR]
    assert len(errors) == 1 and "853000" in errors[0] and "zycode-chat setup" in errors[0]
    assert asked[0] >= wecom.REFUSED_WAIT, "a wrong Secret is not tried again at once"
    assert refused.calls[-1] == ("disconnect",), "the socket that stayed open is closed"


async def test_no_answer_to_the_sign_in_ends_the_attempt(caplog):
    with caplog.at_level(logging.INFO, logger=wecom.logger.name):
        adapter, silent, _, _ = await _adapter(first="silent")
        await _until(lambda: adapter.connected)
    assert silent.calls[-1] == ("disconnect",)
    assert "no answer to the sign-in" in caplog.text


async def test_start_returns_when_the_first_attempt_fails_and_the_adapter_goes_on():
    factory = _Factory("up")
    adapter, down, _, _ = await _adapter(first="down", factory=factory)
    await _until(lambda: factory.clients and adapter.connected)
    assert down.calls[-1] == ("disconnect",)


async def test_start_does_not_wait_for_ever(monkeypatch, caplog):
    monkeypatch.setattr(wecom, "SIGN_IN_SECONDS", 5.0)
    monkeypatch.setattr(wecom, "START_SECONDS", 0.05)
    with caplog.at_level(logging.INFO, logger=wecom.logger.name):
        adapter, _, _, _ = await _adapter(first="silent")
    assert not adapter.connected and "not connected to WeCom yet" in caplog.text


async def test_stop_closes_the_connection_and_ends_the_attempts():
    factory = _Factory("up")
    adapter, client, _, _ = await _adapter(factory=factory)
    await adapter.stop()
    assert client.calls[-1] == ("disconnect",) and not adapter.connected
    await adapter.stop()  # twice is fine
    await asyncio.sleep(0.1)
    assert factory.clients == [] and adapter._supervisor is None


async def test_the_end_of_the_sdks_own_reconnect_is_no_error_in_the_log(caplog):
    log = SdkLogger()
    with caplog.at_level(logging.DEBUG, logger="aibot"):
        log.error("Max reconnect attempts reached (0), giving up")
        log.error("Failed to create WebSocket connection: boom")
    levels = {record.getMessage(): record.levelno for record in caplog.records}
    assert levels["Max reconnect attempts reached (0), giving up"] == logging.DEBUG
    assert levels["Failed to create WebSocket connection: boom"] == logging.ERROR


# -- a proxy that resets the connection (the real platform, through a proxy, 2026-12-08) ----------
# Each failed attempt gave an ``error`` event with a ``ConnectionResetError`` that had no text, and
# an asyncio ERROR with a traceback: ``websockets`` 15.0.1 calls ``connection_lost`` before
# ``connection_made`` and finds no ``recv_messages`` (python-websockets issue 1629).

_KNOWN_ERROR = "'ClientConnection' object has no attribute 'recv_messages'"
_KNOWN_MESSAGE = "Exception in callback Connection.connection_lost(ConnectionResetError())"


def _loop_context(error: BaseException | None = None, message: str = _KNOWN_MESSAGE) -> dict:
    """What the loop gives its exception handler for a callback that raised."""
    return {"message": message, "exception": error or AttributeError(_KNOWN_ERROR)}


async def test_a_failed_attempt_names_the_error_when_the_sdk_gives_no_text(caplog):
    factory = _Factory("up")
    with caplog.at_level(logging.INFO, logger=wecom.logger.name):
        adapter, _, _, _ = await _adapter(first="reset", factory=factory)
        await _until(lambda: adapter.connected)
    assert "connection is down (ConnectionResetError)" in caplog.text
    assert "no answer" not in caplog.text


def test_an_error_with_no_text_is_named_by_its_type_and_one_with_text_is_not_changed():
    for error, text in (
        (ConnectionResetError(), "ConnectionResetError"),
        (TimeoutError(), "TimeoutError"),
        (OSError("connection refused"), "connection refused"),
        ("", ""),  # the SDK has no error to give: there is nothing to name
    ):
        link = _Link()
        link.fail(error)
        assert link.ended and link.error == text
    link = _Link()
    link.fail(ConnectionResetError())
    link.fail(Exception("Max reconnect attempts exceeded"))  # only says that the SDK gave up
    assert link.error == "ConnectionResetError"


async def test_the_known_websockets_callback_error_is_one_debug_line(caplog):
    await _adapter()
    with caplog.at_level(logging.DEBUG):
        asyncio.get_running_loop().call_exception_handler(_loop_context())
    mentions = [r for r in caplog.records if "recv_messages" in r.getMessage()]
    assert len(mentions) == 1
    assert mentions[0].levelno == logging.DEBUG and not mentions[0].exc_info


async def test_any_other_callback_error_goes_to_the_handler_that_was_there():
    loop = asyncio.get_running_loop()
    seen: list[dict] = []
    before = loop.get_exception_handler()
    loop.set_exception_handler(lambda _loop, context: seen.append(context))
    try:
        await _adapter()
        other_error = _loop_context(AttributeError("'X' object has no attribute 'other'"))
        other_callback = _loop_context(message="Exception in callback something_else()")
        loop.call_exception_handler(other_error)
        loop.call_exception_handler(other_callback)
        assert seen == [other_error, other_callback]
    finally:
        loop.set_exception_handler(before)


async def test_with_no_other_handler_a_callback_error_is_logged_as_it_was(caplog):
    await _adapter()
    other = _loop_context(
        AttributeError("'X' object has no attribute 'other'"), "A callback failed"
    )
    with caplog.at_level(logging.ERROR, logger="asyncio"):
        asyncio.get_running_loop().call_exception_handler(other)
    assert "A callback failed" in caplog.text


async def test_the_loop_handler_is_put_back_when_the_adapter_stops():
    loop = asyncio.get_running_loop()
    before = loop.get_exception_handler()
    adapter, _, _, _ = await _adapter()
    assert loop.get_exception_handler() == adapter._on_loop_error
    await adapter.stop()
    assert loop.get_exception_handler() == before
    await adapter.stop()  # twice is fine
    assert loop.get_exception_handler() == before


async def test_a_loop_handler_set_after_ours_stays_when_the_adapter_stops():
    def later(_loop, _context):
        return None

    loop = asyncio.get_running_loop()
    adapter, _, _, _ = await _adapter()
    loop.set_exception_handler(later)
    await adapter.stop()
    assert loop.get_exception_handler() is later


async def test_the_matcher_fits_the_real_error_of_websockets():
    """The text of the error is the one of ``websockets``. If this test fails, the text changed:
    look at ``_websockets_noise`` again. If ``websockets`` raises nothing here any more, the
    handler is no longer needed."""
    pytest.importorskip("websockets.asyncio.client")
    from websockets.asyncio.client import ClientConnection
    from websockets.client import ClientProtocol
    from websockets.uri import parse_uri

    connection = ClientConnection(ClientProtocol(parse_uri("ws://localhost/")))
    try:
        connection.connection_lost(ConnectionResetError())  # before ``connection_made``
    except AttributeError as error:
        assert wecom._websockets_noise(_loop_context(error))
    else:
        pytest.skip("websockets raises nothing here any more")


# -- the /help card ----------------------------------------------------------------------------
#
# What these tests cannot show: how the WeCom clients draw this card, and whether its buttons
# stay tappable after one tap (the platform's docs do not say).


def _tap_frame(key: str, task_id: str = "zy1", req_id: str = "req9") -> dict:
    return {
        "cmd": "aibot_event_callback",
        "headers": {"req_id": req_id},
        "body": {
            "msgid": f"e-{req_id}",
            "aibotid": "bot1",
            "chattype": "single",
            "from": {"userid": "zhang"},
            "event": {
                "eventtype": "template_card_event",
                "template_card_event": {"event_key": key, "task_id": task_id},
            },
        },
    }


@pytest.mark.parametrize("language", ["zh", "en"])
def test_the_help_card_fits_a_template_card_and_each_button_comes_back(language: str):
    # A long list of the agent's commands: it must not push a button off the card.
    agent_commands = [f"skill:{'a-long-name-' * 4}{i}" for i in range(80)]
    card = help_card(
        Texts(language), chat_id="zhang", thread_key="", is_dm=True, agent_commands=agent_commands
    )
    body = template_card(card, "zy1")
    buttons = body["button_list"]
    assert len(buttons) == len(card.buttons) == 6, "no button is cut"
    assert all(0 < len(b["text"]) <= 10 and len(b["key"].encode()) <= 1024 for b in buttons)
    assert len({b["key"] for b in buttons}) == len(buttons), "each button has its own key"
    assert 0 < len(body["main_title"]["title"]) <= 26 and len(body["sub_title_text"]) <= 112
    assert len(markdown_of(card).encode()) <= 20_000
    for button, expected in zip(buttons, card.buttons, strict=True):
        action = parse_card_event(_tap_frame(button["key"]), platform_id="w")
        assert dict(action.value) == expected.value
        assert (action.chat_id, action.value["a"]) == ("zhang", "cmd")


async def test_a_tap_on_the_help_card_runs_the_command_and_the_card_stays(caplog):
    seen: list = []

    class Sink:
        async def on_message(self, message):
            seen.append(message)

        async def on_action(self, action):
            seen.append(action)
            return ActionReply(toast="sent", level="success")

    adapter, client, _, _ = await _adapter(Sink())
    await _say(client)
    card = help_card(Texts("en"), chat_id="zhang", thread_key="", is_dm=True)
    task_id = await adapter.send_card(Chat("w", "zhang", True), card)
    text, buttons = client.calls[-2:]
    assert text[2]["msgtype"] == "markdown" and "/status" in text[2]["markdown"]["content"]
    body = buttons[2]["template_card"]
    assert body["task_id"] == task_id and len(body["button_list"]) == 6
    with caplog.at_level(logging.WARNING):
        await client.handlers["event.template_card_event"](
            _tap_frame(body["button_list"][2]["key"], task_id)
        )
    assert dict(seen[-1].value) == card.buttons[2].value
    assert [c[0] for c in client.calls if c[0] == "update"] == [], "a command is not a decision"
    assert caplog.records == [], "and nothing went wrong in the adapter"


async def test_an_image_over_the_limit_is_refused_after_the_sdk_read_it():
    """Review of PR 158, item 36: the SDK has no limit; the size is checked after."""
    from pi_chat_gateway.platforms.base import ImageTooLarge

    adapter, _, _, _ = await _adapter()
    key = ImageRef("m1", json.dumps({"url": "https://x/1", "aeskey": "k"}))
    data, _ = await adapter.download_image(key)
    with pytest.raises(ImageTooLarge):
        await adapter.download_image(key, max_bytes=len(data) - 1)
