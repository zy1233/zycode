"""Context pruning for computer-use screenshots across multi-turn sessions."""

from __future__ import annotations

from collections.abc import Collection, Mapping, Sequence
from typing import Any

EVICTED_SCREENSHOT_TEXT = (
    "[Earlier computer-use screenshot omitted to save context; capture a fresh snapshot if needed.]"
)


def _message_role(message: Any) -> str | None:
    if isinstance(message, Mapping):
        role = message.get("role")
        return str(role) if role is not None else None
    role = getattr(message, "role", None)
    return str(role) if role is not None else None


def _tool_name(message: Any) -> str:
    if isinstance(message, Mapping):
        name = message.get("toolName") or ""
        return str(name)
    return str(getattr(message, "toolName", "") or "")


def _is_computer_use_tool(name: str, tool_names: Collection[str] | None) -> bool:
    if not name:
        return False
    if tool_names is None:
        return name.startswith("cua_")
    return name in tool_names


def _is_image_block(block: Any) -> bool:
    if isinstance(block, Mapping):
        return block.get("type") == "image"
    return getattr(block, "type", None) == "image"


def _copy_with_content(message: Any, new_content: list[Any]) -> Any:
    if isinstance(message, Mapping):
        copied = dict(message)
        copied["content"] = new_content
        return copied
    model_copy = getattr(message, "model_copy", None)
    if callable(model_copy):
        return model_copy(update={"content": new_content})
    raise TypeError(
        f"Unsupported toolResult message type for screenshot pruning: {type(message)!r}"
    )


def prune_computer_use_screenshots(
    messages: Sequence[Any],
    *,
    max_screenshots: int,
    tool_names: Collection[str] | None = None,
) -> tuple[list[Any], int]:
    """Keep only the newest *max_screenshots* computer-use image blocks across *messages*.

    Older computer-use screenshot blocks in ``toolResult`` messages are replaced in shallow copies
    with :data:`EVICTED_SCREENSHOT_TEXT`. Input messages are never mutated, and images attached by
    the user or returned by non-computer-use tools (such as ``read``) are left untouched.
    """
    keep = max(0, max_screenshots)
    positions: list[tuple[int, int]] = []

    for msg_idx, message in enumerate(messages):
        if _message_role(message) != "toolResult":
            continue
        if not _is_computer_use_tool(_tool_name(message), tool_names):
            continue
        content = (
            message.get("content")
            if isinstance(message, Mapping)
            else getattr(message, "content", None)
        )
        if not isinstance(content, list):
            continue
        for block_idx, block in enumerate(content):
            if _is_image_block(block):
                positions.append((msg_idx, block_idx))

    evict_total = len(positions) - keep
    if evict_total <= 0:
        return list(messages), 0

    evict_by_msg: dict[int, set[int]] = {}
    for msg_idx, block_idx in positions[:evict_total]:
        evict_by_msg.setdefault(msg_idx, set()).add(block_idx)

    pruned: list[Any] = []
    for msg_idx, message in enumerate(messages):
        block_indices = evict_by_msg.get(msg_idx)
        if not block_indices:
            pruned.append(message)
            continue
        content = (
            message.get("content")
            if isinstance(message, Mapping)
            else getattr(message, "content", None)
        )
        assert isinstance(content, list)
        new_content: list[Any] = []
        for block_idx, block in enumerate(content):
            if block_idx in block_indices:
                new_content.append({"type": "text", "text": EVICTED_SCREENSHOT_TEXT})
            else:
                new_content.append(block)
        pruned.append(_copy_with_content(message, new_content))

    return pruned, evict_total
