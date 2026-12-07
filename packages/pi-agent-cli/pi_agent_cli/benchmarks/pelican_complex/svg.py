"""Read an SVG for the complex Pelican benchmark.

Two readers work on the same text. ``strict_problem`` is the standard XML parser: it answers
"does a browser open this file". ``read_svg`` is a tolerant reader: it finds the text, the
shapes and the colors even when a model made a small XML fault (a raw ``<`` in a text, for
example), so one fault does not hide every answer. The tolerant reader follows ``<use>``, groups
and ``transform``, and it reads ``<style>`` rules of simple selectors.

Nothing here knows the prompt or the answers. ``rubric.py`` asks the questions.
"""

from __future__ import annotations

import colorsys
import html
import math
import re
import unicodedata
import xml.etree.ElementTree as ET
from dataclasses import dataclass, field
from functools import cached_property

SVG_NAMESPACE = "http://www.w3.org/2000/svg"

# Limits. A model that loops can write a very large or very deep file. The reader stops at these.
MAX_NODES = 500_000
MAX_INSTANCES = 300_000
MAX_DEPTH = 400

# A text is not seen when its middle is more than this far outside the view box (as a part of
# the box), or when it is smaller than this part of the long side of the box.
OFF_CANVAS_MARGIN = 0.05
MIN_TEXT_SIZE = 0.0015

Matrix = tuple[float, float, float, float, float, float]
Color = tuple[int, int, int]
IDENTITY: Matrix = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)


# --- Find the SVG in a reply ---------------------------------------------------------------

_SVG_TAG = re.compile(r"<(/?)svg(?=[\s/>])[^>]*?(/?)>", re.IGNORECASE)


@dataclass(frozen=True)
class Extraction:
    """What ``extract_svg`` found: the text of one SVG document, or ``None``."""

    svg: str | None
    truncated: bool = False  # the document has no closing tag
    documents: int = 0  # how many complete documents the reply had


def extract_svg(text: str) -> Extraction:
    """Cut the biggest complete ``<svg>`` document out of a reply.

    The reply can hold prose, a code fence, or more than one document. A document inside another
    one (a nested ``<svg>``) belongs to the outer one. A document with no closing tag is returned
    as ``truncated`` when there is no complete one.
    """
    found: list[tuple[int, int]] = []
    depth = 0
    start = 0
    for match in _SVG_TAG.finditer(text):
        closing, self_closing = match.group(1), match.group(2)
        if closing:
            if depth > 0:
                depth -= 1
                if depth == 0:
                    found.append((start, match.end()))
        elif self_closing:
            if depth == 0:
                found.append((match.start(), match.end()))
        else:
            if depth == 0:
                start = match.start()
            depth += 1
    if found:
        first, last = max(found, key=lambda span: span[1] - span[0])
        return Extraction(text[first:last], False, len(found))
    if depth > 0:
        return Extraction(text[start:], True, 0)
    return Extraction(None)


def strict_problem(svg: str) -> str | None:
    """Why the standard XML parser refuses ``svg``, or ``None`` when it is well formed."""
    if re.search(r"<!ENTITY", svg):
        return "The file declares an entity."
    try:
        ET.fromstring(svg)
    except ET.ParseError as error:
        return f"XML error: {error}"
    except Exception as error:
        return f"XML error: {type(error).__name__}"
    return None


# --- A tolerant tree -----------------------------------------------------------------------


@dataclass(eq=False)
class Node:
    tag: str
    attrs: dict[str, str]
    parent: Node | None = None
    children: list[Node] = field(default_factory=list)
    text: str = ""  # the text before the first child
    tail: str = ""  # the text after this element, inside the parent

    @property
    def name(self) -> str:
        return self.tag.lower()


_TOKEN = re.compile(
    r"<!--.*?-->"
    r"|<!\[CDATA\[(?P<cdata>.*?)\]\]>"
    r"|<\?.*?\?>"
    r"|<!DOCTYPE(?:[^<>\[]|\[.*?\])*>"
    r"|</\s*(?P<close>[^\s>/]+)\s*>"
    r"|<(?P<open>[A-Za-z_][^\s/>]*)(?P<attrs>(?:\"[^\"]*\"|'[^']*'|[^>\"'])*)>"
    r"|(?P<text>[^<]+)"
    r"|(?P<stray><)",
    re.DOTALL | re.IGNORECASE,
)
_ATTRIBUTE = re.compile(r"""([^\s=/>"']+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?""")


def _local(name: str) -> str:
    return name.rsplit(":", 1)[-1]


def _attributes(raw: str) -> dict[str, str]:
    attrs: dict[str, str] = {}
    for match in _ATTRIBUTE.finditer(raw):
        name = match.group(1)
        value = next((g for g in match.group(2, 3, 4) if g is not None), "")
        key = name.lower() if ":" not in name or name.lower() == "xmlns" else _local(name).lower()
        attrs[key] = html.unescape(value)
    return attrs


def parse_lenient(source: str) -> tuple[Node | None, bool]:
    """Build a tree from ``source`` and never raise. Returns the root and a ``cut`` flag.

    An end tag with no match is ignored. An element that is not closed stays open to the end.
    A ``<`` that starts no tag is text. The flag is true when the reader stopped at a limit.
    """
    root: Node | None = None
    stack: list[Node] = []
    count = 0

    def add_text(text: str) -> None:
        if not stack:
            return
        top = stack[-1]
        if top.children:
            top.children[-1].tail += text
        else:
            top.text += text

    for match in _TOKEN.finditer(source):
        opened = match.group("open")
        if opened is not None:
            count += 1
            if count > MAX_NODES:
                return root, True
            raw = match.group("attrs")
            stripped = raw.rstrip()
            self_closing = stripped.endswith("/")
            node = Node(_local(opened), _attributes(stripped[:-1] if self_closing else raw))
            if stack:
                node.parent = stack[-1]
                stack[-1].children.append(node)
            elif root is None:
                root = node
            else:
                continue
            if not self_closing and len(stack) < MAX_DEPTH:
                stack.append(node)
            continue
        closed = match.group("close")
        if closed is not None:
            name = _local(closed).lower()
            for depth in range(len(stack) - 1, -1, -1):
                if stack[depth].name == name:
                    del stack[depth:]
                    break
            continue
        if match.group("cdata") is not None:
            add_text(match.group("cdata"))
        elif match.group("text") is not None:
            add_text(html.unescape(match.group("text")))
        elif match.group("stray") is not None:
            add_text("<")
    return root, False


def iter_nodes(root: Node):
    """All nodes of the tree in document order, without recursion."""
    stack = [root]
    while stack:
        node = stack.pop()
        yield node
        stack.extend(reversed(node.children))


# --- Numbers, lengths, transforms, colors --------------------------------------------------

_NUMBER = re.compile(r"[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?")
_LENGTH = re.compile(r"^\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?)\s*([a-zA-Z%]*)\s*$")
_UNITS = {
    "": 1.0,
    "px": 1.0,
    "pt": 4 / 3,
    "pc": 16.0,
    "mm": 96 / 25.4,
    "cm": 96 / 2.54,
    "in": 96.0,
    "em": 16.0,
}


def number(value: str | None, default: float | None = None) -> float | None:
    """The first number in ``value`` (``x="10 20 30"`` gives 10)."""
    if value is None:
        return default
    match = _NUMBER.search(value)
    return float(match.group()) if match else default


def length(value: str | None) -> float | None:
    """A length in user units. ``None`` for a missing value or a percentage."""
    if value is None:
        return None
    match = _LENGTH.match(value)
    if not match or match.group(2) == "%":
        return None
    unit = _UNITS.get(match.group(2).lower())
    return float(match.group(1)) * unit if unit is not None else None


def multiply(first: Matrix, second: Matrix) -> Matrix:
    """The matrix that applies ``second`` and then ``first``."""
    a1, b1, c1, d1, e1, f1 = first
    a2, b2, c2, d2, e2, f2 = second
    return (
        a1 * a2 + c1 * b2,
        b1 * a2 + d1 * b2,
        a1 * c2 + c1 * d2,
        b1 * c2 + d1 * d2,
        a1 * e2 + c1 * f2 + e1,
        b1 * e2 + d1 * f2 + f1,
    )


def apply(matrix: Matrix, x: float, y: float) -> tuple[float, float]:
    return matrix[0] * x + matrix[2] * y + matrix[4], matrix[1] * x + matrix[3] * y + matrix[5]


def translation(x: float, y: float) -> Matrix:
    return (1.0, 0.0, 0.0, 1.0, x, y)


_TRANSFORM = re.compile(r"(matrix|translate|scale|rotate|skewX|skewY)\s*\(([^)]*)\)")


def _one_transform(name: str, nums: list[float]) -> Matrix:
    if name == "matrix" and len(nums) == 6:
        return (nums[0], nums[1], nums[2], nums[3], nums[4], nums[5])
    if name == "translate" and nums:
        return translation(nums[0], nums[1] if len(nums) > 1 else 0.0)
    if name == "scale" and nums:
        return (nums[0], 0.0, 0.0, nums[1] if len(nums) > 1 else nums[0], 0.0, 0.0)
    if name == "rotate" and nums:
        angle = math.radians(nums[0])
        cos, sin = math.cos(angle), math.sin(angle)
        turn: Matrix = (cos, sin, -sin, cos, 0.0, 0.0)
        if len(nums) >= 3:
            cx, cy = nums[1], nums[2]
            return multiply(multiply(translation(cx, cy), turn), translation(-cx, -cy))
        return turn
    if name == "skewX" and nums:
        return (1.0, 0.0, math.tan(math.radians(nums[0])), 1.0, 0.0, 0.0)
    if name == "skewY" and nums:
        return (1.0, math.tan(math.radians(nums[0])), 0.0, 1.0, 0.0, 0.0)
    return IDENTITY


def parse_transform(value: str | None) -> Matrix:
    """The matrix of a ``transform`` list. A list applies from the right: ``T R`` is ``T * R``."""
    matrix = IDENTITY
    if not value:
        return matrix
    for name, args in _TRANSFORM.findall(value):
        nums = [float(item) for item in _NUMBER.findall(args)]
        matrix = multiply(matrix, _one_transform(name, nums))
    return matrix


_NAMED_COLORS: dict[str, Color] = {
    "black": (0, 0, 0),
    "white": (255, 255, 255),
    "red": (255, 0, 0),
    "green": (0, 128, 0),
    "blue": (0, 0, 255),
    "yellow": (255, 255, 0),
    "gold": (255, 215, 0),
    "orange": (255, 165, 0),
    "gray": (128, 128, 128),
    "grey": (128, 128, 128),
    "silver": (192, 192, 192),
    "brown": (165, 42, 42),
    "pink": (255, 192, 203),
    "purple": (128, 0, 128),
    "cyan": (0, 255, 255),
    "aqua": (0, 255, 255),
    "magenta": (255, 0, 255),
    "fuchsia": (255, 0, 255),
    "navy": (0, 0, 128),
    "teal": (0, 128, 128),
    "maroon": (128, 0, 0),
    "olive": (128, 128, 0),
    "lime": (0, 255, 0),
    "crimson": (220, 20, 60),
    "tomato": (255, 99, 71),
    "firebrick": (178, 34, 34),
    "darkred": (139, 0, 0),
    "indianred": (205, 92, 92),
    "orangered": (255, 69, 0),
    "salmon": (250, 128, 114),
    "coral": (255, 127, 80),
    "darkgreen": (0, 100, 0),
    "forestgreen": (34, 139, 34),
    "limegreen": (50, 205, 50),
    "seagreen": (46, 139, 87),
    "springgreen": (0, 255, 127),
    "lightgreen": (144, 238, 144),
    "darkblue": (0, 0, 139),
    "mediumblue": (0, 0, 205),
    "royalblue": (65, 105, 225),
    "dodgerblue": (30, 144, 255),
    "steelblue": (70, 130, 180),
    "skyblue": (135, 206, 235),
    "deepskyblue": (0, 191, 255),
    "lightblue": (173, 216, 230),
    "midnightblue": (25, 25, 112),
    "goldenrod": (218, 165, 32),
    "darkgoldenrod": (184, 134, 11),
    "khaki": (240, 230, 140),
    "ivory": (255, 255, 240),
    "beige": (245, 245, 220),
    "snow": (255, 250, 250),
    "whitesmoke": (245, 245, 245),
    "gainsboro": (220, 220, 220),
    "lightgray": (211, 211, 211),
    "lightgrey": (211, 211, 211),
    "darkgray": (169, 169, 169),
    "darkgrey": (169, 169, 169),
    "dimgray": (105, 105, 105),
    "dimgrey": (105, 105, 105),
    "slategray": (112, 128, 144),
    "slategrey": (112, 128, 144),
}
_NO_COLOR = {"", "none", "transparent", "inherit", "currentcolor", "context-fill", "context-stroke"}


def _channel(token: str) -> int:
    token = token.strip()
    if token.endswith("%"):
        return max(0, min(255, round(float(token[:-1]) * 2.55)))
    return max(0, min(255, round(float(token))))


def parse_color(value: str | None) -> Color | None:
    """An ``(r, g, b)`` tuple, or ``None`` for ``none``, a gradient, or what is not a color."""
    if value is None:
        return None
    text = value.strip().lower()
    if text in _NO_COLOR or text.startswith("url("):
        return None
    try:
        if text.startswith("#"):
            digits = text[1:]
            if len(digits) in (3, 4):
                return (int(digits[0] * 2, 16), int(digits[1] * 2, 16), int(digits[2] * 2, 16))
            if len(digits) in (6, 8):
                return (int(digits[0:2], 16), int(digits[2:4], 16), int(digits[4:6], 16))
            return None
        inside = re.match(r"^(rgba?|hsla?)\(([^)]*)\)", text)
        if inside:
            parts = [p for p in re.split(r"[\s,/]+", inside.group(2)) if p]
            if len(parts) < 3:
                return None
            if inside.group(1).startswith("rgb"):
                return (_channel(parts[0]), _channel(parts[1]), _channel(parts[2]))
            hue = float(parts[0].rstrip("deg")) % 360 / 360
            sat = float(parts[1].rstrip("%")) / 100
            light = float(parts[2].rstrip("%")) / 100
            r, g, b = colorsys.hls_to_rgb(hue, light, sat)
            return (round(r * 255), round(g * 255), round(b * 255))
    except ValueError:
        return None
    return _NAMED_COLORS.get(text)


def hex_color(color: Color) -> str:
    return "#{:02x}{:02x}{:02x}".format(*color)


def _hsv(color: Color) -> tuple[float, float, float]:
    hue, sat, val = colorsys.rgb_to_hsv(color[0] / 255, color[1] / 255, color[2] / 255)
    return hue * 360, sat, val


def color_class(color: Color | None) -> str:
    """A coarse name: ``white``, ``black``, ``gray``, ``red``, ``green``, ``blue``, ``other``.

    ``none`` is for no color at all (no fill, or a gradient).
    """
    if color is None:
        return "none"
    if min(color) >= 215 and max(color) - min(color) <= 40:
        return "white"
    hue, sat, val = _hsv(color)
    if val < 0.22:
        return "black"
    if sat < 0.18:
        return "gray"
    if (hue < 17 or hue >= 340) and sat >= 0.45 and val >= 0.4:
        return "red"
    if 75 <= hue <= 165 and sat >= 0.3:
        return "green"
    if 190 <= hue <= 255 and sat >= 0.35:
        return "blue"
    return "other"


def is_gold(color: Color | None) -> bool:
    if color is None:
        return False
    hue, sat, val = _hsv(color)
    return 36 <= hue <= 56 and sat >= 0.5 and val >= 0.7


def is_yellow(color: Color | None) -> bool:
    if color is None:
        return False
    hue, sat, val = _hsv(color)
    return 40 <= hue <= 68 and sat >= 0.45 and val >= 0.75


# --- Style: presentation attributes, <style> rules, the style attribute --------------------

_COMPOUND = re.compile(r"^(\*|[A-Za-z][\w-]*)?(#[\w-]+)?((?:\.[\w-]+)*)$")
Compound = tuple[str | None, str | None, tuple[str, ...]]


@dataclass(frozen=True)
class Rule:
    chain: tuple[Compound, ...]
    declarations: dict[str, str]
    specificity: tuple[int, int, int]
    order: int


def _declarations(text: str) -> dict[str, str]:
    found: dict[str, str] = {}
    for name, value in re.findall(r"([\w-]+)\s*:\s*([^;]+)", text):
        found[name.lower()] = re.sub(r"\s*!important\s*$", "", value.strip(), flags=re.I)
    return found


def parse_css(css: str, start_order: int = 0) -> list[Rule]:
    """The rules of simple selectors in ``css``. At-rules and pseudo selectors are left out."""
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.DOTALL)
    rules: list[Rule] = []
    position = 0
    while position < len(css):
        brace = css.find("{", position)
        if brace < 0:
            break
        selector = css[position:brace].strip()
        depth = 1
        end = brace + 1
        while end < len(css) and depth:
            depth += {"{": 1, "}": -1}.get(css[end], 0)
            end += 1
        body = css[brace + 1 : end - 1]
        position = end
        if selector.startswith("@"):
            continue
        for part in selector.split(","):
            chain: list[Compound] = []
            for token in re.split(r"[\s>+~]+", part.strip()):
                match = _COMPOUND.match(token) if token else None
                if not match:
                    chain = []
                    break
                tag, ident, classes = match.groups()
                chain.append(
                    (
                        None if tag in (None, "*") else tag.lower(),
                        ident[1:] if ident else None,
                        tuple(c for c in classes.split(".") if c),
                    )
                )
            if not chain:
                continue
            specificity = (
                sum(1 for c in chain if c[1]),
                sum(len(c[2]) for c in chain),
                sum(1 for c in chain if c[0]),
            )
            rules.append(Rule(tuple(chain), _declarations(body), specificity, start_order))
            start_order += 1
    return rules


def _matches(node: Node, compound: Compound) -> bool:
    tag, ident, classes = compound
    if tag is not None and node.name != tag:
        return False
    if ident is not None and node.attrs.get("id") != ident:
        return False
    if classes:
        present = node.attrs.get("class", "").split()
        return all(name in present for name in classes)
    return True


def _rule_matches(node: Node, chain: tuple[Compound, ...]) -> bool:
    if not _matches(node, chain[-1]):
        return False
    ancestor = node.parent
    for compound in reversed(chain[:-1]):
        while ancestor is not None and not _matches(ancestor, compound):
            ancestor = ancestor.parent
        if ancestor is None:
            return False
        ancestor = ancestor.parent
    return True


class Styles:
    """The value of a style property for a node: attribute < ``<style>`` rule < ``style``."""

    def __init__(self, root: Node) -> None:
        rules: list[Rule] = []
        for node in iter_nodes(root):
            if node.name == "style":
                css = node.text + "".join(child.tail for child in node.children)
                rules.extend(parse_css(css, len(rules)))
        self._rules = sorted(rules, key=lambda rule: (rule.specificity, rule.order))
        self._cache: dict[Node, dict[str, str]] = {}

    def declared(self, node: Node) -> dict[str, str]:
        cached = self._cache.get(node)
        if cached is not None:
            return cached
        merged = {key: value.strip() for key, value in node.attrs.items()}
        for rule in self._rules:
            if _rule_matches(node, rule.chain):
                merged.update(rule.declarations)
        if "style" in node.attrs:
            merged.update(_declarations(node.attrs["style"]))
        self._cache[node] = merged
        return merged

    def inherited(self, node: Node | None, prop: str, default: str | None = None) -> str | None:
        """The value of an inherited property: the nearest ancestor that sets it."""
        while node is not None:
            value = self.declared(node).get(prop)
            if value is not None and value.lower() != "inherit":
                return value
            node = node.parent
        return default


# --- The facts of one document -------------------------------------------------------------

_SHAPES = {"path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "image"}
_NOT_DRAWN = {
    "defs",
    "clippath",
    "mask",
    "marker",
    "pattern",
    "lineargradient",
    "radialgradient",
    "filter",
    "style",
    "script",
    "title",
    "desc",
    "metadata",
    "symbol",
    "foreignobject",
}
_SKIP_IN_TEXT = {"title", "desc", "metadata", "script", "style"}
_RESOURCE_TAGS = {"image", "use", "feimage", "script", "link", "textpath", "mpath"}
_ACTIVE_TAGS = {"script", "foreignobject", "iframe", "embed", "object"}
_URL = re.compile(r"url\(\s*['\"]?([^)'\"]*)['\"]?\s*\)", re.IGNORECASE)


def _normal(text: str) -> str:
    result = unicodedata.normalize("NFKC", text)
    return re.sub(r"[\u2010-\u2015\u2212\ufe58\ufe63\uff0d]", "-", result)


def squash(text: str) -> str:
    """Compare form of a text: NFKC, all kinds of dash as ``-``, no white space."""
    return re.sub(r"\s+", "", _normal(text))


def spaced(text: str) -> str:
    """Like ``squash``, but a run of white space stays as one space.

    A text that has numbers is read in this form, so that "7 9 8" is three numbers and not 798.
    """
    return re.sub(r"\s+", " ", _normal(text)).strip()


@dataclass(eq=False)
class TextRun:
    """One ``<text>`` element as it is drawn, with the position of its middle."""

    text: str  # the visible text, white space collapsed
    squashed: str  # see ``squash``
    letters: list[tuple[str, Color | None]]  # each letter that is not a space, with its fill
    x: float  # the middle, in the user space of the root
    y: float
    u: float | None  # the middle, 0 to 1 across the view box (``None``: there is no view box)
    v: float | None
    size: float
    node: Node
    order: int


@dataclass(eq=False)
class Shape:
    kind: str
    node: Node
    matrix: Matrix
    fill: Color | None
    stroke: Color | None
    filled: bool
    stroked: bool
    order: int

    def bbox(self) -> tuple[float, float, float, float] | None:
        """The box of the shape in the user space of the root (control points of curves count)."""
        points = shape_points(self.node, self.kind)
        if not points:
            return None
        moved = [apply(self.matrix, x, y) for x, y in points]
        xs = [p[0] for p in moved]
        ys = [p[1] for p in moved]
        return min(xs), min(ys), max(xs), max(ys)

    def segment(self) -> tuple[float, float, float, float] | None:
        """The two ends of a straight line, or ``None`` for any other shape."""
        points = straight_ends(self.node, self.kind)
        if points is None:
            return None
        (x1, y1), (x2, y2) = (apply(self.matrix, *point) for point in points)
        return x1, y1, x2, y2


@dataclass(eq=False)
class Doc:
    root: Node
    viewbox: tuple[float, float, float, float] | None
    runs: list[TextRun]
    shapes: list[Shape]
    palette: set[str]
    elements: int
    dangling: list[str]
    external: list[str]
    active: list[str]
    cycles: list[str]
    cut: bool  # the reader stopped at a limit

    @cached_property
    def joined(self) -> str:
        """The squashed text of all runs in document order, with nothing between them."""
        return "".join(run.squashed for run in self.runs)


def _path_points(data: str) -> list[tuple[float, float]]:
    """The points of a path: the ends of segments and the control points of curves."""
    points: list[tuple[float, float]] = []
    x = y = 0.0
    start = (0.0, 0.0)
    for command, args in re.findall(r"([MmLlHhVvCcSsQqTtAaZz])([^MmLlHhVvCcSsQqTtAaZz]*)", data):
        nums = [float(n) for n in _NUMBER.findall(args)]
        relative = command.islower()
        kind = command.upper()
        if kind == "Z":
            x, y = start
            continue
        size = {"M": 2, "L": 2, "T": 2, "H": 1, "V": 1, "C": 6, "S": 4, "Q": 4, "A": 7}[kind]
        for index in range(0, len(nums) - size + 1, size):
            chunk = nums[index : index + size]
            if kind in "ML" or kind == "T":
                nx, ny = (x + chunk[0], y + chunk[1]) if relative else (chunk[0], chunk[1])
                points.append((nx, ny))
            elif kind == "H":
                nx, ny = (x + chunk[0] if relative else chunk[0]), y
                points.append((nx, ny))
            elif kind == "V":
                nx, ny = x, (y + chunk[0] if relative else chunk[0])
                points.append((nx, ny))
            elif kind == "A":
                nx, ny = (x + chunk[5], y + chunk[6]) if relative else (chunk[5], chunk[6])
                points.append((nx, ny))
            else:  # C, S, Q: pairs of control points, the last pair is the end
                pairs = [(chunk[i], chunk[i + 1]) for i in range(0, size, 2)]
                if relative:
                    pairs = [(x + px, y + py) for px, py in pairs]
                points.extend(pairs)
                nx, ny = pairs[-1]
            if kind == "M" and index == 0:
                start = (nx, ny)
            x, y = nx, ny
    return points


def shape_points(node: Node, kind: str) -> list[tuple[float, float]]:
    attrs = node.attrs
    if kind == "rect":
        x, y = number(attrs.get("x"), 0.0) or 0.0, number(attrs.get("y"), 0.0) or 0.0
        w, h = number(attrs.get("width"), 0.0) or 0.0, number(attrs.get("height"), 0.0) or 0.0
        return [(x, y), (x + w, y + h)]
    if kind == "circle":
        cx, cy = number(attrs.get("cx"), 0.0) or 0.0, number(attrs.get("cy"), 0.0) or 0.0
        r = number(attrs.get("r"), 0.0) or 0.0
        return [(cx - r, cy - r), (cx + r, cy + r)]
    if kind == "ellipse":
        cx, cy = number(attrs.get("cx"), 0.0) or 0.0, number(attrs.get("cy"), 0.0) or 0.0
        rx, ry = number(attrs.get("rx"), 0.0) or 0.0, number(attrs.get("ry"), 0.0) or 0.0
        return [(cx - rx, cy - ry), (cx + rx, cy + ry)]
    if kind == "line":
        return [
            (number(attrs.get("x1"), 0.0) or 0.0, number(attrs.get("y1"), 0.0) or 0.0),
            (number(attrs.get("x2"), 0.0) or 0.0, number(attrs.get("y2"), 0.0) or 0.0),
        ]
    if kind in ("polyline", "polygon"):
        nums = [float(n) for n in _NUMBER.findall(attrs.get("points", ""))]
        return list(zip(nums[0::2], nums[1::2], strict=False))
    if kind == "path":
        return _path_points(attrs.get("d", ""))
    if kind == "image":
        x, y = number(attrs.get("x"), 0.0) or 0.0, number(attrs.get("y"), 0.0) or 0.0
        w, h = number(attrs.get("width"), 0.0) or 0.0, number(attrs.get("height"), 0.0) or 0.0
        return [(x, y), (x + w, y + h)]
    return []


def straight_ends(node: Node, kind: str) -> tuple[tuple[float, float], tuple[float, float]] | None:
    """The ends of a shape that is one straight segment (a line, or a path of two points)."""
    if kind == "line":
        points = shape_points(node, kind)
        return (points[0], points[1])
    if kind == "polyline":
        points = shape_points(node, kind)
        return (points[0], points[1]) if len(points) == 2 else None
    if kind == "path":
        data = node.attrs.get("d", "")
        if re.search(r"[CcSsQqTtAaZz]", data):
            return None
        points = _path_points(data)
        return (points[0], points[1]) if len(points) == 2 else None
    return None


@dataclass
class _Frame:
    node: Node
    matrix: Matrix  # the matrix of the parent: the node adds its own ``transform``
    opacity: float
    chain: tuple[str, ...]  # the ids on the way from the root, for the ``<use>`` cycle check


def _opacity(raw: str | None) -> float:
    """An ``opacity`` value as 0 to 1 (a missing or bad value is 1)."""
    if raw is None:
        return 1.0
    text = raw.strip()
    try:
        value = float(text[:-1]) / 100 if text.endswith("%") else float(text)
    except ValueError:
        return 1.0
    return max(0.0, min(1.0, value))


def _offset(node: Node) -> Matrix:
    """The shift that ``x`` and ``y`` of a ``<use>`` or a nested ``<svg>`` make."""
    return translation(
        number(node.attrs.get("x"), 0.0) or 0.0, number(node.attrs.get("y"), 0.0) or 0.0
    )


def _painted(styles: Styles, node: Node) -> bool:
    """True when the fill or the stroke of ``node`` is not ``none``."""
    fill = (styles.inherited(node, "fill", "black") or "").lower()
    stroke = (styles.inherited(node, "stroke", "none") or "").lower()
    return fill not in ("none", "transparent") or stroke not in ("none", "transparent")


def _viewbox(root: Node) -> tuple[float, float, float, float] | None:
    raw = root.attrs.get("viewbox")
    if raw:
        nums = [float(n) for n in _NUMBER.findall(raw)]
        if len(nums) == 4 and nums[2] > 0 and nums[3] > 0:
            return nums[0], nums[1], nums[2], nums[3]
    width, height = length(root.attrs.get("width")), length(root.attrs.get("height"))
    if width and height and width > 0 and height > 0:
        return 0.0, 0.0, width, height
    return None


def _text_run(
    node: Node,
    matrix: Matrix,
    styles: Styles,
    viewbox: tuple[float, float, float, float] | None,
    order: int,
) -> TextRun | None:
    parts: list[tuple[str, Node]] = []

    def collect(element: Node, depth: int) -> None:
        if element.text:
            parts.append((element.text, element))
        for child in element.children:
            shown = styles.declared(child).get("display", "").lower() != "none"
            if child.name not in _SKIP_IN_TEXT and depth < 30 and shown:
                collect(child, depth + 1)
            if child.tail:
                parts.append((child.tail, element))

    collect(node, 0)
    letters: list[tuple[str, Color | None]] = []
    raw: list[str] = []
    colors: dict[Node, Color | None] = {}
    for chunk, owner in parts:
        for char in chunk:
            raw.append(" " if char.isspace() else char)
            if not char.isspace():
                if owner not in colors:
                    colors[owner] = parse_color(styles.inherited(owner, "fill", "black"))
                letters.append((char, colors[owner]))
    text = re.sub(r" +", " ", "".join(raw)).strip()
    if not text:
        return None

    x = number(node.attrs.get("x"))
    y = number(node.attrs.get("y"))
    if x is None or y is None:
        for child in node.children:
            if child.name == "tspan":
                x = number(child.attrs.get("x")) if x is None else x
                y = number(child.attrs.get("y")) if y is None else y
                break
    x = 0.0 if x is None else x
    y = 0.0 if y is None else y
    size = length(styles.inherited(node, "font-size")) or 16.0
    anchor = (styles.inherited(node, "text-anchor", "start") or "start").lower()
    width = size * sum(1.0 if unicodedata.east_asian_width(c) in "WF" else 0.55 for c in text)
    cx = x + (width / 2 if anchor == "start" else -width / 2 if anchor == "end" else 0.0)
    cy = y - 0.3 * size
    px, py = apply(matrix, cx, cy)
    u = v = None
    if viewbox is not None:
        u = (px - viewbox[0]) / viewbox[2]
        v = (py - viewbox[1]) / viewbox[3]
        margin = OFF_CANVAS_MARGIN
        if not (-margin <= u <= 1 + margin and -margin <= v <= 1 + margin):
            return None  # outside the picture: nobody sees it
        scale = math.sqrt(abs(matrix[0] * matrix[3] - matrix[1] * matrix[2]))
        if size * scale < MIN_TEXT_SIZE * max(viewbox[2], viewbox[3]):
            return None  # too small to read
    return TextRun(text, squash(text), letters, px, py, u, v, size, node, order)


def _scan_references(root: Node, ids: set[str]) -> tuple[list[str], list[str], list[str]]:
    dangling: list[str] = []
    external: list[str] = []
    active: list[str] = []
    for node in iter_nodes(root):
        name = node.name
        if name in _ACTIVE_TAGS:
            active.append(f"<{name}>")
        values = list(node.attrs.items())
        if name == "style":
            values.append(("style", node.text + "".join(c.tail for c in node.children)))
        for key, value in values:
            if key.startswith("on") and key[2:3].isalpha():
                active.append(f"{key}=")
            if key == "href":
                target = value.strip()
                if target.startswith("#"):
                    if target[1:] not in ids:
                        dangling.append(target)
                elif name in _RESOURCE_TAGS and not target.lower().startswith("data:"):
                    external.append(target[:60])
            for url in _URL.findall(value):
                url = url.strip()
                if url.startswith("#"):
                    if url[1:] not in ids:
                        dangling.append(url)
                elif url and not url.lower().startswith("data:"):
                    external.append(url[:60])
        if name == "style" and re.search(r"@import", node.text, re.IGNORECASE):
            external.append("@import")
    return sorted(set(dangling)), sorted(set(external)), sorted(set(active))


def read_svg(source: str) -> Doc | None:
    """Read ``source`` into the facts that the rubric needs. ``None`` when it has no root."""
    root, cut = parse_lenient(source)
    if root is None or root.name != "svg":
        return None
    styles = Styles(root)
    ids: dict[str, Node] = {}
    elements = 0
    for node in iter_nodes(root):
        elements += 1
        ident = node.attrs.get("id")
        if ident and ident not in ids:
            ids[ident] = node
    viewbox = _viewbox(root)
    runs: list[TextRun] = []
    shapes: list[Shape] = []
    cycles: list[str] = []
    palette: set[str] = set()
    budget = 0
    order = 0

    stack = [_Frame(root, IDENTITY, 1.0, ())]
    while stack:
        frame = stack.pop()
        budget += 1
        if budget > MAX_INSTANCES:
            cut = True
            break
        node = frame.node
        name = node.name
        props = styles.declared(node)
        if name in _NOT_DRAWN or props.get("display", "").lower() == "none":
            continue
        opacity = frame.opacity * _opacity(props.get("opacity"))
        if opacity <= 0.01:
            continue
        matrix = multiply(frame.matrix, parse_transform(props.get("transform")))
        ident = node.attrs.get("id")
        chain = (*frame.chain, ident) if ident else frame.chain

        if name == "use":
            href = node.attrs.get("href", "")
            target = ids.get(href[1:]) if href.startswith("#") else None
            if target is None:
                continue
            if href[1:] in chain:
                cycles.append(href[1:])
                continue
            moved = multiply(matrix, _offset(node))
            if target.name == "symbol":
                for child in reversed(target.children):
                    stack.append(_Frame(child, moved, opacity, (*chain, href[1:])))
            else:
                stack.append(_Frame(target, moved, opacity, chain))
            continue
        if name in _SHAPES or name == "text":
            visibility = (styles.inherited(node, "visibility", "visible") or "").lower()
            if visibility in ("hidden", "collapse") or not _painted(styles, node):
                continue
            order += 1
            if name == "text":
                run = _text_run(node, matrix, styles, viewbox, order)
                if run is not None:
                    runs.append(run)
                continue
            fill_raw = styles.inherited(node, "fill", "black") or "black"
            stroke_raw = styles.inherited(node, "stroke", "none") or "none"
            filled = fill_raw.lower() not in ("none", "transparent") and name != "line"
            stroked = stroke_raw.lower() not in ("none", "transparent")
            fill = parse_color(fill_raw) if filled else None
            stroke = parse_color(stroke_raw) if stroked else None
            palette.update(hex_color(color) for color in (fill, stroke) if color is not None)
            shapes.append(Shape(name, node, matrix, fill, stroke, filled, stroked, order))
            continue
        if name == "svg" and node is not root:
            matrix = multiply(matrix, _offset(node))
        for child in reversed(node.children):
            stack.append(_Frame(child, matrix, opacity, chain))

    dangling, external, active = _scan_references(root, set(ids))
    return Doc(
        root=root,
        viewbox=viewbox,
        runs=runs,
        shapes=shapes,
        palette=palette,
        elements=elements,
        dangling=dangling,
        external=external,
        active=active,
        cycles=sorted(set(cycles)),
        cut=cut,
    )
