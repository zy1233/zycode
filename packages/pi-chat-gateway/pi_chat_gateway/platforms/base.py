"""What the gateway needs from a chat platform, and what it gets back from one."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass, field
from typing import Protocol

from ..render.cards import Card


@dataclass(frozen=True)
class Chat:
    """Where a message goes. A thread is the id of its first message (empty: no thread)."""

    platform: str
    chat_id: str
    is_dm: bool
    thread_id: str = ""


class ImageTooLarge(ValueError):
    """The image is larger than the gateway takes; its bytes were not all read."""


@dataclass(frozen=True)
class ImageRef:
    """An image of an incoming message, fetched only when the gateway decides to use it."""

    message_id: str
    key: str


@dataclass(frozen=True)
class InboundMessage:
    platform: str
    tenant: str
    chat: Chat
    message_id: str
    sender_id: str
    text: str
    event_id: str = ""
    mentions_bot: bool = False
    images: tuple[ImageRef, ...] = ()
    has_files: bool = False


@dataclass(frozen=True)
class InboundAction:
    """A tap on a button of a card the gateway sent."""

    platform: str
    tenant: str
    actor_id: str
    value: Mapping[str, str]
    message_id: str = ""
    chat_id: str = ""
    event_id: str = ""


@dataclass(frozen=True)
class ActionReply:
    """What the platform shows the person who tapped, and the card to put in place, if any."""

    toast: str = ""
    level: str = "info"  # "info" | "success" | "warning" | "error"
    card: Card | None = None


@dataclass(frozen=True)
class Capabilities:
    reactions: bool = True
    threads: bool = True
    max_card_bytes: int = 20_000
    extra: Mapping[str, object] = field(default_factory=dict)


@dataclass(frozen=True)
class LiveCard:
    """A card the gateway keeps changing (a turn, a ``/btw`` answer), as the platform posted it.

    ``ref`` is what ``update_card`` takes for this card; the gateway stores it and hands it back
    as it is (it may be more than a message id: Feishu streams such a card as a CardKit entity).
    ``interval`` is how often the card takes an update, in seconds; ``None``: the gateway's own
    ``update_interval``.
    """

    ref: str
    interval: float | None = None


class InboundSink(Protocol):
    async def on_message(self, message: InboundMessage) -> None: ...

    async def on_action(self, action: InboundAction) -> ActionReply: ...


class PlatformAdapter(Protocol):
    id: str
    capabilities: Capabilities

    async def start(self, sink: InboundSink) -> None:
        """Connect and keep delivering events to *sink* until ``stop``."""

    async def stop(self) -> None: ...

    async def send_card(self, chat: Chat, card: Card, *, reply_to: str = "") -> str:
        """Post *card*; with *reply_to*, as a reply (in the thread, for a thread). Its id back."""

    async def send_card_to_user(self, user_id: str, card: Card) -> str:
        """Post *card* to the direct chat with *user_id*. Its id back."""

    async def send_live_card(self, chat: Chat, card: Card, *, reply_to: str = "") -> LiveCard:
        """Post a card that will change often; the platform may stream it."""

    async def update_card(self, message_id: str, card: Card, *, final: bool = False) -> None:
        """Put *card* in place of the card *message_id* (a message id, or a ``LiveCard.ref``).

        ``final``: the last change of a live card; a streamed card stops streaming.
        """

    def posted_after(self, ref: str) -> bool:
        """Whether the adapter has posted a message into the chat of the live card *ref* since
        that card was posted. A live card is no such message.

        The card changes in place, so such a message stands below it, and the result of the turn
        would be above it. The runner then posts the card again, below that message
        (``SessionRunner._move_below``). An adapter that keeps its live card last by itself says
        ``False`` (WeCom: ``WeComAdapter._stream``). ``platforms/postlog.py`` has the counting.
        """

    async def react(self, message_id: str, reaction: str) -> None:
        """``reaction`` is ``"queued"``, ``"done"`` or ``"failed"``."""

    async def download_image(
        self, image: ImageRef, *, max_bytes: int | None = None
    ) -> tuple[bytes, str]:
        """The bytes and the MIME type of an image of an incoming message. With
        *max_bytes*, an image larger than that raises ``ImageTooLarge``, before more than
        about *max_bytes* are in memory where the platform's SDK lets the adapter see that."""
