"""The approval of an ``edit`` is a diff of its replacements, made from the request alone.

No agent and no network. A diff may cut context, but it may never hide a line that changes, and
it may never hide a line without a count (the rules are in ``render/diff.py``).
"""

from __future__ import annotations

import random
import re
from types import SimpleNamespace

import pytest

from pi_chat_gateway.render import diff
from pi_chat_gateway.render.cards import approval_cards, request_text
from pi_chat_gateway.render.diff import diff_lines, read_edits
from pi_chat_gateway.render.text import REDACTED, Redactor
from pi_chat_gateway.texts import Texts

_HIDDEN = re.compile(r"^@@ (\d+) unchanged lines @@$")


def _edit(*replacements: tuple[str, str], **more: object) -> SimpleNamespace:
    """A permission request of the ``edit`` tool, as the gateway gets it from the agent."""
    return SimpleNamespace(
        title="edit",
        raw_input={
            "path": "src/greet.py",
            "edits": [{"oldText": old, "newText": new} for old, new in replacements],
            **more,
        },
    )


def _numbered(count: int, word: str = "line") -> str:
    return "".join(f"{word} {i}\n" for i in range(1, count + 1))


# -- what the approver reads ----------------------------------------------------------------------


def test_an_edit_is_shown_as_a_diff_with_the_counts_of_lines():
    old = "def greet(name):\n    return f'Hello, {name}'\n"
    new = (
        "def greet(name, loud=False):\n"
        "    text = f'Hello, {name}'\n"
        "    return text.upper() if loud else text\n"
    )
    assert request_text(_edit((old, new))) == (
        "**edit**\n\n"
        "path:\n```\nsrc/greet.py\n```\n\n"
        "diff (+3 -2):\n"
        "```diff\n"
        "-def greet(name):\n"
        "-    return f'Hello, {name}'\n"
        "+def greet(name, loud=False):\n"
        "+    text = f'Hello, {name}'\n"
        "+    return text.upper() if loud else text\n"
        "```"
    )


def test_an_edit_is_not_shown_as_json_any_more():
    text = request_text(_edit(("a\nb\n", "a\nc\n")))
    assert "oldText" not in text and "newText" not in text
    assert "\\n" not in text, "no escaped line breaks"


def test_each_of_many_replacements_has_its_own_block_and_counts():
    text = request_text(_edit(("a\n", "b\n"), ("c\nd\n", "c\n")))
    assert "diff, 2 edits (+1 -2):\n" in text
    assert "edit 1 of 2 (+1 -1):\n```diff\n-a\n+b\n```" in text
    assert "edit 2 of 2 (+0 -1):\n```diff\n c\n-d\n```" in text


def test_a_key_that_is_not_part_of_the_diff_is_still_shown():
    text = request_text(_edit(("a\n", "b\n"), dryRun=True))
    assert "```diff" in text
    assert '"dryRun": true' in text and '"edits"' not in text


def test_write_still_shows_its_whole_text():
    content = _numbered(200)
    call = SimpleNamespace(title="write", raw_input={"path": "a.txt", "content": content})
    text = request_text(call)
    assert "```diff" not in text
    assert "line 1\n" in text and "line 200\n" in text


def test_a_fence_in_the_text_does_not_close_the_diff_block():
    text = request_text(_edit(("a\n", "```\nrm -rf x\n```\n")))
    assert "````diff\n" in text, "the fence is longer than any run of backticks in the text"
    assert text.endswith("\n````")


# -- the lines of a diff --------------------------------------------------------------------------


def test_three_lines_of_context_stay_and_the_rest_is_counted():
    old = _numbered(14)
    new = old.replace("line 8\n", "line 8 changed\nline 8b\n")
    lines, added, removed = diff_lines(old, new)
    assert (added, removed) == (2, 1)
    assert lines == [
        "@@ 4 unchanged lines @@",
        " line 5",
        " line 6",
        " line 7",
        "-line 8",
        "+line 8 changed",
        "+line 8b",
        " line 9",
        " line 10",
        " line 11",
        "@@ 3 unchanged lines @@",
    ]


def test_a_long_block_between_two_changes_is_cut_in_the_middle():
    body = [f"keep {i}\n" for i in range(20)]
    old = "".join(["a\n", *body, "z\n"])
    new = "".join(["A\n", *body, "Z\n"])
    lines, added, removed = diff_lines(old, new)
    assert (added, removed) == (2, 2)
    assert lines == [
        "-a",
        "+A",
        " keep 0",
        " keep 1",
        " keep 2",
        "@@ 14 unchanged lines @@",
        " keep 17",
        " keep 18",
        " keep 19",
        "-z",
        "+Z",
    ]


def test_context_that_would_hide_one_line_is_shown_instead():
    # Four shared lines before the change: three stay and one would be hidden. A line that says
    # "1 unchanged line" is longer than that line, so all four stay.
    lines, _, _ = diff_lines("1\n2\n3\n4\nx\n", "1\n2\n3\n4\ny\n")
    assert lines == [" 1", " 2", " 3", " 4", "-x", "+y"]
    # Five shared lines: two are hidden, and that is counted.
    lines, _, _ = diff_lines("0\n1\n2\n3\n4\nx\n", "0\n1\n2\n3\n4\ny\n")
    assert lines == ["@@ 2 unchanged lines @@", " 2", " 3", " 4", "-x", "+y"]


def test_a_deleted_text_is_all_removed_lines():
    assert diff_lines("a\nb\n", "") == (["-a", "-b"], 0, 2)


def test_a_change_of_the_line_ending_is_a_change():
    lines, added, removed = diff_lines("a\r\nb\r\n", "a\nb\r\n")
    assert lines == ["-a", "+a", " b"]
    assert (added, removed) == (1, 1)


def test_a_missing_last_line_ending_is_a_change():
    assert diff_lines("a", "a\n") == (["-a", "+a"], 1, 1)


def test_a_character_that_is_not_visible_is_shown_as_an_escape():
    old = "keep\x1b[31mred\x1b[0m\n"
    new = "a\rb\x0bc\u2028d\x7f\ttab\n"
    lines, added, removed = diff_lines(old, new)
    assert lines == [
        "-keep\\x1b[31mred\\x1b[0m",
        "+a\\rb\\x0bc\\u2028d\\x7f\ttab",  # the tab stays a tab
    ]
    assert (added, removed) == (1, 1), "only a newline ends a line"
    assert "\x1b" not in request_text(_edit((old, new)))


def test_a_carriage_return_inside_a_line_does_not_end_the_line():
    assert diff_lines("a\rb\n", "a\rc\n") == (["-a\\rb", "+a\\rc"], 1, 1)


def test_two_texts_that_are_the_same_say_so():
    lines, added, removed = diff_lines("x\ny\n", "x\ny\n")
    assert lines == ["@@ the new text is the same as the old text @@", " x", " y"]
    assert (added, removed) == (0, 0)


def _assert_no_line_is_lost(old: str, new: str, monkeypatch: pytest.MonkeyPatch) -> None:
    old_lines, new_lines = old.splitlines(), new.splitlines()

    lines, added, removed = diff_lines(old, new)
    plus = sum(line.startswith("+") for line in lines)
    minus = sum(line.startswith("-") for line in lines)
    context = sum(line.startswith(" ") for line in lines)
    hidden = sum(int(m.group(1)) for line in lines if (m := _HIDDEN.match(line)))
    assert (plus, minus) == (added, removed)
    # Every line of both texts is a changed line, a context line or a counted hidden line.
    assert context + hidden + minus == len(old_lines)
    assert context + hidden + plus == len(new_lines)

    # With no context cut, the diff gives back both texts.
    monkeypatch.setattr(diff, "CONTEXT_LINES", 10**6)
    whole, _, _ = diff_lines(old, new)
    assert [line[1:] for line in whole if line[0] in " -"] == old_lines
    assert [line[1:] for line in whole if line[0] in " +"] == new_lines


@pytest.mark.parametrize("seed", range(40))
def test_no_line_is_lost_between_the_diff_and_the_two_texts(seed: int, monkeypatch):
    rng = random.Random(seed)
    words = ["", "{", "}", "x = 1", "y = 2", "return x", "pass", "# note"]

    def text() -> str:
        return "".join(rng.choice(words) + "\n" for _ in range(rng.randint(0, 40)))

    _assert_no_line_is_lost(text(), text(), monkeypatch)


@pytest.mark.parametrize("seed", range(10))
def test_no_line_is_lost_in_a_long_text_of_few_different_lines(seed: int, monkeypatch):
    # 250 lines: the matcher treats lines that come up often as noise (its ``autojunk``).
    rng = random.Random(seed)
    words = ["", "}", "pass"]
    old = "".join(rng.choice(words) + "\n" for _ in range(150))
    new = "".join(rng.choice(words) + "\n" for _ in range(250))
    _assert_no_line_is_lost(old, new, monkeypatch)


def test_a_text_that_is_the_start_of_the_other_text_does_not_count_a_line_twice():
    # The shared start and the shared end must not overlap: the one line ``a`` is both of them.
    assert diff_lines("a\n", "a\na\n") == ([" a", "+a"], 1, 0)
    assert diff_lines("a\na\n", "a\n") == ([" a", "-a"], 0, 1)
    assert diff_lines("a\n", "a\na\na\n") == ([" a", "+a", "+a"], 2, 0)


@pytest.mark.parametrize("seed", range(20))
def test_no_line_is_lost_when_one_text_is_the_start_or_the_end_of_the_other(seed: int, monkeypatch):
    rng = random.Random(seed)

    def lines(count: int) -> str:
        return "".join(rng.choice(["a", "b"]) + "\n" for _ in range(count))

    base, extra = lines(rng.randint(1, 8)), lines(rng.randint(1, 4))
    for old, new in [
        (base, base + extra),
        (base + extra, base),
        (base, extra + base),
        (extra + base, base),
    ]:
        _assert_no_line_is_lost(old, new, monkeypatch)


def test_a_change_in_the_middle_of_a_long_text_is_found_at_once():
    old = _numbered(500)
    new = old.replace("line 250\n", "line 250 changed\n")
    lines, added, removed = diff_lines(old, new)
    assert (added, removed) == (1, 1)
    assert lines == [
        "@@ 246 unchanged lines @@",
        " line 247",
        " line 248",
        " line 249",
        "-line 250",
        "+line 250 changed",
        " line 251",
        " line 252",
        " line 253",
        "@@ 247 unchanged lines @@",
    ]


def test_a_big_edit_is_shown_in_full():
    old, new = _numbered(3000, "old"), _numbered(3000, "new")
    lines, added, removed = diff_lines(old, new)
    assert (added, removed) == (3000, 3000)
    assert lines[:2] == ["-old 1", "-old 2"] and lines[2999] == "-old 3000"
    assert lines[3000] == "+new 1" and lines[-1] == "+new 3000"
    _, extra = approval_cards(
        t=Texts("en"),
        request_md=request_text(_edit((old, new))),
        redact=None,
        buttons=[],
        max_bytes=8000,
    )
    joined = "\n".join(block for card in extra for block in card.blocks)
    assert "-old 1\n" in joined and "+new 3000\n" in joined, "a diff that is long goes on in cards"


def _around_the_line_same(side: int, word: str) -> str:
    """*side* lines. The line in the middle is ``same``; the other lines are not shared."""
    lines = [f"{word} {i}\n" for i in range(side)]
    lines[side // 2] = "same\n"
    return "".join(lines)


def test_the_matcher_runs_on_a_small_change_and_not_on_a_big_one(monkeypatch):
    # The matcher is slow on a big change, and the gateway runs it on its event loop.
    lines, added, removed = diff_lines(
        _around_the_line_same(50, "old"), _around_the_line_same(50, "new")
    )
    assert (added, removed) == (49, 49)
    assert " same" in lines, "the matcher found the line that both sides share"

    def refuse(*args: object, **kwargs: object) -> None:
        raise AssertionError("the matcher ran on a big change")

    monkeypatch.setattr(diff.difflib, "SequenceMatcher", refuse)
    lines, added, removed = diff_lines(
        _around_the_line_same(2000, "old"), _around_the_line_same(2000, "new")
    )
    # A longer diff, and no line is missing: the shared line is one removed and one added line.
    assert (added, removed) == (2000, 2000)
    assert "-same" in lines and "+same" in lines


# -- what is not a diff ---------------------------------------------------------------------------

_OTHER_SHAPES = [
    "not a list",
    [],
    ["a string"],
    [{"oldText": "a", "newText": "b", "flag": True}],  # a key that a diff would hide
    [{"oldText": 1, "newText": "b"}],
    [{"oldText": "a"}],
    [{"oldText": "", "newText": "b"}],
]


@pytest.mark.parametrize("edits", _OTHER_SHAPES)
def test_a_request_of_another_shape_is_shown_as_it_is(edits):
    assert read_edits({"edits": edits}) is None
    call = SimpleNamespace(title="edit", raw_input={"path": "f.txt", "edits": edits})
    text = request_text(call)
    assert "```diff" not in text
    assert '"edits"' in text, "the input follows as JSON, as before"


def test_read_edits_takes_the_shape_of_the_edit_tool():
    raw = {
        "path": "f",
        "edits": [{"oldText": "a", "newText": ""}, {"oldText": "b", "newText": "c"}],
    }
    assert read_edits(raw) == [("a", ""), ("b", "c")]


# -- safety ---------------------------------------------------------------------------------------


def test_a_secret_in_an_edit_is_hidden_in_the_diff():
    secret = "APP-SECRET-0123456789"
    request = request_text(_edit(("token = ''\n", f"token = '{secret}'\n")))
    card, extra = approval_cards(
        t=Texts("en"), request_md=request, redact=Redactor([secret]), buttons=[]
    )
    shown = "\n".join([*card.blocks, *(block for c in extra for block in c.blocks)])
    assert secret not in shown and REDACTED in shown
