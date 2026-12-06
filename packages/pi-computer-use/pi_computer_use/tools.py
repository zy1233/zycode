"""Schema normalization and MCP tool result shaping for ``pi-computer-use``."""

from __future__ import annotations

import base64
import binascii
import json
import logging
import os
import re
import sys
from collections.abc import Mapping
from pathlib import Path
from typing import Any

from pi_agent_core.coding_tools.truncate import format_size
from pi_agent_core.messages import ImageContent, TextContent
from pi_agent_core.types import AgentToolResult
from pi_computer_use.settings import MAX_RESULT_BYTES, MAX_SAVED_SCREENSHOTS

logger = logging.getLogger(__name__)

_NO_OUTPUT = "(The tool returned no content.)"
_SHOT_RE = re.compile(r"^shot-(\d+)\.")
_MIME_EXTENSIONS = {
    "image/png": "png",
    "image/jpeg": "jpg",
    "image/jpg": "jpg",
    "image/webp": "webp",
    "image/gif": "gif",
    "image/bmp": "bmp",
}


def normalize_tool_schema(raw_schema: Any) -> dict[str, Any]:
    """Ensure every registered tool exposes a valid JSON Schema object dict."""
    if not isinstance(raw_schema, Mapping) or not raw_schema:
        return {"type": "object", "properties": {}}
    schema = dict(raw_schema)
    if "type" not in schema:
        schema["type"] = "object"
    if schema.get("type") == "object" and "properties" not in schema:
        schema["properties"] = {}
    return schema


def _cut(text: str, max_bytes: int) -> str:
    return text.encode("utf-8")[:max_bytes].decode("utf-8", errors="ignore")


def _limit_text(
    blocks: list[TextContent | ImageContent], limit: int
) -> list[TextContent | ImageContent]:
    total = sum(
        len(str(b.get("text", "")).encode("utf-8")) for b in blocks if b.get("type") == "text"
    )
    if total <= limit:
        return blocks
    kept: list[TextContent | ImageContent] = []
    room = limit
    for block in blocks:
        if block.get("type") != "text":
            kept.append(block)
            continue
        if room <= 0:
            continue
        text = str(block.get("text", ""))
        part = _cut(text, room)
        room -= len(part.encode("utf-8"))
        kept.append({"type": "text", "text": part})
    note: TextContent = {
        "type": "text",
        "text": f"[Output cut: the first {format_size(limit)} of {format_size(total)} are shown.]",
    }
    last_text = max((i for i, b in enumerate(kept) if b.get("type") == "text"), default=-1)
    kept.insert(last_text + 1, note)
    return kept


def _block_attr(block: Any, key: str, default: Any = None) -> Any:
    if isinstance(block, Mapping):
        return block.get(key, default)
    return getattr(block, key, default)


def _convert_block(block: Any) -> TextContent | ImageContent | None:
    if isinstance(block, str):
        return {"type": "text", "text": block}

    btype = _block_attr(block, "type")
    if btype == "text":
        text = _block_attr(block, "text")
        return {"type": "text", "text": "" if text is None else str(text)}

    if btype == "image":
        data = _block_attr(block, "data")
        mime = _block_attr(block, "mimeType") or _block_attr(block, "mime_type") or "image/png"
        if isinstance(data, str) and data:
            return {"type": "image", "data": data, "mimeType": str(mime)}
        return None

    if hasattr(block, "model_dump"):
        dumped = block.model_dump(exclude_none=True)
        return {
            "type": "text",
            "text": json.dumps(dumped, ensure_ascii=False, default=str),
        }
    return {"type": "text", "text": str(block)}


def _save_screenshot(
    image: ImageContent,
    screenshot_dir: Path,
    counter: list[int],
) -> Path | None:
    raw_data = image.get("data", "")
    if not isinstance(raw_data, str) or not raw_data:
        return None
    try:
        decoded = base64.b64decode(raw_data, validate=True)
    except (binascii.Error, ValueError):
        logger.warning("Skipping invalid base64 screenshot payload")
        return None

    mime = str(image.get("mimeType") or "image/png").split(";", 1)[0].strip().lower()
    ext = _MIME_EXTENSIONS.get(mime, "png")

    try:
        screenshot_dir.mkdir(parents=True, exist_ok=True)
        if sys.platform != "win32":
            os.chmod(screenshot_dir, 0o700)

        existing = sorted(
            (p for p in screenshot_dir.iterdir() if p.is_file() and _SHOT_RE.match(p.name)),
            key=lambda p: p.name,
        )
        max_existing = 0
        for item in existing:
            match = _SHOT_RE.match(item.name)
            if match:
                max_existing = max(max_existing, int(match.group(1)))
        next_idx = max(counter[0], max_existing) + 1
        counter[0] = next_idx

        target = screenshot_dir / f"shot-{next_idx:04d}.{ext}"
        target.write_bytes(decoded)
        if sys.platform != "win32":
            os.chmod(target, 0o600)

        existing.append(target)
        while len(existing) > MAX_SAVED_SCREENSHOTS:
            oldest = existing.pop(0)
            oldest.unlink(missing_ok=True)
        return target
    except OSError:
        logger.warning(
            "Could not save computer-use screenshot to %s", screenshot_dir, exc_info=True
        )
        return None


def normalize_mcp_result(
    result: Any,
    *,
    raw_tool: str,
    limit: int = MAX_RESULT_BYTES,
    screenshot_dir: Path | None = None,
    screenshot_counter: list[int] | None = None,
) -> AgentToolResult:
    """Convert an MCP ``CallToolResult`` into a pi ``AgentToolResult``.

    Preserves image blocks intact, falls back to ``structuredContent`` JSON when no text is
    present, raises ``RuntimeError`` when ``isError`` is True, truncates overly long text to
    *limit* UTF-8 bytes, and optionally saves decoded screenshots to *screenshot_dir*.
    """
    raw_content = _block_attr(result, "content") or []
    blocks: list[TextContent | ImageContent] = []
    for item in raw_content:
        converted = _convert_block(item)
        if converted is not None:
            blocks.append(converted)

    structured = _block_attr(result, "structuredContent")
    is_error = bool(_block_attr(result, "isError", False))

    def has_text() -> bool:
        return any(b.get("type") == "text" and str(b.get("text", "")).strip() for b in blocks)

    if not has_text() and structured is not None:
        blocks = [b for b in blocks if b.get("type") != "text"]
        blocks.append(
            {"type": "text", "text": json.dumps(structured, ensure_ascii=False, default=str)}
        )

    if is_error:
        error_text = "\n".join(
            str(b.get("text", "")).strip()
            for b in blocks
            if b.get("type") == "text" and str(b.get("text", "")).strip()
        )
        raise RuntimeError(error_text or f"cua-driver tool {raw_tool!r} returned an error")

    if screenshot_dir is not None:
        counter = screenshot_counter if screenshot_counter is not None else [0]
        saved_notes: list[TextContent] = []
        for block in blocks:
            if block.get("type") == "image":
                saved = _save_screenshot(block, screenshot_dir, counter)
                if saved is not None:
                    saved_notes.append({"type": "text", "text": f"[Saved screenshot: {saved}]"})
        blocks.extend(saved_notes)

    if not has_text() and not any(b.get("type") == "image" for b in blocks):
        blocks = [{"type": "text", "text": _NO_OUTPUT}]

    blocks = _limit_text(blocks, limit)
    return AgentToolResult(
        content=blocks,
        details={"computer_use": {"driver": "cua-driver", "tool": raw_tool}},
    )
