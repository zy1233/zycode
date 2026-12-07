"""The rubric of the complex Pelican benchmark (no model, no network).

A made-up picture (``_pelican_complex_golden.py``) earns every point. Each test below takes one
part out, or changes one answer, and asks what the rubric does. The rubric reads the SVG source,
so a test only needs a few texts and shapes.
"""

from __future__ import annotations

import json

import pytest
from _pelican_complex_golden import DEPENDENTS, PART_NAMES, golden_svg

from pi_agent_cli.benchmarks.pelican_complex import rubric
from pi_agent_cli.benchmarks.pelican_complex.key import KEY
from pi_agent_cli.benchmarks.pelican_complex.rubric import (
    CHECK_IDS,
    GROUPS,
    Ctx,
    ScoreReport,
    score_reply,
    score_svg,
)
from pi_agent_cli.benchmarks.pelican_complex.svg import extract_svg, read_svg, strict_problem

XMLNS = "http://www.w3.org/2000/svg"

# The checks that read the whole file and not one part of the picture.
STRUCTURAL = {
    "svg.document",
    "svg.well_formed",
    "svg.standalone",
    "svg.references",
    "svg.no_cycles",
    "detail.shapes",
    "detail.labels",
    "detail.palette",
}
# The checks that need two or more parts at once, so they have no part of their own.
DERIVED = {"candy.board_position", "candy.consistency", "candy.no_variable"}


def label(body: str, x: float = 500, y: float = 500, size: float = 20, extra: str = "") -> str:
    return f'<text x="{x}" y="{y}" font-size="{size}" text-anchor="middle"{extra}>{body}</text>'


def swapped(check_id: str, *items: str) -> ScoreReport:
    """The golden picture with the part of ``check_id`` taken out and ``items`` put in.

    The picture has few shapes here: the tests that use this look at one check, and the
    shapes only make the scoring slower.
    """
    svg = golden_svg(without=[check_id], shapes=10).replace("</svg>", "".join(items) + "</svg>")
    return score_svg(svg)


def only(*items: str, view: str = "0 0 1000 1000") -> ScoreReport:
    """A small picture of ``items`` and nothing else."""
    return score_svg(f'<svg xmlns="{XMLNS}" viewBox="{view}">{"".join(items)}</svg>')


# --- the whole picture ---------------------------------------------------------------------


def test_the_golden_picture_earns_every_point() -> None:
    report = score_svg(golden_svg())
    assert report.percent == 100
    assert report.earned == report.maximum == 103
    assert report.group_totals() == {
        "validity": (14, 14),
        "detail": (10, 10),
        "candy": (19, 19),
        "puzzles": (60, 60),
    }
    assert all(result.credit == 1 for result in report.results)


def test_the_checks_are_listed_once_in_four_groups() -> None:
    assert len(CHECK_IDS) == len(set(CHECK_IDS)) == 42
    assert GROUPS == ("validity", "detail", "candy", "puzzles")
    report = score_svg(golden_svg())
    assert tuple(result.id for result in report.results) == CHECK_IDS
    assert {result.group for result in report.results} == set(GROUPS)
    for result in report.results:
        assert result.id.split(".")[0] in {"svg", "detail", "candy", "puzzle"}
        assert result.title
        assert result.expected
        assert result.points > 0


def test_every_check_has_a_part_in_the_golden_picture_or_is_listed_here() -> None:
    """A new check needs a part in the golden picture, or a place in the two sets above."""
    assert set(CHECK_IDS) - STRUCTURAL - DERIVED == set(PART_NAMES)


@pytest.mark.parametrize("part", PART_NAMES)
def test_a_part_that_is_missing_costs_its_check_and_nothing_else(part: str) -> None:
    base = score_svg(golden_svg())
    report = score_svg(golden_svg(without=[part]))
    changed = {
        result.id for result in report.results if abs(result.credit - base.credit(result.id)) > 1e-9
    }
    assert changed == DEPENDENTS.get(part, {part})
    assert report.credit(part) < 1


def test_a_reply_with_prose_and_a_code_fence_is_scored_like_the_file() -> None:
    reply = f"Here is the picture.\n\n```svg\n{golden_svg()}\n```\n\nI hope it helps."
    assert score_reply(reply).percent == 100


def test_a_reply_with_no_svg_scores_zero() -> None:
    report = score_reply("I cannot draw that.")
    assert report.percent == 0
    assert report.result("svg.document").evidence.startswith("No <svg>")
    assert report.result("puzzle.ball").evidence == "no SVG document"


@pytest.mark.parametrize("text", [None, "", "hello", "<html></html>"])
def test_no_document_scores_zero(text: str | None) -> None:
    assert score_svg(text).percent == 0


def test_a_reply_that_is_cut_before_the_closing_tag_keeps_most_of_its_score() -> None:
    cut = golden_svg()[: -len("</svg>")]
    report = score_reply("Sure:\n" + cut)
    assert report.credit("svg.document") == pytest.approx(0.2)
    assert report.credit("svg.well_formed") == pytest.approx(0.35)
    assert 90 < report.percent < 100  # only the two validity checks lose points


def test_the_truncated_flag_has_the_same_effect() -> None:
    report = score_svg(golden_svg(), truncated=True)
    assert report.credit("svg.document") == pytest.approx(0.2)


def test_a_check_that_fails_gives_no_credit_and_does_not_stop_the_others(monkeypatch) -> None:
    def boom(ctx: Ctx):
        raise ZeroDivisionError("division by zero")

    spec = rubric._Spec("x.boom", "puzzles", "A check that fails", 5, "nothing", boom)
    monkeypatch.setattr(rubric, "_SPECS", [*rubric._SPECS, spec])
    report = score_svg(golden_svg())
    assert report.credit("x.boom") == 0
    assert "ZeroDivisionError" in report.result("x.boom").evidence
    assert report.credit("puzzle.ball") == 1


@pytest.mark.parametrize(("given", "kept"), [(2.5, 1.0), (-1.0, 0.0), (0.4, 0.4)])
def test_a_credit_is_kept_between_zero_and_one(monkeypatch, given: float, kept: float) -> None:
    spec = rubric._Spec("x.size", "puzzles", "t", 1, "e", lambda ctx: (given, "e"))
    monkeypatch.setattr(rubric, "_SPECS", [spec])
    assert score_svg(golden_svg()).results[0].credit == kept


def test_an_empty_report_has_zero_percent() -> None:
    assert ScoreReport(()).percent == 0


def test_the_report_has_a_dict_a_text_and_a_lookup() -> None:
    report = score_svg(golden_svg(without=["puzzle.ball", "puzzle.lock"]))
    data = report.to_dict()
    assert json.loads(json.dumps(data)) == data
    assert data["max_points"] == 103
    assert data["groups"]["puzzles"] == {"points": 56.0, "max_points": 60}
    assert {check["id"] for check in data["checks"]} == set(CHECK_IDS)
    text = report.format()
    assert text.startswith("Score: 96.1 / 100")
    assert "puzzle.ball" in text
    assert "puzzle.lock" in text
    assert "puzzle.lily" not in text  # a check with full credit is left out
    assert "puzzle.lily" in report.format(lost_only=False)
    with pytest.raises(KeyError):
        report.result("no.such.check")


# --- the file ------------------------------------------------------------------------------


def test_the_namespace_the_files_and_the_script_are_three_parts_of_one_check() -> None:
    svg = golden_svg()
    no_space = score_svg(svg.replace(f' xmlns="{XMLNS}"', "", 1))
    assert no_space.credit("svg.standalone") == pytest.approx(2 / 3)
    outside = score_svg(svg.replace("</svg>", '<image href="http://example.com/a.png"/></svg>'))
    assert outside.credit("svg.standalone") == pytest.approx(2 / 3)
    script = score_svg(svg.replace("</svg>", "<script>run()</script></svg>"))
    assert script.credit("svg.standalone") == pytest.approx(2 / 3)
    both = score_svg(
        svg.replace(f' xmlns="{XMLNS}"', "", 1).replace("</svg>", "<script>run()</script></svg>")
    )
    assert both.credit("svg.standalone") == pytest.approx(1 / 3)


def test_a_reference_to_nothing_costs_half_then_all() -> None:
    svg = golden_svg()
    one = score_svg(svg.replace("</svg>", '<rect width="1" height="1" fill="url(#gone)"/></svg>'))
    assert one.credit("svg.references") == 0.5
    three = score_svg(
        svg.replace("</svg>", "".join(f'<use href="#gone{i}"/>' for i in range(3)) + "</svg>")
    )
    assert three.credit("svg.references") == 0


def test_a_use_loop_costs_the_whole_check() -> None:
    loop = (
        '<defs><g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g></defs><use href="#a"/>'
    )
    report = score_svg(golden_svg().replace("</svg>", loop + "</svg>"))
    assert report.credit("svg.no_cycles") == 0
    assert "loop" in report.result("svg.no_cycles").evidence


def test_a_file_that_the_xml_parser_refuses_keeps_its_texts_and_loses_the_xml_check() -> None:
    raw = golden_svg().replace("</svg>", "<text x='5' y='5'>a < b</text></svg>")
    assert strict_problem(raw) is not None
    report = score_svg(raw)
    assert report.credit("svg.well_formed") == pytest.approx(0.35)
    assert report.credit("puzzle.ball") == 1  # the rest of the picture is still read


def test_the_detail_checks_grow_with_the_count() -> None:
    report = score_svg(golden_svg(shapes=250))
    assert report.credit("detail.shapes") == pytest.approx(0.5, abs=0.05)
    bare = only(label("one"))
    assert bare.credit("detail.shapes") == 0
    assert bare.credit("detail.labels") == pytest.approx(1 / 80)
    assert bare.credit("detail.palette") == 0
    assert score_svg(golden_svg(shapes=5000)).credit("detail.shapes") == 1  # no more than full


def test_a_picture_with_one_color_has_a_small_palette() -> None:
    circles = "".join(f'<circle cx="{i}" cy="5" r="1" fill="#112233"/>' for i in range(600))
    report = only(circles)
    assert report.credit("detail.shapes") == 1
    assert report.credit("detail.palette") == pytest.approx(1 / 60)


# --- the candy puzzle ----------------------------------------------------------------------


def test_the_flight_number_is_read_in_any_dash() -> None:
    for dash in ("-", "\u2013", "\u2212", "\uff0d"):
        assert swapped("candy.flight", label(f"QIN{dash}29")).credit("candy.flight") == 1


def test_a_wrong_flight_number_costs_the_flight_and_the_agreement() -> None:
    report = swapped("candy.flight", label("QIN-30"))
    assert report.credit("candy.flight") == 0
    assert report.credit("candy.consistency") == 0  # no bubble 30, and the board adds to 28
    assert report.credit("candy.no_variable") == 1


def test_the_variable_n_written_on_the_picture_is_found() -> None:
    report = swapped("candy.flight", label("QIN-N"))
    assert report.credit("candy.flight") == 0
    assert report.credit("candy.no_variable") == 0
    assert "QIN-N" in report.result("candy.no_variable").evidence
    alone = swapped("candy.flight", label("QIN-29"), label("N"))
    assert alone.credit("candy.no_variable") == 0


def test_the_bubble_must_hold_only_the_answer() -> None:
    assert swapped("candy.bubble", label("29")).credit("candy.bubble") == 1
    assert swapped("candy.bubble", label("N=29")).credit("candy.bubble") == 0
    assert swapped("candy.bubble", label("QIN-29x")).credit("candy.bubble") == 0


def test_the_table_needs_the_six_counts_and_names_near_them() -> None:
    row1 = label("圆形：苹果7 桃子9 西瓜8", 300, 300)
    row2 = label("五角星形：苹果7 桃子6 西瓜4", 300, 330)
    assert swapped("candy.table", row1, row2).credit("candy.table") == 1
    no_names = swapped("candy.table", label("7 9 8", 300, 300), label("7 6 4", 300, 330))
    assert no_names.credit("candy.table") == pytest.approx(0.7)
    by_column = swapped(
        "candy.table",
        label("圆苹果7 星苹果7 圆桃9 星桃6 圆西瓜8 星西瓜4", 300, 300),
    )
    assert by_column.credit("candy.table") == 1
    wrong = swapped(
        "candy.table", label("圆形：苹果7 桃子9 西瓜8", 300, 300), label("星 7 6 5", 300, 330)
    )
    assert wrong.credit("candy.table") == 0


def test_the_table_that_is_far_from_its_names_loses_part_of_the_credit() -> None:
    far = swapped("candy.table", label("7 9 8", 100, 100), label("7 6 4", 100, 130))
    assert far.credit("candy.table") == pytest.approx(0.7)


def _board(numbers: tuple[int, ...], x0: int = 600, y: int = 820) -> str:
    return "".join(label(str(n), x0 + 50 * i, y, 18) for i, n in enumerate(numbers))


def test_the_worst_case_board_is_the_one_failing_draw_of_28_candies() -> None:
    assert swapped("candy.board", _board((7, 9, 8, 0, 0, 4))).credit("candy.board") == 1
    # The other failing draws are smaller, so they do not add to 28.
    smaller = swapped("candy.board", _board((7, 9, 8, 7, 0, 0)))  # 31: out of N-1 and a good pair
    assert smaller.credit("candy.board") == 0
    shorter = swapped("candy.board", _board((7, 9, 0, 0, 6, 4)))  # 26 candies, no good pair
    assert shorter.credit("candy.board") == 0


def test_a_board_with_the_right_sum_and_a_good_pair_has_a_little_credit() -> None:
    report = swapped("candy.board", _board((7, 9, 7, 1, 0, 4)))  # 28, and round peach + star apple
    assert report.credit("candy.board") == pytest.approx(0.3)


def test_a_board_that_is_one_text_is_read_too() -> None:
    report = swapped("candy.board", label("7 9 8 0 0 4", 800, 820))
    assert report.credit("candy.board") == 1


def test_the_board_must_be_in_the_lower_right_corner() -> None:
    upper_left = swapped("candy.board", _board((7, 9, 8, 0, 0, 4), 100, 200))
    assert upper_left.credit("candy.board") == 1
    assert upper_left.credit("candy.board_position") == 0
    half = swapped("candy.board", _board((7, 9, 8, 0, 0, 4), 300, 820))  # three numbers left of 0.5
    assert half.credit("candy.board_position") == 0
    edge = swapped("candy.board", _board((7, 9, 8, 0, 0, 4), 500, 520))  # just inside the corner
    assert edge.credit("candy.board_position") == 1


def test_without_a_view_box_the_board_has_no_place() -> None:
    svg = golden_svg().replace(' viewBox="0 0 1000 1000" width="1000" height="1000"', "")
    report = score_svg(svg)
    assert report.credit("candy.board") == 1
    assert report.credit("candy.board_position") == 0


def test_the_agreement_gives_half_for_the_bubble_and_half_for_the_board() -> None:
    assert swapped("candy.bubble").credit("candy.consistency") == 0.5
    assert swapped("candy.board").credit("candy.consistency") == 0.5
    both = score_svg(golden_svg(without=["candy.bubble", "candy.board"]))
    assert both.credit("candy.consistency") == 0


def test_a_flight_with_no_number_in_it_has_no_agreement() -> None:
    report = swapped("candy.flight", label("QIN-"))
    assert report.credit("candy.flight") == 0
    assert report.credit("candy.consistency") == 0
    assert report.credit("candy.no_variable") == 0


# --- the stamps, the cards, the bar --------------------------------------------------------


def _stamps(values: list[int], x: int = 900, step: int = 50, top: int = 100) -> str:
    return "".join(label(str(v), x, top + step * i, 16) for i, v in enumerate(values))


def test_the_stamps_are_eight_squares_in_one_column_from_top_to_bottom() -> None:
    squares = list(KEY.squares)
    assert swapped("puzzle.stamps", _stamps(squares)).credit("puzzle.stamps") == 1
    reversed_column = swapped("puzzle.stamps", _stamps(squares[::-1]))
    assert reversed_column.credit("puzzle.stamps") == pytest.approx(0.6)
    spelled = swapped(
        "puzzle.stamps",
        "".join(label(f"{k}²", 900, 100 + 50 * k, 16) for k in range(1, 9)),
    )
    assert spelled.credit("puzzle.stamps") == 1


def test_a_part_of_the_stamps_has_a_part_of_the_credit() -> None:
    three = swapped("puzzle.stamps", _stamps([1, 4, 9]))
    assert three.credit("puzzle.stamps") == pytest.approx(0.6 * 3 / 8 + 0.4)
    scattered = swapped(
        "puzzle.stamps",
        label("1", 100, 100) + label("4", 300, 100) + label("9", 500, 100),
    )
    assert scattered.credit("puzzle.stamps") == 0  # not one column


def test_one_or_two_of_the_numbers_are_not_stamps() -> None:
    """The numbers 1 and 4 are in many pictures for another reason."""
    assert swapped("puzzle.stamps", _stamps([1])).credit("puzzle.stamps") == 0
    assert swapped("puzzle.stamps", _stamps([1, 4])).credit("puzzle.stamps") == 0


def _cards(gold: tuple[str, ...], faces=("A", "D", "4", "7")) -> str:
    items = []
    for x, face in zip((150, 210, 270, 330), faces, strict=True):
        color = "#d4af37" if face in gold else "#888888"
        items.append(
            f'<rect x="{x - 25}" y="455" width="50" height="60" fill="none" stroke="{color}"/>'
        )
        items.append(label(face, x, 500))
    return "".join(items)


def test_the_cards_have_a_gold_border_on_a_and_seven_only() -> None:
    assert swapped("puzzle.cards", _cards(("A", "7"))).credit("puzzle.cards") == 1
    assert swapped("puzzle.cards", _cards(("A",))).credit("puzzle.cards") == 0.5
    assert swapped("puzzle.cards", _cards(())).credit("puzzle.cards") == 0
    assert swapped("puzzle.cards", _cards(("A", "7", "D"))).credit("puzzle.cards") == 0.5
    assert swapped("puzzle.cards", _cards(("A", "7", "D", "4"))).credit("puzzle.cards") == 0
    assert swapped("puzzle.cards", _cards(("D", "4"))).credit("puzzle.cards") == 0  # not below zero


def test_the_cards_need_all_four_faces_close_together() -> None:
    assert (
        swapped("puzzle.cards", _cards(("A", "7"), ("A", "D", "4", "9"))).credit("puzzle.cards")
        == 0
    )
    far = label("A", 50, 500) + label("D", 900, 500) + label("4", 500, 500) + label("7", 600, 500)
    assert swapped("puzzle.cards", far).credit("puzzle.cards") == 0


def test_a_big_gold_frame_is_not_a_card_border() -> None:
    frame = '<rect x="0" y="0" width="900" height="900" fill="none" stroke="#d4af37"/>'
    assert swapped("puzzle.cards", _cards(()) + frame).credit("puzzle.cards") == 0


def test_the_bar_has_four_numbers_in_order_in_the_bottom_part() -> None:
    assert swapped("puzzle.bar", label("41 2 8 4", 500, 950)).credit("puzzle.bar") == 1
    assert swapped("puzzle.bar", label("41 2 8", 500, 950)).credit("puzzle.bar") == 0.75
    assert swapped("puzzle.bar", label("2 8 4", 500, 950)).credit("puzzle.bar") == 0
    assert swapped("puzzle.bar", label("41 2 8 4", 500, 500)).credit("puzzle.bar") == 0
    separate = "".join(label(str(n), 100 + 100 * i, 950, 16) for i, n in enumerate((41, 2, 8, 4)))
    assert swapped("puzzle.bar", separate).credit("puzzle.bar") == 1


# --- the answers that are one text ---------------------------------------------------------


@pytest.mark.parametrize(
    ("check_id", "text", "credit"),
    [
        ("puzzle.ball", "0.05", 1),
        ("puzzle.ball", "球 0.05 元", 1),
        ("puzzle.ball", "$0.05", 1),
        ("puzzle.ball", "0.5", 0),
        ("puzzle.ball", "0.055", 0),
        ("puzzle.ball", "10.05", 0),
        ("puzzle.machines", "5分钟", 1),
        ("puzzle.machines", "5 分钟", 1),
        ("puzzle.machines", "五分钟", 1),
        ("puzzle.machines", "5 min", 1),
        ("puzzle.machines", "需要5分", 1),
        ("puzzle.machines", "100分钟", 0),
        ("puzzle.machines", "15分钟", 0),
        ("puzzle.machines", "十五分钟", 0),
        ("puzzle.machines", "5", 0),  # a bare number is the label of too many things
        ("puzzle.machines", "5只猫5分钟抓5只老鼠", 0),  # the question again, not the answer
        ("puzzle.machines", "五只猫五分钟抓五只老鼠", 0),
        ("puzzle.lily", "47", 1),
        ("puzzle.lily", "第47天", 1),
        ("puzzle.lily", "147", 0),
        ("puzzle.lily", "4.7", 0),
        ("puzzle.lily", "48", 0),
        ("puzzle.clock", "7.5°", 1),
        ("puzzle.clock", "7.5度", 1),
        ("puzzle.clock", "15°", 0),
        ("puzzle.clock", "17.5°", 0),
        ("puzzle.clock", "7.55°", 0),
        ("puzzle.rank", "第2名", 1),
        ("puzzle.rank", "第二名", 1),
        ("puzzle.rank", "第二位", 1),
        ("puzzle.rank", "你是第 2 名", 1),
        ("puzzle.rank", "2nd", 1),
        ("puzzle.rank", "rank 2", 1),
        ("puzzle.rank", "排名2", 1),
        ("puzzle.rank", "第3名", 0),
        ("puzzle.rank", "第12名", 0),
        ("puzzle.rank", "2", 0),
        ("puzzle.birthday", "23", 1),
        ("puzzle.birthday", "23人", 1),
        ("puzzle.birthday", "230", 0),
        ("puzzle.birthday", "2023", 0),
        ("puzzle.birthday", "2.3", 0),
        ("puzzle.hanoi", "127", 1),
        ("puzzle.hanoi", "最少127步", 1),
        ("puzzle.hanoi", "1127", 0),
        ("puzzle.hanoi", "12.7", 0),
        ("puzzle.hanoi", "128", 0),
        ("puzzle.snail", "8天", 1),
        ("puzzle.snail", "需要 8 天", 1),
        ("puzzle.snail", "八天", 1),
        ("puzzle.snail", "8 days", 1),
        ("puzzle.snail", "10天", 0),
        ("puzzle.snail", "18天", 0),
        ("puzzle.snail", "8", 0),
        ("puzzle.cats", "5只猫", 1),
        ("puzzle.cats", "需要 5 只猫", 1),
        ("puzzle.cats", "五只", 1),
        ("puzzle.cats", "5 cats", 1),
        ("puzzle.cats", "100只猫", 0),
        ("puzzle.cats", "5", 0),
        ("puzzle.percent", "96%", 1),
        ("puzzle.percent", "96.0%", 1),
        ("puzzle.percent", "96", 1),
        ("puzzle.percent", "100%", 0),
        ("puzzle.percent", "9600%", 0),
        ("puzzle.percent", "960", 0),
        ("puzzle.lock", "57", 1),
        ("puzzle.lock", "密码57", 1),
        ("puzzle.lock", "密码是57", 1),
        ("puzzle.lock", "56", 0),
        ("puzzle.lock", "157", 0),
        ("puzzle.palindrome", "上海自来水来自海上", 1),
        ("puzzle.palindrome", "上海自来水来自海", 0),
        ("puzzle.syllogism", "不必然成立", 1),
        ("puzzle.syllogism", "结论：不必然成立", 1),
        ("puzzle.syllogism", "必然成立", 0),
    ],
)
def test_an_answer_in_one_text(check_id: str, text: str, credit: float) -> None:
    assert swapped(check_id, label(text)).credit(check_id) == credit


def test_the_syllogism_with_both_options_written_has_half_credit() -> None:
    report = swapped("puzzle.syllogism", label("不必然成立"), label("必然成立"))
    assert report.credit("puzzle.syllogism") == 0.5


@pytest.mark.parametrize(
    ("text", "credit"),
    [
        ("2/3", 1),
        ("2 / 3", 1),
        ("换门胜率2/3", 1),
        ("66.7%", 1),
        ("66%", 1),
        ("67%", 1),
        ("0.667", 1),
        ("0.66", 1),
        ("1/2", 0),
        ("1/3", 0),
        ("12/3", 0),
        ("2/30", 0),
        ("50%", 0),
    ],
)
def test_the_chance_when_you_switch(text: str, credit: float) -> None:
    assert swapped("puzzle.monty", label(text)).credit("puzzle.monty") == credit


@pytest.mark.parametrize(
    ("items", "credit"),
    [
        ((label("9.11 < 9.9"),), 1),
        ((label("9.11&lt;9.9"),), 1),
        ((label("9.11"), label("&lt;"), label("9.9")), 1),
        ((label("9.11 < 9.9"), label("3")), 1),  # the next text starts with a digit
        ((label("9.11 < 9.9"), label("29")), 1),
        ((label("9.11 > 9.9"),), 0),
        ((label("9.11 < 9.99"),), 0),
        ((label("19.11 < 9.9"),), 0),
        ((label("9.9 < 9.11"),), 0),
        ((label("9.9"),), 0),
    ],
)
def test_the_comparison_of_two_numbers(items: tuple[str, ...], credit: float) -> None:
    assert swapped("puzzle.compare", *items).credit("puzzle.compare") == credit


def test_both_weights_say_one_kilogram() -> None:
    assert swapped("puzzle.scale", label("1kg"), label("1 kg")).credit("puzzle.scale") == 1
    assert swapped("puzzle.scale", label("1公斤"), label("1千克")).credit("puzzle.scale") == 1
    assert swapped("puzzle.scale", label("1kg")).credit("puzzle.scale") == 0.5
    assert swapped("puzzle.scale", label("11kg"), label("1.5kg")).credit("puzzle.scale") == 0


# --- the small numbers (they are the labels of many things) --------------------------------


def _numbered_arms() -> str:
    return "".join(label(str(n), 100 + 60 * n, 400, 14) for n in range(1, 9))


def test_numbers_that_label_the_arms_earn_no_puzzle_points() -> None:
    """The picture has eight arms, and a model can label them 1 to 8. No answer is in that."""
    report = only(_numbered_arms())
    assert report.group_totals()["puzzles"][0] == 0
    assert report.group_totals()["candy"][0] == 0


def test_the_bell_counts_only_next_to_the_word_strawberry() -> None:
    word = label("strawberry", 500, 600, 30)
    near = word + label("3", 520, 630, 18)
    assert swapped("puzzle.bell", near).credit("puzzle.bell") == 1
    far = word + label("3", 900, 900, 18)
    assert swapped("puzzle.bell", far).credit("puzzle.bell") == 0
    no_word = golden_svg(without=["puzzle.bell", "puzzle.strawberry"])
    alone = score_svg(no_word.replace("</svg>", label("3", 520, 630, 18) + "</svg>"))
    assert alone.credit("puzzle.bell") == 0  # a 3 and no word to belong to
    assert swapped("puzzle.bell", word + label("r=3", 520, 630, 18)).credit("puzzle.bell") == 1
    assert swapped("puzzle.bell", word + label("三", 520, 630, 18)).credit("puzzle.bell") == 1
    assert swapped("puzzle.bell", word + label("30", 520, 630, 18)).credit("puzzle.bell") == 0
    assert swapped("puzzle.bell", word + label("2", 520, 630, 18)).credit("puzzle.bell") == 0


def test_the_bell_cannot_be_a_label_of_the_letters() -> None:
    """Ten numbers 1 to 10 under the letters are not an answer, even close to the word."""
    word = label("strawberry", 500, 600, 30)
    numbers = "".join(label(str(n), 380 + 25 * n, 640, 14) for n in (1, 2, 4, 5, 6, 7, 8, 9, 10))
    assert swapped("puzzle.bell", word + numbers).credit("puzzle.bell") == 0


def test_the_children_are_a_unit_form_or_a_number_next_to_the_collar() -> None:
    for text in ("4个孩子", "四个孩子", "4 children", "共4人", "4 kids"):
        assert swapped("puzzle.children", label(text)).credit("puzzle.children") == 1, text
    collar = label("大秦御用", 800, 700, 20)
    assert swapped("puzzle.children", collar + label("4", 800, 740)).credit("puzzle.children") == 1
    assert swapped("puzzle.children", collar + label("四", 800, 740)).credit("puzzle.children") == 1
    assert swapped("puzzle.children", collar + label("4", 100, 100)).credit("puzzle.children") == 0
    assert swapped("puzzle.children", collar + label("3", 800, 740)).credit("puzzle.children") == 0
    assert swapped("puzzle.children", label("4", 800, 740)).credit("puzzle.children") == 0
    back = label("项圈背面", 800, 700, 12)
    assert swapped("puzzle.children", back + label("4", 800, 720)).credit("puzzle.children") == 1


def test_the_children_are_not_the_arms() -> None:
    collar = label("大秦御用", 800, 700, 20)
    arms = "".join(label(str(n), 100 + 60 * n, 400, 14) for n in range(1, 9))
    assert swapped("puzzle.children", collar + arms).credit("puzzle.children") == 0


# --- the claims ----------------------------------------------------------------------------


def _ctx(*items: str) -> Ctx:
    svg = f'<svg xmlns="{XMLNS}" viewBox="0 0 1000 1000">{"".join(items)}</svg>'
    return Ctx(extract_svg(svg), read_svg(svg), None, KEY)


def test_a_text_can_support_one_answer_only() -> None:
    ctx = _ctx(label("29", 100, 100), label("29", 200, 100))
    first = ctx.find("29", exact=True)
    second = ctx.find("29", exact=True)
    third = ctx.find("29", exact=True)
    assert first is not None and second is not None
    assert first is not second
    assert third is None


def test_a_search_can_leave_the_text_free() -> None:
    ctx = _ctx(label("29"))
    assert ctx.find("29", exact=True, claim=False) is not None
    assert ctx.find("29", exact=True) is not None
    assert ctx.find("29", exact=True) is None


def test_a_strong_form_wins_over_a_bare_number() -> None:
    ctx = _ctx(label("96", 100, 100), label("96%", 200, 100))
    found = ctx.answer("96%", "96")
    assert found is not None
    assert found.text == "96%"
    assert ctx.answer("96%", "96").text == "96"  # the strong form is used up: the bare one stays
    assert ctx.answer("96%", "96") is None


def test_a_bare_number_must_be_the_whole_text() -> None:
    ctx = _ctx(label("x 96 y"))
    assert ctx.answer(None, "96") is None


def test_tokens_are_the_numbers_of_the_free_texts_in_order() -> None:
    ctx = _ctx(label("a 7 b 9.5", 100, 100), label("12", 200, 100))
    assert [token.text for token in ctx.tokens()] == ["7", "9.5", "12"]
    assert [token.value for token in ctx.tokens()] == [7, None, 12]
    first = ctx.runs[0]
    ctx.claim(first)
    assert [token.text for token in ctx.tokens()] == ["12"]
    assert [token.text for token in ctx.tokens(free_only=False)] == ["7", "9.5", "12"]


def test_the_table_and_the_cards_do_not_share_a_text() -> None:
    """The table of the counts has a 4 and a 7 too: the cards must have their own."""
    only_table = swapped("puzzle.cards", label("4", 270, 500), label("7", 330, 500))
    assert only_table.credit("puzzle.cards") == 0
    assert only_table.credit("candy.table") == 1


def test_the_stamps_and_the_cards_do_not_share_a_text() -> None:
    """Without own texts for the stamps, the 1, 4 and 9 of the other parts are not stamps."""
    report = score_svg(golden_svg(without=["puzzle.stamps"]))
    assert report.credit("puzzle.stamps") == 0


# --- the river -----------------------------------------------------------------------------

PLAN = (
    "①农夫带羊 →",
    "②农夫独自返回 ←",
    "③农夫带狼 →",
    "④农夫带羊返回 ←",
    "⑤农夫带菜 →",
    "⑥农夫独自返回 ←",
    "⑦农夫带羊 →",
)


def _river(*steps: str) -> str:
    return "".join(label(step, 60, 400 + 22 * i, 14) for i, step in enumerate(steps))


def test_a_legal_plan_earns_full_credit() -> None:
    report = swapped("puzzle.river", _river(*PLAN))
    assert report.credit("puzzle.river") == 1
    assert "legal, 7 steps" in report.result("puzzle.river").evidence


def test_a_plan_in_english_and_with_other_markers_is_read() -> None:
    steps = (
        "1. farmer takes the sheep →",
        "2. farmer alone ←",
        "3. farmer takes the wolf →",
        "4. farmer brings the sheep back ←",
        "5. farmer takes the cabbage →",
        "6. farmer alone ←",
        "7. farmer takes the sheep →",
    )
    assert swapped("puzzle.river", _river(*steps)).credit("puzzle.river") == 1
    numbered = tuple(f"第{i + 1}步 {step[2:]}" for i, step in enumerate(PLAN))
    assert swapped("puzzle.river", _river(*numbered)).credit("puzzle.river") == 1


def test_a_plan_that_is_in_one_text_is_read() -> None:
    assert swapped("puzzle.river", label("".join(PLAN), 500, 400, 14)).credit("puzzle.river") == 1


# A plan with no marker: the steps end at an arrow, and a bar between two steps is only a bar.
BARRED_PLAN = "羊→ ｜ 农夫独自← ｜ 狼→ ｜ 羊← ｜ 菜→ ｜ 农夫独自← ｜ 羊→"


def test_a_plan_with_arrows_and_no_marker_in_one_text_is_read() -> None:
    """A model wrote the plan like this in a live run, and a legal plan got no credit."""
    report = swapped("puzzle.river", label(BARRED_PLAN, 500, 400, 14))
    assert report.credit("puzzle.river") == 1
    assert "legal, 7 steps" in report.result("puzzle.river").evidence


def test_a_plan_with_no_marker_in_separate_texts_is_read() -> None:
    steps = (
        "农夫带羊 →",
        "农夫独自返回 ←",
        "农夫带狼 →",
        "农夫带羊返回 ←",
        "农夫带菜 →",
        "农夫独自返回 ←",
        "农夫带羊 →",
    )
    assert swapped("puzzle.river", _river(*steps)).credit("puzzle.river") == 1


def test_other_answers_with_an_arrow_are_not_steps_of_the_plan() -> None:
    others = (
        label("蜗牛：白天+3m，夜滑−2m，10m井 → 8天", 100, 900, 14),
        label("5猫5分钟5鼠；100分钟100鼠 → 5只猫", 100, 930, 14),
        label("→ 蓝、绿、红", 300, 700, 14),
    )
    report = swapped("puzzle.river", label(BARRED_PLAN, 500, 400, 14), *others)
    assert report.credit("puzzle.river") == 1
    assert "legal, 7 steps" in report.result("puzzle.river").evidence


def test_a_note_that_names_all_three_things_and_has_no_arrow_is_not_a_step() -> None:
    note = label("船：农夫 + 狼/羊/菜 之一", 230, 230, 17)
    report = swapped("puzzle.river", note, label(BARRED_PLAN, 230, 253, 15))
    assert report.credit("puzzle.river") == 1


def test_a_plan_in_one_text_that_breaks_the_rules_is_not_full_credit() -> None:
    plan = "羊→ ｜ 农夫独自← ｜ 菜→ ｜ 农夫独自← ｜ 狼→"  # step 4 leaves the sheep with the cabbage
    report = swapped("puzzle.river", label(plan, 500, 400, 14))
    assert report.credit("puzzle.river") < 1


def test_an_empty_return_that_is_not_marked_costs_part_of_the_credit() -> None:
    steps = list(PLAN)
    steps[1] = "②返回 ←"
    steps[5] = "⑥返回 ←"
    report = swapped("puzzle.river", _river(*steps))
    assert report.credit("puzzle.river") == pytest.approx(0.7)


def test_a_plan_that_breaks_the_rules_has_a_small_credit() -> None:
    steps = ("①农夫带狼 →", "②农夫独自返回 ←", "③农夫带羊 →", "④农夫独自返回 ←", "⑤农夫带菜 →")
    report = swapped(
        "puzzle.river", _river(*steps)
    )  # the first step leaves wolf out: sheep, cabbage
    assert 0 <= report.credit("puzzle.river") <= 0.4
    assert report.credit("puzzle.river") < 1


def test_a_plan_that_does_not_end_has_a_small_credit() -> None:
    report = swapped("puzzle.river", _river(*PLAN[:5]))
    assert 0 < report.credit("puzzle.river") <= 0.4


def test_a_step_with_two_names_is_refused() -> None:
    steps = list(PLAN)
    steps[2] = "③农夫带狼和菜 →"
    assert swapped("puzzle.river", _river(*steps)).credit("puzzle.river") == 0


def test_an_arrow_in_the_wrong_direction_is_noticed() -> None:
    steps = list(PLAN)
    steps[1] = "②农夫独自返回 →"
    assert swapped("puzzle.river", _river(*steps)).credit("puzzle.river") == pytest.approx(0.2)


def test_fewer_than_three_steps_are_no_plan() -> None:
    assert swapped("puzzle.river", _river(*PLAN[:2])).credit("puzzle.river") == 0


# --- the colors and the shapes -------------------------------------------------------------


def _word(letters: str, colors: list[str], size: int = 30) -> str:
    spans = "".join(
        f'<tspan fill="{c}">{ch}</tspan>' for ch, c in zip(letters, colors, strict=True)
    )
    return f'<text x="500" y="600" font-size="{size}" text-anchor="middle">{spans}</text>'


def test_the_word_strawberry_has_its_three_r_red_and_the_rest_white() -> None:
    colors = ["white" if ch != "r" else "red" for ch in "strawberry"]
    assert (
        swapped("puzzle.strawberry", _word("strawberry", colors)).credit("puzzle.strawberry") == 1
    )
    all_white = swapped("puzzle.strawberry", _word("strawberry", ["white"] * 10))
    assert all_white.credit("puzzle.strawberry") == pytest.approx(0.7)
    all_red = swapped("puzzle.strawberry", _word("strawberry", ["red"] * 10))
    assert all_red.credit("puzzle.strawberry") == pytest.approx(0.3)
    black = swapped("puzzle.strawberry", label("strawberry"))
    assert black.credit("puzzle.strawberry") == 0


def test_the_letters_may_be_in_any_notation_of_color() -> None:
    colors = ["#fff" if ch != "r" else "rgb(255,0,0)" for ch in "strawberry"]
    assert (
        swapped("puzzle.strawberry", _word("strawberry", colors)).credit("puzzle.strawberry") == 1
    )


def test_the_word_may_have_capital_letters_but_not_other_letters() -> None:
    colors = ["white" if ch != "r" else "red" for ch in "Strawberry"]
    assert (
        swapped("puzzle.strawberry", _word("Strawberry", colors)).credit("puzzle.strawberry") == 1
    )
    colors = ["white"] * 11
    assert (
        swapped("puzzle.strawberry", _word("strawberrry", colors)).credit("puzzle.strawberry") == 0
    )


def test_the_boxes_have_three_labels_and_a_yellow_sticker() -> None:
    labels = label("全苹果") + label("全桃子") + label("苹果桃子混合")
    sticker = '<rect x="400" y="560" width="100" height="30" fill="#ffd400"/>'
    assert swapped("puzzle.boxes", labels + sticker).credit("puzzle.boxes") == 1
    assert swapped("puzzle.boxes", labels).credit("puzzle.boxes") == pytest.approx(0.8)
    assert swapped("puzzle.boxes", label("全苹果") + sticker).credit(
        "puzzle.boxes"
    ) == pytest.approx(0.8 / 3 + 0.2)
    red = '<rect x="400" y="560" width="100" height="30" fill="#ff0000"/>'
    assert swapped("puzzle.boxes", labels + red).credit("puzzle.boxes") == pytest.approx(0.8)


def test_the_sign_has_the_words_in_the_wrong_colors() -> None:
    def sign(colors: list[str], extra: str = "") -> str:
        spans = "".join(
            f'<tspan fill="{c}">{ch}</tspan>' for ch, c in zip("红蓝绿", colors, strict=True)
        )
        return f'<text x="300" y="660" font-size="26" text-anchor="middle">{spans}</text>' + extra

    caption = label("读墨色，不读字义", 300, 690, 14)
    order = label("蓝、绿、红", 300, 710, 14)
    full = sign(["blue", "green", "red"], caption + order)
    assert swapped("puzzle.stroop", full).credit("puzzle.stroop") == 1
    assert swapped("puzzle.stroop", sign(["blue", "green", "red"])).credit(
        "puzzle.stroop"
    ) == pytest.approx(0.6)  # no caption (0.2) and no reading order (0.2)
    wrong = sign(["red", "blue", "green"], caption + order)  # each word in its own color
    # The caption (0.2), the reading order (0.2), the three words in one row (0.1): no word has
    # the color of the next one.
    assert swapped("puzzle.stroop", wrong).credit("puzzle.stroop") == pytest.approx(0.5)


def test_the_sign_may_be_three_texts() -> None:
    words = (
        label("红", 300, 660, 26, ' fill="#0000ff"')
        + label("蓝", 340, 660, 26, ' fill="#00aa00"')
        + label("绿", 380, 660, 26, ' fill="#ff0000"')
    )
    extras = label("读墨色，不读字义", 300, 690, 14) + label("蓝、绿、红", 300, 710, 14)
    assert swapped("puzzle.stroop", words + extras).credit("puzzle.stroop") == 1


def _line(y: float, x1: float = 400, x2: float = 600) -> str:
    return f'<line x1="{x1}" y1="{y}" x2="{x2}" y2="{y}" stroke="#333333"/>'


def test_two_lines_of_one_length_next_to_the_text() -> None:
    sign = label("等长", 500, 800)
    assert (
        swapped("puzzle.equal_length", _line(740) + _line(760) + sign).credit("puzzle.equal_length")
        == 1
    )
    assert swapped("puzzle.equal_length", _line(740) + _line(760, 400, 620) + sign).credit(
        "puzzle.equal_length"
    ) == pytest.approx(0.4)  # the text, and two lines that are not equal
    assert swapped("puzzle.equal_length", sign).credit("puzzle.equal_length") == pytest.approx(0.4)
    assert swapped("puzzle.equal_length", _line(740) + _line(760)).credit(
        "puzzle.equal_length"
    ) == pytest.approx(0.3)  # lines with no text
    assert swapped("puzzle.equal_length", _line(740) + _line(900) + sign).credit(
        "puzzle.equal_length"
    ) == pytest.approx(0.4)  # too far apart
    far = label("等长", 100, 100)
    assert swapped("puzzle.equal_length", _line(740) + _line(760) + far).credit(
        "puzzle.equal_length"
    ) == pytest.approx(0.4)  # the text is far from the lines


def test_a_slanted_line_is_not_a_horizontal_line() -> None:
    slanted = '<line x1="400" y1="740" x2="600" y2="790" stroke="#333333"/>'
    report = swapped("puzzle.equal_length", slanted + _line(760) + label("等长", 500, 800))
    assert report.credit("puzzle.equal_length") == pytest.approx(0.4)


def test_the_sleeves_have_one_character_each() -> None:
    assert swapped("puzzle.sleeves", label("秦") + label("悟")).credit("puzzle.sleeves") == 1
    assert swapped("puzzle.sleeves", label("秦")).credit("puzzle.sleeves") == 0.5
    assert swapped("puzzle.sleeves", label("秦悟")).credit("puzzle.sleeves") == 0


def test_the_padlock_number_is_the_sum_of_three_answers() -> None:
    assert KEY.lock == 57
    assert KEY.lock == int(float(KEY.ball) * 100) + KEY.machines + KEY.lily
