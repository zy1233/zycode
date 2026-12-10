"""WeCom (企业微信) smart bot, through the official SDK ``wecom-aibot-python-sdk`` (``aibot``).

The bot keeps one long connection (``wss://openws.work.weixin.qq.com``): the gateway connects
out with the bot's id and secret, and a second connection of the same bot takes the place of
the first one, so one gateway runs per bot. The SDK runs on the gateway's own event loop.

The adapter keeps the connection, not the SDK (``WeComAdapter._supervise``). With SDK 1.0.2 (run
on Windows, 2026-12-03) the SDK reconnects only after an abrupt end. After a normal close (code
1000 or 1001) it sends no event and stays down. When its first reconnect fails, its receive loop
ends with an exception, because nothing listens to its ``error`` event: the process lives on,
and the bot hears nothing. So the adapter tells the SDK to give up (``max_reconnect_attempts=0``)
and opens a new client itself, after 1 s, then 2, 4 ... 30 s. The real server answers a wrong
Bot ID or Secret with an ``error`` event (code 853000) and keeps the socket open, so a sign-in
that is not accepted ends the attempt; the next one comes 60 s later at the earliest.
``websockets`` 15, which the SDK uses, takes the proxy of the system or of the environment by
default, so the connection may run through a proxy. A loss of the network then shows as a close
without a close frame, and a failed attempt as a reset (``_websockets_noise``).

The rules of the platform (the long-connection docs, read 2026-11-29), and what the adapter does:

- A reply goes to a message: it reuses the ``req_id`` of the callback, for 24 hours. The adapter
  keeps the last callback of each chat and replies to it; without one (or an old one) it sends
  proactively (``aibot_send_msg``), which works only in a chat that wrote to the bot first.
- A turn card is a stream reply: each frame carries the whole text (20,480 bytes at most). The
  doc says a stream ends 10 minutes after it started; other sources say about 6. The adapter
  closes it after 5 minutes (``STREAM_SECONDS``) and goes on in a new one. Replies and proactive
  messages share 30 a minute and 1000 an hour per chat: a live card takes an update every 4 s
  (``LIVE_INTERVAL``).
- A stream changes its own message in place. A message that the adapter sends later (an
  approval, a notice) stands below it, so the turn would go on above the approvals, and the
  person would have to scroll up for the result (seen in the first runs on the real platform).
  So after such a message the next update opens a new stream at the bottom, and the old message
  becomes a line that points down (``WeComAdapter._stream``). The docs say that the first frame
  with a new ``stream.id`` makes a new message, and that all replies to one callback use its
  ``req_id`` (read 2026-12-08). If the platform refuses the new message, the turn goes on in the
  old one, as before, and the last update tries once more. A stream is not such a message: two
  live cards in one chat (a turn and a ``/btw``) would else move below each other without end.
- Buttons are a template card (``button_interaction``): its subtitle holds 112 characters, so
  the whole request goes first as Markdown and the buttons follow. A tap
  (``template_card_event``) may change the card within 5 seconds (``aibot_respond_update_msg``),
  and only then: an approval that times out or is cancelled gets a line of its own instead.
- No reactions and no threads: a group has one current session, as a direct chat has.
- An image (direct chats only) is downloaded and decrypted with its own AES key by the SDK.

The connection was tried against the real platform (README, "Not verified"). The button styles
(1 to 4) are taken as 1 = primary, 2 = plain, 3 = danger without a check of how a client shows
them.
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import logging
import re
import time
import uuid
from collections.abc import Callable, Mapping
from dataclasses import dataclass, field
from typing import Any

# At the top, so that a missing extra is the ``pip install`` hint (review of PR 158, 32).
from aibot import WSClient, WSClientOptions

from ..config import PlatformConfig
from ..render.cards import Card
from ..render.text import utf8_len
from ..texts import Texts
from .base import (
    Capabilities,
    Chat,
    ImageRef,
    ImageTooLarge,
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
# The connection (``WeComAdapter._supervise``), in seconds.
RECONNECT_FIRST = 1.0  # the wait before the first new attempt after a loss
RECONNECT_MAX = 30.0  # the longest wait between two attempts
RECONNECT_STABLE = 60.0  # a connection that held this long: the next loss starts at the first wait
REFUSED_WAIT = 60.0  # the wait after a refusal of the Bot ID or Secret, at the least
SIGN_IN_SECONDS = 20.0  # the platform gave no answer to the sign-in in this time
WATCH_SECONDS = 2.0  # how often a quiet connection is looked at: a normal close sends no event
START_SECONDS = 20.0  # how long ``start`` waits for the first attempt to end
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
        text = self._text(message, args)
        if text.startswith("Max reconnect attempts reached"):
            # The adapter reconnects, not the SDK (``max_reconnect_attempts=0``): "giving up" is
            # how the SDK says that it leaves this to us, and the adapter logs the loss itself.
            self._log.debug("%s", text)
            return
        self._log.error("%s", text)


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
    posted: int = 0  # ``WeComAdapter._posted`` of the chat when the current stream began
    moved_failed: bool = False  # the last try to go on below a new message did not work


def _headers(frame: Mapping[str, Any]) -> dict[str, Any]:
    return {"headers": {"req_id": (frame.get("headers") or {}).get("req_id", "")}}


# What the SDK reports when the platform refuses the sign-in: "... (code: 853000)".
_REFUSED = re.compile(r"\(code: (-?\d+)\)\s*$")


def _next_wait(wait: float) -> float:
    """The wait after *wait* seconds between two attempts: twice as long, up to the limit."""
    return min(wait * 2, RECONNECT_MAX)


def _websockets_noise(context: Mapping[str, Any]) -> bool:
    """True for one error that ``websockets`` (15.0.1, and later versions too) raises in a
    callback of the loop when a connection ends before it was made, as when a proxy resets it:
    ``connection_lost`` runs before ``connection_made`` and finds no ``recv_messages`` (issue 1629
    of python-websockets, closed without a change). The attempt has failed anyway, and the SDK
    reports that with an ``error`` event; the error of the callback adds a traceback to the log
    for each failed attempt, and nothing else."""
    error = context.get("exception")
    return (
        isinstance(error, AttributeError)
        and "recv_messages" in str(error)
        and "connection_lost" in str(context.get("message", ""))
    )


@dataclass
class _Link:
    """One connection attempt of one SDK client, and what the SDK told about it."""

    client: Any = None
    signed_in: bool = False  # the platform accepted the Bot ID and the Secret
    ended: bool = False  # the SDK reported a close or an error: this connection is over
    refused: str = ""  # the code of the platform, when it refused the Bot ID or the Secret
    error: str = ""  # the first error that the SDK reported
    dropped: bool = False  # ``disconnect`` was called
    changed: asyncio.Event = field(default_factory=asyncio.Event)  # set at each report

    def sign_in(self) -> None:
        self.signed_in = True
        self.changed.set()

    def close(self, reason: str) -> None:
        self.ended = True
        self.error = self.error or reason
        self.changed.set()

    def fail(self, error: object) -> None:
        text = str(error)
        if not text and isinstance(error, BaseException):
            text = type(error).__name__  # a reset connection has no text: say what it was
        self.ended = True
        if text.startswith("Authentication failed"):
            found = _REFUSED.search(text)
            self.refused = found.group(1) if found else "?"
        if not self.error and not text.startswith("Max reconnect attempts"):
            self.error = text  # the one after it only says that the SDK left the rest to us
        self.changed.set()


class WeComAdapter:
    def __init__(
        self,
        platform: PlatformConfig,
        credentials: Mapping[str, str],
        *,
        client: Any = None,
        make_client: Callable[[], Any] | None = None,
        ws_url: str = "",
        clock: Any = time.monotonic,
    ) -> None:
        """*client* serves the first connection (a test passes one); *make_client* makes each
        later one (the default builds an SDK client); *ws_url* is another endpoint than the
        platform's own (a private deployment, a test server)."""
        self.id = platform.id
        self.capabilities = Capabilities(reactions=False, threads=False, max_card_bytes=18_000)
        self._bot_id = credentials["bot_id"]
        self._secret = credentials["secret"]
        self._ws_url = ws_url
        self._first = client
        self._client = client
        self._new_client: Callable[[], Any] = make_client or self._make_client
        self._clock = clock
        self._sink: InboundSink | None = None
        self._running = False  # the adapter wants a connection (not stopped, not taken over)
        self._up = False  # signed in, and the connection holds
        self._seen_up = False
        self._link: _Link | None = None
        self._supervisor: asyncio.Task[None] | None = None
        self._attempted = asyncio.Event()  # the first attempt has ended, well or badly
        self._wake = asyncio.Event()  # stop or take-over: do not wait for the next attempt
        self._loop: asyncio.AbstractEventLoop | None = None  # where ``_on_loop_error`` is set
        self._loop_handler: Callable[[asyncio.AbstractEventLoop, dict[str, Any]], Any] | None = None
        self._frames: dict[str, tuple[Mapping[str, Any], float]] = {}  # chat -> last callback
        self._streams: dict[str, _Stream] = {}
        # chat -> the messages that the adapter has sent there, other than stream frames. A
        # stream that began before the last of them is above it (``_stream``).
        self._posted: dict[str, int] = {}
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
                # The adapter reconnects (``_supervise``). With the SDK's own reconnect on,
                # two mechanisms would open two connections of one bot, and the platform
                # drops the older one.
                max_reconnect_attempts=0,
                ws_url=self._ws_url,
                logger=SdkLogger(),
            )
        )

    @property
    def connected(self) -> bool:
        """True while the platform has accepted the sign-in and the connection holds."""
        return self._up

    async def start(self, sink: InboundSink) -> None:
        """Start to connect, and wait for the first attempt to end (at most ``START_SECONDS``).

        It returns also when that attempt fails: the adapter goes on in the background."""
        self._sink = sink
        self._running = True
        self._attempted.clear()
        self._wake.clear()
        loop = asyncio.get_running_loop()
        if self._loop is None:
            self._loop, self._loop_handler = loop, loop.get_exception_handler()
            loop.set_exception_handler(self._on_loop_error)
        client = self._first if self._first is not None else self._new_client()
        self._first = None
        self._client = client
        self._supervisor = asyncio.get_running_loop().create_task(
            self._supervise(client), name=f"wecom-{self.id}"
        )
        try:
            await asyncio.wait_for(self._attempted.wait(), START_SECONDS)
        except TimeoutError:
            logger.warning("%s: not connected to WeCom yet; the gateway keeps trying", self.id)

    async def stop(self) -> None:
        self._running = False
        self._sink = None
        self._interrupt()
        task, self._supervisor = self._supervisor, None
        if task is not None:
            task.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await task
        if self._link is not None:
            self._drop(self._link)
        loop, self._loop = self._loop, None
        if loop is not None and loop.get_exception_handler() == self._on_loop_error:
            loop.set_exception_handler(self._loop_handler)  # not a handler set after ours

    def _on_loop_error(self, loop: asyncio.AbstractEventLoop, context: dict[str, Any]) -> None:
        """The handler of the loop for a callback that raised (``set_exception_handler``). The
        known error of ``websockets`` is one DEBUG line; any other error goes where it went
        before."""
        if _websockets_noise(context):
            logger.debug(
                "%s: a callback of websockets failed for a connection that ended before it was "
                "made (known, no harm): %s",
                self.id,
                context["exception"],
            )
        elif self._loop_handler is not None:
            self._loop_handler(loop, context)
        else:
            loop.default_exception_handler(context)

    def _interrupt(self) -> None:
        """Wake whatever waits: the next attempt, or a look at the connection."""
        self._wake.set()
        if self._link is not None:
            self._link.changed.set()

    # -- the connection ------------------------------------------------------------------------

    async def _supervise(self, client: Any) -> None:
        """Keep one connection: connect, watch it, and connect again whenever it ends.

        Each attempt has its own SDK client (the SDK takes ``connect`` once per client, and a
        client that went down has tasks of its own to clean up). The wait between attempts
        doubles up to ``RECONNECT_MAX`` and starts again after a connection that held for
        ``RECONNECT_STABLE``; after a refusal of the Bot ID or Secret it is 60 s at the least.
        Nothing that goes wrong ends this task, except ``stop`` and a take-over.
        """
        delay = RECONNECT_FIRST
        while self._running:
            link = self._link = _Link()
            up_at: float | None = None
            try:
                if client is None:
                    client = self._new_client()
                link.client = self._client = client
                self._wire(client, link)
                await client.connect()
                if await self._sign_in(client, link):
                    up_at = self._clock()
                    self._up = True
                    logger.info(
                        "%s: connected to WeCom%s", self.id, " again" if self._seen_up else ""
                    )
                    self._seen_up = True
                self._attempted.set()
                if up_at is not None:
                    await self._watch(client, link)
            except Exception as exc:  # not ``CancelledError``: ``stop`` ends this task
                link.error = link.error or f"{type(exc).__name__}: {exc}"
                logger.warning("%s: the WeCom connection failed", self.id, exc_info=True)
            finally:
                self._up = False
                self._attempted.set()
                self._drop(link)
            client = None
            if not self._running:
                return
            if up_at is not None and self._clock() - up_at >= RECONNECT_STABLE:
                delay = RECONNECT_FIRST
            wait = max(delay, REFUSED_WAIT) if link.refused else delay
            self._report_loss(link, up_at, wait)
            await self._sleep(wait)
            delay = _next_wait(delay)

    def _wire(self, client: Any, link: _Link) -> None:
        """Listen to *client*, all its events: the SDK raises an exception in its own receive
        loop when an ``error`` event has no listener."""
        client.on("message", self._safely(self._on_message_frame))
        client.on("event.template_card_event", self._safely(self._on_card_event))
        client.on(
            "event.disconnected_event", self._safely(lambda frame: self._on_replaced(frame, link))
        )
        client.on("authenticated", lambda *_: link.sign_in())
        client.on("disconnected", lambda reason="", *_: link.close(str(reason)))
        client.on("error", lambda error="", *_: link.fail(error))

    def _safely(self, handler: Callable[[Any], Any]) -> Callable[[Any], Any]:
        """*handler* for a frame, with no exception out of it. ``pyee`` gives the exception of an
        async handler back to the client as an ``error`` event, and an ``error`` event ends the
        connection (``_Link.fail``): one frame that we cannot handle must not do that."""

        async def run(frame: Any) -> None:
            try:
                await handler(frame)
            except Exception:
                logger.exception("%s: handling a frame failed", self.id)

        return run

    async def _sleep(self, seconds: float) -> None:
        """Wait *seconds* before the next attempt; ``stop`` and a take-over end the wait."""
        with contextlib.suppress(TimeoutError):
            await asyncio.wait_for(self._wake.wait(), seconds)

    @staticmethod
    async def _pause(link: _Link, seconds: float) -> None:
        """Wait up to *seconds*, or until the SDK reports something on *link*."""
        with contextlib.suppress(TimeoutError):
            await asyncio.wait_for(link.changed.wait(), seconds)
        link.changed.clear()

    async def _sign_in(self, client: Any, link: _Link) -> bool:
        """True when the platform accepts the Bot ID and the Secret; False when the attempt fails.

        The real platform answers a wrong Secret with an ``error`` event and keeps the socket
        open (probed 2026-12-03), so ``is_connected`` alone does not tell."""
        loop = asyncio.get_running_loop()
        deadline = loop.time() + SIGN_IN_SECONDS
        while self._running:
            if link.signed_in:
                return True
            if link.ended or not client.is_connected:
                return False
            left = deadline - loop.time()
            if left <= 0:
                link.error = link.error or "no answer to the sign-in"
                return False
            await self._pause(link, min(left, WATCH_SECONDS))
        return False

    async def _watch(self, client: Any, link: _Link) -> None:
        """Return when the connection is over. A normal close (code 1000 or 1001), also one that
        the SDK makes after two missed heartbeat answers, sends no event: look at the socket."""
        while self._running and not link.ended:
            if not client.is_connected:
                link.error = link.error or "the server closed the connection"
                return
            await self._pause(link, WATCH_SECONDS)

    def _report_loss(self, link: _Link, up_at: float | None, wait: float) -> None:
        if not self._running:
            return
        if link.refused:
            logger.error(
                "%s: WeCom refused the Bot ID or the Secret (code %s). Run `zycode-chat setup` "
                "again with the right values, then restart the gateway. Trying again in %.0f s.",
                self.id,
                link.refused,
                wait,
            )
            return
        reason = link.error or (
            "the server closed the connection" if up_at is not None else "no answer"
        )
        logger.warning(
            "%s: the WeCom connection is down (%s); connecting again in %.0f s",
            self.id,
            _short(reason, 160),
            wait,
        )

    @staticmethod
    def _drop(link: _Link) -> None:
        """Close the connection of *link*, once: the SDK warns about a second call."""
        if link.dropped or link.client is None:
            return
        link.dropped = True
        try:
            link.client.disconnect()
        except Exception:
            logger.debug("closing the WeCom connection failed", exc_info=True)

    async def _on_replaced(self, frame: Any, link: _Link | None = None) -> None:
        if link is not None and link is not self._link:
            return  # a late word from a connection that we closed ourselves: not a take-over
        # The adapter would connect again and take the bot back, and the other gateway would do
        # the same: they would push each other off for ever. This one gives way (finding 31).
        logger.error(
            "%s: another connection of this bot took over; this gateway stops using it "
            "(one gateway per bot). Stop the other one and restart this one.",
            self.id,
        )
        self._running = False
        self._sink = None
        self._interrupt()
        if self._link is not None:
            self._drop(self._link)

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

    def _note_post(self, chat_id: str) -> None:
        """Count a message that the adapter sends: it stands below every stream that began before.

        Call it just before the send: the client queues a reply at once, so a stream frame that
        the adapter sends after this call is queued after the message.
        """
        self._posted[chat_id] = self._posted.get(chat_id, 0) + 1

    async def _markdown(self, chat_id: str, content: str) -> None:
        self._note_post(chat_id)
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
        self._note_post(chat_id)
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

    def _moved_text(self) -> str:
        """What the old message of a stream says when the turn goes on below it."""
        texts = getattr(self._sink, "t", None) or Texts()
        return f"> {texts('stream_moved')}"

    async def _move(self, stream: _Stream, content: str, *, finish: bool, posted: int) -> bool:
        """Go on in a new stream at the bottom of the chat; the old message points down.

        The new stream replies to the newest callback of the chat, as the approval does: the
        client sends the replies to one callback in order, so the new message cannot come
        before the approval. False: it did not work, and the old message goes on as before.
        """
        assert stream.frame is not None
        old_id, old_frame = stream.stream_id, stream.frame
        frame, new_id = self._frame_for(stream.chat_id) or old_frame, uuid.uuid4().hex
        try:
            await self._client.reply_stream(_headers(frame), new_id, content, finish=finish)
        except Exception:
            # Nothing else may keep the answer from the person: it shows in the old message,
            # above the approvals, as before this change. The last update tries once more.
            logger.warning(
                "%s: the turn card could not go on below a new message; it stays where it is",
                self.id,
                exc_info=True,
            )
            stream.posted, stream.moved_failed = posted, True
            return False
        stream.stream_id, stream.frame, stream.started = new_id, frame, self._clock()
        stream.posted, stream.moved_failed, stream.shown = posted, False, content
        with contextlib.suppress(Exception):  # the old message must not stop the turn
            await self._client.reply_stream(
                _headers(old_frame), old_id, self._moved_text(), finish=True
            )
        return True

    async def _stream(self, stream: _Stream, content: str, *, finish: bool) -> None:
        assert stream.frame is not None
        posted = self._posted.get(stream.chat_id, 0)
        # A message of the adapter (an approval, a notice) came into the chat after this stream
        # began, so the stream is above it. The turn would go on up there, and its result would
        # be out of sight, above the approvals. So the turn goes on in a new stream at the
        # bottom. After a failed move, only the last update tries again.
        below = posted != stream.posted or (finish and stream.moved_failed)
        if (
            stream.stream_id
            and below
            and await self._move(stream, content, finish=finish, posted=posted)
        ):
            return
        if not stream.stream_id or self._clock() - stream.started > STREAM_SECONDS:
            if stream.stream_id:
                # The platform ends a stream after some minutes: close this one with what it
                # shows already (not the new text, which would show twice), go on in another.
                await self._client.reply_stream(
                    _headers(stream.frame), stream.stream_id, stream.shown, finish=True
                )
            stream.stream_id, stream.started = uuid.uuid4().hex, self._clock()
            stream.posted = posted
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

    def posted_after(self, ref: str) -> bool:
        # ``False`` on purpose: ``_stream`` goes on in a new stream below a later message by
        # itself, because a stream is tied to a callback and must answer the newest one. If the
        # runner moved the card too, a turn would move twice.
        return False

    async def react(self, message_id: str, reaction: str) -> None:
        raise NotImplementedError("WeCom has no reactions")  # the runner sends a line instead

    async def download_image(
        self, image: ImageRef, *, max_bytes: int | None = None
    ) -> tuple[bytes, str]:
        info = json.loads(image.key)
        # The SDK reads and decrypts the whole file, with no limit; the size is checked after
        # (review of PR 158, item 36; named in the README).
        data, _ = await self._client.download_file(info["url"], info.get("aeskey") or None)
        if max_bytes is not None and len(data) > max_bytes:
            raise ImageTooLarge(f"{len(data)} bytes")
        return data, image_type(data)


__all__ = ["WeComAdapter", "markdown_of", "parse_card_event", "parse_message", "template_card"]
