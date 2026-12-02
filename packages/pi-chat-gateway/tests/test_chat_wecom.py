"""The WeCom adapter, with callback frames built by hand and a fake SDK client: no network.

What these tests cannot show: that a live tenant takes the stream and card bodies as the
docs describe them, that the button styles look right, and how the clients show Markdown.
"""

from __future__ import annotations

import json

import pytest

pytest.importorskip("aibot")

from pi_chat_gateway.config import PlatformConfig
from pi_chat_gateway.platforms.base import ActionReply, Chat, ImageRef
from pi_chat_gateway.platforms.wecom import (
    LIVE_INTERVAL,
    REPLY_WINDOW,
    STREAM_SECONDS,
    WeComAdapter,
    markdown_of,
    parse_card_event,
    parse_message,
    template_card,
)
from pi_chat_gateway.render.cards import Button, Card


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
    def __init__(self) -> None:
        self.calls: list[tuple] = []
        self.handlers: dict[str, object] = {}

    def on(self, event, handler):
        self.handlers[event] = handler

    async def connect(self):
        return self

    def disconnect(self):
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


async def _adapter(sink=None):
    client, clock = _Client(), _Clock()
    adapter = WeComAdapter(
        PlatformConfig(id="w", type="wecom", domain=""),
        {"bot_id": "bot1", "secret": "s"},
        client=client,
        clock=clock,
    )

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
    _, client, _, sink = await _adapter()
    await client.handlers["event.disconnected_event"]({"body": {}})
    assert client.calls[-1] == ("disconnect",)
    await _say(client, "after")
    assert sink.messages == [], "this gateway gave way"
