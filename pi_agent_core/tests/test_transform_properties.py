"""Properties of ``normalize_tool_call_ids`` (Hypothesis).

A history can switch provider, so the ids of its tool calls are rewritten for the target
provider. For any history: each rewritten id has the target's prefix, a tool result still
points to its call, a second pass changes nothing, and the same history gives the same ids
in each request (the provider's prompt cache needs the same request prefix).
"""

from __future__ import annotations

from hypothesis import given
from hypothesis import strategies as st

from pi_agent_core.messages import AssistantMessage, Message, ToolResultMessage
from pi_agent_core.transform import normalize_tool_call_ids
from pi_agent_core.types import Model

_TARGETS = {
    "anthropic": Model(provider="anthropic", model_id="m"),
    "openai": Model(provider="openai", model_id="m"),
}
_PREFIX = {"anthropic": "toolu_", "openai": "call_"}
_SUFFIX = st.text(alphabet="abc01", min_size=1, max_size=6)


def _history(ids: list[str]) -> list[Message]:
    """One assistant message per id, each followed by the result of its call."""
    messages: list[Message] = []
    for tool_id in ids:
        messages.append(
            AssistantMessage(
                content=[{"type": "toolCall", "id": tool_id, "name": "read", "arguments": {}}],
                timestamp=0,
            )
        )
        messages.append(
            ToolResultMessage(toolCallId=tool_id, toolName="read", content=[], timestamp=0)
        )
    return messages


def _ids(messages: list[Message]) -> list[tuple[str, str]]:
    """``(call id, result id)`` for each pair that ``_history`` built."""
    pairs: list[tuple[str, str]] = []
    for call, result in zip(messages[::2], messages[1::2], strict=True):
        assert isinstance(call, AssistantMessage)
        assert isinstance(result, ToolResultMessage)
        pairs.append((call.content[0]["id"], result.toolCallId))  # type: ignore[typeddict-item]
    return pairs


# The ids of one source provider: all OpenAI-style, all Anthropic-style, or all bare.
# Known limit, not covered here: a history that holds both ``call_a`` and ``toolu_a`` gives
# ``toolu_a`` for both. Real ids are long and random, so the two do not meet in practice;
# check the TypeScript reference before changing it.
_ONE_SOURCE_IDS = st.sampled_from(["call_", "toolu_", ""]).flatmap(
    lambda prefix: st.lists(_SUFFIX.map(lambda s: prefix + s), unique=True, max_size=6)
)


@given(ids=_ONE_SOURCE_IDS, target=st.sampled_from(sorted(_TARGETS)))
def test_each_result_points_to_its_call_and_each_id_has_the_target_prefix(
    ids: list[str], target: str
) -> None:
    out = normalize_tool_call_ids(_history(ids), _TARGETS[target])

    pairs = _ids(out)
    for call_id, result_id in pairs:
        assert call_id == result_id
        assert call_id.startswith(_PREFIX[target])
    # Different calls keep different ids.
    assert len({call_id for call_id, _ in pairs}) == len(ids)


@given(ids=_ONE_SOURCE_IDS, target=st.sampled_from(sorted(_TARGETS)))
def test_a_second_pass_changes_nothing_and_each_pass_gives_the_same_ids(
    ids: list[str], target: str
) -> None:
    model = _TARGETS[target]
    once = normalize_tool_call_ids(_history(ids), model)

    assert normalize_tool_call_ids(once, model) == once
    assert normalize_tool_call_ids(_history(ids), model) == once


@given(
    suffixes=st.lists(_SUFFIX, unique=True, max_size=6),
    target=st.sampled_from(["anthropic", "openai"]),
)
def test_ids_that_already_have_the_target_prefix_are_not_changed(
    suffixes: list[str], target: str
) -> None:
    ids = [_PREFIX[target] + s for s in suffixes]

    out = normalize_tool_call_ids(_history(ids), _TARGETS[target])

    assert [call_id for call_id, _ in _ids(out)] == ids
