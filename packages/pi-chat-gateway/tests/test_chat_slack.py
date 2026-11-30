"""The Slack adapter, with event payloads built by hand and a fake Web API client: no network.

What these tests cannot show: that a live workspace takes the blocks, the Socket Mode
envelopes look like this there, and the scopes of the README's manifest are enough.
"""

from __future__ import annotations

import json
from types import SimpleNamespace

import pytest

pytest.importorskip("slack_sdk")

from pi_chat_gateway.config import PlatformConfig
from pi_chat_gateway.platforms.base import ActionReply, Chat, ImageRef
from pi_chat_gateway.platforms.slack import (
    LIVE_INTERVAL,
    MAX_BLOCKS,
    SlackAdapter,
    blocks_of,
    mrkdwn,
    parse_action,
    parse_event,
)
from pi_chat_gateway.render.cards import Button, Card

BOT = "UBOT"


def test_mrkdwn_converts_markdown_and_escapes_what_slack_reads_as_markup():
    text = mrkdwn("# Title\n**bold** `a<b` & <!channel>\n```bash\necho **x** <y>\n```\n~~gone~~")
    assert text.split("\n") == [
        "*Title*",
        "*bold* `a&lt;b` &amp; &lt;!channel&gt;",
        "```",  # the language would show as text
        "echo **x** &lt;y&gt;",  # code stays as it is, escaped
        "```",
        "~gone~",
    ]


def test_blocks_of_a_card():
    card = Card(
        title="zycode · 需要审批",
        blocks=("**bash**", "x" * 7000),
        buttons=(Button("允许一次", {"a": "approve", "o": "allow-once"}, "primary"),),
        note="上下文 1/2",
        summary="需要审批",
    )
    blocks, text = blocks_of(card)
    assert blocks[0] == {"type": "header", "text": {"type": "plain_text", "text": card.title}}
    sections = [b for b in blocks if b["type"] == "section"]
    assert len(sections) == 4 and all(len(b["text"]["text"]) <= 3000 for b in sections)
    assert blocks[-2]["type"] == "context"
    button = blocks[-1]["elements"][0]
    assert button["style"] == "primary"
    assert json.loads(button["value"]) == {"a": "approve", "o": "allow-once"}
    assert text == "需要审批"


def test_a_card_never_has_more_than_50_blocks():
    card = Card(
        title="t", blocks=tuple(f"block {i}" for i in range(80)), buttons=(Button("b", {}),)
    )
    blocks, _ = blocks_of(card)
    assert len(blocks) == MAX_BLOCKS and blocks[-1]["type"] == "actions"


def _event(**event) -> dict:
    return {"team_id": "T1", "event_id": "Ev1", "event": {"ts": "1.1", "user": "U1", **event}}


def test_a_direct_message():
    message = parse_event(
        _event(type="message", channel_type="im", channel="D1", text="hi <@UBOT> &amp; you"),
        platform_id="s",
        bot_user_id=BOT,
    )
    assert message.chat == Chat("s", "D1", True, "")
    assert (message.text, message.sender_id, message.tenant) == ("hi & you", "U1", "T1")
    assert message.message_id == "D1:1.1" and message.event_id == "Ev1"


def test_a_mention_starts_a_thread_and_a_reply_in_it_keeps_the_thread():
    root = parse_event(
        _event(type="app_mention", channel="C1", text="<@UBOT> look at <https://x.y|this> <@U2>"),
        platform_id="s",
        bot_user_id=BOT,
    )
    assert root.chat == Chat("s", "C1", False, "") and root.mentions_bot
    assert root.text == "look at this (https://x.y) @U2"
    reply = parse_event(
        _event(type="app_mention", channel="C1", ts="2.2", thread_ts="1.1", text="<@UBOT> more"),
        platform_id="s",
        bot_user_id=BOT,
    )
    assert reply.chat.thread_id == "C1:1.1" and reply.message_id == "C1:2.2"


@pytest.mark.parametrize(
    "event",
    [
        {"type": "message", "channel_type": "im", "channel": "D1", "bot_id": "B1"},
        {"type": "message", "channel_type": "im", "channel": "D1", "subtype": "message_changed"},
        {"type": "message", "channel_type": "channel", "channel": "C1"},
        {"type": "message", "channel_type": "im", "channel": "D1", "user": BOT},
        {"type": "reaction_added"},
    ],
)
def test_what_is_not_a_message_for_the_gateway(event):
    assert parse_event(_event(**event), platform_id="s", bot_user_id=BOT) is None


def test_images_and_other_files():
    message = parse_event(
        _event(
            type="message",
            channel_type="im",
            channel="D1",
            subtype="file_share",
            files=[
                {"mimetype": "image/png", "url_private_download": "https://files.slack.com/a.png"},
                {"mimetype": "application/pdf", "url_private": "https://files.slack.com/b.pdf"},
            ],
        ),
        platform_id="s",
        bot_user_id=BOT,
    )
    assert message.images == (ImageRef("D1:1.1", "https://files.slack.com/a.png"),)
    assert message.has_files


def _tap(value: dict) -> dict:
    return {
        "type": "block_actions",
        "user": {"id": "U1", "team_id": "T1"},
        "team": {"id": "T1"},
        "channel": {"id": "D1"},
        "container": {"message_ts": "3.3", "channel_id": "D1"},
        "trigger_id": "trig1",
        "actions": [{"action_id": "zycode_0", "value": json.dumps(value), "action_ts": "4.4"}],
    }


def test_a_button_tap():
    action = parse_action(_tap({"a": "approve", "r": "r1"}), platform_id="s")
    assert (action.actor_id, action.tenant, action.chat_id) == ("U1", "T1", "D1")
    assert dict(action.value) == {"a": "approve", "r": "r1"}
    assert (action.message_id, action.event_id) == ("D1:3.3", "trig1")
    assert parse_action({"type": "view_submission"}, platform_id="s") is None


# -- the adapter with a fake client -------------------------------------------------------------


class _Web:
    def __init__(self) -> None:
        self.calls: list[tuple[str, dict]] = []

    def __getattr__(self, name: str):
        async def call(**kwargs):
            self.calls.append((name, kwargs))
            if name == "chat_postMessage":
                channel = kwargs["channel"]
                return {"channel": "D9" if channel.startswith("U") else channel, "ts": "9.9"}
            if name == "auth_test":
                return {"user_id": BOT, "team_id": "T1", "user": "zycode", "team": "Acme"}
            return {"ok": True}

        return call


class _Socket:
    def __init__(self) -> None:
        self.acks: list[str] = []
        self.socket_mode_request_listeners: list = []

    async def send_socket_mode_response(self, response) -> None:
        self.acks.append(response.envelope_id)

    async def connect(self) -> None:
        return None


def _adapter() -> tuple[SlackAdapter, _Web, _Socket]:
    web, socket = _Web(), _Socket()
    platform = PlatformConfig(id="s", type="slack", domain="")
    adapter = SlackAdapter(
        platform,
        {"bot_token": "xoxb-1", "app_token": "xapp-1"},
        web_client=web,
        socket_client=socket,
    )
    return adapter, web, socket


async def test_sending_replying_in_a_thread_updating_and_reacting():
    adapter, web, _ = _adapter()
    assert "UBOT" in await adapter.check()
    card = Card(title="t", blocks=("b",))
    assert await adapter.send_card(Chat("s", "D1", True), card) == "D1:9.9"
    name, post = web.calls[-1]
    assert name == "chat_postMessage" and "thread_ts" not in post
    assert post["unfurl_links"] is False and post["unfurl_media"] is False
    await adapter.send_card(Chat("s", "C1", False, "C1:1.1"), card, reply_to="C1:2.2")
    assert web.calls[-1][1]["thread_ts"] == "1.1", "the thread's first message, not the reply"
    assert await adapter.send_card_to_user("U1", card) == "D9:9.9"
    live = await adapter.send_live_card(Chat("s", "D1", True), card)
    assert live.interval == LIVE_INTERVAL
    await adapter.update_card("D1:9.9", card, final=True)
    assert web.calls[-1][0] == "chat_update" and web.calls[-1][1]["ts"] == "9.9"
    await adapter.react("D1:1.1", "queued")
    await adapter.react("D1:1.1", "done")
    assert [n for n, _ in web.calls[-3:]] == ["reactions_add", "reactions_add", "reactions_remove"]
    assert web.calls[-2][1]["name"] == "white_check_mark"


async def test_envelopes_are_acknowledged_first_and_handled():
    adapter, web, socket = _adapter()
    seen = []

    class Sink:
        async def on_message(self, message):
            seen.append(message)

        async def on_action(self, action):
            seen.append(action)
            return ActionReply(toast="closed", level="warning", card=Card(title="closed"))

    await adapter.start(Sink())
    assert socket.socket_mode_request_listeners == [adapter._on_request]
    event = SimpleNamespace(
        type="events_api",
        envelope_id="env1",
        payload=_event(type="message", channel_type="im", channel="D1", text="hi"),
    )
    await adapter._on_request(None, event)
    assert socket.acks == ["env1"]
    await adapter.handle(event)
    tap = SimpleNamespace(type="interactive", envelope_id="env2", payload=_tap({"a": "approve"}))
    await adapter.handle(tap)
    assert seen[0].text == "hi" and seen[-1].value["a"] == "approve"
    names = [n for n, _ in web.calls]
    assert names[-2:] == ["chat_update", "chat_postEphemeral"]
    assert web.calls[-1][1] == {"channel": "D1", "user": "U1", "text": "closed"}


async def test_the_bot_token_goes_to_slack_hosts_only():
    adapter, _, _ = _adapter()
    with pytest.raises(ValueError, match="not a Slack file"):
        await adapter.download_image(ImageRef("D1:1.1", "https://evil.example/x.png"))
    with pytest.raises(ValueError, match="not a Slack file"):
        await adapter.download_image(ImageRef("D1:1.1", "http://files.slack.com/x.png"))


def test_a_section_stays_within_3000_characters_after_the_escape():
    """``&`` grows to five characters and ``<`` to four (review of PR 158, finding 6)."""
    code = "\n".join("const f = (a: Map<string, number>) => a.size && 1 && 2;" for _ in range(200))
    blocks, _ = blocks_of(Card(title="t", blocks=(f"```ts\n{code}\n```", "&" * 2800)))
    sections = [b["text"]["text"] for b in blocks if b["type"] == "section"]
    assert sections and all(len(text) <= 3000 for text in sections)
    assert sum(text.count("&amp;&amp; 1 &amp;&amp; 2;") for text in sections) == 200, "no line lost"


def test_the_notification_text_cannot_mention_anyone():
    _, text = blocks_of(Card(title="t", summary="<!channel> look <@U1>"))
    assert "<" not in text and "&lt;!channel&gt;" in text
