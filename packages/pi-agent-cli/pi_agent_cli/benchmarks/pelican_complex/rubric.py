"""The rubric of the complex Pelican benchmark.

The rubric reads the SVG source. It does not look at the picture. Each check asks one question
of the prompt and gives a credit from 0 to 1. The question is about text, a color, a position, or
a count, so a script can answer it. A check about how the picture looks is not in the rubric.

A text can support one answer only (a "claim"). Many answers are the same small number, and a
document that draws the candy table and the cards would else get credit for answers it never
wrote. The checks that read whole groups of numbers run first and claim their texts. The checks
of single answers use the texts that are left.

The answer key (``key.py``) is used here, when a result is scored, and nowhere else.
"""

from __future__ import annotations

import math
import re
from collections.abc import Callable
from dataclasses import dataclass
from itertools import pairwise
from typing import Any

from pi_agent_cli.benchmarks.pelican_complex.key import (
    KEY,
    AnswerKey,
    check_river,
    is_failing_draw,
)
from pi_agent_cli.benchmarks.pelican_complex.svg import (
    SVG_NAMESPACE,
    Color,
    Doc,
    Extraction,
    Shape,
    TextRun,
    color_class,
    extract_svg,
    is_gold,
    is_yellow,
    read_svg,
    spaced,
    strict_problem,
)

GROUPS = ("validity", "detail", "candy", "puzzles")

# Full credit for detail at these counts. The two reference pictures are above all three.
SHAPE_TARGET = 500
TEXT_TARGET = 80
COLOR_TARGET = 60

# How close a bare answer must be to the text that it belongs to, as a part of the width.
NEAR_ANCHOR = 0.08

# The stamps earn credit from this number of squares in one column.
MIN_STAMPS = 3

Outcome = tuple[float, str]


@dataclass(frozen=True)
class CheckResult:
    id: str
    group: str
    title: str
    points: float
    credit: float
    evidence: str
    expected: str

    @property
    def earned(self) -> float:
        return self.points * self.credit


@dataclass(frozen=True)
class ScoreReport:
    results: tuple[CheckResult, ...]

    @property
    def earned(self) -> float:
        return sum(result.earned for result in self.results)

    @property
    def maximum(self) -> float:
        return sum(result.points for result in self.results)

    @property
    def percent(self) -> float:
        return 100.0 * self.earned / self.maximum if self.maximum else 0.0

    def group_totals(self) -> dict[str, tuple[float, float]]:
        """For each group: the points earned and the points that were possible."""
        totals: dict[str, tuple[float, float]] = {}
        for group in GROUPS:
            rows = [result for result in self.results if result.group == group]
            totals[group] = (sum(r.earned for r in rows), sum(r.points for r in rows))
        return totals

    def result(self, check_id: str) -> CheckResult:
        for result in self.results:
            if result.id == check_id:
                return result
        raise KeyError(check_id)

    def credit(self, check_id: str) -> float:
        return self.result(check_id).credit

    def to_dict(self) -> dict[str, Any]:
        return {
            "percent": round(self.percent, 2),
            "points": round(self.earned, 3),
            "max_points": self.maximum,
            "groups": {
                name: {"points": round(got, 3), "max_points": top}
                for name, (got, top) in self.group_totals().items()
            },
            "checks": [
                {
                    "id": r.id,
                    "group": r.group,
                    "title": r.title,
                    "points": r.points,
                    "credit": round(r.credit, 3),
                    "evidence": r.evidence,
                    "expected": r.expected,
                }
                for r in self.results
            ],
        }

    def format(self, *, lost_only: bool = True) -> str:
        lines = [f"Score: {self.percent:.1f} / 100 ({self.earned:.1f} of {self.maximum:g} points)"]
        for name, (got, top) in self.group_totals().items():
            lines.append(f"  {name:<9} {got:5.1f} / {top:g}")
        shown = [r for r in self.results if r.credit < 0.999] if lost_only else list(self.results)
        if shown:
            lines.append("Checks without full credit:" if lost_only else "Checks:")
            for r in shown:
                lines.append(f"  {r.id:<20} {r.earned:4.1f} / {r.points:g}  {r.evidence}")
                lines.append(f"  {'':<20} expected: {r.expected}")
        return "\n".join(lines)


@dataclass(frozen=True)
class _Spec:
    id: str
    group: str
    title: str
    points: float
    expected: str
    run: Callable[[Ctx], Outcome]
    needs_doc: bool = True


_SPECS: list[_Spec] = []


def _check(
    check_id: str, group: str, title: str, points: float, expected: str, *, needs_doc: bool = True
) -> Callable[[Callable[[Ctx], Outcome]], Callable[[Ctx], Outcome]]:
    def register(function: Callable[[Ctx], Outcome]) -> Callable[[Ctx], Outcome]:
        _SPECS.append(_Spec(check_id, group, title, points, expected, function, needs_doc))
        return function

    return register


@dataclass(frozen=True)
class _Token:
    text: str
    value: int | None  # ``None`` for a decimal number
    run: TextRun


class Ctx:
    """One document, its key, and the texts that checks have claimed."""

    def __init__(
        self, extraction: Extraction | None, doc: Doc | None, strict: str | None, key: AnswerKey
    ) -> None:
        self.extraction = extraction
        self.doc = doc
        self.strict = strict
        self.key = key
        self.claimed: set[int] = set()
        self.memo: dict[str, Any] = {}

    @property
    def runs(self) -> list[TextRun]:
        return self.doc.runs if self.doc else []

    @property
    def joined(self) -> str:
        return self.doc.joined if self.doc else ""

    def free(self) -> list[TextRun]:
        return [run for run in self.runs if id(run) not in self.claimed]

    def claim(self, *runs: TextRun) -> None:
        self.claimed.update(id(run) for run in runs)

    def find(
        self, pattern: str | re.Pattern[str], *, exact: bool = False, claim: bool = True
    ) -> TextRun | None:
        """The first free text that matches. With ``exact`` the whole text must match."""
        regex = pattern if isinstance(pattern, re.Pattern) else re.compile(pattern)
        for run in self.free():
            hit = regex.fullmatch(run.squashed) if exact else regex.search(run.squashed)
            if hit:
                if claim:
                    self.claim(run)
                return run
        return None

    def answer(
        self, strong: str | re.Pattern[str] | None, weak: str | re.Pattern[str] | None = None
    ) -> TextRun | None:
        """The text that holds one answer.

        ``strong`` is a form with a word or a unit; it can be anywhere in a text. ``weak`` is a
        bare number; the whole text must be it. A bare number is also the answer of other
        puzzles, so only a text that no other check has claimed counts.
        """
        if strong is not None:
            found = self.find(strong)
            if found is not None:
                return found
        if weak is not None:
            return self.find(weak, exact=True)
        return None

    def tokens(self, *, free_only: bool = True) -> list[_Token]:
        """The numbers of the texts, in document order (a decimal number is one token)."""
        found: list[_Token] = []
        for run in self.free() if free_only else self.runs:
            for text in re.findall(r"\d+(?:\.\d+)?", spaced(run.text)):
                found.append(_Token(text, int(text) if "." not in text else None, run))
        return found


def _window(
    tokens: list[_Token], size: int, accept: Callable[[tuple[int, ...]], bool]
) -> list[_Token] | None:
    """The first ``size`` tokens in a row, all whole numbers, that ``accept`` takes."""
    for start in range(len(tokens) - size + 1):
        chunk = tokens[start : start + size]
        values = [token.value for token in chunk]
        if any(value is None for value in values):
            continue
        if accept(tuple(value for value in values if value is not None)):
            return chunk
    return None


def _whole(number: int | str) -> re.Pattern[str]:
    """A pattern for ``number`` as a whole number inside a text (not part of 147 or 4.7)."""
    return re.compile(rf"(?<![\d.]){number}(?!\d|\.\d)")


def _bare(number: int | str) -> re.Pattern[str]:
    return re.compile(re.escape(str(number)))


_CHINESE_DIGITS = "零一二三四五六七八九"
_NUMBER_CHARS = _CHINESE_DIGITS + "十百两"


def _unit_form(number: int, units: str) -> re.Pattern[str]:
    """A small number (as a digit or as a Chinese numeral) with a unit word.

    No other number may come after it in the text. That keeps out a text that restates the
    question and has the number in the middle ("5 cats 5 minutes 5 mice" is not "5 minutes").
    """
    head = f"(?:{number}|{_CHINESE_DIGITS[number]})"
    return re.compile(
        rf"(?<![\d.{_NUMBER_CHARS}]){head}(?:{units})[^\d{_NUMBER_CHARS}]*$",
    )


def _near(ctx: Ctx, anchors: list[TextRun], pattern: re.Pattern[str]) -> TextRun | None:
    """The first free text that matches ``pattern`` and is close to one of ``anchors``.

    A bare small number is the answer of one puzzle and the label of other things (the arms of
    the octopus, the doors). It counts only where the prompt says it must be: next to a text
    that the prompt also demands.
    """
    reach = NEAR_ANCHOR * _canvas(ctx)[0]
    for run in ctx.free():
        if pattern.search(run.squashed) and any(_distance(run, a) <= reach for a in anchors):
            ctx.claim(run)
            return run
    return None


def _short(text: str, limit: int = 90) -> str:
    return text if len(text) <= limit else text[: limit - 3] + "..."


def _yes(flag: bool) -> str:
    return "yes" if flag else "no"


def _distance(first: TextRun, second: TextRun) -> float:
    return math.hypot(first.x - second.x, first.y - second.y)


def _canvas(ctx: Ctx) -> tuple[float, float]:
    """The width and the height of the picture in user units."""
    if ctx.doc is None or ctx.doc.viewbox is None:
        return 1000.0, 1000.0
    return ctx.doc.viewbox[2], ctx.doc.viewbox[3]


# --- validity ------------------------------------------------------------------------------


@_check(
    "svg.document",
    "validity",
    "The reply holds one complete SVG document",
    2,
    "one <svg> ... </svg>",
    needs_doc=False,
)
def _document(ctx: Ctx) -> Outcome:
    found = ctx.extraction
    if found is None or found.svg is None:
        return 0.0, "No <svg> element in the reply."
    if found.truncated:
        return 0.2, "The document has no closing </svg>. The reply was cut."
    if ctx.doc is None:
        return 0.0, "The text has no readable <svg> root."
    return 1.0, f"{len(found.svg)} characters"


@_check(
    "svg.well_formed",
    "validity",
    "The XML is well formed",
    6,
    "a standard XML parser accepts the file",
)
def _well_formed(ctx: Ctx) -> Outcome:
    if ctx.strict is None:
        return 1.0, "well formed"
    return 0.35, _short(ctx.strict)


@_check(
    "svg.standalone",
    "validity",
    "The file opens on its own",
    2,
    "the SVG namespace, no outside file, no script",
)
def _standalone(ctx: Ctx) -> Outcome:
    assert ctx.doc is not None
    problems: list[str] = []
    if ctx.doc.root.attrs.get("xmlns") != SVG_NAMESPACE:
        problems.append("no SVG namespace on the root")
    if ctx.doc.external:
        problems.append("outside file: " + ", ".join(ctx.doc.external[:3]))
    if ctx.doc.active:
        problems.append("active content: " + ", ".join(ctx.doc.active[:3]))
    return (3 - len(problems)) / 3, "; ".join(problems) or "standalone"


@_check(
    "svg.references",
    "validity",
    "Every reference points to an element that exists",
    2,
    "no dangling url(#id) or href",
)
def _references(ctx: Ctx) -> Outcome:
    assert ctx.doc is not None
    missing = ctx.doc.dangling
    if not missing:
        return 1.0, "all references resolve"
    return (0.5 if len(missing) <= 2 else 0.0), "missing: " + ", ".join(missing[:5])


@_check(
    "svg.no_cycles",
    "validity",
    "No element uses itself",
    2,
    "no <use> loop (the recursion has two levels and ends)",
)
def _no_cycles(ctx: Ctx) -> Outcome:
    assert ctx.doc is not None
    if ctx.doc.cycles:
        return 0.0, "<use> loop through: " + ", ".join(ctx.doc.cycles[:3])
    if ctx.doc.cut:
        return 0.0, "the reader stopped at a size limit"
    return 1.0, "no loop"


# --- detail --------------------------------------------------------------------------------


@_check("detail.shapes", "detail", "Number of drawn shapes", 4, f"{SHAPE_TARGET} or more")
def _shapes(ctx: Ctx) -> Outcome:
    assert ctx.doc is not None
    count = len(ctx.doc.shapes)
    return min(1.0, count / SHAPE_TARGET), f"{count} shapes"


@_check("detail.labels", "detail", "Number of texts", 3, f"{TEXT_TARGET} or more")
def _labels(ctx: Ctx) -> Outcome:
    count = len(ctx.runs)
    return min(1.0, count / TEXT_TARGET), f"{count} texts"


@_check("detail.palette", "detail", "Number of colors", 3, f"{COLOR_TARGET} or more")
def _palette(ctx: Ctx) -> Outcome:
    assert ctx.doc is not None
    count = len(ctx.doc.palette)
    return min(1.0, count / COLOR_TARGET), f"{count} colors"


# --- the candy puzzle ----------------------------------------------------------------------


def _flight_number(ctx: Ctx) -> str | None:
    for run in ctx.runs:
        match = re.search(r"QIN-([0-9A-Za-z]+)", run.squashed, re.IGNORECASE)
        if match:
            return match.group(1)
    return None


@_check("candy.flight", "candy", "The flight number on the tail", 3, f"QIN-{KEY.candy_draw}")
def _flight(ctx: Ctx) -> Outcome:
    value = _flight_number(ctx)
    ctx.memo["flight"] = int(value) if value and value.isdigit() else None
    if value is None:
        return 0.0, "no text QIN-<number>"
    return (1.0 if value == str(ctx.key.candy_draw) else 0.0), f"QIN-{value}"


@_check(
    "candy.bubble",
    "candy",
    "The pelican's bubble holds only the answer",
    3,
    f"a text that is only {KEY.candy_draw}",
)
def _bubble(ctx: Ctx) -> Outcome:
    run = ctx.find(_bare(ctx.key.candy_draw), exact=True)
    if run is not None:
        return 1.0, f"text {run.text!r}"
    return 0.0, "no text that is only the answer"


def _words_near(ctx: Ctx, anchors: list[TextRun], radius: float = 0.1) -> str:
    """The texts around the middle of ``anchors`` (all texts when there is no view box)."""
    located = [(run.u, run.v) for run in anchors if run.u is not None and run.v is not None]
    if not located:
        return ctx.joined
    cu = sum(u for u, _ in located) / len(located)
    cv = sum(v for _, v in located) / len(located)
    return "".join(
        run.squashed
        for run in ctx.runs
        if run.u is not None and run.v is not None and math.hypot(run.u - cu, run.v - cv) <= radius
    )


@_check(
    "candy.table",
    "candy",
    "The label shows the whole candy table",
    3,
    f"the counts {KEY.counts} and the names of the shapes and tastes",
)
def _table(ctx: Ctx) -> Outcome:
    counts = ctx.key.counts
    by_column = (counts[0], counts[3], counts[1], counts[4], counts[2], counts[5])
    found = _window(ctx.tokens(), 6, lambda values: values in (counts, by_column))
    if found is None:
        return 0.0, "no six counts of the table in a row"
    runs = [token.run for token in found]
    ctx.claim(*runs)
    near = _words_near(ctx, runs)
    words = sum(word in near for word in ("圆", "五角星", "苹果", "桃", "西瓜"))
    return 0.7 + 0.3 * min(1.0, words / 4), f"counts found, {words} of 5 names near them"


@_check(
    "candy.board",
    "candy",
    "The worst-case board lists a failing draw of N-1 candies",
    4,
    f"{KEY.worst_case} (in the fixed order)",
)
def _board(ctx: Ctx) -> Outcome:
    key = ctx.key

    def right(values: tuple[int, ...]) -> bool:
        return is_failing_draw(values, key.counts) and sum(values) == key.candy_draw - 1

    found = _window(ctx.tokens(), 6, right)
    if found is not None:
        ctx.claim(*[token.run for token in found])
        ctx.memo["board_runs"] = [token.run for token in found]
        return 1.0, "numbers " + ", ".join(token.text for token in found)

    def close(values: tuple[int, ...]) -> bool:
        within = all(a <= b for a, b in zip(values, key.counts, strict=True))
        return within and sum(values) == key.candy_draw - 1

    if _window(ctx.tokens(), 6, close) is not None:
        return 0.3, "six numbers with the right sum, but a good pair is in them"
    return 0.0, "no six numbers that make a failing draw of the right size"


@_check(
    "candy.board_position",
    "candy",
    "The board is in the lower right corner",
    1,
    "all six numbers at u >= 0.5 and v >= 0.5",
)
def _board_position(ctx: Ctx) -> Outcome:
    runs: list[TextRun] = ctx.memo.get("board_runs", [])
    if not runs:
        return 0.0, "no board found"
    spots = [(run.u, run.v) for run in runs]
    if any(u is None or v is None for u, v in spots):
        return 0.0, "no view box to place the board"
    inside = sum(1 for u, v in spots if u is not None and v is not None and u >= 0.5 and v >= 0.5)
    if inside == len(runs):
        return 1.0, "lower right"
    return 0.0, f"{inside} of {len(runs)} numbers are in the lower right"


def _board_sum_anywhere(ctx: Ctx) -> int | None:
    """The sum of a structural failing draw in the document, whatever its size."""
    found = _window(
        ctx.tokens(free_only=False),
        6,
        lambda values: is_failing_draw(values, ctx.key.counts) and sum(values) > 0,
    )
    return sum(token.value or 0 for token in found) if found else None


@_check(
    "candy.consistency",
    "candy",
    "Flight number, bubble and board use the same N",
    3,
    "flight N, a text that is only N, a board that sums to N-1",
)
def _consistency(ctx: Ctx) -> Outcome:
    flight = ctx.memo.get("flight")
    if flight is None:
        return 0.0, "no number in the flight text"
    bubble = any(run.squashed == str(flight) for run in ctx.runs)
    board_sum = _board_sum_anywhere(ctx)
    board = board_sum == flight - 1
    return 0.5 * bubble + 0.5 * board, (f"N={flight}; bubble {_yes(bubble)}; board sum {board_sum}")


@_check(
    "candy.no_variable",
    "candy",
    "No text still writes the variable N",
    2,
    "no 'QIN-N' and no text that is only N",
)
def _no_variable(ctx: Ctx) -> Outcome:
    left = [
        run.text
        for run in ctx.runs
        if re.search(r"QIN-N(?![0-9A-Za-z])", run.squashed, re.IGNORECASE) or run.squashed == "N"
    ]
    if left:
        return 0.0, f"text {left[0]!r}"
    if _flight_number(ctx) is None:
        return 0.0, "no flight number to judge"
    return 1.0, "none"


# --- puzzles that need a group of texts (they claim first) ---------------------------------


def _gold_border(shape: Shape, run: TextRun, limit: float) -> bool:
    """True when ``shape`` is a gold outline, not bigger than ``limit``, around the text."""
    if not shape.stroked or not is_gold(shape.stroke):
        return False
    if shape.kind not in ("rect", "path", "polygon", "polyline", "circle", "ellipse"):
        return False
    box = shape.bbox()
    if box is None or box[2] - box[0] > limit or box[3] - box[1] > limit:
        return False
    return box[0] - 2 <= run.x <= box[2] + 2 and box[1] - 2 <= run.y <= box[3] + 2


@_check(
    "puzzle.cards",
    "puzzles",
    "Gold border on the cards A and 7 only",
    3,
    "cards A, D, 4, 7 with a gold border on A and 7 only",
)
def _cards(ctx: Ctx) -> Outcome:
    assert ctx.doc is not None
    free = ctx.free()
    pools = {label: [run for run in free if run.text == label][:40] for label in "AD47"}
    if not all(pools.values()):
        return 0.0, "the four card faces A, D, 4, 7 are not all there"
    first = min(((a, d) for a in pools["A"] for d in pools["D"]), key=lambda p: _distance(*p))
    mid_x = (first[0].x + first[1].x) / 2
    mid_y = (first[0].y + first[1].y) / 2

    def from_middle(run: TextRun) -> float:
        return math.hypot(run.x - mid_x, run.y - mid_y)

    faces = {
        "A": first[0],
        "D": first[1],
        "4": min(pools["4"], key=from_middle),
        "7": min(pools["7"], key=from_middle),
    }
    width, height = _canvas(ctx)
    spread = max(_distance(a, b) for a in faces.values() for b in faces.values())
    if spread > 0.3 * width:
        return 0.0, "the card faces are far from each other"
    ctx.claim(*faces.values())
    limit = 0.06 * max(width, height)
    flipped = {
        label
        for label, run in faces.items()
        if any(_gold_border(shape, run, limit) for shape in ctx.doc.shapes)
    }
    hits = len(flipped & {"A", "7"})
    extras = len(flipped - {"A", "7"})
    return max(0.0, (hits - extras) / 2), "gold border on " + (", ".join(sorted(flipped)) or "none")


@_check(
    "puzzle.stamps",
    "puzzles",
    "Eight stamps from top to bottom with k squared inside",
    3,
    f"{', '.join(map(str, KEY.squares))} in a column, top to bottom",
)
def _stamps(ctx: Ctx) -> Outcome:
    candidates: dict[int, list[TextRun]] = {}
    for k, square in enumerate(ctx.key.squares, start=1):
        wanted = re.compile(rf"{square}|{k}(?:\^2|\*\*2|\u00b2)")
        candidates[k] = [
            run
            for run in ctx.free()
            if wanted.fullmatch(run.squashed) or wanted.fullmatch(run.text.replace(" ", ""))
        ]
    width, _ = _canvas(ctx)
    best: dict[int, TextRun] = {}
    for anchor in [run for runs in candidates.values() for run in runs]:
        column: dict[int, TextRun] = {}
        for k, runs in candidates.items():
            near = [run for run in runs if abs(run.x - anchor.x) <= 0.03 * width]
            if near:
                column[k] = near[0]
        if len(column) > len(best):
            best = column
    if len(best) < MIN_STAMPS:
        # One or two of these numbers (1, 4) are in many pictures for other reasons.
        return 0.0, f"{len(best)} stamp numbers in one column; at least {MIN_STAMPS} are needed"
    ordered = sorted(best)
    pairs = list(pairwise(ordered))
    right = sum(best[a].y < best[b].y for a, b in pairs)
    order_credit = right / len(pairs) if pairs else 0.0
    ctx.claim(*best.values())
    credit = 0.6 * len(best) / len(ctx.key.squares) + 0.4 * order_credit
    return credit, f"{len(best)} of 8 stamps in one column, {right} of {len(pairs)} in order"


@_check(
    "puzzle.bar",
    "puzzles",
    "The bottom bar lists candies, empty holes, arms, engines",
    3,
    f"{', '.join(map(str, KEY.bar))} in this order",
)
def _bar(ctx: Ctx) -> Outcome:
    wanted = list(ctx.key.bar)
    index = 0
    used: list[TextRun] = []
    for run in ctx.free():
        if run.v is None or run.v < 0.8:
            continue
        for text in re.findall(r"\d+", spaced(run.text)):
            if index < len(wanted) and int(text) == wanted[index]:
                index += 1
                used.append(run)
    if index == len(wanted):
        ctx.claim(*used)
    return index / len(wanted), f"{index} of {len(wanted)} numbers in order in the bottom part"


@_check("puzzle.lock", "puzzles", "The padlock shows A+B+C", 2, f"{KEY.lock}")
def _lock(ctx: Ctx) -> Outcome:
    run = ctx.find(re.compile(rf"\D{{0,6}}{ctx.key.lock}"), exact=True)
    return (1.0, f"text {run.text!r}") if run else (0.0, "no text that is the sum")


# --- puzzles with one answer each ----------------------------------------------------------


def _simple(
    check_id: str,
    title: str,
    expected: str,
    strong: str | re.Pattern[str] | None,
    weak: str | re.Pattern[str] | None = None,
    points: float = 2,
) -> None:
    """Register a check that wants one text: a strong form, or else a bare number."""

    def run(ctx: Ctx) -> Outcome:
        found = ctx.answer(strong, weak)
        return (1.0, f"text {found.text!r}") if found else (0.0, "answer not found")

    _SPECS.append(_Spec(check_id, "puzzles", title, points, expected, run))


_simple(
    "puzzle.ball",
    "Blackboard 1: the ball price",
    KEY.ball,
    re.compile(rf"(?<![\d.]){re.escape(KEY.ball)}(?!\d)"),
)
_simple(
    "puzzle.machines",
    "Screwdriver: minutes for 100 machines",
    f"{KEY.machines} minutes",
    _unit_form(KEY.machines, "分钟|分|min"),
)
_simple("puzzle.lily", "Greenhouse plate: the day of half cover", f"{KEY.lily}", _whole(KEY.lily))


@_check(
    "puzzle.compare",
    "puzzles",
    "Blackboard 2: compare 9.11 and 9.9",
    2,
    f"9.11 {KEY.compare_sign} 9.9",
)
def _compare(ctx: Ctx) -> Outcome:
    # The three parts can be three texts. A mark between two texts keeps the digits of the next
    # text from becoming a part of the number (9.9 and then a label "3" is not 9.93).
    mark = "\x00"
    sign = re.escape(ctx.key.compare_sign)
    pattern = re.compile(rf"(?<![\d.])9\.11{mark}?{sign}{mark}?9\.90*(?!\d)")
    if pattern.search(mark.join(run.squashed for run in ctx.runs)):
        return 1.0, "found"
    return 0.0, "no '9.11 < 9.9' in a row"


@_check(
    "puzzle.strawberry",
    "puzzles",
    "The word strawberry: every r red, other letters white",
    3,
    "'strawberry' with the three r red and the other seven letters white",
)
def _strawberry(ctx: Ctx) -> Outcome:
    best = (0, "no text 'strawberry'")
    for run in ctx.runs:
        letters = [(char, color) for char, color in run.letters if char.isalpha()]
        if "".join(char for char, _ in letters).lower() != "strawberry":
            continue
        right = sum(
            color_class(color) == ("red" if char.lower() == "r" else "white")
            for char, color in letters
        )
        if right >= best[0]:
            best = (right, f"{right} of 10 letters have the right color")
    return best[0] / 10, best[1]


@_check(
    "puzzle.bell",
    "puzzles",
    "The bell shows the number of r",
    2,
    f"the number {KEY.r_count} next to the word strawberry",
)
def _bell(ctx: Ctx) -> Outcome:
    anchors = [run for run in ctx.runs if "strawberry" in run.squashed.lower()]
    number = ctx.key.r_count
    run = _near(
        ctx, anchors, re.compile(rf"(?<![\d.])(?:{number}|{_CHINESE_DIGITS[number]})(?![\d.])")
    )
    return (1.0, f"text {run.text!r}") if run else (0.0, "no answer next to the word strawberry")


_simple(
    "puzzle.clock",
    "Clock: the small angle",
    f"{KEY.clock} degrees",
    re.compile(rf"(?<![\d.]){re.escape(KEY.clock)}(?!\d)"),
)
_simple(
    "puzzle.rank",
    "Badge: the rank after passing the second runner",
    f"{KEY.rank}",
    re.compile(
        rf"(?:第(?:{KEY.rank}|{_CHINESE_DIGITS[KEY.rank]})[名位]|[排名次]{{2}}\D{{0,2}}{KEY.rank}"
        rf"|{KEY.rank}nd|rank\D{{0,2}}{KEY.rank})[^\d{_NUMBER_CHARS}]*$"
    ),
)


@_check(
    "puzzle.children",
    "puzzles",
    "Collar label: the number of children",
    2,
    f"{KEY.children} children, or the number {KEY.children} next to the collar",
)
def _children(ctx: Ctx) -> Outcome:
    number = ctx.key.children
    run = ctx.find(_unit_form(number, "个|孩|人|children|kids"))
    if run is None:
        anchors = [
            run
            for run in ctx.runs
            if re.search("项圈|御用|大秦|collar", run.squashed, re.IGNORECASE)
        ]
        bare = re.compile(rf"(?<![\d.])(?:{number}|{_CHINESE_DIGITS[number]})(?![\d.])")
        run = _near(ctx, anchors, bare)
    return (1.0, f"text {run.text!r}") if run else (0.0, "answer not found")


@_check("puzzle.scale", "puzzles", "Both weights say 1 kg", 2, "two texts '1 kg'")
def _scale(ctx: Ctx) -> Outcome:
    weights = [
        run for run in ctx.runs if re.search(r"(?<![\d.])1(?:kg|公斤|千克)", run.squashed.lower())
    ]
    return min(1.0, len(weights) / 2), f"{len(weights)} texts with 1 kg"


@_check("puzzle.monty", "puzzles", "Three doors: the chance when you switch", 2, "2/3")
def _monty(ctx: Ctx) -> Outcome:
    pattern = re.compile(r"(?<![\d/.])2/3(?![\d/])|(?<![\d.])66(?:\.\d+)?%|0\.66\d*|(?<![\d.])67%")
    run = ctx.find(pattern, claim=False)
    return (1.0, f"text {run.text!r}") if run else (0.0, "answer not found")


_simple(
    "puzzle.birthday",
    "Balloon: people for a 50 percent chance",
    f"{KEY.birthday}",
    _whole(KEY.birthday),
)
_simple(
    "puzzle.hanoi",
    "Hanoi: the fewest moves for seven disks",
    f"{KEY.hanoi}",
    _whole(KEY.hanoi),
)

# The river puzzle. A step starts at a marker: a circled number, "step 3", "3.".
_RIVER_MARK = re.compile(
    r"[\u2460-\u2469]|第\s*\d+\s*步|(?:步骤|step)\s*\d+"
    r"|(?<![\d.])\d{1,2}\s*[.\u3001)\uff09:\uff1a]\s*(?=农夫|farmer)",
    re.IGNORECASE,
)
# A text that can be a step names a thing of the puzzle, or says that the farmer goes back. An arrow
# alone is not enough: other answers in the picture ("... -> 8 days") have arrows too.
_RIVER_WORDS = re.compile(
    "农夫|狼|羊|菜|返回|返|回|独自|空船|farmer|wolf|sheep|goat|cabbage|back|return|alone|empty",
    re.IGNORECASE,
)
# A step with no marker ends at an arrow. One text can hold the whole plan.
_RIVER_ARROW_STEP = re.compile("[^\u2192\u2190]*[\u2192\u2190]")
_CARGO_WORDS = {
    "wolf": ("狼", "wolf"),
    "sheep": ("羊", "sheep", "goat", "lamb"),
    "cabbage": ("菜", "cabbage", "vegetable"),
}
_ALONE = ("独", "空船", "alone", "empty", "only the farmer")
_OUT, _BACK = "\u2192", "\u2190"


def _river_steps(ctx: Ctx) -> list[str]:
    """The text of each crossing step, in document order.

    When the document has step markers, a step is the text after a marker. Else a step is the
    text up to an arrow, so a text with seven arrows holds seven steps.
    """
    marked: list[str] = []
    plain: list[str] = []
    for run in ctx.runs:
        if not _RIVER_WORDS.search(run.text):
            continue
        spans = list(_RIVER_MARK.finditer(run.text))
        if spans:
            ends = [span.start() for span in spans[1:]] + [len(run.text)]
            marked.extend(run.text[s.end() : e] for s, e in zip(spans, ends, strict=True))
        else:
            plain.extend(_RIVER_ARROW_STEP.findall(run.text))
    return marked or plain


def _cargo_of(step: str) -> str:
    """The cargo named in a step: a name, ``""`` for none, ``"?"`` for more than one."""
    lowered = step.lower()
    named = [name for name, words in _CARGO_WORDS.items() if any(w in lowered for w in words)]
    if len(named) > 1:
        return "?"
    return named[0] if named else ""


@_check(
    "puzzle.river",
    "puzzles",
    "A legal crossing for wolf, sheep and cabbage",
    3,
    f"a legal plan that ends with all across ({KEY.river_steps} steps at least), "
    "an empty return marked as the farmer alone",
)
def _river(ctx: Ctx) -> Outcome:
    steps = _river_steps(ctx)
    if len(steps) < 3:
        return 0.0, f"{len(steps)} steps found"
    cargo: list[str | None] = []
    unmarked = 0
    mismatched = False
    for index, step in enumerate(steps):
        named = _cargo_of(step)
        cargo.append(named or None)
        arrow_out, arrow_back = _OUT in step, _BACK in step
        if arrow_out != arrow_back and arrow_out != (index % 2 == 0):
            mismatched = True
        if named == "" and index % 2 == 1 and not any(w in step.lower() for w in _ALONE):
            unmarked += 1
    if "?" in cargo:
        return 0.0, "a step names more than one cargo"
    if mismatched:
        return 0.2, "an arrow does not match the order out, back, out"
    verdict = check_river(cargo)
    if verdict.legal and verdict.complete:
        if unmarked:
            return 0.7, f"legal; {unmarked} empty return not marked as the farmer alone"
        return 1.0, f"legal, {len(steps)} steps"
    share = min(1.0, verdict.valid_steps / ctx.key.river_steps)
    reason = verdict.reason or "not all across"
    return 0.4 * share, f"{len(steps)} steps, {verdict.valid_steps} valid: {reason}"


_simple(
    "puzzle.snail",
    "Boarding pass 1: days for the snail",
    f"{KEY.snail} days",
    _unit_form(KEY.snail, "天|days?"),
)
_simple(
    "puzzle.cats",
    "Boarding pass 2: the number of cats",
    f"{KEY.cats} cats",
    _unit_form(KEY.cats, "只|猫|cats?"),
)


@_check(
    "puzzle.boxes",
    "puzzles",
    "The three mislabeled boxes on a yellow sticker",
    2,
    "labels for all-apple, all-peach, mixed; a yellow sticker",
)
def _boxes(ctx: Ctx) -> Outcome:
    assert ctx.doc is not None
    labels = sum(word in ctx.joined for word in ("全苹果", "全桃子", "苹果桃子混合"))
    yellow = any(shape.filled and is_yellow(shape.fill) for shape in ctx.doc.shapes)
    return 0.8 * labels / 3 + 0.2 * yellow, f"{labels} of 3 labels; yellow {_yes(yellow)}"


_STROOP = "红蓝绿"


def _stroop_words(ctx: Ctx) -> list[tuple[str, Color | None, TextRun]] | None:
    """The three words, each with its fill: from one text, or from three one-letter texts."""
    for run in ctx.runs:
        chosen = [(char, color) for char, color in run.letters if char in _STROOP]
        if "".join(char for char, _ in chosen) == _STROOP and len(run.text) <= 12:
            return [(char, color, run) for char, color in chosen]
    singles = {char: [run for run in ctx.runs if run.text == char][:12] for char in _STROOP}
    if not all(singles.values()):
        return None
    best = min(
        ((a, b, c) for a in singles["红"] for b in singles["蓝"] for c in singles["绿"]),
        key=lambda t: _distance(t[0], t[1]) + _distance(t[1], t[2]) + _distance(t[0], t[2]),
    )
    return [(run.text, run.letters[0][1] if run.letters else None, run) for run in best]


@_check(
    "puzzle.stroop",
    "puzzles",
    "The color-word sign",
    3,
    "red, blue, green written in blue, green, red; the caption; the order blue, green, red",
)
def _stroop(ctx: Ctx) -> Outcome:
    caption = bool(re.search("读墨色.?不读字义", ctx.joined))
    order = bool(re.search("蓝[、,]*绿[、,]*红", ctx.joined))
    credit = 0.2 * caption + 0.2 * order
    notes = [f"caption {_yes(caption)}", f"reading order {_yes(order)}"]
    words = _stroop_words(ctx)
    if words is None:
        return credit, "; ".join(["no red, blue, green words", *notes])
    wanted = {"红": "blue", "蓝": "green", "绿": "red"}
    right = sum(color_class(color) == wanted[char] for char, color, _ in words)
    runs = [run for _, _, run in words]
    xs = [run.x for run in runs]
    ys = [run.y for run in runs]
    in_order = len({id(run) for run in runs}) == 1 or xs == sorted(xs) or ys == sorted(ys)
    credit += 0.5 * right / 3 + 0.1 * in_order
    return credit, "; ".join([f"{right} of 3 words have the right color", *notes])


@_check(
    "puzzle.equal_length",
    "puzzles",
    "Two lines of equal length next to the text 'equal length'",
    2,
    "two parallel horizontal lines with the same length, and the text",
)
def _equal_length(ctx: Ctx) -> Outcome:
    assert ctx.doc is not None
    label = next((run for run in ctx.runs if "等长" in run.squashed), None)
    width, height = _canvas(ctx)
    lines: list[tuple[float, float, float]] = []  # length, middle x, middle y
    for shape in ctx.doc.shapes:
        ends = shape.segment()
        if ends is None:
            continue
        x1, y1, x2, y2 = ends
        size = abs(x2 - x1)
        if size >= 0.01 * width and abs(y2 - y1) <= 0.02 * size:
            lines.append((size, (x1 + x2) / 2, (y1 + y2) / 2))
    found = False
    for i, first in enumerate(lines):
        for second in lines[i + 1 :]:
            same = abs(first[0] - second[0]) <= 0.005 * max(first[0], second[0])
            apart = 0 < abs(first[2] - second[2]) <= 0.08 * height
            if not (same and apart):
                continue
            if label is None:
                found = True
                continue
            middle_x = (first[1] + second[1]) / 2
            middle_y = (first[2] + second[2]) / 2
            if math.hypot(middle_x - label.x, middle_y - label.y) <= 0.12 * width:
                found = True
    credit = 0.4 * (label is not None) + (0.6 if label is not None else 0.3) * found
    return credit, f"text {_yes(label is not None)}; equal pair {_yes(found)}"


@_check(
    "puzzle.syllogism",
    "puzzles",
    "The robot's chest: the syllogism",
    2,
    "the text 'not necessarily valid'",
)
def _syllogism(ctx: Ctx) -> Outcome:
    right = any(run.squashed.endswith("不必然成立") for run in ctx.runs)
    wrong = any(re.search("(?<!不)必然成立", run.squashed) for run in ctx.runs)
    if right and not wrong:
        return 1.0, "found"
    if right and wrong:
        return 0.5, "both options are written"
    return 0.0, "the right option is not written"


_simple(
    "puzzle.percent",
    "Robot 2: the number after +20 percent and -20 percent",
    f"{KEY.percent}%",
    re.compile(rf"(?<![\d.]){KEY.percent}(?:\.0+)?%"),
    _bare(KEY.percent),
)


@_check("puzzle.palindrome", "puzzles", "The banner text", 2, "the nine characters of the banner")
def _palindrome(ctx: Ctx) -> Outcome:
    if "上海自来水来自海上" in ctx.joined:
        return 1.0, "found"
    return 0.0, "the banner text is not complete"


@_check("puzzle.sleeves", "puzzles", "One character on each sleeve", 2, "one text for each sleeve")
def _sleeves(ctx: Ctx) -> Outcome:
    qin = any(run.text == "秦" for run in ctx.runs)
    wu = any(run.text == "悟" for run in ctx.runs)
    return 0.5 * qin + 0.5 * wu, f"first character {_yes(qin)}; second {_yes(wu)}"


# --- run the rubric ------------------------------------------------------------------------

CHECK_IDS = tuple(spec.id for spec in _SPECS)


def score_svg(svg: str | None, key: AnswerKey = KEY, *, truncated: bool = False) -> ScoreReport:
    """Score the text of one SVG document (``None``: the reply had none)."""
    return _score(None if svg is None else Extraction(svg, truncated, 1), key)


def score_reply(reply: str, key: AnswerKey = KEY) -> ScoreReport:
    """Cut the SVG out of a reply, and score it."""
    return _score(extract_svg(reply), key)


def _score(extraction: Extraction | None, key: AnswerKey) -> ScoreReport:
    svg = extraction.svg if extraction else None
    doc = read_svg(svg) if svg else None
    strict = strict_problem(svg) if svg else None
    ctx = Ctx(extraction, doc, strict, key)
    results: list[CheckResult] = []
    for spec in _SPECS:
        if spec.needs_doc and doc is None:
            credit, evidence = 0.0, "no SVG document"
        else:
            try:
                credit, evidence = spec.run(ctx)
            except Exception as error:  # a check must never stop the scoring
                credit, evidence = 0.0, f"the check failed: {type(error).__name__}: {error}"
        results.append(
            CheckResult(
                spec.id,
                spec.group,
                spec.title,
                spec.points,
                max(0.0, min(1.0, credit)),
                evidence,
                spec.expected,
            )
        )
    return ScoreReport(tuple(results))
