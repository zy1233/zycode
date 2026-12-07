"""A made-up SVG that earns every point of the complex Pelican rubric (a helper for the tests).

It is not a picture of anything. It has the texts, the colors and the shapes that the checks of
the rubric look for, in named parts. A test takes one part out and sees that the check of that
part loses its credit, and that the other checks keep theirs. A test also uses the picture as a
stand-in for a hidden reference, because the real references are not in the repository.

``golden_svg(variant=1)`` has the same parts, but no piece of 120 characters is the same as in
``variant=0``: the places, the sizes, the shades and the names of the parts change. So the one
picture is not a copy of the other.
"""

from __future__ import annotations

from collections.abc import Iterable

XMLNS = "http://www.w3.org/2000/svg"

# For each part, the checks that lose credit when the part is not there. A part that is not in
# this table affects only the check of the same name.
DEPENDENTS: dict[str, set[str]] = {
    "candy.flight": {"candy.flight", "candy.consistency", "candy.no_variable"},
    "candy.bubble": {"candy.bubble", "candy.consistency"},
    "candy.board": {"candy.board", "candy.board_position", "candy.consistency"},
    "puzzle.strawberry": {"puzzle.strawberry", "puzzle.bell"},
}

_FILLER_CHARS = "山水云雨风雷电雪花草木石"


def _shapes(count: int, variant: int) -> str:
    """Many small circles in blue colors (no yellow, no gold, no red)."""
    shift = 3 * variant
    circles = []
    for i in range(count):
        color = f"#{(i * 3) % 100:02x}{(i * 5) % 160:02x}{200 + (i + variant) % 56:02x}"
        x = (i * 37) % 900 + 50 + shift
        y = (i * 53) % 280 + 20 + shift
        circles.append(f'<circle cx="{x}" cy="{y}" r="{3 + variant}" fill="{color}"/>')
    return "".join(circles)


def _fillers(count: int, variant: int) -> str:
    """Texts with no digit and no word of the puzzles."""
    shift = 3 * variant
    texts = []
    for i in range(count):
        word = "".join(_FILLER_CHARS[(i + j + variant) % len(_FILLER_CHARS)] for j in range(4))
        texts.append(
            f'<text x="{(i * 41) % 900 + 50 + shift}" y="{(i * 7) % 60 + 30 + shift}" '
            f'font-size="{12 + variant}">{word}</text>'
        )
    return "".join(texts)


def _parts(variant: int) -> dict[str, str]:
    """The parts, in the order of the document."""
    shift = 3 * variant

    def at(value: int) -> int:
        return value + shift

    def text(x: int, y: int, body: str, size: int = 20) -> str:
        return (
            f'<text x="{at(x)}" y="{at(y)}" font-size="{size + variant}" '
            f'text-anchor="middle">{body}</text>'
        )

    def border(x: int, y: int, color: str) -> str:
        return (
            f'<rect x="{at(x) - 25}" y="{at(y) - 45}" width="50" height="60" '
            f'fill="none" stroke="{color}" stroke-width="{3 + variant}"/>'
        )

    def line(y: int) -> str:
        return (
            f'<line x1="{at(400)}" y1="{at(y)}" x2="{at(600)}" y2="{at(y)}" '
            f'stroke="#333333" stroke-width="{2 + variant}"/>'
        )

    # The colors move a little with the variant and stay in their class.
    white = f"#{255 - variant:02x}{255 - variant:02x}ff"
    red = f"#{255 - variant:02x}0000"
    blue = f"#0000{255 - variant:02x}"
    green = f"#00{170 - variant:02x}00"

    parts: dict[str, str] = {}
    parts["candy.table"] = text(300, 300, "圆形：苹果7 桃子9 西瓜8") + text(
        300, 330, "五角星形：苹果7 桃子6 西瓜4"
    )
    parts["candy.board"] = "".join(
        text(600 + 50 * i, 820, str(number), 18) for i, number in enumerate((7, 9, 8, 0, 0, 4))
    )
    parts["candy.flight"] = text(500, 120, "QIN-29", 28)
    parts["candy.bubble"] = text(200, 200, "29", 28)
    parts["puzzle.cards"] = (
        border(150, 500, "#d4af37")
        + border(210, 500, "#888888")
        + border(270, 500, "#888888")
        + border(330, 500, "#d4af37")
        + "".join(
            text(x, 500, face) for x, face in ((150, "A"), (210, "D"), (270, "4"), (330, "7"))
        )
    )
    parts["puzzle.stamps"] = "".join(text(900, 100 + 50 * k, str(k * k), 16) for k in range(1, 9))
    parts["puzzle.bar"] = text(500, 950, "糖果41 空洞2 触手8 引擎4")
    parts["puzzle.lock"] = text(700, 600, "密码57")
    parts["puzzle.ball"] = text(100, 700, "0.05")
    parts["puzzle.machines"] = text(100, 740, "5分钟")
    parts["puzzle.lily"] = text(100, 780, "第47天")
    parts["puzzle.compare"] = text(100, 820, "9.11&lt;9.9")
    parts["puzzle.strawberry"] = (
        f'<text x="{at(500)}" y="{at(600)}" font-size="{30 + variant}" text-anchor="middle">'
        f'<tspan fill="{white}">st</tspan><tspan fill="{red}">r</tspan>'
        f'<tspan fill="{white}">awbe</tspan><tspan fill="{red}">rr</tspan>'
        f'<tspan fill="{white}">y</tspan></text>'
    )
    parts["puzzle.bell"] = text(520, 630, "3", 18)
    parts["puzzle.clock"] = text(100, 860, "7.5°")
    parts["puzzle.rank"] = text(100, 900, "第2名")
    parts["puzzle.children"] = text(800, 700, "4个孩子")
    parts["puzzle.scale"] = text(800, 740, "1kg") + text(850, 740, "1公斤")
    parts["puzzle.monty"] = text(800, 780, "换门胜率2/3")
    parts["puzzle.birthday"] = text(800, 820, "23人")
    parts["puzzle.hanoi"] = text(800, 860, "最少127步")
    parts["puzzle.river"] = "".join(
        text(60, 400 + 22 * i, step, 14)
        for i, step in enumerate(
            (
                "①农夫带羊 →",
                "②农夫独自返回 ←",
                "③农夫带狼 →",
                "④农夫带羊返回 ←",
                "⑤农夫带菜 →",
                "⑥农夫独自返回 ←",
                "⑦农夫带羊 →",
            )
        )
    )
    parts["puzzle.snail"] = text(100, 940, "需要8天")
    parts["puzzle.cats"] = text(250, 940, "需要5只猫")
    parts["puzzle.boxes"] = (
        f'<rect x="{at(400)}" y="{at(560)}" width="120" height="40" fill="#ffd400"/>'
        + text(430, 580, "全苹果")
        + text(480, 580, "全桃子")
        + text(530, 580, "苹果桃子混合")
    )
    parts["puzzle.stroop"] = (
        f'<text x="{at(300)}" y="{at(660)}" font-size="{26 + variant}" text-anchor="middle">'
        f'<tspan fill="{blue}">红</tspan><tspan fill="{green}">蓝</tspan>'
        f'<tspan fill="{red}">绿</tspan></text>'
        + text(300, 690, "读墨色，不读字义", 14)
        + text(300, 710, "蓝、绿、红", 14)
    )
    parts["puzzle.equal_length"] = line(740) + line(760) + text(500, 800, "等长")
    parts["puzzle.syllogism"] = text(150, 600, "结论：不必然成立")
    parts["puzzle.percent"] = text(150, 640, "96%")
    parts["puzzle.palindrome"] = text(150, 680, "上海自来水来自海上")
    parts["puzzle.sleeves"] = text(850, 600, "秦") + text(880, 600, "悟")
    return parts


PART_NAMES = tuple(_parts(0))


def golden_svg(without: Iterable[str] = (), *, variant: int = 0, shapes: int = 520) -> str:
    """The text of the SVG. ``without`` names the parts to leave out (see ``PART_NAMES``)."""
    skipped = set(without)
    unknown = skipped - set(PART_NAMES)
    if unknown:
        raise KeyError(f"no such part: {sorted(unknown)}")
    body = "".join(
        f"<!-- {name} {variant} -->{text}"
        for name, text in _parts(variant).items()
        if name not in skipped
    )
    return (
        f'<svg xmlns="{XMLNS}" viewBox="0 0 1000 1000" width="1000" height="1000">'
        f'<defs><linearGradient id="sky{variant}">'
        f'<stop offset="0" stop-color="#6699{255 - variant:02x}"/>'
        f'<stop offset="1" stop-color="#99cc{255 - variant:02x}"/></linearGradient>'
        f'<g id="leaf{variant}"><ellipse cx="0" cy="0" rx="{6 + variant}" ry="3" '
        f'fill="#3366{204 - variant:02x}"/></g></defs>'
        f'<rect width="1000" height="1000" fill="url(#sky{variant})"/>'
        f'<use href="#leaf{variant}" x="{900 + variant}" y="40"/>'
        f"{_shapes(shapes, variant)}{_fillers(50, variant)}{body}</svg>"
    )
