"""Slack, through the official SDK ``slack_sdk`` (Socket Mode: the gateway connects out).

Events, slash commands and button taps come over the Socket Mode connection (app-level token
``xapp-...``, scope ``connections:write``); everything else goes through the Web API with the
bot token (``xoxb-...``). Every envelope is acknowledged at once (Slack wants it within 3
seconds), then handled.

What the gateway uses:

- direct messages to the app (``message.im``) and @mentions in a channel (``app_mention``); a
  mention starts a thread, and the session is that thread (``thread_ts``);
- slash commands, one for each gateway command: ``/zycode-new`` is ``/new`` (``commands.py``).
  Slack reads any message that starts with ``/`` as a command of its own, so a plain ``/new`` in
  a direct message never reaches the app, and a command of the app cannot be given in a thread
  at all. Slack shows the commands of the app when the person types ``/``, which is what the
  platforms without commands (WeCom) lack. The gateway takes them from the direct message with
  the app only; anywhere else the answer is a hint (shown to that person only);
- cards as Block Kit messages: a header, ``mrkdwn`` sections (3000 characters at most each),
  a context line, and buttons (``block_actions`` over Socket Mode). Posted with
  ``unfurl_links`` and ``unfurl_media`` off. A turn card is updated with ``chat.update`` every
  1.5 s at most (``chat.update`` is Tier 3, about 50 a minute per workspace). A message that
  the adapter posts after a turn card (an approval, a notice) stands below it: ``posted_after``
  says so, from a count of the messages posted in each channel and thread (``postlog.py``),
  and the runner then posts the card again at the bottom;
- reactions for a steer (⏳ ``hourglass_flowing_sand``, ✅ ``white_check_mark``, ❌ ``x``);
- images of a message (``files[]``), downloaded with the bot token from Slack's own hosts only.

Not used yet: the streaming API (``chat.startStream``), which works in threads, ends after 10
minutes and 12,000 characters, and needs recipient ids in channels. Not run against a live
workspace yet.
"""

from __future__ import annotations

import asyncio
import json
import logging
import re
from collections.abc import Mapping
from typing import Any
from urllib.parse import urlparse

# At the top, so that a missing extra is the ``pip install`` hint of ``kinds.make_adapter``,
# not a traceback later (review of PR 158, finding 32).
import aiohttp
from slack_sdk.http_retry.builtin_async_handlers import AsyncRateLimitErrorRetryHandler
from slack_sdk.socket_mode.aiohttp import SocketModeClient
from slack_sdk.socket_mode.response import SocketModeResponse
from slack_sdk.web.async_client import AsyncWebClient

from ..commands import COMMANDS, NATIVE_PREFIX, native_command
from ..config import PlatformConfig
from ..render.cards import Card
from ..render.text import code_spans, split_markdown
from ..texts import Texts
from .base import (
    ActionReply,
    Capabilities,
    Chat,
    ImageRef,
    ImageTooLarge,
    InboundAction,
    InboundMessage,
    InboundSink,
    LiveCard,
)
from .postlog import PostLog

logger = logging.getLogger(__name__)

# ``chat.update`` is about 50 calls a minute per workspace, and three turns may run at once:
# 20 a minute per card (review of PR 158, finding 34).
LIVE_INTERVAL = 3.0
SECTION_BYTES = 2900  # a section holds 3000 characters; bytes are counted, which is stricter
SECTION_CHARS = 3000  # after the escape: 3001 gives ``invalid_blocks`` for the whole message
MAX_BLOCKS = 50
HEADER_CHARS = 150
BUTTON_TEXT_CHARS = 75
REACTIONS = {"queued": "hourglass_flowing_sand", "done": "white_check_mark", "failed": "x"}
BUTTON_STYLES = ("primary", "danger")
FILE_HOSTS = (".slack.com", ".slack-edge.com")


# -- text ---------------------------------------------------------------------------------------

_FENCE = re.compile(r"^(\s*)(`{3,})([^`]*)$")
_BOLD = re.compile(r"\*\*(.+?)\*\*|__(.+?)__")
_STRIKE = re.compile(r"~~(.+?)~~")
_HEADING = re.compile(r"^#{1,6}\s+(.*)$")


def _escape(text: str) -> str:
    """Slack reads ``&``, ``<`` and ``>`` as markup (``<!channel>``, ``<@U...>``): escape them."""
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def _prose(text: str) -> str:
    text = _BOLD.sub(lambda m: f"*{m.group(1) or m.group(2)}*", text)
    return _STRIKE.sub(r"~\1~", text)


def _line(line: str) -> str:
    heading = _HEADING.match(line)
    if heading:
        return f"*{_escape(heading.group(1)).strip()}*"
    out, last = [], 0
    for start, end in code_spans(line):  # one pass; a regular expression was quadratic (N2)
        out.append(_prose(_escape(line[last:start])))
        out.append(_escape(line[start:end]))
        last = end
    out.append(_prose(_escape(line[last:])))
    return "".join(out)


def mrkdwn(markdown: str) -> str:
    """Markdown (already sanitized: links and images are code) as Slack ``mrkdwn``.

    ``**bold**`` becomes ``*bold*``, a heading a bold line, ``~~x~~`` ``~x~``; a code fence
    loses its language (Slack would show it as text); ``&``, ``<`` and ``>`` are escaped
    everywhere, so no text of the agent becomes a mention or a link.
    """
    out: list[str] = []
    fence = ""
    for line in markdown.split("\n"):
        match = _FENCE.match(line)
        if match and (not fence or match.group(2).startswith(fence)):
            if fence:
                out.append(f"{match.group(1)}```")
                fence = ""
            else:
                out.append(f"{match.group(1)}```")
                fence = match.group(2)
            continue
        out.append(_escape(line) if fence else _line(line))
    return "\n".join(out)


def _plain(text: str, limit: int) -> str:
    text = text.replace("\n", " ").strip() or " "
    return text if len(text) <= limit else text[: limit - 1] + "…"


# -- cards --------------------------------------------------------------------------------------


def blocks_of(card: Card) -> tuple[list[dict[str, Any]], str]:
    """A ``Card`` as Block Kit blocks, and the text for notifications."""
    blocks: list[dict[str, Any]] = [
        {"type": "header", "text": {"type": "plain_text", "text": _plain(card.title, HEADER_CHARS)}}
    ]
    for block in card.blocks:
        for text in _sections(block, SECTION_BYTES):
            blocks.append({"type": "section", "text": {"type": "mrkdwn", "text": text}})
    if card.note:
        blocks.append(
            {"type": "context", "elements": [{"type": "mrkdwn", "text": mrkdwn(card.note)}]}
        )
    if card.buttons:
        elements = []
        for index, button in enumerate(card.buttons):
            element: dict[str, Any] = {
                "type": "button",
                "action_id": f"zycode_{index}",
                "text": {"type": "plain_text", "text": _plain(button.label, BUTTON_TEXT_CHARS)},
                "value": json.dumps(dict(button.value), separators=(",", ":")),
            }
            if button.style in BUTTON_STYLES:
                element["style"] = button.style
            elements.append(element)
        blocks.append({"type": "actions", "elements": elements})
    if len(blocks) > MAX_BLOCKS:
        # Keep the header, the end (the buttons, the note) and as much text as fits.
        tail = [b for b in blocks[-2:] if b["type"] in ("actions", "context")]
        keep = MAX_BLOCKS - len(tail) - 1
        blocks = [
            *blocks[:keep],
            {"type": "section", "text": {"type": "mrkdwn", "text": "…"}},
            *tail,
        ]
    # The text of notifications and push is mrkdwn too: ``<!channel>`` there would ping.
    return blocks, _plain(_escape(card.summary or card.title), 3000)


def _sections(block: str, budget: int) -> list[str]:
    """*block* as section texts of at most ``SECTION_CHARS`` characters each, measured after
    the conversion: the escape makes ``&`` five characters and ``<`` and ``>`` four."""
    out: list[str] = []
    for piece in split_markdown(block, budget):
        if not piece.strip():
            continue
        text = mrkdwn(piece)
        if len(text) > SECTION_CHARS and budget > 256:
            out.extend(_sections(piece, budget // 2))
        else:
            out.append(text[:SECTION_CHARS])
    return out


# -- ids ----------------------------------------------------------------------------------------


def message_ref(channel: str, ts: str) -> str:
    return f"{channel}:{ts}"


def parse_ref(ref: str) -> tuple[str, str]:
    channel, _, ts = ref.partition(":")
    return channel, ts


# -- events -------------------------------------------------------------------------------------

_MENTION = re.compile(r"<@([A-Z0-9]+)(?:\|[^>]*)?>")
_LINK = re.compile(r"<((?:https?|mailto):[^|>]+)(?:\|([^>]*))?>")


def _incoming_text(text: str, bot_user_id: str) -> str:
    def mention(match: re.Match[str]) -> str:
        return "" if match.group(1) == bot_user_id else f"@{match.group(1)}"

    text = _MENTION.sub(mention, text)
    text = _LINK.sub(lambda m: f"{m.group(2)} ({m.group(1)})" if m.group(2) else m.group(1), text)
    text = text.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
    return re.sub(r"[ \t]{2,}", " ", text).strip()


def parse_event(
    payload: Mapping[str, Any], *, platform_id: str, bot_user_id: str
) -> InboundMessage | None:
    """An ``events_api`` payload as a message for the gateway; ``None`` for anything else."""
    event = payload.get("event") or {}
    kind = event.get("type")
    if kind == "message":
        if event.get("channel_type") != "im":
            return None  # channels come as app_mention
        if event.get("subtype") not in (None, "file_share"):
            return None  # edits, deletions, joins, bot messages
    elif kind != "app_mention":
        return None
    user = event.get("user") or ""
    if not user or event.get("bot_id") or user == bot_user_id:
        return None
    channel = event.get("channel") or ""
    ts = event.get("ts") or ""
    is_dm = kind == "message"
    thread_ts = event.get("thread_ts") or ""
    thread_id = message_ref(channel, thread_ts) if thread_ts and not is_dm else ""
    message_id = message_ref(channel, ts)
    images, has_files = [], False
    for file in event.get("files") or []:
        url = file.get("url_private_download") or file.get("url_private") or ""
        if str(file.get("mimetype", "")).startswith("image/") and url:
            images.append(ImageRef(message_id, url))
        else:
            has_files = True
    return InboundMessage(
        platform=platform_id,
        tenant=str(payload.get("team_id") or event.get("team") or ""),
        chat=Chat(platform_id, channel, is_dm, thread_id),
        message_id=message_id,
        sender_id=user,
        text=_incoming_text(event.get("text") or "", bot_user_id),
        event_id=str(payload.get("event_id") or message_id),
        mentions_bot=True,  # a direct message, or an app_mention
        images=tuple(images),
        has_files=has_files,
    )


def manifest_commands() -> list[dict[str, Any]]:
    """``features.slash_commands`` of the app manifest: ``/zycode-<name>`` for each command.

    The README holds the same list in the manifest that it shows (a test compares them). No
    ``url``: Socket Mode delivers the commands. ``should_escape`` is off: a project name or a
    question is plain text, and Slack must not turn ``@name`` into ``<@U...>``.
    """
    out: list[dict[str, Any]] = []
    for spec in COMMANDS:
        entry: dict[str, Any] = {
            "command": f"/{NATIVE_PREFIX}{spec.name}",
            "description": spec.summary,
            "should_escape": False,
        }
        if spec.usage:
            entry["usage_hint"] = spec.usage
        out.append(entry)
    return out


def _is_direct(channel_id: str) -> bool:
    """The ids of direct messages start with ``D`` (``C``: channel, ``G``: private group)."""
    return channel_id.startswith("D")


def parse_slash(payload: Mapping[str, Any], *, platform_id: str) -> InboundMessage | None:
    """A ``slash_commands`` payload as the message that the gateway would get by typed text.

    ``/zycode-new`` becomes ``/new``. Only the direct message with the app takes commands this
    way: Slack does not allow a slash command in a thread, and the session of a channel is a
    thread. ``None``: not a command of ours, or not in a direct message.
    """
    name = native_command(str(payload.get("command") or ""))
    channel = str(payload.get("channel_id") or "")
    user = str(payload.get("user_id") or "")
    if name is None or not user or not _is_direct(channel):
        return None
    trigger = str(payload.get("trigger_id") or "")
    text = str(payload.get("text") or "").strip()
    return InboundMessage(
        platform=platform_id,
        tenant=str(payload.get("team_id") or ""),
        chat=Chat(platform_id, channel, True, ""),
        message_id=message_ref(channel, f"cmd-{trigger}"),
        sender_id=user,
        text=f"/{name} {text}".strip(),
        event_id=f"cmd:{trigger}",
        mentions_bot=True,
    )


def parse_action(payload: Mapping[str, Any], *, platform_id: str) -> InboundAction | None:
    """A ``block_actions`` payload (a tap on a button of ours) for the gateway."""
    if payload.get("type") != "block_actions":
        return None
    actions = payload.get("actions") or []
    if not actions:
        return None
    try:
        value = json.loads(actions[0].get("value") or "")
    except ValueError:
        return None
    if not isinstance(value, dict):
        return None
    user = payload.get("user") or {}
    team = payload.get("team") or {}
    channel = (payload.get("channel") or {}).get("id") or ""
    container = payload.get("container") or {}
    ts = container.get("message_ts") or ""
    return InboundAction(
        platform=platform_id,
        tenant=str(team.get("id") or user.get("team_id") or ""),
        actor_id=str(user.get("id") or ""),
        value={str(k): str(v) for k, v in value.items()},
        message_id=message_ref(channel or container.get("channel_id", ""), ts),
        chat_id=channel,
        event_id=str(payload.get("trigger_id") or f"{channel}:{ts}:{actions[0].get('action_ts')}"),
    )


# -- the adapter --------------------------------------------------------------------------------


class SlackAdapter:
    def __init__(
        self,
        platform: PlatformConfig,
        credentials: Mapping[str, str],
        *,
        web_client: Any = None,
        socket_client: Any = None,
    ) -> None:
        self.id = platform.id
        self.capabilities = Capabilities(reactions=True, threads=True, max_card_bytes=12_000)
        self._bot_token = credentials["bot_token"]
        self._app_token = credentials["app_token"]
        if web_client is None:
            web_client = AsyncWebClient(
                token=self._bot_token,
                retry_handlers=[AsyncRateLimitErrorRetryHandler(max_retry_count=2)],
            )
        self._web = web_client
        self._socket = socket_client
        self._sink: InboundSink | None = None
        self._tasks: set[asyncio.Task[Any]] = set()
        self.bot_user_id = ""
        self.team_id = ""
        # What was posted in each channel or thread, and where each live card stands in that
        # count: ``posted_after`` tells the runner when a card has to go below a later message.
        self._log = PostLog()

    # -- life cycle ----------------------------------------------------------------------------

    async def check(self) -> str:
        """``user (U...) in team``: the bot token works."""
        auth = await self._web.auth_test()
        self.bot_user_id = str(auth.get("user_id") or "")
        self.team_id = str(auth.get("team_id") or "")
        return f"{auth.get('user')} ({self.bot_user_id}) in {auth.get('team')} ({self.team_id})"

    async def start(self, sink: InboundSink) -> None:
        self._sink = sink
        for attempt in range(2):
            try:
                await self.check()
                break
            except Exception:
                if attempt:
                    logger.warning("%s: auth.test failed; mentions are not recognized", self.id)
                else:
                    await asyncio.sleep(2.0)
        if self._socket is None:
            self._socket = SocketModeClient(app_token=self._app_token, web_client=self._web)
        self._socket.socket_mode_request_listeners.append(self._on_request)
        await self._socket.connect()

    async def stop(self) -> None:
        self._sink = None
        if self._socket is not None:
            close = getattr(self._socket, "close", None)
            if close is not None:
                await close()

    # -- what comes in -------------------------------------------------------------------------

    async def _on_request(self, client: Any, req: Any) -> None:
        """Acknowledge at once, then handle the envelope in its own task."""
        await self._ack(req, self._slash_hint(req))
        task = asyncio.get_running_loop().create_task(self.handle(req))
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)

    async def _ack(self, req: Any, payload: dict[str, str] | None = None) -> None:
        await self._socket.send_socket_mode_response(
            SocketModeResponse(envelope_id=req.envelope_id, payload=payload)
        )

    def _slash_hint(self, req: Any) -> dict[str, str] | None:
        """The answer to a slash command that the gateway does not take (only its sender sees it).

        The answer is the acknowledgement itself, as Slack wants it within 3 seconds. A command
        that the gateway takes gets an empty acknowledgement: its answer is a card in the chat.
        """
        if req.type != "slash_commands":
            return None
        payload = req.payload or {}
        command = str(payload.get("command") or "")
        texts = getattr(self._sink, "t", None) or Texts("en")
        if native_command(command) is None:
            text = texts("slash_unknown", command=command)
        elif not _is_direct(str(payload.get("channel_id") or "")):
            text = texts("slash_not_here")
        else:
            return None
        return {"response_type": "ephemeral", "text": _escape(text)}

    async def handle(self, req: Any) -> None:
        sink = self._sink
        if sink is None:
            return
        try:
            if req.type == "events_api":
                message = parse_event(
                    req.payload, platform_id=self.id, bot_user_id=self.bot_user_id
                )
                if message is not None:
                    await sink.on_message(message)
            elif req.type == "slash_commands":
                message = parse_slash(req.payload, platform_id=self.id)
                if message is not None:
                    await sink.on_message(message)
            elif req.type == "interactive":
                action = parse_action(req.payload, platform_id=self.id)
                if action is not None:
                    reply = await sink.on_action(action)
                    await self._apply(action, reply)
        except Exception:
            logger.exception("%s: handling a Slack %s envelope failed", self.id, req.type)

    async def _apply(self, action: InboundAction, reply: ActionReply) -> None:
        """What the gateway answers a tap with: the card in place, and a warning for the tapper."""
        if reply.card is not None and action.message_id:
            await self.update_card(action.message_id, reply.card)
        if reply.toast and reply.level in ("warning", "error") and action.chat_id:
            await self._web.chat_postEphemeral(
                channel=action.chat_id, user=action.actor_id, text=reply.toast
            )

    # -- sending -------------------------------------------------------------------------------

    async def _post(
        self, channel: str, card: Card, thread_ts: str = "", *, live: bool = False
    ) -> tuple[str, int]:
        """The reference of the new message, and the count of the place from before the request.

        A live card is no message that buries another live card: it is not counted.
        """
        blocks, text = blocks_of(card)
        kwargs: dict[str, Any] = {}
        if thread_ts:
            kwargs["thread_ts"] = thread_ts
        before = self._log.count((channel, thread_ts))
        response = await self._web.chat_postMessage(
            channel=channel,
            blocks=blocks,
            text=text,
            unfurl_links=False,
            unfurl_media=False,
            **kwargs,
        )
        if not live:
            # The channel that Slack names: a user id opens the direct message with that user.
            self._log.posted((str(response["channel"]), thread_ts))
        return message_ref(str(response["channel"]), str(response["ts"])), before

    def _thread_ts(self, chat: Chat) -> str:
        # A reply in a thread names the thread's first message, never a reply in it.
        return parse_ref(chat.thread_id)[1] if chat.thread_id else ""

    async def send_card(self, chat: Chat, card: Card, *, reply_to: str = "") -> str:
        ref, _ = await self._post(chat.chat_id, card, self._thread_ts(chat))
        return ref

    async def send_card_to_user(self, user_id: str, card: Card) -> str:
        ref, _ = await self._post(user_id, card)  # posting to a user id opens the direct message
        return ref

    async def send_live_card(self, chat: Chat, card: Card, *, reply_to: str = "") -> LiveCard:
        thread_ts = self._thread_ts(chat)
        ref, before = await self._post(chat.chat_id, card, thread_ts, live=True)
        self._log.began(ref, (chat.chat_id, thread_ts), before)
        return LiveCard(ref=ref, interval=LIVE_INTERVAL)

    async def update_card(self, message_id: str, card: Card, *, final: bool = False) -> None:
        channel, ts = parse_ref(message_id)
        blocks, text = blocks_of(card)
        await self._web.chat_update(channel=channel, ts=ts, blocks=blocks, text=text)
        if final:
            self._log.ended(message_id)

    def posted_after(self, ref: str) -> bool:
        return self._log.posted_after(ref)

    async def react(self, message_id: str, reaction: str) -> None:
        name = REACTIONS.get(reaction)
        if name is None:
            return
        channel, ts = parse_ref(message_id)
        await self._web.reactions_add(channel=channel, timestamp=ts, name=name)
        if reaction != "queued":
            try:  # one state per message: the hourglass goes once the outcome is on
                await self._web.reactions_remove(
                    channel=channel, timestamp=ts, name=REACTIONS["queued"]
                )
            except Exception:
                logger.debug("taking the hourglass off failed", exc_info=True)

    async def download_image(
        self, image: ImageRef, *, max_bytes: int | None = None
    ) -> tuple[bytes, str]:
        host = urlparse(image.key).hostname or ""
        if urlparse(image.key).scheme != "https" or not host.endswith(FILE_HOSTS):
            # The bot token goes to Slack only; a file shared from elsewhere is not fetched.
            raise ValueError(f"not a Slack file: {host}")
        headers = {"Authorization": f"Bearer {self._bot_token}"}
        async with (
            aiohttp.ClientSession() as session,
            session.get(image.key, headers=headers, allow_redirects=False) as response,
        ):
            response.raise_for_status()
            mime = response.headers.get("Content-Type", "").split(";")[0].strip()
            if not mime.startswith("image/"):
                raise ValueError(f"not an image: {mime or 'no type'}")
            if max_bytes is None:
                return await response.read(), mime
            # The size before the body, then the body in parts: an image that is too large is
            # never all in memory (review of PR 158, item 36).
            if (response.content_length or 0) > max_bytes:
                raise ImageTooLarge(f"{response.content_length} bytes")
            data = bytearray()
            async for part in response.content.iter_chunked(64 * 1024):
                data += part
                if len(data) > max_bytes:
                    raise ImageTooLarge(f"more than {max_bytes} bytes")
            return bytes(data), mime
