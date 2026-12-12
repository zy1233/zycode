"""The Feishu adapter, with event payloads built by hand and a fake SDK client: no network.

What these tests cannot show: that a live tenant accepts the cards and the reaction types, and
that it delivers ``card.action.trigger`` over the long connection the way lark-oapi 1.9.0 reads
it. The README lists them as not verified.
"""

from __future__ import annotations

import asyncio
import io
import itertools
import json
import os
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace

import pytest
from gateway_support import SECRET, T, make_config

lark = pytest.importorskip("lark_oapi")

from lark_oapi.api.im.v1 import P2ImMessageReceiveV1  # noqa: E402
from lark_oapi.event.callback.model.p2_card_action_trigger import P2CardActionTrigger  # noqa: E402

from conftest import tool_agent_command  # noqa: E402
from pi_chat_gateway.config import PlatformConfig  # noqa: E402
from pi_chat_gateway.gateway import Gateway  # noqa: E402
from pi_chat_gateway.platforms.base import ActionReply, Chat, ImageRef  # noqa: E402
from pi_chat_gateway.platforms.cardkit import (  # noqa: E402
    SEQUENCE_JUMP,
    STREAM_INTERVAL,
    changed_block,
)
from pi_chat_gateway.platforms.feishu import (  # noqa: E402
    FeishuAdapter,
    callback_response,
    card_json,
    image_type,
    parse_card_action,
    parse_message_event,
)
from pi_chat_gateway.render.cards import Button, Card  # noqa: E402
from pi_chat_gateway.store import Owner, Store  # noqa: E402

BOT = "ou_bot"


def _event(
    message: dict, *, sender_type: str = "user", sender: str = "ou_owner"
) -> P2ImMessageReceiveV1:
    payload = {
        "schema": "2.0",
        "header": {"event_id": "ev_1", "event_type": "im.message.receive_v1", "tenant_key": "tk"},
        "event": {
            "sender": {
                "sender_id": {"open_id": sender},
                "sender_type": sender_type,
                "tenant_key": "tk",
            },
            "message": {
                "message_id": "om_1",
                "chat_id": "oc_1",
                "chat_type": "p2p",
                "message_type": "text",
                "content": json.dumps({"text": "hello"}),
                **message,
            },
        },
    }
    return lark.JSON.unmarshal(json.dumps(payload), P2ImMessageReceiveV1)


def test_a_direct_message():
    message = parse_message_event(_event({}), platform_id="f", bot_open_id=BOT)
    assert message.chat == Chat("f", "oc_1", True, "")
    assert (message.text, message.sender_id, message.tenant) == ("hello", "ou_owner", "tk")
    assert message.mentions_bot and message.event_id == "ev_1"


def test_a_group_mention_and_a_thread_reply():
    mention = {"key": "@_user_1", "id": {"open_id": BOT}, "name": "zycode"}
    other = {"key": "@_user_2", "id": {"open_id": "ou_bob"}, "name": "Bob"}
    root = parse_message_event(
        _event(
            {
                "chat_type": "group",
                "content": json.dumps({"text": "@_user_1 ask @_user_2 about it"}),
                "mentions": [mention, other],
            }
        ),
        platform_id="f",
        bot_open_id=BOT,
    )
    assert root.mentions_bot and root.text == "ask @Bob about it"
    assert root.chat.thread_id == ""  # the gateway starts a thread on it
    reply = parse_message_event(
        _event(
            {"chat_type": "group", "root_id": "om_root", "content": json.dumps({"text": "more"})}
        ),
        platform_id="f",
        bot_open_id=BOT,
    )
    assert reply.chat.thread_id == "om_root" and not reply.mentions_bot


def test_messages_of_apps_are_ignored():
    assert (
        parse_message_event(_event({}, sender_type="app"), platform_id="f", bot_open_id=BOT) is None
    )


def test_rich_text_images_and_files():
    post = {
        "title": "Bug",
        "content": [
            [{"tag": "text", "text": "see "}, {"tag": "a", "text": "log", "href": "https://x.y"}],
            [{"tag": "img", "image_key": "img_1"}],
        ],
    }
    message = parse_message_event(
        _event({"message_type": "post", "content": json.dumps(post)}),
        platform_id="f",
        bot_open_id=BOT,
    )
    assert message.text == "Bug\nsee log https://x.y" and message.images == (
        ImageRef("om_1", "img_1"),
    )
    image = parse_message_event(
        _event({"message_type": "image", "content": json.dumps({"image_key": "img_2"})}),
        platform_id="f",
        bot_open_id=BOT,
    )
    assert image.images == (ImageRef("om_1", "img_2"),) and image.text == ""
    file = parse_message_event(
        _event({"message_type": "file", "content": json.dumps({"file_key": "f"})}),
        platform_id="f",
        bot_open_id=BOT,
    )
    assert file.has_files


def _card_action(value: dict, message_id: str = "om_card") -> P2CardActionTrigger:
    payload = {
        "schema": "2.0",
        "header": {"event_id": "ev_tap", "event_type": "card.action.trigger", "tenant_key": "tk"},
        "event": {
            "operator": {"open_id": "ou_owner", "tenant_key": "tk"},
            "action": {"tag": "button", "value": value},
            "context": {"open_message_id": message_id, "open_chat_id": "oc_1"},
        },
    }
    return lark.JSON.unmarshal(json.dumps(payload), P2CardActionTrigger)


def test_a_card_tap():
    action = parse_card_action(_card_action({"a": "approve", "r": "r1"}), platform_id="f")
    assert action.actor_id == "ou_owner" and action.tenant == "tk"
    assert dict(action.value) == {"a": "approve", "r": "r1"}
    assert (action.message_id, action.chat_id, action.event_id) == ("om_card", "oc_1", "ev_tap")


def test_card_json_is_a_shared_2_0_card_with_callback_buttons():
    card = Card(
        title="zycode · Approval needed",
        color="orange",
        blocks=("**bash**", "```bash\nls\n```"),
        buttons=(Button("Allow once", {"a": "approve", "o": "allow-once"}, "primary"),),
        note="end_turn",
    )
    data = card_json(card)
    assert data["schema"] == "2.0" and data["config"]["update_multi"] is True
    assert data["header"]["template"] == "orange"
    elements = data["body"]["elements"]
    assert [e["tag"] for e in elements] == ["markdown", "markdown", "markdown", "column_set"]
    button = elements[-1]["columns"][0]["elements"][0]
    assert button["type"] == "primary"
    assert button["behaviors"] == [
        {"type": "callback", "value": {"a": "approve", "o": "allow-once"}}
    ]
    response = callback_response(ActionReply(toast="ok", level="success", card=card))
    marshaled = json.loads(lark.JSON.marshal(response))
    assert marshaled["toast"] == {"type": "success", "content": "ok"}
    assert marshaled["card"]["type"] == "raw" and marshaled["card"]["data"]["schema"] == "2.0"


def test_image_types():
    assert image_type(b"\x89PNG\r\n\x1a\nrest") == "image/png"
    assert image_type(b"\xff\xd8\xffrest") == "image/jpeg"
    assert image_type(b"RIFF\x00\x00\x00\x00WEBPrest") == "image/webp"


# -- the adapter with a fake client -------------------------------------------------------------


def _ok(**data):
    return SimpleNamespace(success=lambda: True, data=SimpleNamespace(**data), code=0, msg="")


def _fail(code: int, msg: str = "refused"):
    return SimpleNamespace(success=lambda: False, data=None, code=code, msg=msg)


class _Calls:
    def __init__(self) -> None:
        self.calls: list[tuple[str, object]] = []
        self.queued: dict[str, list[object]] = {}  # name -> answers to give first, in order

    def record(self, name: str, result):
        async def call(request):
            self.calls.append((name, request))
            queued = self.queued.get(name)
            return queued.pop(0) if queued else result

        return call

    def names(self) -> list[str]:
        return [name for name, _ in self.calls]


def _client(calls: _Calls):
    message = SimpleNamespace(
        acreate=calls.record("create", _ok(message_id="om_new")),
        areply=calls.record("reply", _ok(message_id="om_reply")),
        apatch=calls.record("patch", _ok()),
    )
    reaction = SimpleNamespace(
        acreate=calls.record("reaction", _ok(reaction_id="re_1")),
        adelete=calls.record("unreact", _ok()),
    )
    resource = SimpleNamespace(
        aget=calls.record(
            "resource",
            SimpleNamespace(success=lambda: True, file=io.BytesIO(b"\x89PNG\r\n\x1a\nxx")),
        )
    )
    info = SimpleNamespace(
        raw=SimpleNamespace(content=json.dumps({"bot": {"open_id": BOT}}).encode())
    )
    cardkit = SimpleNamespace(
        card=SimpleNamespace(
            acreate=calls.record("entity_create", _ok(card_id="ck_1")),
            aupdate=calls.record("entity_update", _ok()),
            asettings=calls.record("entity_settings", _ok()),
        ),
        card_element=SimpleNamespace(acontent=calls.record("entity_text", _ok())),
    )
    return SimpleNamespace(
        im=SimpleNamespace(
            v1=SimpleNamespace(
                message=message, message_reaction=reaction, message_resource=resource
            )
        ),
        cardkit=SimpleNamespace(v1=cardkit),
        arequest=calls.record("bot_info", info),
    )


def _adapter(calls: _Calls, *, cardkit: bool = True) -> FeishuAdapter:
    platform = PlatformConfig(id="f", type="feishu", domain="lark", cardkit=cardkit)
    return FeishuAdapter(platform, {"app_id": "cli_x", "app_secret": "s"}, client=_client(calls))


async def test_sending_replying_updating_and_reacting():
    calls = _Calls()
    adapter = _adapter(calls)
    assert await adapter.fetch_bot_open_id() == BOT
    card = Card(title="t", blocks=("b",))
    assert await adapter.send_card(Chat("f", "oc_1", True), card) == "om_new"
    _, create = calls.calls[-1]
    assert create.receive_id_type == "chat_id" and create.request_body.receive_id == "oc_1"
    assert create.request_body.msg_type == "interactive"
    assert json.loads(create.request_body.content)["schema"] == "2.0"
    assert (
        await adapter.send_card(Chat("f", "oc_g", False, "om_root"), card, reply_to="om_root")
        == "om_reply"
    )
    _, reply = calls.calls[-1]
    assert reply.message_id == "om_root" and reply.request_body.reply_in_thread is True
    await adapter.send_card_to_user("ou_owner", card)
    assert calls.calls[-1][1].receive_id_type == "open_id"
    await adapter.update_card("om_new", card)
    assert calls.calls[-1][0] == "patch" and calls.calls[-1][1].message_id == "om_new"
    await adapter.react("om_1", "queued")
    assert calls.calls[-1][1].request_body.reaction_type.emoji_type == "OnIt"
    data, mime = await adapter.download_image(ImageRef("om_1", "img_1"))
    assert mime == "image/png" and data.startswith(b"\x89PNG")


async def test_a_tap_is_answered_from_the_gateways_loop():
    adapter = _adapter(_Calls())
    replies = []

    class Sink:
        async def on_message(self, message):
            return None

        async def on_action(self, action):
            replies.append(action)
            return ActionReply(toast="done", level="success", card=Card(title="closed"))

    adapter._loop = asyncio.get_running_loop()
    adapter._sink = Sink()
    # The SDK calls the handler on the connection's own thread.
    response = await asyncio.to_thread(adapter._on_card_action, _card_action({"a": "approve"}))
    assert replies and replies[0].value["a"] == "approve"
    assert (
        response.toast.content == "done"
        and response.card.data["header"]["title"]["content"] == "closed"
    )


async def test_the_hourglass_goes_when_the_outcome_is_on():
    # Live run 2026-11-29: a steer message showed both ⏳ and ✅.
    calls = _Calls()
    adapter = _adapter(calls)
    await adapter.react("om_1", "queued")
    await adapter.react("om_1", "done")
    names = [name for name, _ in calls.calls]
    assert names == ["reaction", "reaction", "unreact"]
    _, unreact = calls.calls[-1]
    assert unreact.message_id == "om_1" and unreact.reaction_id == "re_1"
    await adapter.react("om_2", "failed")  # no hourglass on it: nothing to take off
    assert [name for name, _ in calls.calls][-1] == "reaction"


# -- live cards: CardKit entities ----------------------------------------------------------------

DM = Chat("f", "oc_1", True)


def _turn(*blocks: str, title: str = "zycode · 运行中", note: str = "", summary: str = "") -> Card:
    return Card(title=title, blocks=blocks, note=note, summary=summary)


async def _live(calls: _Calls, card: Card):
    adapter = _adapter(calls)
    live = await adapter.send_live_card(DM, card)
    return adapter, live


def test_which_block_changed():
    old = _turn("🔧 `ls`", "He")
    assert changed_block(old, _turn("🔧 `ls`", "Hello")) == 1
    assert changed_block(old, _turn("🔧 `ls`", "He", summary="other")) == -1  # summary: no
    assert changed_block(old, _turn("✅ `ls`", "Hello")) is None  # two blocks
    assert changed_block(old, _turn("🔧 `ls`", "He", "x")) is None  # one more block
    assert changed_block(old, _turn("🔧 `ls`", "He", title="zycode · 完成")) is None
    assert changed_block(None, old) is None


async def test_a_live_card_is_a_card_entity_that_streams():
    calls = _Calls()
    adapter, live = await _live(calls, _turn("思考中..."))
    assert calls.names() == ["entity_create", "create"]
    create = calls.calls[0][1].request_body
    data = json.loads(create.data)
    assert create.type == "card_json" and data["schema"] == "2.0"
    assert data["config"]["streaming_mode"] is True and data["config"]["update_multi"] is True
    assert data["config"]["streaming_config"]["print_strategy"] == "fast"
    assert "summary" not in data["config"]  # the chat list shows the platform's "[生成中...]"
    assert data["body"]["elements"][0]["element_id"] == "b0"
    send = calls.calls[1][1]
    assert send.request_body.msg_type == "interactive"
    assert json.loads(send.request_body.content) == {"type": "card", "data": {"card_id": "ck_1"}}
    assert live.ref == "cardkit:ck_1:om_new" and live.interval == STREAM_INTERVAL
    reply = await adapter.send_live_card(
        Chat("f", "oc_g", False, "om_root"), _turn("x"), reply_to="om_root"
    )
    assert calls.names()[-1] == "reply" and reply.ref == "cardkit:ck_1:om_reply"


async def test_a_growing_answer_streams_and_any_other_change_replaces_the_card():
    calls = _Calls()
    adapter, live = await _live(calls, _turn("🔧 `ls`", "He"))
    del calls.calls[:]
    await adapter.update_card(live.ref, _turn("🔧 `ls`", "Hello"))
    await adapter.update_card(live.ref, _turn("🔧 `ls`", "Hello"))  # nothing changed: no call
    assert calls.names() == ["entity_text"]
    text = calls.calls[0][1]
    assert (text.card_id, text.element_id) == ("ck_1", "b1")
    assert (text.request_body.content, text.request_body.sequence) == ("Hello", 1)
    await adapter.update_card(live.ref, _turn("🔧 `ls`", "✅ `cat`", "Hello"))
    assert calls.names()[-1] == "entity_update"
    update = calls.calls[-1][1].request_body
    assert update.sequence == 2 and json.loads(update.card.data)["config"]["streaming_mode"] is True
    done = _turn("✅ `ls`", "Hello", title="zycode · 完成", note="上下文 1/2", summary="Hello")
    await adapter.update_card(live.ref, done, final=True)
    assert calls.names()[-2:] == ["entity_settings", "entity_update"]
    settings = calls.calls[-2][1].request_body
    assert json.loads(settings.settings) == {"config": {"streaming_mode": False}}
    final = calls.calls[-1][1].request_body
    data = json.loads(final.card.data)
    assert (settings.sequence, final.sequence) == (3, 4)
    assert data["config"]["streaming_mode"] is False and data["config"]["summary"] == {
        "content": "Hello"
    }
    assert data["body"]["elements"][-1] == {
        "tag": "markdown",
        "content": "上下文 1/2",
        "text_size": "notation",
        "element_id": "note",
    }
    assert not [n for n in calls.names() if n == "patch"], "an entity is never patched as a message"


@pytest.mark.parametrize("code", [300309, 200850])
async def test_streaming_that_the_platform_ended_is_turned_on_again(code: int):
    # The platform ends streaming mode 10 minutes after it was turned on (code 300309, or
    # 200850, streaming timed out: the API gives both the same cure).
    calls = _Calls()
    adapter, live = await _live(calls, _turn("He"))
    calls.queued["entity_text"] = [_fail(code, "Card streaming closed")]
    del calls.calls[:]
    await adapter.update_card(live.ref, _turn("Hello"))
    assert calls.names() == ["entity_text", "entity_settings", "entity_text"]
    assert json.loads(calls.calls[1][1].request_body.settings) == {
        "config": {"streaming_mode": True}
    }
    assert [c[1].request_body.sequence for c in calls.calls] == [1, 2, 3]


async def test_a_stream_that_cannot_be_turned_on_again_is_replaced_from_then_on():
    calls = _Calls()
    adapter, live = await _live(calls, _turn("He"))
    calls.queued["entity_text"] = [_fail(300309)]
    calls.queued["entity_settings"] = [_fail(300310)]
    del calls.calls[:]
    await adapter.update_card(live.ref, _turn("Hello"))
    await adapter.update_card(live.ref, _turn("Hello there"))
    assert calls.names() == ["entity_text", "entity_settings", "entity_update", "entity_update"]
    data = json.loads(calls.calls[-1][1].request_body.card.data)
    assert data["config"]["streaming_mode"] is False


async def test_a_refused_sequence_jumps_ahead_once():
    calls = _Calls()
    adapter, live = await _live(calls, _turn("He"))
    calls.queued["entity_text"] = [_fail(300317, "sequence")]
    del calls.calls[:]
    await adapter.update_card(live.ref, _turn("Hello"))
    sequences = [c[1].request_body.sequence for c in calls.calls]
    assert calls.names() == ["entity_text", "entity_text"]
    assert sequences == [1, 1 + SEQUENCE_JUMP + 1]


async def test_a_card_entity_of_an_earlier_process_is_closed_with_a_later_sequence():
    # After a restart the gateway marks the cards it left open as interrupted: this process
    # never numbered that entity, so its operations start from the clock.
    calls = _Calls()
    adapter = _adapter(calls)
    await adapter.update_card(
        "cardkit:ck_9:om_9", _turn("中断", title="zycode · 已中断"), final=True
    )
    assert calls.names() == ["entity_settings", "entity_update"]
    first, second = (c[1].request_body.sequence for c in calls.calls)
    assert first > 10_000_000 and second == first + 1
    assert calls.calls[0][1].card_id == "ck_9"


async def test_without_the_scope_live_cards_are_plain_cards_for_a_while():
    calls = _Calls()
    adapter = _adapter(calls)
    calls.queued["entity_create"] = [
        _fail(
            99991672, "Access denied. One of the following scopes is required: [cardkit:card:write]"
        )
    ]
    live = await adapter.send_live_card(DM, _turn("思考中..."))
    assert calls.names() == ["entity_create", "create"]
    assert live.ref == "om_new" and live.interval is None
    assert json.loads(calls.calls[-1][1].request_body.content)["schema"] == "2.0"
    await adapter.update_card(live.ref, _turn("Hello"), final=True)
    assert calls.names()[-1] == "patch"
    again = await adapter.send_live_card(DM, _turn("思考中..."))
    assert calls.names()[-1] == "create" and calls.names().count("entity_create") == 1
    assert again.interval is None
    adapter._cardkit._clock = lambda: float("inf")  # ten minutes later: CardKit is tried again
    assert (await adapter.send_live_card(DM, _turn("x"))).ref.startswith("cardkit:")


async def test_an_entity_that_cannot_be_sent_falls_back_to_a_plain_card():
    calls = _Calls()
    adapter = _adapter(calls)
    calls.queued["create"] = [_fail(230002, "bot is not in the chat")]
    live = await adapter.send_live_card(DM, _turn("x"))
    assert calls.names() == ["entity_create", "create", "create"]
    assert live.ref == "om_new" and live.interval is None
    assert adapter._cardkit.usable(), "a failed send is not a reason to stop using CardKit"


async def test_cardkit_false_posts_plain_cards():
    calls = _Calls()
    adapter = _adapter(calls, cardkit=False)
    live = await adapter.send_live_card(DM, _turn("x"))
    assert calls.names() == ["create"] and live == type(live)(ref="om_new")


# -- the result is the last message of a turn ---------------------------------------------------
#
# A live card (a CardKit entity, or a plain card) changes in place. A message that the adapter
# posts after it (an approval, a notice) stands below it, and the answer of the turn would be
# above that message. The adapter says so (``posted_after``); the runner then posts the card
# again, below. The rule itself is tested in ``test_chat_result_last.py``; these tests have
# Feishu's places, refs and calls, with a fake tenant that keeps the messages in order.


class _Tenant:
    """A fake Feishu tenant: the messages in the order that they were made, and the card
    entities of CardKit, which refuse a ``sequence`` that does not grow (as the platform does)."""

    def __init__(self) -> None:
        self.messages: list[dict] = []
        self.entities: dict[str, dict] = {}
        self.refused: list[str] = []  # entity operations with a sequence that did not grow
        self.fail: dict[str, list] = {}  # name of a call -> answers to give first
        self._ids = itertools.count(1)
        self.reply_chat = "oc_1"
        message = SimpleNamespace(
            acreate=self._call("create", self._create),
            areply=self._call("reply", self._reply),
            apatch=self._call("patch", self._patch),
        )
        reaction = SimpleNamespace(
            acreate=self._call("reaction", lambda request: _ok(reaction_id="re_1")),
            adelete=self._call("unreact", lambda request: _ok()),
        )
        entity = SimpleNamespace(
            acreate=self._call("entity_create", self._entity_create),
            aupdate=self._call("entity_update", self._entity_update),
            asettings=self._call("entity_settings", self._entity_settings),
        )
        self.client = SimpleNamespace(
            im=SimpleNamespace(
                v1=SimpleNamespace(
                    message=message, message_reaction=reaction, message_resource=SimpleNamespace()
                )
            ),
            cardkit=SimpleNamespace(
                v1=SimpleNamespace(
                    card=entity,
                    card_element=SimpleNamespace(
                        acontent=self._call("entity_text", self._entity_text)
                    ),
                )
            ),
        )

    def _call(self, name: str, handler):
        async def call(request):
            queued = self.fail.get(name)
            return queued.pop(0) if queued else handler(request)

        return call

    def _make(self, chat_id: str, content: str) -> dict:
        message = {"id": f"om_{next(self._ids)}", "chat_id": chat_id, "content": content}
        message["versions"] = [content]
        self.messages.append(message)
        return message

    def _create(self, request):
        body = request.request_body
        # A card to a person (``open_id``) lands in the direct chat with that person.
        chat_id = body.receive_id if request.receive_id_type == "chat_id" else "oc_dm"
        message = self._make(chat_id, body.content)
        return _ok(message_id=message["id"], chat_id=chat_id)

    def _reply(self, request):
        message = self._make(self.reply_chat, request.request_body.content)
        return _ok(message_id=message["id"], chat_id=self.reply_chat)

    def _patch(self, request):
        message = next(m for m in self.messages if m["id"] == request.message_id)
        message["content"] = request.request_body.content
        message["versions"].append(message["content"])
        return _ok()

    def _entity_create(self, request):
        card_id = f"ck_{next(self._ids)}"
        data = request.request_body.data
        self.entities[card_id] = {"json": data, "sequence": 0, "streaming": True}
        return _ok(card_id=card_id)

    def _next_sequence(self, request) -> dict | None:
        """The entity of a request, or ``None``: the sequence did not grow (the platform says
        300317 then)."""
        entity = self.entities[request.card_id]
        sequence = request.request_body.sequence
        if sequence <= entity["sequence"]:
            self.refused.append(request.card_id)
            return None
        entity["sequence"] = sequence
        return entity

    def _entity_update(self, request):
        entity = self._next_sequence(request)
        if entity is None:
            return _fail(300317, "sequence")
        entity["json"] = request.request_body.card.data
        return _ok()

    def _entity_settings(self, request):
        entity = self._next_sequence(request)
        if entity is None:
            return _fail(300317, "sequence")
        entity["streaming"] = json.loads(request.request_body.settings)["config"]["streaming_mode"]
        return _ok()

    def _entity_text(self, request):
        entity = self._next_sequence(request)
        if entity is None:
            return _fail(300317, "sequence")
        card = json.loads(entity["json"])
        for element in card["body"]["elements"]:
            if element.get("element_id") == request.element_id:
                element["content"] = request.request_body.content
        entity["json"] = json.dumps(card)
        return _ok()

    def shown(self, message: dict) -> dict:
        """The card JSON that the chat shows for *message* now."""
        content = json.loads(message["content"])
        if content.get("type") == "card":  # an entity: the message holds only its id
            return json.loads(self.entities[content["data"]["card_id"]]["json"])
        return content

    def words(self, message: dict) -> str:
        card = self.shown(message)
        parts = [card["header"]["title"]["content"]]
        parts += [e["content"] for e in card["body"]["elements"] if e.get("tag") == "markdown"]
        return "\n".join(parts)

    def buttons(self, message: dict) -> list[dict]:
        found = []
        for element in self.shown(message)["body"]["elements"]:
            for column in element.get("columns", []):
                found += [e for e in column["elements"] if e.get("tag") == "button"]
        return found


class _Local(FeishuAdapter):
    """The adapter without its long connection: the test delivers the events itself."""

    async def start(self, sink) -> None:
        self._loop, self._sink = asyncio.get_running_loop(), sink
        self.bot_open_id = BOT


def _tenant_adapter(platform: PlatformConfig | None = None, **options):
    tenant = _Tenant()
    platform = platform or PlatformConfig(id="f", type="feishu", domain="feishu", **options)
    adapter = _Local(platform, {"app_id": "cli_x", "app_secret": SECRET}, client=tenant.client)
    return adapter, tenant


async def test_a_message_after_a_live_card_is_below_it_and_a_live_card_is_not_a_message():
    adapter, _ = _tenant_adapter()
    live = await adapter.send_live_card(DM, _turn("x"))
    assert live.ref.startswith("cardkit:") and not adapter.posted_after(live.ref)
    await adapter.update_card(live.ref, _turn("y"))
    assert not adapter.posted_after(live.ref), "an update is no new message"
    other = await adapter.send_live_card(DM, _turn("a /btw"))
    assert not adapter.posted_after(live.ref), "a second live card is no message below"
    await adapter.send_card(DM, _turn("an approval"))
    assert adapter.posted_after(live.ref) and adapter.posted_after(other.ref)


async def test_a_plain_live_card_is_asked_about_in_the_same_way():
    adapter, _ = _tenant_adapter(cardkit=False)
    live = await adapter.send_live_card(DM, _turn("x"))
    assert not live.ref.startswith("cardkit:") and not adapter.posted_after(live.ref)
    await adapter.send_card(DM, _turn("a notice"))
    assert adapter.posted_after(live.ref)


async def test_the_move_below_leaves_the_new_card_last_and_the_old_one_done():
    adapter, tenant = _tenant_adapter()
    live = await adapter.send_live_card(DM, _turn("x"))
    await adapter.send_card(DM, _turn("approval"))
    below = await adapter.send_live_card(DM, _turn("x again"))  # what the runner does
    await adapter.update_card(live.ref, _turn("pointer"), final=True)
    assert not adapter.posted_after(live.ref) and not adapter.posted_after(below.ref)
    first, _, last = tenant.messages
    assert below.ref.endswith(f":{last['id']}")
    assert tenant.words(first).endswith("pointer"), "the old card shows the line"
    assert [e["streaming"] for e in tenant.entities.values()] == [False, True]
    assert tenant.refused == []


async def test_the_last_update_ends_the_question():
    adapter, _ = _tenant_adapter()
    live = await adapter.send_live_card(DM, _turn("x"))
    plain_adapter, _ = _tenant_adapter(cardkit=False)
    plain = await plain_adapter.send_live_card(DM, _turn("x"))
    for ask, ref in ((adapter, live.ref), (plain_adapter, plain.ref)):
        await ask.send_card(DM, _turn("n"))
        assert ask.posted_after(ref)
        await ask.update_card(ref, _turn("y"), final=True)
        assert not ask.posted_after(ref)
        await ask.send_card(DM, _turn("n"))
        assert not ask.posted_after(ref), "a card that is done is not asked about again"


async def test_a_thread_and_its_chat_are_two_places():
    adapter, tenant = _tenant_adapter()
    tenant.reply_chat = "oc_g"
    thread = Chat("f", "oc_g", False, "om_root")
    live = await adapter.send_live_card(thread, _turn("x"), reply_to="om_in_thread")
    await adapter.send_card(Chat("f", "oc_g", False, ""), _turn("the group itself"))
    await adapter.send_card(Chat("f", "oc_g", False, "om_other"), _turn("another thread"))
    await adapter.send_card(Chat("f", "oc_other", False, "om_root"), _turn("same root elsewhere"))
    assert not adapter.posted_after(live.ref)
    await adapter.send_card(thread, _turn("in the thread"), reply_to="om_in_thread")
    assert adapter.posted_after(live.ref)


async def test_a_card_to_a_person_is_below_the_live_card_of_their_direct_chat():
    """The approval of a group's turn goes to the owner's direct chat, where a turn may run."""
    adapter, _ = _tenant_adapter()
    direct = await adapter.send_live_card(Chat("f", "oc_dm", True), _turn("x"))  # the owner's chat
    group = await adapter.send_live_card(Chat("f", "oc_g", False, "om_root"), _turn("x"))
    await adapter.send_card_to_user("ou_owner", _turn("approval"))  # Feishu names the chat oc_dm
    assert adapter.posted_after(direct.ref) and not adapter.posted_after(group.ref)


async def test_a_card_to_a_person_whose_chat_is_not_named_is_not_counted():
    adapter, tenant = _tenant_adapter()
    live = await adapter.send_live_card(Chat("f", "oc_dm", True), _turn("x"))
    tenant.fail["create"] = [_ok(message_id="om_x")]  # an answer without ``chat_id``
    assert await adapter.send_card_to_user("ou_owner", _turn("approval")) == "om_x"
    assert not adapter.posted_after(live.ref), "no chat id in the answer: nothing to count"


async def test_a_message_that_feishu_refuses_is_not_counted():
    adapter, tenant = _tenant_adapter()
    live = await adapter.send_live_card(DM, _turn("x"))
    tenant.fail["create"] = [_fail(230002, "bot is not in the chat")]
    with pytest.raises(Exception, match="230002"):
        await adapter.send_card(DM, _turn("approval"))
    assert not adapter.posted_after(live.ref)


@pytest.mark.parametrize("options", [{}, {"cardkit": False}], ids=["cardkit", "plain"])
async def test_a_message_that_lands_while_the_live_card_is_on_its_way_counts_as_below_it(options):
    """The count is read before the first call. The answers may come in another order than
    Feishu stored the messages in, and "below" is the safe answer: the card moves once more."""
    adapter, tenant = _tenant_adapter(**options)
    original = tenant.client.im.v1.message.acreate
    landed: list[bool] = []

    async def landing(request):
        if not landed:
            landed.append(True)
            await adapter.send_card(DM, _turn("an approval"))
        return await original(request)

    tenant.client.im.v1.message.acreate = landing
    live = await adapter.send_live_card(DM, _turn("x"))
    assert landed and adapter.posted_after(live.ref)


async def test_an_entity_that_cannot_be_sent_leaves_a_plain_live_card_that_is_asked_about():
    adapter, tenant = _tenant_adapter()
    tenant.fail["create"] = [_fail(230002, "bot is not in the chat")]
    live = await adapter.send_live_card(DM, _turn("x"))
    assert not live.ref.startswith("cardkit:")
    assert not adapter.posted_after(live.ref)
    await adapter.send_card(DM, _turn("approval"))
    assert adapter.posted_after(live.ref)


async def _until(predicate, timeout: float = 120.0) -> None:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    while not predicate():
        if loop.time() > deadline:
            raise TimeoutError("the tenant never saw what the test waited for")
        await asyncio.sleep(0.05)


async def test_in_a_real_turn_with_an_approval_the_result_is_the_last_message(
    home: Path, project: Path
):
    """The gateway, a real agent that asks to write a file, and this adapter with a fake tenant.

    The agent asks while the turn card is on the screen. The turn goes on in a new card below
    the request; the old card says so. The tap allows the write, and the answer is in the last
    message of the chat.
    """
    call = {"name": "write", "arguments": {"path": "out.txt", "content": "from the chat"}}
    credentials = {"app_id": "cli_x", "app_secret": SECRET}
    config = replace(
        make_config(home, project),
        platforms=(PlatformConfig(id="f", type="feishu", domain="feishu"),),
        agent_env={"PI_TEST_TOOL_CALL": json.dumps(call), "PI_TEST_PERMISSION": "ask"},
    )
    adapter, tenant = _tenant_adapter(config.platforms[0])
    store = Store(home)
    store.set_owner(Owner("f", "ou_owner", "tk", "oc_1", 0.0))
    gateway = Gateway(
        config,
        {"f": credentials},
        [adapter],
        store=store,
        base_env=dict(os.environ),
        agent_command=tool_agent_command(),
    )
    await gateway.start()
    try:
        text = json.dumps({"text": "write the file"})
        message = parse_message_event(_event({"content": text}), platform_id="f", bot_open_id=BOT)
        await adapter._sink.on_message(message)

        def asks():
            return [m for m in tenant.messages if tenant.buttons(m)]

        await _until(asks)
        approval = asks()[0]
        await _until(lambda: len(tenant.messages) == 3)  # the turn card below the request
        allow = next(
            b for b in tenant.buttons(approval) if b["text"]["content"] == T("btn_allow_once")
        )
        value = allow["behaviors"][0]["value"]
        tap = parse_card_action(_card_action(value, approval["id"]), platform_id="f")
        await adapter._sink.on_action(tap)
        await _until(lambda: "Hello from mock" in tenant.words(tenant.messages[-1]))
        await _until(lambda: T("status_done") in tenant.words(tenant.messages[-1]))
        await _until(lambda: store.open_cards("f") == [])
    finally:
        await gateway.close()
    assert (project / "out.txt").read_text(encoding="utf-8") == "from the chat"
    first, ask, last = tenant.messages
    assert ask is approval and len(tenant.messages) == 3
    assert T("stream_moved") in tenant.words(first)
    assert "Hello from mock" not in tenant.words(first)
    assert T("approval_title_allowed") in tenant.words(ask)
    assert T("status_done") in tenant.words(last), "the result is the last message"
    assert [e["streaming"] for e in tenant.entities.values()] == [False, False], "no card runs"
    assert tenant.refused == [], "the sequences of both entities grew"


async def test_an_image_over_the_limit_is_refused():
    """Review of PR 158, item 36: at most the limit and one byte are copied out."""
    from pi_chat_gateway.platforms.base import ImageTooLarge

    size = len(b"\x89PNG\r\n\x1a\nxx")  # what the fake client's resource holds
    # The fake client hands the same stream each time: a new adapter for each read.
    with pytest.raises(ImageTooLarge):
        await _adapter(_Calls()).download_image(ImageRef("om_1", "img_1"), max_bytes=size - 1)
    data, _ = await _adapter(_Calls()).download_image(ImageRef("om_1", "img_1"), max_bytes=size)
    assert len(data) == size
