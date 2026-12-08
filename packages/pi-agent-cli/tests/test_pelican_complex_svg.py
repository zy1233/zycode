"""The SVG reader of the complex Pelican benchmark (no model, no network).

Two readers look at the same text: the standard XML parser ("does a browser open it") and a
tolerant reader that still finds the texts and the colors when a model makes a small XML fault.
"""

from __future__ import annotations

import math

import pytest

from pi_agent_cli.benchmarks.pelican_complex import svg as reader
from pi_agent_cli.benchmarks.pelican_complex.svg import (
    Extraction,
    apply,
    color_class,
    extract_svg,
    is_gold,
    is_yellow,
    length,
    number,
    parse_color,
    parse_transform,
    read_svg,
    squash,
    strict_problem,
)

XMLNS = "http://www.w3.org/2000/svg"


def page(*items: str, view: str = "0 0 1000 1000") -> str:
    return f'<svg xmlns="{XMLNS}" viewBox="{view}">{"".join(items)}</svg>'


def label(body: str, x: float = 500, y: float = 500, size: float = 20, extra: str = "") -> str:
    return f'<text x="{x}" y="{y}" font-size="{size}" text-anchor="middle"{extra}>{body}</text>'


def doc_of(*items: str, view: str = "0 0 1000 1000"):
    document = read_svg(page(*items, view=view))
    assert document is not None
    return document


# --- find the SVG in a reply ---------------------------------------------------------------


def test_extract_a_plain_document() -> None:
    text = page('<rect width="1" height="1"/>')
    assert extract_svg(text) == Extraction(text, False, 1)


def test_extract_from_prose_and_a_code_fence() -> None:
    text = page("<rect/>")
    found = extract_svg(f"Here it is:\n```svg\n{text}\n```\nI hope you like it.")
    assert found.svg == text
    assert not found.truncated


def test_a_nested_svg_belongs_to_the_outer_document() -> None:
    text = f'<svg xmlns="{XMLNS}"><svg x="5"><rect/></svg><circle r="1"/></svg>'
    found = extract_svg("before " + text + " after")
    assert found.svg == text
    assert found.documents == 1


def test_a_self_closing_root_is_a_document() -> None:
    found = extract_svg(f'<svg xmlns="{XMLNS}"/>')
    assert found.svg == f'<svg xmlns="{XMLNS}"/>'
    assert found.documents == 1


def test_the_biggest_of_two_documents_is_chosen() -> None:
    small = page("<rect/>")
    big = page("<rect/>" * 10)
    found = extract_svg(f"first {small} second {big}")
    assert found.svg == big
    assert found.documents == 2


def test_a_document_with_no_closing_tag_is_truncated() -> None:
    cut = f'<svg xmlns="{XMLNS}"><rect/><circle r="3"/>'
    found = extract_svg("Sure! " + cut)
    assert found.svg == cut
    assert found.truncated
    assert found.documents == 0


def test_a_complete_document_wins_over_a_truncated_one() -> None:
    whole = page("<rect/>")
    found = extract_svg(whole + '\n<svg xmlns="x"><rect/>')
    assert found.svg == whole
    assert not found.truncated


def test_no_svg_in_the_reply() -> None:
    assert extract_svg("I cannot draw.") == Extraction(None)
    assert extract_svg("") == Extraction(None)
    assert extract_svg("<svgfoo></svgfoo>").svg is None  # a name that only starts with svg


def test_tags_are_found_in_any_case() -> None:
    text = '<SVG xmlns="http://www.w3.org/2000/svg"><rect/></SVG>'
    assert extract_svg(text).svg == text


# --- the standard XML parser ---------------------------------------------------------------


def test_a_good_document_has_no_xml_problem() -> None:
    assert strict_problem(page(label("a &lt; b"))) is None


@pytest.mark.parametrize(
    ("text", "start"),
    [
        (page(label("a < b")), "XML error"),  # a raw < in a text
        (f'<svg xmlns="{XMLNS}"><g><rect/></svg>', "XML error"),  # a tag that is not closed
        (page(label("a &nbsp; b")), "XML error"),  # an entity that XML does not know
        (page(label("a & b")), "XML error"),  # a raw ampersand
        (
            f'<!DOCTYPE svg [<!ENTITY a "b">]><svg xmlns="{XMLNS}"><text>&a;</text></svg>',
            "The file declares an entity",
        ),
    ],
)
def test_xml_problems_are_named(text: str, start: str) -> None:
    problem = strict_problem(text)
    assert problem is not None
    assert problem.startswith(start)


# --- the tolerant reader -------------------------------------------------------------------


@pytest.mark.parametrize("text", ["", "hello", "<html><body/></html>", "<rect/>"])
def test_no_root_svg_no_document(text: str) -> None:
    assert read_svg(text) is None


def test_a_raw_less_than_sign_does_not_hide_the_text() -> None:
    document = doc_of(label("a < b"), label("c"))
    assert [run.text for run in document.runs] == ["a < b", "c"]


def test_entities_and_cdata_are_read() -> None:
    document = doc_of(label("9.11 &lt; 9.9"), label("<![CDATA[x < y]]>"))
    assert [run.text for run in document.runs] == ["9.11 < 9.9", "x < y"]


def test_an_element_that_is_not_closed_does_not_hide_the_texts() -> None:
    text = f'<svg xmlns="{XMLNS}" viewBox="0 0 100 100"><g>{label("kept", 50, 50)}</svg>'
    document = read_svg(text)
    assert document is not None
    assert [run.text for run in document.runs] == ["kept"]


def test_an_end_tag_with_no_start_is_ignored() -> None:
    document = doc_of("</g>", label("kept"), "</nothing>")
    assert [run.text for run in document.runs] == ["kept"]


def test_white_space_in_a_text_is_collapsed() -> None:
    document = doc_of("<text x='5' y='5'>  two\n   words  </text>")
    assert document.runs[0].text == "two words"


def test_a_text_is_squashed_for_comparison() -> None:
    assert squash("ＱＩＮ－２９ ") == "QIN-29"
    assert squash("QIN\u201329") == "QIN-29"  # en dash
    assert squash("QIN\u221229") == "QIN-29"  # minus sign
    assert squash("a b\n c\t") == "abc"
    document = doc_of(label("QIN \u2013 29"))
    assert document.runs[0].squashed == "QIN-29"
    assert document.joined == "QIN-29"


# --- numbers, lengths, transforms ----------------------------------------------------------


def test_number() -> None:
    assert number("10 20") == 10
    assert number("-1.5e1px") == -15
    assert number(None, 5) == 5
    assert number("x") is None


@pytest.mark.parametrize(
    ("text", "expected"),
    [
        ("12", 12),
        ("12px", 12),
        ("1in", 96),
        ("1em", 16),
        ("3pt", 4),
        (" 2 px ", 2),
        ("10%", None),
        ("abc", None),
        ("1foo", None),
        (None, None),
    ],
)
def test_length(text: str | None, expected: float | None) -> None:
    got = length(text)
    assert got == (pytest.approx(expected) if expected is not None else None)


def test_transform_lists_apply_from_the_right() -> None:
    matrix = parse_transform("translate(10 20) scale(2)")
    assert apply(matrix, 1, 1) == pytest.approx((12, 22))  # scale first, then move


def test_rotate_and_skew_and_matrix() -> None:
    assert apply(parse_transform("rotate(90)"), 1, 0) == pytest.approx((0, 1))
    assert apply(parse_transform("rotate(90 10 10)"), 20, 10) == pytest.approx((10, 20))
    assert apply(parse_transform("matrix(1 0 0 1 5 6)"), 0, 0) == (5, 6)
    assert apply(parse_transform("skewX(45)"), 0, 1) == pytest.approx((1, 1))
    assert apply(parse_transform("scale(2 3)"), 1, 1) == (2, 3)
    assert apply(parse_transform("translate(7)"), 1, 1) == (8, 1)


def test_a_missing_or_bad_transform_is_the_identity() -> None:
    assert apply(parse_transform(None), 3, 4) == (3, 4)
    assert apply(parse_transform("wobble(3)"), 3, 4) == (3, 4)
    assert apply(parse_transform("matrix(1 2 3)"), 3, 4) == (3, 4)


# --- colors --------------------------------------------------------------------------------


@pytest.mark.parametrize(
    ("text", "expected"),
    [
        ("#f00", (255, 0, 0)),
        ("#FF0000", (255, 0, 0)),
        ("#ff000080", (255, 0, 0)),
        ("#f008", (255, 0, 0)),
        ("rgb(255, 0, 0)", (255, 0, 0)),
        ("rgb(100%, 0%, 0%)", (255, 0, 0)),
        ("rgba(0 0 255 / 0.5)", (0, 0, 255)),
        ("hsl(120, 100%, 50%)", (0, 255, 0)),
        ("red", (255, 0, 0)),
        (" Red ", (255, 0, 0)),
        ("none", None),
        ("transparent", None),
        ("currentColor", None),
        ("url(#sky)", None),
        ("#12", None),
        ("#12345", None),
        ("notacolor", None),
        ("rgb(1,2)", None),
        (None, None),
    ],
)
def test_parse_color(text: str | None, expected: tuple[int, int, int] | None) -> None:
    assert parse_color(text) == expected


@pytest.mark.parametrize(
    ("color", "name"),
    [
        ((255, 255, 255), "white"),
        ((245, 245, 245), "white"),
        ((0, 0, 0), "black"),
        ((30, 30, 30), "black"),
        ((128, 128, 128), "gray"),
        ((255, 0, 0), "red"),
        ((204, 34, 34), "red"),
        ((250, 20, 80), "red"),  # hue 344, a pink red
        ((250, 20, 100), "other"),  # hue 339, more pink than red
        ((0, 170, 0), "green"),
        ((0, 0, 255), "blue"),
        ((255, 255, 0), "other"),
        ((255, 165, 0), "other"),
        (None, "none"),
    ],
)
def test_color_class(color: tuple[int, int, int] | None, name: str) -> None:
    assert color_class(color) == name


def test_gold_and_yellow() -> None:
    assert is_gold((212, 175, 55))
    assert is_gold((255, 215, 0))
    assert not is_gold((255, 255, 0))  # pure yellow is not gold
    assert not is_gold((136, 136, 136))
    assert not is_gold(None)
    assert is_yellow((255, 212, 0))
    assert is_yellow((255, 255, 0))
    assert not is_yellow((255, 0, 0))
    assert not is_yellow(None)


# --- style ---------------------------------------------------------------------------------


def _letter_colors(document) -> list[str]:
    return [color_class(color) for _, color in document.runs[0].letters]


def test_an_attribute_a_rule_and_the_style_attribute_have_this_order() -> None:
    attribute = doc_of(label("a", extra=' fill="red"'))
    assert _letter_colors(attribute) == ["red"]
    rule = doc_of("<style>.b{fill:#0000ff}</style>", label("a", extra=' fill="red" class="b"'))
    assert _letter_colors(rule) == ["blue"]
    style = doc_of(
        "<style>.b{fill:#0000ff}</style>",
        label("a", extra=' fill="red" class="b" style="fill:#00aa00"'),
    )
    assert _letter_colors(style) == ["green"]


def test_fill_is_inherited_from_a_group() -> None:
    document = doc_of('<g fill="#ff0000">', label("a"), "</g>")
    assert _letter_colors(document) == ["red"]


def test_selectors_by_tag_id_and_descendant() -> None:
    css = "text{fill:#0000ff} #t2{fill:#ff0000} g.sign text{fill:#00aa00}"
    document = doc_of(
        f"<style>{css}</style>",
        label("a"),
        label("b", extra=' id="t2"'),
        '<g class="sign">',
        label("c"),
        "</g>",
    )
    colors = [[color_class(color) for _, color in run.letters] for run in document.runs]
    assert colors == [["blue"], ["red"], ["green"]]


def test_at_rules_and_pseudo_selectors_are_left_out() -> None:
    css = "@media print{text{fill:#ff0000}} text:hover{fill:#ff0000} /* text{fill:#ff0000} */"
    document = doc_of(f"<style>{css}</style>", label("a", extra=' fill="#0000ff"'))
    assert _letter_colors(document) == ["blue"]


def test_each_tspan_has_its_own_color() -> None:
    body = '<tspan fill="#0000ff">ab</tspan>c<tspan fill="#ff0000">d</tspan>'
    document = doc_of(label(body, extra=' fill="#00aa00"'))
    assert [(char, color_class(color)) for char, color in document.runs[0].letters] == [
        ("a", "blue"),
        ("b", "blue"),
        ("c", "green"),
        ("d", "red"),
    ]


# --- where a text is -----------------------------------------------------------------------


def test_a_text_has_the_middle_of_its_words_and_its_place_in_the_picture() -> None:
    document = doc_of(label("T", x=250, y=750, size=10))
    run = document.runs[0]
    assert (run.x, run.y) == pytest.approx((250, 747))  # the baseline is 0.3 size below the middle
    assert (run.u, run.v) == pytest.approx((0.25, 0.747))


def test_the_anchor_moves_the_middle() -> None:
    start = doc_of("<text x='100' y='50' font-size='10'>TTTT</text>").runs[0]  # width 4 * 5.5
    end = doc_of("<text x='100' y='50' font-size='10' text-anchor='end'>TTTT</text>").runs[0]
    wide = doc_of("<text x='100' y='50' font-size='10'>天天天天</text>").runs[0]  # width 4 * 10
    assert start.x == pytest.approx(111)
    assert end.x == pytest.approx(89)
    assert wide.x == pytest.approx(120)


def test_a_view_box_with_an_offset_is_normalized() -> None:
    document = doc_of(label("T", x=1400, y=2210, size=10), view="0 1000 2800 2420")
    run = document.runs[0]
    assert run.u == pytest.approx(0.5)
    assert run.v == pytest.approx((2207 - 1000) / 2420)


def test_the_size_of_the_root_is_the_view_box_when_there_is_none() -> None:
    text = f'<svg xmlns="{XMLNS}" width="200" height="100">{label("T", 100, 50)}</svg>'
    document = read_svg(text)
    assert document is not None
    assert document.viewbox == (0, 0, 200, 100)
    assert document.runs[0].u == pytest.approx(0.5)


def test_without_a_view_box_there_is_no_place() -> None:
    document = read_svg(f'<svg xmlns="{XMLNS}">{label("T")}</svg>')
    assert document is not None
    assert document.viewbox is None
    assert document.runs[0].u is None
    assert document.runs[0].v is None


def test_a_group_transform_moves_its_texts() -> None:
    document = doc_of('<g transform="translate(100 50)">', label("T", 10, 20, 10), "</g>")
    assert (document.runs[0].x, document.runs[0].y) == pytest.approx((110, 67))


def test_a_text_takes_x_and_y_from_its_first_tspan() -> None:
    document = doc_of(
        "<text font-size='10' text-anchor='middle'><tspan x='300' y='400'>T</tspan></text>"
    )
    assert (document.runs[0].x, document.runs[0].y) == pytest.approx((300, 397))


def test_a_nested_svg_moves_its_content() -> None:
    inner = f'<svg x="30" y="40">{label("T", 10, 20, 10)}</svg>'
    document = doc_of(inner)
    assert (document.runs[0].x, document.runs[0].y) == pytest.approx((40, 57))


# --- what nobody sees ----------------------------------------------------------------------


@pytest.mark.parametrize(
    "extra",
    [
        ' display="none"',
        ' style="display:none"',
        ' visibility="hidden"',
        ' opacity="0"',
        ' fill="none"',
    ],
)
def test_a_hidden_text_is_not_a_text(extra: str) -> None:
    document = doc_of(label("hidden", extra=extra), label("shown"))
    assert [run.text for run in document.runs] == ["shown"]


def test_a_text_in_a_hidden_group_is_hidden() -> None:
    document = doc_of('<g display="none">', label("hidden"), "</g>", label("shown"))
    assert [run.text for run in document.runs] == ["shown"]


def test_a_text_far_outside_the_picture_is_not_a_text() -> None:
    document = doc_of(
        label("far", x=5000), label("above", y=-900), label("edge", x=1030), label("in")
    )
    assert [run.text for run in document.runs] == ["edge", "in"]  # 3 % outside is still seen


def test_a_text_too_small_to_read_is_not_a_text() -> None:
    document = doc_of(label("tiny", size=0.5), label("small", size=2), label("big", size=20))
    assert [run.text for run in document.runs] == ["small", "big"]


def test_the_scale_of_a_group_counts_for_the_size_of_a_text() -> None:
    document = doc_of('<g transform="scale(0.01)">', label("tiny", 5000, 5000, 20), "</g>")
    assert document.runs == []


def test_a_text_in_defs_is_not_drawn_but_a_use_draws_it() -> None:
    body = '<defs><g id="t">' + label("once", 100, 100) + '</g></defs><use href="#t"/>'
    document = doc_of(body, '<use href="#t" x="300" y="0"/>')
    assert [run.text for run in document.runs] == ["once", "once"]
    assert [round(run.x) for run in document.runs] == [100, 400]


def test_a_use_of_a_symbol_draws_its_children() -> None:
    body = '<symbol id="s">' + label("sym", 10, 10) + '</symbol><use href="#s" x="50" y="50"/>'
    document = doc_of(body)
    assert [(round(run.x), round(run.y)) for run in document.runs] == [(60, 54)]


# --- shapes, colors, references ------------------------------------------------------------


def test_shapes_have_fill_stroke_box_and_ends() -> None:
    document = doc_of(
        '<rect x="10" y="20" width="30" height="40" fill="#ff0000" stroke="#d4af37"/>',
        '<line x1="0" y1="5" x2="100" y2="5" stroke="#333333"/>',
        '<circle cx="50" cy="50" r="10" fill="none" stroke="#000000"/>',
        '<path d="M10 10 L50 10 L50 50 Z" fill="#00aa00"/>',
        '<rect width="5" height="5" fill="none"/>',  # no fill and no stroke: not painted
    )
    kinds = [shape.kind for shape in document.shapes]
    assert kinds == ["rect", "line", "circle", "path"]
    rect, line, circle, path = document.shapes
    assert rect.bbox() == (10, 20, 40, 60)
    assert rect.filled and rect.stroked and is_gold(rect.stroke)
    assert line.segment() == (0, 5, 100, 5)
    assert not line.filled  # a line has a stroke only
    assert rect.segment() is None
    assert not circle.filled and circle.stroked
    assert path.bbox() == (10, 10, 50, 50)
    assert document.palette == {"#ff0000", "#d4af37", "#333333", "#000000", "#00aa00"}


def test_a_gradient_fill_is_a_shape_with_no_color() -> None:
    document = doc_of(
        '<defs><linearGradient id="g"/></defs><rect width="9" height="9" fill="url(#g)"/>'
    )
    assert document.shapes[0].fill is None
    assert document.dangling == []


def test_references_are_checked() -> None:
    document = doc_of(
        '<rect width="1" height="1" fill="url(#missing)"/>',
        '<use href="#nothing"/>',
        '<image href="http://example.com/a.png"/>',
        "<script>alert(1)</script>",
        '<circle r="1" onclick="x()"/>',
    )
    assert document.dangling == ["#missing", "#nothing"]
    assert document.external == ["http://example.com/a.png"]
    assert document.active == ["<script>", "onclick="]


def test_a_data_uri_is_not_an_outside_file() -> None:
    document = doc_of('<image href="data:image/png;base64,AAAA" width="1" height="1"/>')
    assert document.external == []


def test_a_css_import_is_an_outside_file() -> None:
    document = doc_of('<style>@import url("http://example.com/a.css");</style>')
    assert "@import" in document.external


def test_a_use_loop_is_found_and_ends() -> None:
    body = (
        '<defs><g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g></defs>'
        '<use href="#a"/>' + label("after")
    )
    document = doc_of(body)
    assert document.cycles
    assert [run.text for run in document.runs] == ["after"]


def test_a_use_of_itself_is_a_loop() -> None:
    document = doc_of('<g id="a"><use href="#a"/></g>')
    assert document.cycles == ["a"]


def test_the_reader_stops_at_its_limit_and_says_so(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(reader, "MAX_INSTANCES", 50)
    document = doc_of(*[label("t") for _ in range(200)])
    assert document.cut
    assert len(document.runs) < 200


def test_the_tree_stops_at_its_node_limit(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(reader, "MAX_NODES", 20)
    root, cut = reader.parse_lenient(page(*["<g/>" for _ in range(100)]))
    assert cut
    assert root is not None


def test_a_deep_tree_does_not_overflow_the_stack() -> None:
    depth = 5000
    text = f'<svg xmlns="{XMLNS}" viewBox="0 0 10 10">' + "<g>" * depth + label("deep", 5, 5)
    text += "</g>" * depth + "</svg>"
    document = read_svg(text)
    assert document is not None  # no RecursionError


def test_the_number_of_elements_is_counted() -> None:
    document = doc_of("<g><rect/><rect/></g>")
    assert document.elements == 4  # svg, g, rect, rect


def test_the_hex_form_of_a_color() -> None:
    assert reader.hex_color((255, 0, 10)) == "#ff000a"


def test_the_place_of_a_rotated_text_is_the_rotated_place_of_its_middle() -> None:
    """The reader moves the baseline to the middle of the line, and then turns the point."""
    document = doc_of('<g transform="rotate(30)">', label("T", 100, 100, 20), "</g>")
    assert len(document.runs) == 1
    x, y = apply(parse_transform("rotate(30)"), 100, 100 - 6)
    assert (document.runs[0].x, document.runs[0].y) == pytest.approx((x, y))
    assert math.isfinite(document.runs[0].x)
