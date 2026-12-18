"""Properties of usage accumulation: Invariant 6, "per-field max, not sum" (Hypothesis).

A stream reports usage in one of three shapes (one final report, complementary splits, or
cumulative snapshots); ``test_usage.py`` has one example of each. These tests state what holds
for any list of chunks: the order of the chunks does not matter, a repeated chunk changes
nothing, and the total is never less than input plus output.
"""

from __future__ import annotations

from typing import Any

from hypothesis import given
from hypothesis import strategies as st

from pi_agent_core.adapters.langchain_stream import _merge_usage_meta, _usage_from_meta

_COUNT = st.integers(min_value=0, max_value=10_000)
_CHUNK = st.fixed_dictionaries(
    {},
    optional={
        "input_tokens": _COUNT,
        "output_tokens": _COUNT,
        "total_tokens": _COUNT,
        "input_token_details": st.fixed_dictionaries(
            {}, optional={"cache_read": _COUNT, "cache_creation": _COUNT}
        ),
        "output_token_details": st.fixed_dictionaries({}, optional={"reasoning": _COUNT}),
    },
)
_CHUNKS = st.lists(_CHUNK, max_size=8)


def _accumulate(chunks: list[dict[str, Any]]) -> dict[str, Any]:
    acc: dict[str, Any] = {}
    for chunk in chunks:
        _merge_usage_meta(acc, chunk)
    return acc


@given(chunks=_CHUNKS, data=st.data())
def test_the_order_of_the_chunks_does_not_change_the_usage(
    chunks: list[dict[str, Any]], data: st.DataObject
) -> None:
    shuffled = data.draw(st.permutations(chunks))

    assert _usage_from_meta(_accumulate(shuffled)) == _usage_from_meta(_accumulate(chunks))


@given(chunks=_CHUNKS)
def test_a_chunk_that_comes_twice_does_not_change_the_usage(
    chunks: list[dict[str, Any]],
) -> None:
    doubled = [chunk for chunk in chunks for _ in range(2)]

    assert _accumulate(doubled) == _accumulate(chunks)


@given(steps=st.lists(st.tuples(_COUNT, _COUNT), min_size=1, max_size=8))
def test_cumulative_snapshots_give_the_last_snapshot_and_not_the_sum(
    steps: list[tuple[int, int]],
) -> None:
    # SiliconFlow/vLLM-style gateways send the running total on every chunk.
    snapshots: list[dict[str, Any]] = []
    input_tokens = output_tokens = 0
    for add_input, add_output in steps:
        input_tokens += add_input
        output_tokens += add_output
        snapshots.append({"input_tokens": input_tokens, "output_tokens": output_tokens})

    usage = _usage_from_meta(_accumulate(snapshots))

    assert (usage.input, usage.output) == (input_tokens, output_tokens)
    assert usage.totalTokens == input_tokens + output_tokens


@given(chunks=_CHUNKS)
def test_the_total_is_at_least_input_plus_output_and_every_reported_total(
    chunks: list[dict[str, Any]],
) -> None:
    usage = _usage_from_meta(_accumulate(chunks))

    assert usage.totalTokens >= usage.input + usage.output
    assert usage.totalTokens >= max((c.get("total_tokens", 0) for c in chunks), default=0)
    for field, key in (("input", "input_tokens"), ("output", "output_tokens")):
        assert getattr(usage, field) == max((c.get(key, 0) for c in chunks), default=0)
