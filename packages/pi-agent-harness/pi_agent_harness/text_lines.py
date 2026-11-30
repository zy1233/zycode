"""Read the first lines of a text file without reading the rest of it."""

from __future__ import annotations

from pathlib import Path


def read_head_lines(path: str | Path, max_lines: int | None = None) -> list[str]:
    """The first *max_lines* lines of a text file (all of them for ``None``), minus the tail.

    Universal newlines, then a line ends at "\n" only: not ``str.splitlines``, which also splits
    at U+2028, U+2029, "\x85" and others. JSON leaves those unescaped, so a session header with
    one (in a ``cwd``, say) would come back as two broken lines (review of PR 158, finding 22),
    as ``JsonlSessionStorage`` already knows (``_split_lines``). The file is read only as far as
    ``max_lines`` needs: a session list wants one line from each file, and files can be big.
    """
    with open(path, encoding="utf-8") as handle:
        if max_lines is None or max_lines < 0:
            everything = _lines(handle.read())
            return everything if max_lines is None else everything[:max_lines]
        lines: list[str] = []
        while len(lines) < max_lines:
            segment = handle.readline()  # ends at a "\n" (after translation), or at the end
            if not segment:
                break
            lines.append(segment[:-1] if segment.endswith("\n") else segment)
        return lines


def _lines(text: str) -> list[str]:
    lines = text.split("\n")
    if lines[-1] == "":
        lines.pop()
    return lines
