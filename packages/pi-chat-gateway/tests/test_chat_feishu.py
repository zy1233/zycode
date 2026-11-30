"""The Feishu adapter, with event payloads built by hand and a fake SDK client: no network.

What these tests cannot show: that a live tenant accepts the cards and the reaction types, and
that it delivers ``card.action.trigger`` over the long connection the way lark-oapi 1.9.0 reads
it. The README lists them as not verified.
"""

from __future__ import annotations

import asyncio
import io
import json
from types import SimpleNamespace

import pytest

lark = pytest.importorskip("lark_oapi")

from lark_oapi.api.im.v1 import P2ImMessageReceiveV1  # noqa: E402
from lark_oapi.event.callback.model.p2_card_action_trigger import P2CardActionTrigger  # noqa: E402

from pi_chat_gateway.config import PlatformConfig  # noqa: E402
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


def _card_action(value: dict) -> P2CardActionTrigger:
    payload = {
        "schema": "2.0",
        "header": {"event_id": "ev_tap", "event_type": "card.action.trigger", "tenant_key": "tk"},
        "event": {
            "operator": {"open_id": "ou_owner", "tenant_key": "tk"},
            "action": {"tag": "button", "value": value},
            "context": {"open_message_id": "om_card", "open_chat_id": "oc_1"},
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
