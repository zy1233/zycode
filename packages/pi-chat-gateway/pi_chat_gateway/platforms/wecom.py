"""WeCom (企业微信) smart bot, through the official SDK ``wecom-aibot-python-sdk`` (``aibot``).

The bot keeps one long connection (``wss://openws.work.weixin.qq.com``): the gateway connects
out with the bot's id and secret, and a second connection of the same bot takes the place of
the first one, so one gateway runs per bot. The SDK runs on the gateway's own event loop.

The rules of the platform (the long-connection docs, read 2026-11-29), and what the adapter does:

- A reply goes to a message: it reuses the ``req_id`` of the callback, for 24 hours. The adapter
  keeps the last callback of each chat and replies to it; without one (or an old one) it sends
  proactively (``aibot_send_msg``), which works only in a chat that wrote to the bot first.
- A turn card is a stream reply: each frame carries the whole text (20,480 bytes at most), and a
  stream ends 10 minutes after it started, so the adapter closes it at 9.5 minutes and goes on in
  a new one. Replies and proactive messages share 30 a minute and 1000 an hour per chat: a
  live card takes an update every 2.5 s.
- Buttons are a template card (``button_interaction``): its subtitle holds 112 characters, so
  the whole request goes first as Markdown and the buttons follow. A tap
  (``template_card_event``) may change the card within 5 seconds (``aibot_respond_update_msg``),
  and only then: an approval that times out or is cancelled gets a line of its own instead.
- No reactions and no threads: a group has one current session, as a direct chat has.
- An image (direct chats only) is downloaded and decrypted with its own AES key by the SDK.

Not run against a live tenant yet. The button styles (1 to 4) are taken as 1 = primary,
2 = plain, 3 = danger without a check of how a client shows them.
"""

from __future__ import annotations

import asyncio
import json
import logging
import re
import time
import uuid
from collections.abc import Mapping
from dataclasses import dataclass
from typing import Any

# At the top, so that a missing extra is the ``pip install`` hint (review of PR 158, 32).
from aibot import WSClient, WSClientOptions

from ..config import PlatformConfig
from ..render.cards import Card
from ..render.text import utf8_len
from .base import (
    Capabilities,
    Chat,
    ImageRef,
    InboundAction,
    InboundMessage,
    InboundSink,
    LiveCard,
)

logger = logging.getLogger(__name__)

# 30 messages a minute per chat, and it is not known whether stream frames count: 15 a minute
# leaves room for notices and approvals (review of PR 158, finding 34).
LIVE_INTERVAL = 4.0
REPLY_WINDOW = 23 * 3600.0  # the platform allows 24 h after a callback
# The doc says a stream ends 10 minutes after it began; two other sources report about 6
# (errcodes 846604 and 846608). Not verified: a new stream begins after 5 (finding 35).
STREAM_SECONDS = 300.0
MAX_CONTENT_BYTES = 20_000  # 20,480 bytes at most
EVENT_SECONDS = 4.0  # a card may change within 5 s of the tap
TITLE_CHARS, DESC_CHARS, SUBTITLE_CHARS, BUTTON_CHARS = 26, 30, 112, 10
MAX_BUTTONS = 6
STYLES = {"primary": 1, "default": 2, "danger": 3}
CLOSED_KEY = json.dumps({"a": "closed"}, separators=(",", ":"))
IMAGE_MAGIC = (
    (b"\x89PNG\r\n\x1a\n", "image/png"),
    (b"\xff\xd8\xff", "image/jpeg"),
    (b"GIF8", "image/gif"),
)


class SdkLogger:
    """The SDK's log, through ``logging`` (so through the gateway's filter), with no DEBUG.

    The SDK's own logger prints every line to stderr, DEBUG included, and at DEBUG it prints
    every frame it receives: message text, chat ids, and the download URL and AES key of an
    image (review of PR 158, finding 5)."""

    def __init__(self, name: str = "aibot") -> None:
        self._log = logging.getLogger(name)

    @staticmethod
    def _text(message: str, args: tuple[object, ...]) -> str:
        return " ".join([str(message), *(str(a) for a in args)])

    def debug(self, message: str, *args: object) -> None:
        return None

    def info(self, message: str, *args: object) -> None:
        self._log.info("%s", self._text(message, args))

    def warn(self, message: str, *args: object) -> None:
        self._log.warning("%s", self._text(message, args))

    def error(self, message: str, *args: object) -> None:
        self._log.error("%s", self._text(message, args))


# -- content ------------------------------------------------------------------------------------


def _fit(text: str, limit: int = MAX_CONTENT_BYTES) -> str:
    """At most *limit* UTF-8 bytes; the end is kept (a turn's newest text is at the end)."""
    if utf8_len(text) <= limit:
        return text
    data = text.encode("utf-8")[-(limit - 4) :]
    return "…\n" + data.decode("utf-8", errors="ignore")


def markdown_of(card: Card) -> str:
    """A ``Card`` as WeCom Markdown: the title in bold, the blocks, the note quoted."""
    parts = [f"**{card.title}**", *card.blocks]
    if card.note:
        parts.append(f"> {card.note}")
    return _fit("\n\n".join(part for part in parts if part))


def _short(text: str, limit: int) -> str:
    text = re.sub(r"\s+", " ", text).strip()
    return text if len(text) <= limit else text[: limit - 1] + "…"


def _title(card: Card) -> str:
    return card.title.split(" · ", 1)[-1]  # "zycode · 需要审批": the card says enough


def template_card(card: Card, task_id: str) -> dict[str, Any]:
    """The buttons of *card* as a ``button_interaction`` template card."""
    first = next((block for block in card.blocks if block.strip()), "")
    buttons = [
        {
            "text": _short(button.label, BUTTON_CHARS),
            "style": STYLES.get(button.style, 2),
            "key": json.dumps(dict(button.value), separators=(",", ":")),
        }
        for button in card.buttons[:MAX_BUTTONS]
    ]
    if not buttons:  # a closed card keeps a button, which does nothing
        buttons = [{"text": "已处理", "style": 2, "key": CLOSED_KEY}]
    return {
        "card_type": "button_interaction",
        "main_title": {
            "title": _short(_title(card), TITLE_CHARS),
            "desc": _short(card.summary or card.title, DESC_CHARS),
        },
        "sub_title_text": _short(first.replace("`", ""), SUBTITLE_CHARS),
        "button_list": buttons,
        "task_id": task_id,
    }


def image_type(data: bytes) -> str:
    for magic, mime in IMAGE_MAGIC:
        if data.startswith(magic):
            return mime
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "image/webp"
    return "application/octet-stream"


# -- what comes in ------------------------------------------------------------------------------

_LEADING_MENTION = re.compile(r"^\s*@\S+\s*")


def _chat_of(body: Mapping[str, Any], platform_id: str) -> tuple[Chat, str]:
    sender = str((body.get("from") or {}).get("userid") or "")
    is_dm = body.get("chattype") != "group"
    chat_id = sender if is_dm else str(body.get("chatid") or "")
    return Chat(platform_id, chat_id, is_dm, ""), sender


def parse_message(frame: Mapping[str, Any], *, platform_id: str) -> InboundMessage | None:
    """An ``aibot_msg_callback`` frame as a message for the gateway."""
    body = frame.get("body") or {}
    chat, sender = _chat_of(body, platform_id)
    if not sender or not chat.chat_id:
        return None
    message_id = str(body.get("msgid") or frame.get("headers", {}).get("req_id") or "")
    texts: list[str] = []
    images: list[ImageRef] = []
    has_files = False

    def take(kind: str, item: Mapping[str, Any]) -> None:
        nonlocal has_files
        if kind == "text":
            texts.append(str((item.get("text") or {}).get("content") or ""))
        elif kind == "voice":
            texts.append(str((item.get("voice") or {}).get("content") or ""))
        elif kind == "image":
            image = item.get("image") or {}
            if image.get("url"):
                key = json.dumps({"url": image["url"], "aeskey": image.get("aeskey", "")})
                images.append(ImageRef(message_id, key))
        else:
            has_files = True

    kind = str(body.get("msgtype") or "")
    if kind == "mixed":
        for item in (body.get("mixed") or {}).get("msg_item") or []:
            take(str(item.get("msgtype") or ""), item)
    else:
        take(kind, body)
    text = "\n".join(t for t in texts if t)
    if not chat.is_dm:
        text = _LEADING_MENTION.sub("", text, count=1)  # "@bot ..." (a group calls it this way)
    return InboundMessage(
        platform=platform_id,
        tenant=str(body.get("aibotid") or ""),
        chat=chat,
        message_id=message_id,
        sender_id=sender,
        text=text.strip(),
        event_id=message_id,
        mentions_bot=True,  # a group calls the bot only with an @mention
        images=tuple(images),
        has_files=has_files,
    )


def parse_card_event(frame: Mapping[str, Any], *, platform_id: str) -> InboundAction | None:
    """A ``template_card_event`` (a tap on a button of ours) for the gateway."""
    body = frame.get("body") or {}
    event = (body.get("event") or {}).get("template_card_event") or {}
    try:
        value = json.loads(event.get("event_key") or "")
    except ValueError:
        return None
    if not isinstance(value, dict):
        return None
    chat, sender = _chat_of(body, platform_id)
    return InboundAction(
        platform=platform_id,
        tenant=str(body.get("aibotid") or ""),
        actor_id=sender,
        value={str(k): str(v) for k, v in value.items()},
        message_id=str(event.get("task_id") or ""),
        chat_id=chat.chat_id,
        event_id=str(body.get("msgid") or frame.get("headers", {}).get("req_id") or ""),
    )


# -- the adapter --------------------------------------------------------------------------------


@dataclass
class _Stream:
    chat_id: str
    frame: Mapping[str, Any] | None  # the callback it replies to; None: proactive
    stream_id: str = ""
    started: float = 0.0
    shown: str = ""  # what the current stream shows


def _headers(frame: Mapping[str, Any]) -> dict[str, Any]:
    return {"headers": {"req_id": (frame.get("headers") or {}).get("req_id", "")}}


class WeComAdapter:
    def __init__(
        self,
        platform: PlatformConfig,
        credentials: Mapping[str, str],
        *,
        client: Any = None,
        clock: Any = time.monotonic,
    ) -> None:
        self.id = platform.id
        self.capabilities = Capabilities(reactions=False, threads=False, max_card_bytes=18_000)
        self._bot_id = credentials["bot_id"]
        self._secret = credentials["secret"]
        self._client = client
        self._clock = clock
        self._sink: InboundSink | None = None
        self._frames: dict[str, tuple[Mapping[str, Any], float]] = {}  # chat -> last callback
        self._streams: dict[str, _Stream] = {}
        self._cards: dict[str, str] = {}  # task id -> chat
        self._tapped: set[str] = set()  # task ids whose card a tap changed

    # -- life cycle ----------------------------------------------------------------------------

    async def check(self) -> str:
        return ""  # connecting would take the one long connection from a gateway that runs

    def _make_client(self) -> Any:
        return WSClient(
            WSClientOptions(
                bot_id=self._bot_id,
                secret=self._secret,
                max_reconnect_attempts=-1,
                logger=SdkLogger(),
            )
        )

    async def start(self, sink: InboundSink) -> None:
        self._sink = sink
        if self._client is None:
            self._client = self._make_client()
        self._client.on("message", self._on_message_frame)
        self._client.on("event.template_card_event", self._on_card_event)
        self._client.on("event.disconnected_event", self._on_replaced)
        await self._client.connect()

    async def stop(self) -> None:
        self._sink = None
        if self._client is not None:
            self._client.disconnect()

    async def _on_replaced(self, frame: Any) -> None:
        # The SDK would connect again and take the bot back, and the other gateway would do the
        # same: they would push each other off for ever. This one gives way (finding 31).
        logger.error(
            "%s: another connection of this bot took over; this gateway stops using it "
            "(one gateway per bot). Stop the other one and restart this one.",
            self.id,
        )
        self._sink = None
        if self._client is not None:
            self._client.disconnect()

    # -- what comes in -------------------------------------------------------------------------

    def _mine(self, frame: Mapping[str, Any]) -> bool:
        bot = (frame.get("body") or {}).get("aibotid")
        return not bot or bot == self._bot_id

    async def _on_message_frame(self, frame: Mapping[str, Any]) -> None:
        sink = self._sink
        if sink is None or not self._mine(frame):
            return
        message = parse_message(frame, platform_id=self.id)
        if message is None:
            return
        self._frames[message.chat.chat_id] = (frame, self._clock())
        try:
            await sink.on_message(message)
        except Exception:
            logger.exception("%s: handling a message failed", self.id)

    async def _on_card_event(self, frame: Mapping[str, Any]) -> None:
        sink = self._sink
        if sink is None or not self._mine(frame):
            return
        action = parse_card_event(frame, platform_id=self.id)
        if action is None:
            return
        if action.value.get("a") == "closed":
            return  # the button of a closed card does nothing
        try:
            reply = await asyncio.wait_for(sink.on_action(action), EVENT_SECONDS)
        except Exception:
            logger.warning("%s: a tap was not answered in time", self.id, exc_info=True)
            return
        if reply.card is not None and action.message_id:
            try:
                await self._client.update_template_card(
                    _headers(frame), template_card(reply.card, action.message_id)
                )
                self._tapped.add(action.message_id)
            except Exception:
                logger.warning("%s: updating a card after a tap failed", self.id, exc_info=True)

    # -- sending -------------------------------------------------------------------------------

    def _frame_for(self, chat_id: str) -> Mapping[str, Any] | None:
        entry = self._frames.get(chat_id)
        if entry is None or self._clock() - entry[1] > REPLY_WINDOW:
            return None
        return entry[0]

    async def _markdown(self, chat_id: str, content: str) -> None:
        frame = self._frame_for(chat_id)
        if frame is not None:
            await self._client.reply(
                _headers(frame), {"msgtype": "markdown", "markdown": {"content": content}}
            )
        else:
            await self._client.send_message(
                chat_id, {"msgtype": "markdown", "markdown": {"content": content}}
            )

    async def _buttons(self, chat_id: str, card: Card) -> str:
        task_id = f"zy{uuid.uuid4().hex}"
        await self._markdown(chat_id, markdown_of(card))  # the whole request, then the buttons
        body = {"msgtype": "template_card", "template_card": template_card(card, task_id)}
        frame = self._frame_for(chat_id)
        if frame is not None:
            await self._client.reply(_headers(frame), body)
        else:
            await self._client.send_message(chat_id, body)
        self._cards[task_id] = chat_id
        return task_id

    async def send_card(self, chat: Chat, card: Card, *, reply_to: str = "") -> str:
        if card.buttons:
            return await self._buttons(chat.chat_id, card)
        await self._markdown(chat.chat_id, markdown_of(card))
        ref = f"msg-{uuid.uuid4().hex}"
        self._cards[ref] = chat.chat_id
        return ref

    async def send_card_to_user(self, user_id: str, card: Card) -> str:
        return await self.send_card(Chat(self.id, user_id, True), card)

    async def send_live_card(self, chat: Chat, card: Card, *, reply_to: str = "") -> LiveCard:
        frame = self._frame_for(chat.chat_id)
        ref = f"stream-{uuid.uuid4().hex}"
        stream = self._streams[ref] = _Stream(chat.chat_id, frame)
        if frame is None:
            # Nothing to reply to: one message now, and the final one at the end.
            await self._markdown(chat.chat_id, markdown_of(card))
        else:
            await self._stream(stream, markdown_of(card), finish=False)
        return LiveCard(ref=ref, interval=LIVE_INTERVAL)

    async def _stream(self, stream: _Stream, content: str, *, finish: bool) -> None:
        assert stream.frame is not None
        if not stream.stream_id or self._clock() - stream.started > STREAM_SECONDS:
            if stream.stream_id:
                # The platform ends a stream after some minutes: close this one with what it
                # shows already (not the new text, which would show twice), go on in another.
                await self._client.reply_stream(
                    _headers(stream.frame), stream.stream_id, stream.shown, finish=True
                )
            stream.stream_id, stream.started = uuid.uuid4().hex, self._clock()
        await self._client.reply_stream(
            _headers(stream.frame), stream.stream_id, content, finish=finish
        )
        stream.shown = content

    async def update_card(self, message_id: str, card: Card, *, final: bool = False) -> None:
        stream = self._streams.get(message_id)
        if stream is not None:
            if stream.frame is None:
                if final:
                    await self._markdown(stream.chat_id, markdown_of(card))
            else:
                await self._stream(stream, markdown_of(card), finish=final)
            if final:
                self._streams.pop(message_id, None)
            return
        if message_id in self._tapped:
            self._tapped.discard(message_id)
            return  # the tap changed the card already
        chat_id = self._cards.get(message_id)
        if chat_id is not None and message_id.startswith("zy"):
            # A card changes only within 5 s of a tap: a timeout or a cancel is a line instead.
            text = "\n\n".join(part for part in (f"**{card.title}**", *card.blocks[-1:]) if part)
            await self._markdown(chat_id, _fit(text))

    async def react(self, message_id: str, reaction: str) -> None:
        raise NotImplementedError("WeCom has no reactions")  # the runner sends a line instead

    async def download_image(self, image: ImageRef) -> tuple[bytes, str]:
        info = json.loads(image.key)
        data, _ = await self._client.download_file(info["url"], info.get("aeskey") or None)
        return data, image_type(data)


__all__ = ["WeComAdapter", "markdown_of", "parse_card_event", "parse_message", "template_card"]
