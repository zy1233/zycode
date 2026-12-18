"""Properties of the ``edit`` tool's text functions (Hypothesis).

``apply_edits_to_normalized_content`` is compared with a simple reference: when ``old_text``
occurs once, the result is the text before it, then ``new_text``, then the text after it. The
other tests are round trips (line endings, BOM) and idempotence (fuzzy normalization).
"""

from __future__ import annotations

from hypothesis import assume, given
from hypothesis import strategies as st

from pi_agent_core.coding_tools.edit import (
    apply_edits_to_normalized_content,
    detect_line_ending,
    normalize_for_fuzzy_match,
    normalize_to_lf,
    restore_line_endings,
    strip_bom,
)

# The text around an edit. It holds no marker character, so a marker occurs only once.
_PLAIN = st.text(alphabet=st.sampled_from("ab \t\n"), max_size=40)
# What an edit replaces: a marker that the plain text cannot contain.
_MARKER_A = st.text(alphabet="xy", max_size=6).map(lambda s: f"@{s}@")
_MARKER_B = st.text(alphabet="xy", max_size=6).map(lambda s: f"#{s}#")
_NEW_TEXT = st.text(alphabet=st.sampled_from("abz\n"), max_size=20)
# Any text, with the characters that fuzzy matching changes.
_FUZZY_TEXT = st.text(
    alphabet=st.sampled_from("ab \t\n\u00a0\u2018\u2019\u201c\u201d\u2013\u2014\u3000\ufb01é"),
    max_size=60,
)


@given(before=_PLAIN, old=_MARKER_A, new=_NEW_TEXT, after=_PLAIN)
def test_one_edit_replaces_exactly_the_one_occurrence(
    before: str, old: str, new: str, after: str
) -> None:
    content = before + old + after

    base, result = apply_edits_to_normalized_content(content, [(old, new)], "f.txt")

    assert base == content
    assert result == before + new + after


@given(
    parts=st.tuples(_PLAIN, _PLAIN, _PLAIN),
    old_a=_MARKER_A,
    old_b=_MARKER_B,
    new_a=_NEW_TEXT,
    new_b=_NEW_TEXT,
)
def test_disjoint_edits_give_the_same_result_in_any_order(
    parts: tuple[str, str, str], old_a: str, old_b: str, new_a: str, new_b: str
) -> None:
    # Each edit is matched against the original text, so the order of the list does not matter.
    content = parts[0] + old_a + parts[1] + old_b + parts[2]
    expected = parts[0] + new_a + parts[1] + new_b + parts[2]

    _, forward = apply_edits_to_normalized_content(
        content, [(old_a, new_a), (old_b, new_b)], "f.txt"
    )
    _, backward = apply_edits_to_normalized_content(
        content, [(old_b, new_b), (old_a, new_a)], "f.txt"
    )

    assert forward == backward == expected


@given(text=st.text(alphabet=st.sampled_from("ab\n"), max_size=40))
def test_crlf_text_comes_back_unchanged_after_the_lf_round_trip(text: str) -> None:
    crlf = restore_line_endings(text, "\r\n")

    assert normalize_to_lf(crlf) == text
    assert restore_line_endings(normalize_to_lf(crlf), detect_line_ending(crlf)) == crlf
    if "\n" in text:
        assert detect_line_ending(crlf) == "\r\n"
    assert detect_line_ending(text) == "\n"


@given(text=st.text(max_size=20), has_bom=st.booleans())
def test_the_bom_comes_back_unchanged(text: str, has_bom: bool) -> None:
    assume(not text.startswith("\ufeff"))
    original = ("\ufeff" if has_bom else "") + text

    bom, rest = strip_bom(original)

    assert bom + rest == original
    assert rest == text
    assert not rest.startswith("\ufeff")


@given(text=_FUZZY_TEXT)
def test_fuzzy_normalization_is_idempotent(text: str) -> None:
    # The edit tool searches in normalized text. Normalizing it a second time must not move
    # the match, so one pass must already give the final form.
    once = normalize_for_fuzzy_match(text)

    assert normalize_for_fuzzy_match(once) == once
    assert all(line == line.rstrip() for line in once.split("\n"))
