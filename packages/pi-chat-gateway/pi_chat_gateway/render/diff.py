"""The approval of an ``edit`` as a diff: what changes, from the request alone.

The built-in ``edit`` tool takes a path and a list of replacements (each ``oldText`` becomes
``newText``). A card that shows that list as JSON is hard to read: the line breaks are ``\\n``.
This module turns the replacements into a diff. It reads no file. The old text is the text that
the model sent, so nothing from the disk goes to the chat.

Rules (each one has a test):

* Every line that changes is in the diff. A person who reads it knows what the call does.
* A line that is the same on both sides is context. At most three lines of context stay on each
  side of a change. A block of context that is cut says how many lines it hides.
* A line ends at ``\\n`` only. A character that is a control character, or that some programs
  read as a line break, is shown as an escape (``\\x1b``, ``\\r``, ``\\u2028``), as the JSON of the
  request showed it before. A tab stays a tab.
* A request of another shape (a key that is not known, a text that is not a string, an empty
  ``oldText``) is not turned into a diff. ``request_text`` shows it as it is.
"""

from __future__ import annotations

import difflib
import re
from collections.abc import Mapping
from typing import Any

# Lines of context to keep on each side of a change.
CONTEXT_LINES = 3

# ``SequenceMatcher`` compares each line of one side with each line of the other, and its time
# grows with the pairs. The gateway runs this on its event loop. With texts made to be slow, one
# PC needed 0.1 s at 40,000 pairs and 0.5 s at 100,000. Above this many pairs, the lines between
# the shared start and the shared end are shown as removed, then added, with no matching of
# lines inside them: that is a longer diff, never a missing line.
_MAX_PAIRS = 40_000

_Opcode = tuple[str, int, int, int, int]

# What is shown for a character that a person cannot see, or that a program may read as a line
# break. The tab is not in it. A line break (``\n``) is not in it either: it ends the line.
_VISIBLE = {
    **{code: f"\\x{code:02x}" for code in (*range(0x20), 0x7F) if code not in (0x09, 0x0A)},
    0x0D: "\\r",
    0x85: "\\x85",
    0x2028: "\\u2028",
    0x2029: "\\u2029",
}

_LINE = re.compile(r"[^\n]*\n|[^\n]+")


def read_edits(raw: Mapping[str, Any]) -> list[tuple[str, str]] | None:
    """The ``(oldText, newText)`` pairs of an ``edit`` request, or ``None`` for another shape.

    The test is exact on purpose: a replacement with a key that is not known would have that
    key hidden by a diff. The request is then shown as it is.
    """
    edits = raw.get("edits")
    if not isinstance(edits, list) or not edits:
        return None
    pairs: list[tuple[str, str]] = []
    for item in edits:
        if not isinstance(item, Mapping) or set(item) != {"oldText", "newText"}:
            return None
        old, new = item["oldText"], item["newText"]
        if not isinstance(old, str) or not isinstance(new, str) or not old:
            return None
        pairs.append((old, new))
    return pairs


def diff_lines(old: str, new: str) -> tuple[list[str], int, int]:
    """The diff of two texts as lines, and how many lines it adds and removes.

    A line of the diff starts with ``-`` (removed), ``+`` (added) or a space (context), or it
    is a line ``@@ N unchanged lines @@`` that stands for context that is not shown. Two lines
    are the same only if their line endings are the same too: a change of the ending, or a
    missing last ending, is a change, and it is shown.
    """
    a = _LINE.findall(old)
    b = _LINE.findall(new)
    ops = _opcodes(a, b)
    if all(tag == "equal" for tag, *_ in ops):
        same = ["@@ the new text is the same as the old text @@"]
        return same + [" " + _shown(line) for line in a], 0, 0
    out: list[str] = []
    added = removed = 0
    for index, (tag, i1, i2, j1, j2) in enumerate(ops):
        if tag == "equal":
            out.extend(
                _context(
                    [_shown(line) for line in a[i1:i2]],
                    head=0 if index == 0 else CONTEXT_LINES,
                    tail=0 if index == len(ops) - 1 else CONTEXT_LINES,
                )
            )
            continue
        out.extend("-" + _shown(line) for line in a[i1:i2])
        out.extend("+" + _shown(line) for line in b[j1:j2])
        removed += i2 - i1
        added += j2 - j1
    return out, added, removed


def _shown(line: str) -> str:
    """*line* as it goes into the diff: its ending taken off (``\\n`` or ``\\r\\n``) and each
    character that is not visible written as an escape."""
    bare = line[:-2] if line.endswith("\r\n") else line.removesuffix("\n")
    return bare.translate(_VISIBLE)


def _context(lines: list[str], *, head: int, tail: int) -> list[str]:
    """The lines that both sides share, cut to *head* lines after the change before them and
    *tail* lines before the change after them. A line says how many lines are not shown."""
    hidden = len(lines) - head - tail
    if hidden < 2:  # a line that counts one line is longer than the line
        return [" " + line for line in lines]
    return [
        *(" " + line for line in lines[:head]),
        f"@@ {hidden} unchanged lines @@",
        *(" " + line for line in lines[len(lines) - tail :]),
    ]


def _opcodes(a: list[str], b: list[str]) -> list[_Opcode]:
    """What ``SequenceMatcher.get_opcodes`` returns, with the shared ends found first.

    Code is edited in small places: most requests are a shared start, a change and a shared
    end. The ends cost one pass over the lines; the matcher sees the change only.
    """
    start = 0
    limit = min(len(a), len(b))
    while start < limit and a[start] == b[start]:
        start += 1
    end = 0
    limit -= start
    while end < limit and a[len(a) - 1 - end] == b[len(b) - 1 - end]:
        end += 1
    a_stop, b_stop = len(a) - end, len(b) - end
    ops: list[_Opcode] = []
    if start:
        ops.append(("equal", 0, start, 0, start))
    if start < a_stop or start < b_stop:
        if (a_stop - start) * (b_stop - start) <= _MAX_PAIRS:
            matcher = difflib.SequenceMatcher(None, a[start:a_stop], b[start:b_stop])
            ops.extend(
                (tag, i1 + start, i2 + start, j1 + start, j2 + start)
                for tag, i1, i2, j1, j2 in matcher.get_opcodes()
            )
        else:
            ops.append(("replace", start, a_stop, start, b_stop))
    if end:
        ops.append(("equal", a_stop, len(a), b_stop, len(b)))
    return ops
