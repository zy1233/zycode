"""Making the agent's Markdown safe to post, and cutting it to the size of a card.

Everything a chat platform shows leaves the machine and stays on the platform's servers. Three
things are done to text before it goes out (design section 7):

1. **Redaction.** Known secret values (the gateway's credentials, the values in ``local.env``)
   are replaced exactly, then a few common token formats. Best effort, not a guarantee.
2. **No fetching on the platform's side.** A link that the platform previews, or a Markdown image
   that it renders, makes the platform's servers fetch a URL the model wrote, with no click
   needed; a prompt injection can put data into that URL. So images become plain text, and
   links and bare URLs are shown as code (not clickable, not previewed).
3. **No markup of the platform.** Card Markdown has tags of its own (``<at id=all>`` mentions
   everyone in Feishu). A ``<`` that starts a tag gets a zero-width space after it, so it shows
   as text.

Code blocks and inline code are left as they are, except for redaction.

The regular expressions do the common forms. Then a CommonMark parser reads the result
(``_live_markup``): if it still finds a link, an image or HTML outside code, every link and tag
opener of the text, code included, gets a zero-width space, so no renderer reads one. That
is ugly, and it is rare: a gap in the expressions cannot reach a platform (review of PR 158).
"""

from __future__ import annotations

import bisect
import re
from collections.abc import Iterable
from dataclasses import dataclass

from markdown_it import MarkdownIt

REDACTED = "[redacted]"
# In place of an ``iui`` block (ACP item X18): the Agents window shows the same line.
IUI_FALLBACK_LINE = "Interactive view (open this chat in VS Code)"
_ZWSP = "​"
# Values shorter than this are not replaced exactly: they would hit ordinary words.
_MIN_SECRET_LENGTH = 8

_PATTERNS = [
    re.compile(
        r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----", re.S
    ),
    re.compile(r"\bsk-[A-Za-z0-9_\-]{16,}"),
    re.compile(r"\bAKIA[0-9A-Z]{16}\b"),
    re.compile(r"\bgh[pousr]_[A-Za-z0-9]{20,}\b"),
    re.compile(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b"),
    re.compile(r"\bxox[abprs]-[A-Za-z0-9\-]{10,}"),
    re.compile(r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}"),
]

# Not only a line start: a block can be the first thing in a list item.
_IUI_OPENING = re.compile(r"(?:`{3,}|~{3,})[ \t]*iui(?!\S)")
_FENCE = re.compile(r"^(?P<indent> {0,3})(?P<fence>`{3,}|~{3,})(?P<info>[^\n]*)$")
_TICKS = re.compile(r"`+")
_BLANK_LINE = re.compile(r"\n[ \t]*\n")
# Bounded, so that a long line of brackets costs little (each start scans 300 characters at most).
# A target stops at ``(``: a URL with parentheses is not matched here, and the parser below
# finds it; ``[a](`` repeated then costs a few characters per start, not 2048.
_IMAGE = re.compile(r"!\[([^\]\n]{0,300})\]\(([^()\s]{0,2048})(?:\s+\"[^\"\n]{0,300}\")?\)")
_IMAGE_REF = re.compile(r"!\[([^\]\n]{0,300})\](?:\[[^\]\n]{0,300}\])?")
_LINK = re.compile(r"\[([^\]\n]{1,300})\]\(([^()\s]{1,2048})(?:\s+\"[^\"\n]{0,300}\")?\)")
_REF_DEFINITION = re.compile(r"^( {0,3}\[[^\]\n]{1,300}\]:)[ \t]*(\S+)", re.M)
_AUTOLINK = re.compile(r"<((?:https?|ftp|mailto):[^>\s]+)>", re.I)
# Not after a letter or digit, so ``_https://x_`` is found too; ``www.`` and ``//host`` as well.
_BARE_URL = re.compile(
    r"(?<![A-Za-z0-9])((?:(?:https?|ftp):)?//[^\s<>`\"']+|www\.[^\s<>`\"']+)", re.I
)
# Tags, and the mention forms of Slack and WeCom (``<@U1>``, ``<#C1|x>``, ``<!channel>``).
_TAG_START = re.compile(r"<(?=[A-Za-z/!?@#])")
# What the last resort breaks: link and image openers, reference forms, URL schemes, tags.
_DEFANG = re.compile(r"(?<=\])(?=[(\[:])|(?<=!)(?=\[)|(?<=:)(?=//)|(?<=<)(?=\S)|(?<=www)(?=\.)")
_PARSER = MarkdownIt("commonmark")
_HOLDER = re.compile(r"\x00(\d+)\x00")
_TRAILING = ".,;:!?)]}'\""


# The start of a token that the patterns above would replace once it is long enough. It is
# looked for in the last word only: a search to the end from each start is quadratic (N2).
_TOKEN_START = re.compile(r"\bsk-|\bAKIA|\bgh[pousr]_|\bgithub_pat_|\bxox[abprs]-|\beyJ")
# Characters of a known secret that a card in progress may show at its end.
_HELD_PREFIX = 4


class Redactor:
    def __init__(self, secrets: Iterable[str] = ()) -> None:
        values = sorted(
            {s for s in secrets if s and len(s) >= _MIN_SECRET_LENGTH}, key=len, reverse=True
        )
        self._values = values
        self._exact = re.compile("|".join(re.escape(v) for v in values)) if values else None

    def hold_back(self, text: str) -> str:
        """*text* without an end that may be the start of a secret.

        Text in progress arrives in pieces, and a token can come over several of them; the
        exact match sees a whole value only. So a card that is still changing does not show
        an end that is the start of a known secret (more than three characters of it) or of a
        token in a known format: it shows once the next piece came (review of PR 158, 4).
        """
        cut = len(text)
        for value in self._values:
            window = text[-(len(value) - 1) :] if len(value) > 1 else ""
            for i, ch in enumerate(window):
                rest = len(window) - i
                if rest < _HELD_PREFIX:
                    break
                if ch == value[0] and value.startswith(window[i:]):
                    cut = min(cut, len(text) - rest)
                    break
        word = len(text)
        while word > 0 and not text[word - 1].isspace():
            word -= 1
        match = _TOKEN_START.search(text, word)
        if match:
            cut = min(cut, match.start())
        # A private key spans lines: held from its BEGIN line until its END line came (N6).
        begin = text.rfind("-----BEGIN ")
        if begin >= 0 and text.find("-----END ", begin) < 0:
            cut = min(cut, begin)
        return text[:cut]

    def __call__(self, text: str) -> str:
        if self._exact is not None:
            text = self._exact.sub(REDACTED, text)
        for pattern in _PATTERNS:
            text = pattern.sub(REDACTED, text)
        return text


def _code_span(text: str) -> str:
    ticks = "``" if "`" in text else "`"
    return f"{ticks}{text}{ticks}" if ticks == "`" else f"{ticks} {text} {ticks}"


def _split_url(url: str) -> tuple[str, str]:
    """A bare URL and the punctuation after it that belongs to the sentence."""
    end = len(url)
    while end > 0 and url[end - 1] in _TRAILING:
        end -= 1
    return url[:end], url[end:]


def _neutralize_plain(text: str) -> str:
    """Links, images and tags in text that is not code."""
    # A backtick here is not part of a code span (``code_spans``): escaped, it cannot pair
    # with the backticks put around a URL below and take the URL out of code (review N1).
    text = re.sub(r"(?<!\\)`", "\\`", text)
    holders: list[str] = []

    def hold(value: str) -> str:
        holders.append(value)
        return f"\x00{len(holders) - 1}\x00"

    text = _IMAGE.sub(
        lambda m: hold(f"[image: {m.group(1) or 'untitled'}] {_code_span(m.group(2))}"), text
    )
    text = _IMAGE_REF.sub(lambda m: hold(f"[image: {m.group(1) or 'untitled'}]"), text)
    text = _LINK.sub(lambda m: hold(f"{m.group(1)} ({_code_span(m.group(2))})"), text)
    text = _REF_DEFINITION.sub(lambda m: hold(f"{m.group(1)} {_code_span(m.group(2))}"), text)
    text = _AUTOLINK.sub(lambda m: hold(_code_span(m.group(1))), text)

    def bare(m: re.Match[str]) -> str:
        url, tail = _split_url(m.group(1))
        return hold(_code_span(url)) + tail

    text = _BARE_URL.sub(bare, text)
    text = _TAG_START.sub("<" + _ZWSP, text)
    # A backslash right before a code span made here would escape its first backtick (N1).
    text = text.replace("\\\x00", "\\" + _ZWSP + "\x00")
    # A holder can hold another one (an image inside a link): restore until none is left.
    while "\x00" in text:
        text = _HOLDER.sub(lambda m: holders[int(m.group(1))], text)
    return text


def code_spans(text: str) -> list[tuple[int, int]]:
    """Where the code spans of *text* are, by CommonMark: a backtick run that is not escaped
    opens one, and the next run of the same length closes it; no span crosses a blank line.

    One pass over the runs, with the runs of each length in a list (``bisect``): a regular
    expression that tries every opening run against the rest of the text is quadratic when the
    runs grow (1, 2, 3, ... backticks; review of PR 158, N2)."""
    runs = [(m.start(), m.end()) for m in _TICKS.finditer(text)]
    if len(runs) < 2:
        return []
    by_length: dict[int, list[int]] = {}
    for index, (start, end) in enumerate(runs):
        by_length.setdefault(end - start, []).append(index)
    blanks = [m.start() for m in _BLANK_LINE.finditer(text)]
    spans: list[tuple[int, int]] = []
    i = 0
    while i < len(runs):
        start, end = runs[i]
        if start > 0 and text[start - 1] == "\\":
            i += 1  # escaped: literal backticks
            continue
        same = by_length[end - start]
        k = bisect.bisect_right(same, i)
        if k < len(same):
            close_start, close_end = runs[same[k]]
            b = bisect.bisect_left(blanks, end - 1)
            if not (b < len(blanks) and blanks[b] < close_start):
                spans.append((start, close_end))
                i = same[k] + 1
                continue
        i += 1
    return spans


def _neutralize_line_runs(text: str) -> str:
    """Inline code stays; the rest of a paragraph is neutralized."""
    out: list[str] = []
    last = 0
    for start, end in code_spans(text):
        out.append(_neutralize_plain(text[last:start]))
        out.append(text[start:end])
        last = end
    out.append(_neutralize_plain(text[last:]))
    return "".join(out)


def _opens_fence(line: str) -> re.Match[str] | None:
    """A fence line by CommonMark: the info string of a backtick fence has no backtick."""
    match = _FENCE.match(line)
    if match and match.group("fence")[0] == "`" and "`" in match.group("info"):
        return None
    return match


def _live_markup(text: str) -> bool:
    """Whether a CommonMark renderer finds a link, an image or HTML in *text*."""
    if "](" not in text and "]:" not in text and "<" not in text:
        return False  # a link, an image or a tag needs one of these: no parse (it is slow)
    for token in _PARSER.parse(text):
        if token.type == "html_block":
            return True
        for child in token.children or ():
            if child.type in ("link_open", "image", "html_inline"):
                return True
    return False


def defang(text: str) -> str:
    """Every link opener, reference form, URL scheme and tag opener of *text* broken by a
    zero-width space, code included: the last resort when the regular expressions missed one."""
    return _DEFANG.sub(_ZWSP, text)


def guard(text: str) -> str:
    """*text* if no renderer finds a link, an image or HTML in it; else ``defang(text)``."""
    return defang(text) if _live_markup(text) else text


def sanitize(text: str, redact: Redactor | None = None) -> str:
    """The agent's Markdown, safe for a card: redacted, no fetchable links, no platform tags."""
    text = text.replace("\x00", "")  # the placeholders of _neutralize_plain use it
    if redact is not None:
        text = redact(text)
    return guard(_sanitize_markdown(text))


def _sanitize_markdown(text: str) -> str:
    lines = text.split("\n")
    out: list[str] = []
    prose: list[str] = []
    fence: str | None = None
    for line in lines:
        if fence is None:
            match = _opens_fence(line)
            if match:
                if prose:
                    out.append(_neutralize_line_runs("\n".join(prose)))
                    prose = []
                fence = match.group("fence")
                out.append(line)
            else:
                prose.append(line)
        else:
            out.append(line)
            stripped = line.strip()
            if stripped.startswith(fence[0] * len(fence)) and set(stripped) <= {fence[0]}:
                fence = None
    if prose:
        out.append(_neutralize_line_runs("\n".join(prose)))
    return "\n".join(out)


def without_iui(text: str) -> str:
    """*text* with each ``iui`` block (a view that only some clients can draw) as one line.

    A chat of the desktop app or of ``zypi`` can go on here, so an answer can have one although
    the agent of a chat session is not asked to write any. The parser finds the blocks: one can
    be in a list or a quote, and one that is not closed ends with it.
    """
    if not _IUI_OPENING.search(text):
        return text
    lines = text.split("\n")
    for token in reversed(_PARSER.parse(text)):
        if token.type != "fence" or token.map is None or token.info.split()[:1] != ["iui"]:
            continue
        start, end = token.map
        while end > start + 1 and not lines[end - 1].strip():
            end -= 1  # a block with no closing line: the empty lines after it stay
        opening = _IUI_OPENING.search(lines[start])
        if opening is not None:
            lines[start:end] = [lines[start][: opening.start()] + IUI_FALLBACK_LINE]
    return "\n".join(lines)


def utf8_len(text: str) -> int:
    return len(text.encode("utf-8"))


@dataclass(frozen=True)
class _Fence:
    marker: str
    info: str


def split_markdown(text: str, max_bytes: int) -> list[str]:
    """Cut Markdown into pieces of at most *max_bytes* UTF-8 bytes.

    Cuts fall between paragraphs where possible, then between lines, and only inside a line
    when one line is too long. A code block that is cut is closed at the end of a piece and
    opened again, with its info string, at the start of the next.
    """
    if max_bytes < 64:
        raise ValueError("max_bytes is too small to hold a piece")
    if utf8_len(text) <= max_bytes:
        return [text]
    pieces: list[str] = []
    current: list[str] = []
    size = 0
    fence: _Fence | None = None

    def close_piece() -> None:
        nonlocal current, size
        if not current:
            return
        body = "\n".join(current)
        if fence is not None:
            body += "\n" + fence.marker
        pieces.append(body)
        current = []
        size = 0
        if fence is not None:
            reopen = fence.marker + fence.info
            current.append(reopen)
            size = utf8_len(reopen) + 1

    reserve = 16  # room for a closing fence
    for line in text.split("\n"):
        for chunk in _cut_line(line, max_bytes - reserve - 32):
            added = utf8_len(chunk) + 1
            if size + added > max_bytes - reserve and current:
                close_piece()
            current.append(chunk)
            size += added
        match = _opens_fence(line)
        if fence is None and match:
            fence = _Fence(match.group("fence"), match.group("info"))
        elif fence is not None and _closes(line, fence.marker):
            fence = None
    if current:
        pieces.append("\n".join(current))
    return [piece for piece in pieces if piece.strip()]


def _closes(line: str, marker: str) -> bool:
    """Whether *line* closes a code block that *marker* opened."""
    stripped = line.strip()
    return stripped.startswith(marker[0] * len(marker)) and set(stripped) <= {marker[0]}


def _cut_line(line: str, limit: int) -> list[str]:
    if utf8_len(line) <= limit:
        return [line]
    out: list[str] = []
    current = ""
    for ch in line:
        if utf8_len(current) + utf8_len(ch) > limit:
            out.append(current)
            current = ""
        current += ch
    if current:
        out.append(current)
    return out


def tail(text: str, max_bytes: int, marker: str = "...") -> str:
    """The end of *text* within *max_bytes*: a turn in progress shows its latest output."""
    if utf8_len(text) <= max_bytes:
        return text
    encoded = text.encode("utf-8")[-(max_bytes - utf8_len(marker) - 1) :]
    kept = encoded.decode("utf-8", "ignore")
    newline = kept.find("\n")
    if 0 <= newline < len(kept) // 2:
        kept = kept[newline + 1 :]
    return f"{marker}\n{kept}"


def preview(text: str, limit: int = 80) -> str:
    flat = " ".join(text.split())
    return flat if len(flat) <= limit else flat[: limit - 3] + "..."
