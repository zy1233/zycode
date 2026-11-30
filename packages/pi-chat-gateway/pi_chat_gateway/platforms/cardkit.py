"""Feishu CardKit: live cards that stream (card entities, ``/open-apis/cardkit/v1``).

A live card (a turn, a ``/btw`` answer) is a card entity with ``streaming_mode`` on. The adapter
sends the entity as a message by its ``card_id``, then changes it only through CardKit (the docs
do not say that ``im/v1`` message patch works on an entity's message, so it is never used on
one). When the only change is the text of one Markdown block (the answer while it grows), it goes
out through the stream-text API, and the client types the new end of the text; any other change
replaces the whole card. The last change turns streaming off and puts the final card in place.

What the CardKit docs say (read 2026-11-29), and what this module does about it:

- An entity can be sent once and lives 14 days: one entity per live card.
- Every operation on an entity carries a ``sequence`` strictly larger than the one before
  (int32). An entity of this process counts from 1. An entity of an earlier process (after a
  restart the gateway marks the cards it left open as interrupted) counts from the clock, above
  anything a process counts to. A refused sequence (code 300317) jumps ahead once.
- Streaming mode ends by itself 10 minutes after it was turned on, and streaming text fails
  then (300309). It is turned on again and the text sent once more; if that fails too, the card
  is replaced in full from then on.
- While streaming is on, the chat list shows the summary "[生成中...]"; the final card sets the
  summary (the start of the answer).
- Each API takes 50 calls a second and 1000 a minute per app. A live card takes an update every
  ``STREAM_INTERVAL`` seconds, so the at most three turns that run at once stay inside both.
- The app needs the scope ``cardkit:card:write``. Without it, creating an entity fails, and the
  adapter posts plain cards (updated by message patch, as before) and tries CardKit again after
  ``RETRY_AFTER`` seconds.

Seen working in a live tenant (2026-11-29): creating an entity, stream-text, streaming off and
the final card, the summary while it streams, the fallback on ``99991672`` (scope missing), and an
entity of a killed process closed by the next one. Not seen yet: the 10-minute end of streaming
(300309) and a refused sequence (300317). The tests drive a fake SDK client.
"""

from __future__ import annotations

import asyncio
import json
import logging
import time
from collections.abc import Awaitable, Callable
from dataclasses import dataclass, field
from typing import Any

from lark_oapi.api.cardkit.v1 import Card as EntityCard
from lark_oapi.api.cardkit.v1 import (
    ContentCardElementRequest,
    ContentCardElementRequestBody,
    CreateCardRequest,
    CreateCardRequestBody,
    SettingsCardRequest,
    SettingsCardRequestBody,
    UpdateCardRequest,
    UpdateCardRequestBody,
)

from ..render.cards import Card

logger = logging.getLogger(__name__)

STREAM_INTERVAL = 0.5
RETRY_AFTER = 600.0
REF_PREFIX = "cardkit:"
# Streaming closed (300309) and streaming timed out (200850): the stream-text API gives both the
# same cure, turning streaming on again (review of PR 158, finding 30).
STREAMING_CLOSED = (300309, 200850)
SEQUENCE_REFUSED = 300317
SEQUENCE_JUMP = 100_000
NO_CHANGE = -1
# An entity of an earlier process counts in seconds since this moment: above what that process
# counted to (one per update), and inside an int32 for decades.
_SEQUENCE_EPOCH = 1_700_000_000

# A Card as entity JSON (every element named), with streaming mode on or off.
CardJson = Callable[[Card, bool], str]


class CardKitError(RuntimeError):
    def __init__(self, what: str, response: Any) -> None:
        self.code = getattr(response, "code", None)
        msg = getattr(response, "msg", None)
        super().__init__(f"{what} failed: code={self.code} msg={msg}")


def make_ref(card_id: str, message_id: str) -> str:
    return f"{REF_PREFIX}{card_id}:{message_id}"


def parse_ref(ref: str) -> tuple[str, str] | None:
    """(card id, message id) of a CardKit reference; ``None`` for a plain message id."""
    if not ref.startswith(REF_PREFIX):
        return None
    card_id, _, message_id = ref[len(REF_PREFIX) :].partition(":")
    return (card_id, message_id) if card_id else None


def entity_message(card_id: str) -> str:
    """The ``content`` of an ``interactive`` message that shows the entity *card_id*."""
    return json.dumps({"type": "card", "data": {"card_id": card_id}})


def changed_block(old: Card | None, new: Card) -> int | None:
    """The index of the one block that changed, ``NO_CHANGE``, or ``None``: replace the card.

    The summary does not count: while streaming, the chat list shows the platform's own, and
    the final card sets it.
    """
    if old is None:
        return None
    frame_old = (old.title, old.color, old.note, old.buttons, len(old.blocks))
    frame_new = (new.title, new.color, new.note, new.buttons, len(new.blocks))
    if frame_old != frame_new:
        return None
    changed = [i for i, (a, b) in enumerate(zip(old.blocks, new.blocks, strict=True)) if a != b]
    if not changed:
        return NO_CHANGE
    return changed[0] if len(changed) == 1 else None


@dataclass
class _Entity:
    card_id: str
    message_id: str
    sequence: int = 0
    streaming: bool = True
    shown: Card | None = None  # what the entity shows now, as far as this process knows
    lock: asyncio.Lock = field(default_factory=asyncio.Lock)


class CardKit:
    """The live cards of one Feishu app that are card entities, and the calls that change them."""

    def __init__(
        self,
        client: Any,
        card_json: CardJson,
        *,
        clock: Callable[[], float] = time.monotonic,
        wall_clock: Callable[[], float] = time.time,
    ) -> None:
        self._client = client
        self._card_json = card_json
        self._clock = clock
        self._wall_clock = wall_clock
        self._entities: dict[str, _Entity] = {}
        self._retry_at = float("-inf")

    # -- whether to use it ---------------------------------------------------------------------

    def usable(self) -> bool:
        return self._clock() >= self._retry_at

    def failed(self, error: BaseException) -> None:
        """Creating an entity failed: post plain cards for a while."""
        self._retry_at = self._clock() + RETRY_AFTER
        logger.warning(
            "CardKit is not usable (%s): live cards are plain cards for the next %d minutes. "
            "Streaming needs the app scope cardkit:card:write.",
            error,
            int(RETRY_AFTER // 60),
        )

    # -- an entity's life ----------------------------------------------------------------------

    async def create(self, card: Card) -> str:
        """A new entity that shows *card*, streaming. Its ``card_id`` back."""
        body = CreateCardRequestBody.builder().type("card_json").data(self._card_json(card, True))
        request = CreateCardRequest.builder().request_body(body.build()).build()
        response = await self._client.cardkit.v1.card.acreate(request)
        card_id = getattr(getattr(response, "data", None), "card_id", None)
        if not response.success() or not card_id:
            raise CardKitError("creating a card entity", response)
        return str(card_id)

    def adopt(self, card_id: str, message_id: str, card: Card) -> str:
        """The entity is in a message now: keep track of it. Its reference back."""
        ref = make_ref(card_id, message_id)
        self._entities[ref] = _Entity(card_id, message_id, shown=card)
        return ref

    async def update(self, ref: str, card: Card, *, final: bool) -> None:
        entity = self._entity(ref)
        async with entity.lock:
            if not final:
                await self._change(entity, card)
                return
            try:
                await self._finish(entity, card)
            finally:
                self._entities.pop(ref, None)

    def _entity(self, ref: str) -> _Entity:
        entity = self._entities.get(ref)
        if entity is None:
            ids = parse_ref(ref)
            if ids is None:
                raise ValueError(f"not a CardKit card: {ref!r}")
            # One of an earlier process: what it showed and its last sequence are unknown.
            start = max(0, int(self._wall_clock()) - _SEQUENCE_EPOCH)
            entity = _Entity(ids[0], ids[1], sequence=start)
            self._entities[ref] = entity
        return entity

    async def _change(self, entity: _Entity, card: Card) -> None:
        index = changed_block(entity.shown, card)
        if index == NO_CHANGE:
            return
        if (
            index is not None
            and entity.streaming
            and card.blocks[index]
            and await self._stream(entity, index, card.blocks[index])
        ):
            entity.shown = card
            return
        await self._replace(entity, card, streaming=entity.streaming)
        entity.shown = card

    async def _stream(self, entity: _Entity, index: int, text: str) -> bool:
        """Stream the text of block *index*. ``False``: replace the card instead."""
        element_id = f"b{index}"
        try:
            await self._stream_text(entity, element_id, text)
            return True
        except CardKitError as exc:
            if exc.code not in STREAMING_CLOSED:
                logger.info("streaming text failed (%s); replacing the card", exc)
                return False
        # Streaming mode ends by itself 10 minutes after it was turned on: turn it on again.
        try:
            await self._settings(entity, streaming=True)
            await self._stream_text(entity, element_id, text)
            return True
        except CardKitError as exc:
            logger.info("turning streaming on again failed (%s); replacing from now on", exc)
            entity.streaming = False
            return False

    async def _finish(self, entity: _Entity, card: Card) -> None:
        if entity.streaming:
            try:
                await self._settings(entity, streaming=False)
            except CardKitError as exc:
                logger.info("turning streaming off failed (%s)", exc)
            entity.streaming = False
        await self._replace(entity, card, streaming=False)
        entity.shown = card

    # -- the calls -----------------------------------------------------------------------------

    async def _stream_text(self, entity: _Entity, element_id: str, text: str) -> None:
        def call(sequence: int) -> Awaitable[Any]:
            body = ContentCardElementRequestBody.builder().content(text).sequence(sequence)
            request = (
                ContentCardElementRequest.builder()
                .card_id(entity.card_id)
                .element_id(element_id)
                .request_body(body.build())
                .build()
            )
            return self._client.cardkit.v1.card_element.acontent(request)

        await self._call(entity, "streaming text", call)

    async def _replace(self, entity: _Entity, card: Card, *, streaming: bool) -> None:
        data = self._card_json(card, streaming)

        def call(sequence: int) -> Awaitable[Any]:
            new_card = EntityCard.builder().type("card_json").data(data).build()
            body = UpdateCardRequestBody.builder().card(new_card).sequence(sequence).build()
            request = UpdateCardRequest.builder().card_id(entity.card_id).request_body(body).build()
            return self._client.cardkit.v1.card.aupdate(request)

        await self._call(entity, "updating a card entity", call)

    async def _settings(self, entity: _Entity, *, streaming: bool) -> None:
        settings = json.dumps({"config": {"streaming_mode": streaming}})

        def call(sequence: int) -> Awaitable[Any]:
            body = SettingsCardRequestBody.builder().settings(settings).sequence(sequence).build()
            request = (
                SettingsCardRequest.builder().card_id(entity.card_id).request_body(body).build()
            )
            return self._client.cardkit.v1.card.asettings(request)

        await self._call(entity, "setting streaming mode", call)

    async def _call(
        self, entity: _Entity, what: str, call: Callable[[int], Awaitable[Any]]
    ) -> None:
        """One operation with the next sequence; once more, further on, if the entity refuses it."""
        for attempt in range(2):
            entity.sequence += 1
            response = await call(entity.sequence)
            if response.success():
                return
            error = CardKitError(what, response)
            if error.code != SEQUENCE_REFUSED or attempt:
                raise error
            # The entity has seen a larger sequence than ours (one of an earlier process).
            entity.sequence += SEQUENCE_JUMP
