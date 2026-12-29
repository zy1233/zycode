"""OpenRouter's ``reasoning_details``: the thinking of a model as structured entries.

Some models show only a summary of their thinking, or none. The thinking itself comes as an
encrypted entry (``reasoning.encrypted``), and only that entry gives the model its thinking back.
With ``Model.replay_reasoning`` on, or not set and the endpoint is OpenRouter, an answer keeps its
entries (``AssistantMessage.reasoningReplay``) and the later requests carry them, unchanged and in
their order, as pi's ``openai-completions`` does. Such a message sends no ``reasoning_content``:
its text is only a part of the thinking.

An entry is of use only to the service that made it, so it goes back only to the same model at the
same address. Behind that address, a gateway can still move a chat to another host, which cannot
open the entry of the first one and answers 400. The request is then sent one more time without the
entries, and the entries made before it stay out of the later requests.

``crates/zycode-llm/src/reasoning_details.rs`` is the same for ``pi-rust``. Both read the cases in
``tests/conformance/providers/reasoning_details.json``.
"""

from __future__ import annotations

import json
import math
from dataclasses import dataclass
from typing import Any

from pi_agent_core.adapters.openrouter import is_openrouter
from pi_agent_core.messages import AssistantMessage
from pi_agent_core.types import Model

REASONING_DETAILS = "reasoning_details"

# After so many refusals the entries stay out until the process ends.
MAX_REFUSALS = 3

# The field that holds the content of an entry, for the types that this file knows.
_PAYLOAD = {
    "reasoning.text": "text",
    "reasoning.summary": "summary",
    "reasoning.encrypted": "data",
}

# The entries that refused requests carried, by address and model: how often, and the time (ms)
# before which an answer's entries stay out.
_REFUSED: dict[tuple[str, str], tuple[int, float]] = {}


def service_address(model: Model) -> str | None:
    """The address of the service of *model*, in one form.

    No user name, no query, no ``/`` at the end, lower case. None with no ``base_url``: the
    default addresses give no entries.
    """
    url = (model.base_url or "").strip()
    scheme, separator, rest = url.partition("://")
    if separator:
        for mark in "?#":
            rest = rest.partition(mark)[0]
        host, slash, path = rest.partition("/")
        url = f"{scheme}://{host.rpartition('@')[2]}{slash}{path}"
    return url.rstrip("/").lower() or None


def details_by_default(model: Model) -> bool:
    """Whether a model entry with no ``replay_reasoning`` sends the ``reasoning_details`` back.

    Only to OpenRouter, which documents that they go back unchanged. Its answers bring them for
    the models that show only a summary too. The text of a message without them stays out: nothing
    says whether it is the thinking or a summary.
    """
    return (
        model.replay_reasoning is None
        and model.provider.lower() in ("openai", "deepseek")
        and is_openrouter(model.base_url)
    )


class Collector:
    """The entries of one answer, from the pieces of its stream."""

    def __init__(self) -> None:
        self.entries: list[dict[str, Any]] = []

    def add(self, delta: Any) -> None:
        """Add the ``reasoning_details`` of one delta.

        Pieces of text and of a summary with the same ``index`` that follow each other are one
        entry (``appendOpenAIReasoningDetail`` of pi-ai). Each other entry, also of an unknown
        type, stays as it is.
        """
        if not isinstance(delta, list):
            return
        for piece in delta:
            if isinstance(piece, dict) and isinstance(piece.get("type"), str):
                self._add_piece(dict(piece))

    def _add_piece(self, piece: dict[str, Any]) -> None:
        kind = piece["type"]
        field = _PAYLOAD.get(kind)
        if field is not None and not isinstance(piece.get(field), str):
            # The last piece of a text can bring only its signature.
            signature = piece.get("signature")
            if kind != "reasoning.text" or not (isinstance(signature, str) and signature):
                return
            piece[field] = ""
        last = self.entries[-1] if self.entries else None
        if (
            field is not None
            and kind != "reasoning.encrypted"
            and last is not None
            and last["type"] == kind
            and _same_index(last, piece)
        ):
            last[field] += piece[field]
            for key, value in piece.items():
                # A field that the entry lacks comes from the piece.
                if key != field and value is not None and last.get(key) in (None, ""):
                    last[key] = value
            return
        self.entries.append(piece)

    def finish(self, endpoint: str) -> dict[str, Any] | None:
        """What the message keeps (``reasoningReplay``), or None when the answer had no entry."""
        return {"endpoint": endpoint, "details": self.entries} if self.entries else None


def _same_index(one: dict[str, Any], two: dict[str, Any]) -> bool:
    a, b = one.get("index"), two.get("index")
    return a is None or b is None or a == b


@dataclass(frozen=True)
class Gate:
    """Which messages of a request can bring their entries."""

    endpoint: str
    model_id: str
    since: float

    @classmethod
    def of(cls, model: Model) -> Gate | None:
        """None when no message can (no address)."""
        endpoint = service_address(model)
        if endpoint is None:
            return None
        _, since = _REFUSED.get((endpoint, model.model_id), (0, -math.inf))
        return cls(endpoint, model.model_id, since)

    def details(self, message: AssistantMessage) -> list[dict[str, Any]] | None:
        """The entries of *message*, when this request can bring them."""
        replay = message.reasoningReplay
        if not isinstance(replay, dict) or message.model != self.model_id:
            return None
        details = replay.get("details")
        if replay.get("endpoint") != self.endpoint or message.timestamp < self.since:
            return None
        return details if isinstance(details, list) and details else None

    def remember_refusal(self, now: float) -> None:
        """The service took the request without the entries after it refused it with them.

        The entries of the answers before *now* stay out from here on. A host that made them may
        not answer again, and the new host gives its own.
        """
        key = (self.endpoint, self.model_id)
        count = _REFUSED.get(key, (0, 0.0))[0] + 1
        _REFUSED[key] = (count, math.inf if count >= MAX_REFUSALS else now)


# What providers say about a request that is too large, in lower case.
_TOO_LARGE = (
    "context length",
    "context_length",
    "context window",
    "too long",
    "too large",
    "too many tokens",
    "token count",
)


def is_refusal(status: Any, body: str) -> bool:
    """Whether an answer can be a refusal of the entries of a request that carried some.

    400 or 422. The text need not say so. OpenRouter can hide the words of the provider ("Provider
    returned error"), and each later request would carry the same entries, so the session could
    not go on. If the entries are not to blame, the request without them fails too, and that error
    is shown.

    Two errors have their own cure and must not take the thinking away: a request that is too
    large, and one that names only ``reasoning_content`` (``_is_replay_refusal``).
    """
    if status not in (400, 422):
        return False
    text = body.lower()
    if "reasoning_content" in text and REASONING_DETAILS not in text:
        return False
    return not any(words in text for words in _TOO_LARGE)


def to_text(pieces: Any) -> str:
    """The pieces of one delta as a line of text, for ``additional_kwargs`` of LangChain.

    LangChain joins the chunks of an answer for its callbacks. It adds text to text, but it can
    refuse two lists of pieces whose fields differ.
    """
    return json.dumps(pieces) + "\n"


def from_chunk(value: Any) -> Any:
    """The pieces that a chunk carries: the list itself, or the line of ``to_text``."""
    if not isinstance(value, str):
        return value
    try:
        return json.loads(value)
    except ValueError:
        return None
