"""The prompt and the answer key of the complex Pelican benchmark (no model, no network).

The prompt is the text that a model gets, so the first tests pin it. The key comes from small
solvers; the tests check each solver on its own and the final values together.
"""

from __future__ import annotations

from fractions import Fraction
from itertools import product

import pytest

from pi_agent_cli.benchmarks.pelican_complex.key import (
    KEY,
    PAIRS,
    ball_price,
    birthday_people,
    build_key,
    candy_counts,
    cats_needed,
    check_river,
    clock_angle,
    hanoi_moves,
    is_failing_draw,
    lily_day,
    machine_minutes,
    percent_after,
    shortest_river_plan,
    snail_days,
    solve_candy,
)
from pi_agent_cli.benchmarks.pelican_complex.prompt import (
    PELICAN_COMPLEX_PROMPT,
    PROMPT_FILE,
    load_prompt,
    prompt_sha256,
)

# The SHA-256 of the prompt. When this test fails, the prompt changed. Then read ``key.py`` and
# ``rubric.py`` again, because the answers belong to this text, and set the new value on purpose.
PROMPT_SHA256 = "bd671627fdb326b776e05126be834040806454a11c79b140eb42ccb35b695519"


# --- the prompt ----------------------------------------------------------------------------


def test_prompt_is_pinned() -> None:
    assert prompt_sha256(PELICAN_COMPLEX_PROMPT) == PROMPT_SHA256


def test_prompt_file_has_lf_line_ends_and_no_bom() -> None:
    raw = PROMPT_FILE.read_bytes()
    assert b"\r" not in raw
    assert not raw.startswith(b"\xef\xbb\xbf")


def test_load_prompt_makes_lf_and_cuts_the_edges(tmp_path) -> None:
    path = tmp_path / "prompt.txt"
    path.write_bytes(b"\r\n  line one\r\nline two\r\n\r\n")
    assert load_prompt(path) == "line one\nline two"


def test_prompt_sha256_is_a_digest_of_utf8() -> None:
    assert prompt_sha256("") == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    assert len(prompt_sha256("鹈鹕")) == 64


def test_prompt_does_not_hold_the_answers() -> None:
    """The model gets this text as it is. It writes the variable N, and never the value."""
    assert f"QIN-{KEY.candy_draw}" not in PELICAN_COMPLEX_PROMPT
    assert "QIN-N" in PELICAN_COMPLEX_PROMPT
    for answer in (str(KEY.hanoi), str(KEY.lock), KEY.ball):
        assert answer not in PELICAN_COMPLEX_PROMPT


# --- the candy puzzle ----------------------------------------------------------------------


def test_candy_counts_come_from_the_table_of_the_prompt() -> None:
    assert candy_counts(PELICAN_COMPLEX_PROMPT) == (7, 9, 8, 7, 6, 4)
    assert KEY.counts == (7, 9, 8, 7, 6, 4)


def test_candy_counts_refuse_a_prompt_without_the_table() -> None:
    with pytest.raises(ValueError, match="six counts"):
        candy_counts("no table here")


def test_a_changed_table_changes_the_key() -> None:
    table = "| 圆形 | 3 | 2 | 1 |\n| 五角星形 | 1 | 2 | 1 |\n"
    assert candy_counts(table) == (3, 2, 1, 1, 2, 1)
    key = build_key(table)
    # The biggest draw with no good pair takes both melons, the round apple (3 against 2 star
    # peaches) and the round peach (2 against 1 star apple): 1 + 1 + 3 + 2 = 7.
    assert key.worst_case == (3, 2, 1, 0, 0, 1)
    assert key.candy_draw == 8


def test_a_table_with_two_worst_draws_stops_the_key() -> None:
    """The scorer wants one worst-case board. A tie would make the board ambiguous."""
    table = "| 圆形 | 1 | 1 | 1 |\n| 五角星形 | 1 | 1 | 1 |\n"
    with pytest.raises(ValueError, match="not one draw"):
        build_key(table)


def test_the_good_pairs_are_round_apple_with_star_peach_and_round_peach_with_star_apple() -> None:
    assert PAIRS == ((0, 4), (1, 3))


def _good_pair(draw: tuple[int, ...]) -> bool:
    """The rule of the prompt, written again with no help from ``key.py``.

    The kinds: 0 round apple, 1 round peach, 2 round melon, 3 star apple, 4 star peach,
    5 star melon. A draw is good when it has a round apple and a star peach, or a round peach and
    a star apple.
    """
    return (draw[0] > 0 and draw[4] > 0) or (draw[1] > 0 and draw[3] > 0)


def test_the_candy_answer_is_right_for_every_draw() -> None:
    """Try all 201,600 draws that the bag can give: no other rule is used than ``_good_pair``."""
    counts = KEY.counts
    biggest_failing = -1
    biggest: list[tuple[int, ...]] = []
    for draw in product(*(range(most + 1) for most in counts)):
        if _good_pair(draw):
            continue
        total = sum(draw)
        if total > biggest_failing:
            biggest_failing, biggest = total, [draw]
        elif total == biggest_failing:
            biggest.append(draw)
    assert biggest_failing + 1 == KEY.candy_draw == 29
    assert biggest == [KEY.worst_case] == [(7, 9, 8, 0, 0, 4)]
    assert sum(KEY.worst_case) == KEY.candy_draw - 1


def test_solve_candy_on_a_small_bag() -> None:
    draw, worst = solve_candy((1, 1, 1, 1, 1, 1))
    assert draw == 5
    assert all(sum(item) == 4 for item in worst)
    assert all(is_failing_draw(item, (1, 1, 1, 1, 1, 1)) for item in worst)


def test_is_failing_draw() -> None:
    counts = (7, 9, 8, 7, 6, 4)
    assert is_failing_draw((7, 9, 8, 0, 0, 4), counts)
    assert not is_failing_draw((1, 0, 0, 0, 1, 0), counts)  # round apple and star peach
    assert not is_failing_draw((0, 1, 0, 1, 0, 0), counts)  # round peach and star apple
    assert not is_failing_draw((8, 0, 0, 0, 0, 0), counts)  # more than the bag has
    assert not is_failing_draw((1, 2, 3), counts)  # not six numbers


# --- the small puzzles ---------------------------------------------------------------------


def test_the_small_solvers() -> None:
    assert ball_price() == Fraction(1, 20)
    assert machine_minutes() == 5
    assert lily_day() == 47
    assert clock_angle() == Fraction(15, 2)
    assert clock_angle(6, 0) == 180
    assert clock_angle(12, 0) == 0
    assert birthday_people() == 23
    assert snail_days() == 8
    assert cats_needed() == 5
    assert percent_after() == 96
    assert hanoi_moves() == 127
    assert hanoi_moves(1) == 1


def test_the_snail_does_not_slide_back_after_it_is_out() -> None:
    # 10 meters, up 3 and down 2: it is at 9 m after day 7 and out on day 8 (not day 10).
    assert snail_days(3, 2, 10) == 8
    assert snail_days(5, 0, 10) == 2


def test_the_key_values_together() -> None:
    assert KEY.candy_draw == 29
    assert KEY.ball == "0.05"
    assert KEY.machines == 5
    assert KEY.lily == 47
    assert KEY.compare_sign == "<"
    assert KEY.r_count == 3
    assert KEY.clock == "7.5"
    assert KEY.rank == 2
    assert KEY.children == 4
    assert KEY.switch == Fraction(2, 3)
    assert KEY.birthday == 23
    assert KEY.hanoi == 127
    assert KEY.snail == 8
    assert KEY.cats == 5
    assert KEY.percent == 96
    assert KEY.lock == 5 + 5 + 47
    assert KEY.squares == (1, 4, 9, 16, 25, 36, 49, 64)
    assert KEY.bar == (41, 2, 8, 4)
    assert KEY.bar[0] == sum(KEY.counts)
    assert KEY.river_steps == 7


# --- the river puzzle ----------------------------------------------------------------------


def test_the_shortest_river_plan_is_legal_and_has_seven_steps() -> None:
    plan = shortest_river_plan()
    verdict = check_river(plan)
    assert (verdict.legal, verdict.complete) == (True, True)
    assert len(plan) == 7
    assert plan[0] == "sheep"  # nothing else can go first
    assert plan[-1] == "sheep"


def test_a_known_plan_is_accepted() -> None:
    plan = ["sheep", None, "wolf", "sheep", "cabbage", None, "sheep"]
    assert check_river(plan).complete


def test_a_plan_that_leaves_the_wolf_with_the_sheep_is_refused() -> None:
    verdict = check_river(["cabbage"])
    assert not verdict.legal
    assert verdict.valid_steps == 0
    assert "unsafe" in verdict.reason


def test_a_plan_that_leaves_the_sheep_with_the_cabbage_is_refused() -> None:
    verdict = check_river(["wolf"])
    assert not verdict.legal
    assert verdict.valid_steps == 0


def test_cargo_must_be_on_the_bank_of_the_farmer() -> None:
    # The sheep crosses. On the way back the farmer is on the far bank, and the wolf is not.
    verdict = check_river(["sheep", "wolf"])
    assert not verdict.legal
    assert verdict.valid_steps == 1
    assert "wolf" in verdict.reason


def test_a_legal_plan_that_does_not_end_is_not_complete() -> None:
    verdict = check_river(["sheep", None])
    assert verdict.legal
    assert not verdict.complete
    assert verdict.near == frozenset({"farmer", "wolf", "cabbage"})
    assert "Not all crossed" in verdict.reason


def test_the_river_plan_is_not_shorter_than_seven_steps() -> None:
    """A search over every plan of six steps or fewer finds no way across."""
    cargo = (None, "wolf", "sheep", "cabbage")
    for length in range(1, 7):
        for plan in product(cargo, repeat=length):
            assert not check_river(plan).complete
