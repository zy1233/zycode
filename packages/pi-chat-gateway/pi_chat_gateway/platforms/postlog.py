"""Which live cards still stand last in their chat.

A live card (a turn) changes in place. A message that the adapter posts after it stands below it,
so the answer of the card ends up above that message: an approval, a notice, the answer to a
command. ``PostLog`` counts what an adapter posts in each place, and keeps the count that each
live card was posted at. ``posted_after`` then says whether a message came after the card; the
runner posts the card again, below that message (``SessionRunner._move_below``).

A place is a chat, or a thread of a chat: the platforms show a thread apart from its chat.
Slack, Feishu and the fake platform of the tests use it. WeCom does not: its adapter moves a
stream itself.
"""

from __future__ import annotations

# (chat id, thread id); an empty thread id: the chat itself.
Place = tuple[str, str]


class PostLog:
    def __init__(self) -> None:
        self._posted: dict[Place, int] = {}
        self._live: dict[str, tuple[Place, int]] = {}

    def count(self, place: Place) -> int:
        """What was posted in *place* so far. Read it *before* a live card is posted."""
        return self._posted.get(place, 0)

    def posted(self, place: Place) -> None:
        """A message went into *place* (the platform has taken it). A live card is no message."""
        self._posted[place] = self._posted.get(place, 0) + 1

    def began(self, ref: str, place: Place, count: int) -> None:
        """The live card *ref* is in *place*. *count* is ``count(place)`` from before the request:
        a message that comes in while the card is on its way may stand above it."""
        self._live[ref] = (place, count)

    def ended(self, ref: str) -> None:
        """The last update of the live card *ref* is done."""
        self._live.pop(ref, None)

    def posted_after(self, ref: str) -> bool:
        live = self._live.get(ref)
        return live is not None and self._posted.get(live[0], 0) > live[1]
