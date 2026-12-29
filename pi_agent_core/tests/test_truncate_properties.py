"""Properties of ``truncate_head`` and ``truncate_tail`` (Hypothesis).

The example tests in ``test_coding_tools_*`` check chosen inputs. These tests state what must be
true for every input, and Hypothesis makes the inputs: many short lines, one long line, multi-byte
characters, a trailing newline, limits of 0 and 1. A failure shrinks to the smallest input.

Each test pairs properties: a limit alone ("the output is small") is also true of an empty
output, so the tests also say which part of the input the output is.
"""

from __future__ import annotations

from hypothesis import assume, example, given
from hypothesis import strategies as st

from pi_agent_core.coding_tools.truncate import truncate_head, truncate_tail

# Text with many line ends and some multi-byte characters (2, 3 and 4 bytes in UTF-8).
_LINE_TEXT = st.text(alphabet=st.sampled_from("ab \t\né€😀"), max_size=200)
_MAX_LINES = st.integers(min_value=1, max_value=12)
_MAX_BYTES = st.integers(min_value=1, max_value=120)


def _byte_len(text: str) -> int:
    return len(text.encode("utf-8"))


@given(content=_LINE_TEXT, max_lines=_MAX_LINES, max_bytes=_MAX_BYTES)
def test_head_output_obeys_both_limits_and_is_a_prefix_of_whole_lines(
    content: str, max_lines: int, max_bytes: int
) -> None:
    result = truncate_head(content, max_lines=max_lines, max_bytes=max_bytes)

    if not result.truncated:
        assert result.content == content
        return
    assert result.output_lines <= max_lines
    assert _byte_len(result.content) <= max_bytes
    assert result.output_bytes == _byte_len(result.content)
    assert not result.last_line_partial
    # Whole lines only: the output is the first N lines of the input, joined again. An empty
    # output can be one empty line, so ``output_lines`` (not the text) says if a line is there.
    kept = result.content.split("\n") if result.output_lines else []
    assert kept == content.split("\n")[: len(kept)]
    assert len(kept) == result.output_lines


@given(content=_LINE_TEXT, max_lines=_MAX_LINES, max_bytes=_MAX_BYTES)
def test_tail_output_obeys_both_limits_and_is_a_suffix_of_the_input(
    content: str, max_lines: int, max_bytes: int
) -> None:
    result = truncate_tail(content, max_lines=max_lines, max_bytes=max_bytes)

    if not result.truncated:
        assert result.content == content
        return
    assert result.output_lines <= max_lines
    assert _byte_len(result.content) <= max_bytes
    assert result.output_bytes == _byte_len(result.content)
    # A trailing newline does not count as a line, so compare without it.
    assert content.removesuffix("\n").endswith(result.content)
    if not result.last_line_partial:
        kept = result.content.split("\n") if result.output_lines else []
        assert len(kept) == result.output_lines
        lines = content.removesuffix("\n").split("\n")
        assert kept == lines[len(lines) - len(kept) :]


@given(content=_LINE_TEXT)
def test_content_within_the_limits_comes_back_unchanged(content: str) -> None:
    lines = len(content.removesuffix("\n").split("\n")) if content else 0
    size = _byte_len(content)
    limits = {"max_lines": max(lines, 1), "max_bytes": max(size, 1)}

    for truncate in (truncate_head, truncate_tail):
        result = truncate(content, **limits)
        assert not result.truncated, truncate.__name__
        assert result.content == content
        assert (result.total_lines, result.total_bytes) == (lines, size)


@given(content=_LINE_TEXT, max_lines=_MAX_LINES, max_bytes=_MAX_BYTES)
def test_the_totals_describe_the_input_and_not_the_output(
    content: str, max_lines: int, max_bytes: int
) -> None:
    lines = len(content.removesuffix("\n").split("\n")) if content else 0
    for truncate in (truncate_head, truncate_tail):
        result = truncate(content, max_lines=max_lines, max_bytes=max_bytes)
        assert result.total_bytes == _byte_len(content), truncate.__name__
        assert result.total_lines == lines, truncate.__name__
        assert result.truncated == (lines > max_lines or _byte_len(content) > max_bytes)


@given(content=_LINE_TEXT, max_lines=_MAX_LINES, max_bytes=_MAX_BYTES)
@example(content="hello\nworld\n", max_lines=2, max_bytes=11)
@example(content="a\n", max_lines=10, max_bytes=1)
def test_truncated_by_names_a_limit_that_the_input_is_over(
    content: str, max_lines: int, max_bytes: int
) -> None:
    # In the examples only the last newline is over the byte limit, and no line is dropped. pi's
    # older truncateHead says "lines" there; its newer copy (``packages/durable``) says "bytes".
    for truncate in (truncate_head, truncate_tail):
        result = truncate(content, max_lines=max_lines, max_bytes=max_bytes)
        over = {
            "lines": result.total_lines > max_lines,
            "bytes": result.total_bytes > max_bytes,
            None: not result.truncated,
        }
        assert over[result.truncated_by], (truncate.__name__, result.truncated_by, over)


@given(
    lines=st.lists(
        st.text(alphabet=st.sampled_from("ab é😀"), max_size=12), min_size=2, max_size=8
    ),
    data=st.data(),
)
def test_head_keeps_every_line_that_fits_exactly_at_the_byte_limit(
    lines: list[str], data: st.DataObject
) -> None:
    # Random limits seldom fall on a line end, so an off-by-one passes them. Here the limit is
    # the size of the first k lines: exactly those k lines fit, and one byte less keeps k - 1.
    assume(lines[-1] != "")
    content = "\n".join(lines)
    k = data.draw(st.integers(min_value=1, max_value=len(lines) - 1))
    limit = _byte_len("\n".join(lines[:k]))
    if limit == 0:
        return

    at_limit = truncate_head(content, max_lines=len(lines), max_bytes=limit)
    assert at_limit.content == "\n".join(lines[:k])
    assert (at_limit.output_lines, at_limit.truncated_by) == (k, "bytes")

    below = truncate_head(content, max_lines=len(lines), max_bytes=limit - 1)
    assert below.first_line_exceeds_limit == (_byte_len(lines[0]) > limit - 1)
    if not below.first_line_exceeds_limit:
        assert below.output_lines < k
        assert below.content == "\n".join(lines[: below.output_lines])
