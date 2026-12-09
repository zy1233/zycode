"""Give the OpenAI SDK the messages and tools of a chat request as they are.

Before each request, the OpenAI Python SDK walks the whole request body against the TypedDict
types of the API (``openai._utils._transform``): it renames the keys that have an alias and
formats dates and files. The messages and tools of a chat-completions request have no such key,
so the walk does not change them. But it is slow: for each message it tries every member of the
message union, and it does this on every request. With a history of 1,000 messages it took
about 0.16 s of each request, and with 3,000 messages about 0.44 s, more than all other steps
of the adapter together.

LangChain builds these lists from plain JSON values (``str``, ``int``, ``list``, ``dict``), so
nothing in them needs the walk. This wrapper moves them into ``extra_body`` just before the SDK
call and leaves an empty list in their place. The SDK adds ``extra_body`` to the request body as
it is, and a key of ``extra_body`` replaces the value of the same key of the body at its place.
So the JSON that goes on the wire has the same bytes (``test_sdk_passthrough`` checks this).

Only ``create`` and ``with_raw_response.create`` are wrapped: they are the two calls of
``ChatOpenAI`` (and of ``ChatDeepSeek``) that send a chat completion. Every other attribute is
the SDK's own. The structured-output path of LangChain (``beta.chat.completions.stream``) does
not go through this resource and keeps the SDK's walk.
"""

from __future__ import annotations

from typing import Any

# Keys of a chat-completions request that hold plain JSON lists that the SDK walk does not change.
_PASSTHROUGH_KEYS = ("messages", "tools")


def _passthrough(kwargs: dict[str, Any]) -> dict[str, Any]:
    if not isinstance(kwargs.get("messages"), list):
        return kwargs
    out = dict(kwargs)
    extra = dict(out.get("extra_body") or {})
    for key in _PASSTHROUGH_KEYS:
        if key in extra:
            # The caller put the key there itself: leave the whole request as it is.
            return kwargs
    for key in _PASSTHROUGH_KEYS:
        if isinstance(out.get(key), list):
            # An empty list keeps the key at its place in the body; extra_body puts the real
            # list in that place again, so the body has the same bytes.
            extra[key] = out[key]
            out[key] = []
    out["extra_body"] = extra
    return out


class _PassthroughCreate:
    """An SDK object whose ``create`` gets the lists of the request in ``extra_body``."""

    def __init__(self, inner: Any) -> None:
        self._inner = inner

    def create(self, *args: Any, **kwargs: Any) -> Any:
        return self._inner.create(*args, **_passthrough(kwargs))

    def __getattr__(self, name: str) -> Any:
        return getattr(self._inner, name)


class PassthroughCompletions(_PassthroughCreate):
    """The chat-completions resource of the OpenAI SDK, with the lists of a request passed as
    they are (see the module docstring)."""

    @property
    def with_raw_response(self) -> _PassthroughCreate:
        return _PassthroughCreate(self._inner.with_raw_response)


def pass_lists_through(chat: Any) -> Any:
    """Wrap the SDK clients of a LangChain ``BaseChatOpenAI`` model in place; return the model.

    A client that is missing or already wrapped is left as it is.
    """
    for name in ("client", "async_client"):
        client = getattr(chat, name, None)
        if client is None or isinstance(client, PassthroughCompletions):
            continue
        if not callable(getattr(client, "create", None)):
            continue
        setattr(chat, name, PassthroughCompletions(client))
    return chat
