"""Result blocks of the coding tools and the web tools (ACP extension X15): the JSON that a tool
puts in ``details["blocks"]``. The projection copies it to ``_meta["pi/blocks"]``. ``pi-rust``
makes the same values (``crates/zycode-tools/src/blocks.rs``)."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any

#: The most rows of a ``table`` and the most paths of a ``files`` block.
BLOCK_MAX_ROWS = 50
#: The most characters of one cell.
BLOCK_MAX_CELL_CHARS = 80


def block_cell(text: str) -> str:
    """A cell: one line of at most ``BLOCK_MAX_CELL_CHARS`` characters, cut at the end."""
    text = " ".join(str(text).split())
    if len(text) <= BLOCK_MAX_CELL_CHARS:
        return text
    return text[: BLOCK_MAX_CELL_CHARS - 3] + "..."


def block_path(path: str) -> str:
    """A path: at most ``BLOCK_MAX_CELL_CHARS`` characters, cut at the start, so the file name
    stays."""
    if len(path) <= BLOCK_MAX_CELL_CHARS:
        return path
    return "..." + path[len(path) - (BLOCK_MAX_CELL_CHARS - 3) :]


def counted(n: int, one: str, many: str) -> str:
    """``1 match``, ``2 matches``."""
    return f"{n} {one if n == 1 else many}"


@dataclass
class FileEntry:
    path: str
    line: int | None = None
    count: int | None = None


def files_block(title: str, entries: list[FileEntry]) -> dict[str, Any]:
    """A ``files`` block: at most ``BLOCK_MAX_ROWS`` paths, and ``more`` for the others."""
    items: list[dict[str, Any]] = []
    for entry in entries[:BLOCK_MAX_ROWS]:
        item: dict[str, Any] = {"path": block_path(entry.path)}
        if entry.line is not None:
            item["line"] = entry.line
        if entry.count is not None:
            item["count"] = entry.count
        items.append(item)
    block: dict[str, Any] = {"kind": "files", "title": title, "items": items}
    if len(entries) > BLOCK_MAX_ROWS:
        block["more"] = len(entries) - BLOCK_MAX_ROWS
    return block


def site_of(url: str) -> str:
    """The site of an address: after ``://`` up to the first ``/``, ``?`` or ``#``. With no
    ``://``, the whole text."""
    rest = url.split("://", 1)[1] if "://" in url else url
    for i, ch in enumerate(rest):
        if ch in "/?#":
            return rest[:i]
    return rest
