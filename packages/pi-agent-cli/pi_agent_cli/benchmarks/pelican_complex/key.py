"""The answer key of the complex Pelican benchmark.

Each answer comes from a small solver. The candy data comes from the table in the prompt, so a
change of the prompt shows in the key. A test pins the final values. Only the scorer reads this
module. A run never sees it.
"""

from __future__ import annotations

import re
from collections import deque
from collections.abc import Sequence
from dataclasses import dataclass
from decimal import Decimal
from fractions import Fraction
from itertools import product

from pi_agent_cli.benchmarks.pelican_complex.prompt import PELICAN_COMPLEX_PROMPT

# The six candy kinds, in the fixed order of the prompt: round apple, round peach, round melon,
# star apple, star peach, star melon.
KIND_COUNT = 6
# A draw is good when it has both kinds of one pair:
# (round apple, star peach) or (round peach, star apple).
PAIRS = ((0, 4), (1, 3))

# What the prompt says about the plate, the octopus and the engines.
PLATE_HOLES = 6
PLATE_TIGHT = 3
PLATE_TURNING = 1
OCTOPUS_ARMS = 8
ENGINES = 4

_TABLE_ROW = re.compile(r"^\|\s*(圆形|五角星形)\s*\|(.+)\|\s*$", re.MULTILINE)


def candy_counts(prompt: str) -> tuple[int, ...]:
    """The six candy counts, read from the table of the prompt (round row, then star row)."""
    rows: dict[str, list[int]] = {}
    for match in _TABLE_ROW.finditer(prompt):
        rows[match.group(1)] = [int(number) for number in re.findall(r"\d+", match.group(2))]
    counts = (*rows.get("圆形", ()), *rows.get("五角星形", ()))
    if len(counts) != KIND_COUNT:
        raise ValueError("The candy table of the prompt has no six counts.")
    return counts


def is_failing_draw(draw: Sequence[int], counts: Sequence[int]) -> bool:
    """True when ``draw`` can be taken from the bag and has no good pair."""
    if len(draw) != len(counts):
        return False
    if any(not 0 <= amount <= most for amount, most in zip(draw, counts, strict=True)):
        return False
    return not any(draw[a] > 0 and draw[b] > 0 for a, b in PAIRS)


def solve_candy(counts: tuple[int, ...]) -> tuple[int, tuple[tuple[int, ...], ...]]:
    """The fewest candies that always give a good pair, and the biggest failing draws.

    A failing draw has no good pair, so it leaves out one kind of each pair. The biggest one
    takes every candy of the other kinds.
    """
    best = -1
    worst: list[tuple[int, ...]] = []
    for present in product((False, True), repeat=len(counts)):
        if any(present[a] and present[b] for a, b in PAIRS):
            continue
        draw = tuple(count if here else 0 for count, here in zip(counts, present, strict=True))
        total = sum(draw)
        if total > best:
            best, worst = total, [draw]
        elif total == best and draw not in worst:
            worst.append(draw)
    return best + 1, tuple(worst)


def ball_price() -> Fraction:
    """A racket and a ball cost 1.10 and the racket costs 1.00 more: ball + (ball + 1.00)."""
    return (Fraction(110, 100) - Fraction(100, 100)) / 2


def machine_minutes() -> int:
    """5 machines make 5 parts in 5 minutes. 100 machines make 100 parts in how many minutes?"""
    rate = Fraction(5, 5 * 5)  # parts for each machine in each minute
    return int(Fraction(100) / (rate * 100))


def lily_day(full_day: int = 48) -> int:
    """The area doubles every day, so it was half the day before the pond was full."""
    return full_day - 1


def clock_angle(hour: int = 3, minute: int = 15) -> Fraction:
    """The small angle between the hands, in degrees."""
    hour_angle = Fraction((hour % 12) * 30) + Fraction(minute, 2)
    minute_angle = Fraction(minute * 6)
    angle = abs(hour_angle - minute_angle) % 360
    return min(angle, 360 - angle)


def birthday_people(days: int = 365) -> int:
    """The fewest people for which two share a birthday with a chance above 50 percent."""
    all_different = Fraction(1)
    people = 0
    while True:
        people += 1
        all_different *= Fraction(days - people + 1, days)
        if 1 - all_different > Fraction(1, 2):
            return people


def snail_days(up: int = 3, down: int = 2, depth: int = 10) -> int:
    """Days until the snail is out of the well. It does not slide back after it is out."""
    height = 0
    day = 0
    while True:
        day += 1
        height += up
        if height >= depth:
            return day
        height -= down


def cats_needed() -> int:
    """5 cats catch 5 mice in 5 minutes. How many cats catch 100 mice in 100 minutes?"""
    rate = Fraction(5, 5 * 5)  # mice for each cat in each minute
    return int(Fraction(100) / (rate * 100))


def percent_after(up: int = 20, down: int = 20) -> int:
    """A number goes up by ``up`` percent, then the new value goes down by ``down`` percent."""
    return int(Fraction(100 + up, 100) * Fraction(100 - down, 100) * 100)


def hanoi_moves(disks: int = 7) -> int:
    return 2**disks - 1


# The river puzzle. The farmer starts on the near bank with the wolf, the sheep and the cabbage.
RIVER_CARGO = ("wolf", "sheep", "cabbage")
_EVERYONE = frozenset({"farmer", *RIVER_CARGO})


@dataclass(frozen=True)
class RiverVerdict:
    legal: bool
    complete: bool
    valid_steps: int
    near: frozenset[str]  # who is on the near bank at the end of the valid steps
    reason: str = ""


def _river_unsafe(bank: frozenset[str]) -> bool:
    """A bank with no farmer is unsafe when the wolf is with the sheep, or the sheep with the
    cabbage."""
    if "farmer" in bank:
        return False
    return {"wolf", "sheep"} <= bank or {"sheep", "cabbage"} <= bank


def check_river(steps: Sequence[str | None]) -> RiverVerdict:
    """Run a list of crossings. A step is the cargo (``wolf``, ``sheep``, ``cabbage``) or None.

    The farmer rows every step, so the steps go out, back, out, back, and so on.
    """
    near = _EVERYONE
    for index, cargo in enumerate(steps):
        outward = index % 2 == 0
        source = near if outward else _EVERYONE - near
        problem = ""
        if "farmer" not in source:
            problem = "The farmer is not on this bank."
        elif cargo is not None and cargo not in source:
            problem = f"The {cargo} is not on this bank."
        moving = frozenset({"farmer"} | ({cargo} if cargo else set()))
        if not problem and _river_unsafe(source - moving):
            problem = "The bank that the farmer left is unsafe."
        if problem:
            return RiverVerdict(False, False, index, near, problem)
        near = near - moving if outward else near | moving
    return RiverVerdict(True, not near, len(steps), near, "" if not near else "Not all crossed.")


def shortest_river_plan() -> tuple[str | None, ...]:
    """A shortest plan, found by a breadth-first search. The key uses its length."""
    queue: deque[tuple[str | None, ...]] = deque([()])
    seen = {_EVERYONE}
    while queue:
        plan = queue.popleft()
        for cargo in (None, *RIVER_CARGO):
            candidate = (*plan, cargo)
            verdict = check_river(candidate)
            if not verdict.legal:
                continue
            if verdict.complete:
                return candidate
            if verdict.near not in seen:
                seen.add(verdict.near)
                queue.append(candidate)
    raise RuntimeError("The river puzzle has no plan.")


@dataclass(frozen=True)
class AnswerKey:
    counts: tuple[int, ...]
    candy_draw: int  # N
    worst_case: tuple[int, ...]  # the one biggest failing draw: N - 1 candies
    ball: str
    machines: int
    lily: int
    compare_sign: str
    r_count: int
    clock: str
    rank: int
    children: int
    switch: Fraction
    birthday: int
    hanoi: int
    snail: int
    cats: int
    percent: int
    lock: int
    squares: tuple[int, ...]
    bar: tuple[int, int, int, int]
    river_steps: int


def build_key(prompt: str) -> AnswerKey:
    counts = candy_counts(prompt)
    draw, worst = solve_candy(counts)
    if len(worst) != 1:
        raise ValueError("The worst case of the candy puzzle is not one draw.")
    price = ball_price()
    machines = machine_minutes()
    lily = lily_day()
    return AnswerKey(
        counts=counts,
        candy_draw=draw,
        worst_case=worst[0],
        ball=f"{float(price):.2f}",
        machines=machines,
        lily=lily,
        compare_sign="<" if Decimal("9.11") < Decimal("9.9") else ">",
        r_count="strawberry".count("r"),
        clock=f"{float(clock_angle()):g}",
        # You pass the runner who was second: you are second now.
        rank=2,
        # Three sisters and one brother. Each sister has exactly one brother.
        children=3 + 1,
        # The host always opens a goat door and always offers the switch: switching wins 2/3.
        switch=Fraction(2, 3),
        birthday=birthday_people(),
        hanoi=hanoi_moves(),
        snail=snail_days(),
        cats=cats_needed(),
        percent=percent_after(),
        # A is the ball price times 100, B the machine answer, C the lily answer.
        lock=int(price * 100) + machines + lily,
        squares=tuple(k * k for k in range(1, 9)),
        bar=(sum(counts), PLATE_HOLES - PLATE_TIGHT - PLATE_TURNING, OCTOPUS_ARMS, ENGINES),
        river_steps=len(shortest_river_plan()),
    )


KEY = build_key(PELICAN_COMPLEX_PROMPT)
