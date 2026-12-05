"""Tests for ``pi_computer_use.context``."""

from __future__ import annotations

from pi_agent_core.messages import AssistantMessage, ToolResultMessage, UserMessage
from pi_computer_use.context import EVICTED_SCREENSHOT_TEXT, prune_computer_use_screenshots


def _shot(call_id: str, data: str, tool_name: str = "cua_get_window_state") -> ToolResultMessage:
    return ToolResultMessage(
        toolCallId=call_id,
        toolName=tool_name,
        content=[
            {"type": "text", "text": f"state {call_id}"},
            {"type": "image", "data": data, "mimeType": "image/png"},
        ],
        timestamp=1,
    )


def test_prune_keeps_newest_n_and_preserves_user_and_read_images():
    user_img = UserMessage(
        content=[
            {"type": "text", "text": "look at this"},
            {"type": "image", "data": "USER_IMG", "mimeType": "image/png"},
        ],
        timestamp=1,
    )
    read_img = ToolResultMessage(
        toolCallId="call_read",
        toolName="read",
        content=[
            {"type": "text", "text": "Read image file [image/png]"},
            {"type": "image", "data": "READ_IMG", "mimeType": "image/png"},
        ],
        timestamp=2,
    )
    s1 = _shot("c1", "SHOT1")
    s2 = _shot("c2", "SHOT2", tool_name="cua_get_desktop_state")
    s3 = _shot("c3", "SHOT3")
    assistant = AssistantMessage(content=[{"type": "text", "text": "done"}], timestamp=6)

    original = [user_img, s1, read_img, s2, s3, assistant]
    pruned, evicted = prune_computer_use_screenshots(original, max_screenshots=2)

    assert evicted == 1
    # Input messages were not mutated
    assert s1.content[1]["type"] == "image"
    # User image, read image, and newest 2 cua_* screenshots stay intact
    assert pruned[0].content[1]["data"] == "USER_IMG"
    assert pruned[2].content[1]["data"] == "READ_IMG"
    assert pruned[1].content[0]["text"] == "state c1"
    assert pruned[1].content[1] == {"type": "text", "text": EVICTED_SCREENSHOT_TEXT}
    assert pruned[3].content[1]["data"] == "SHOT2"
    assert pruned[4].content[1]["data"] == "SHOT3"


def test_prune_max_zero_evicts_all_and_handles_multi_image_message():
    multi = ToolResultMessage(
        toolCallId="cm",
        toolName="cua_run_steps",
        content=[
            {"type": "image", "data": "A", "mimeType": "image/png"},
            {"type": "text", "text": "middle"},
            {"type": "image", "data": "B", "mimeType": "image/jpeg"},
        ],
        timestamp=1,
    )
    pruned, evicted = prune_computer_use_screenshots([multi], max_screenshots=0)
    assert evicted == 2
    assert pruned[0].content == [
        {"type": "text", "text": EVICTED_SCREENSHOT_TEXT},
        {"type": "text", "text": "middle"},
        {"type": "text", "text": EVICTED_SCREENSHOT_TEXT},
    ]
    # Unchanged original
    assert multi.content[0]["type"] == "image"

    # Under budget -> untouched list, 0 evicted
    same, count = prune_computer_use_screenshots([multi], max_screenshots=2)
    assert count == 0
    assert same[0] is multi
