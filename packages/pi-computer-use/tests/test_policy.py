"""Tests for ``pi_computer_use.policy``."""

from __future__ import annotations

import pytest

from pi_computer_use.policy import (
    CURATED_CORE_TOOLS,
    NAME_LIMIT,
    annotations_for_tool,
    execution_mode_for_tool,
    prompt_guidelines_for_tool,
    prompt_snippet_for_tool,
    public_name,
)


@pytest.mark.parametrize(
    "raw_tool",
    [
        "list_apps",
        "list_windows",
        "get_window_state",
        "get_desktop_state",
        "get_screen_size",
        "get_cursor_position",
        "verify_state",
        "zoom",
        "parse_visual_regions",
        "get_browser_state",
        "get_guide",
        "health_report",
        "check_permissions",
    ],
)
def test_read_only_tools_annotations_and_parallel_execution(raw_tool: str):
    ann = annotations_for_tool(raw_tool)
    assert ann == {"readOnlyHint": True, "destructiveHint": False, "openWorldHint": False}
    assert execution_mode_for_tool(raw_tool) is None


@pytest.mark.parametrize(
    "raw_tool",
    [
        "start_session",
        "end_session",
        "set_agent_cursor_enabled",
        "set_agent_cursor_motion",
        "set_agent_cursor_theme",
        "set_agent_cursor_badge",
    ],
)
def test_bookkeeping_tools_annotations_and_sequential_execution(raw_tool: str):
    ann = annotations_for_tool(raw_tool)
    assert ann == {"readOnlyHint": False, "destructiveHint": False, "openWorldHint": False}
    assert execution_mode_for_tool(raw_tool) == "sequential"


def test_clipboard_read_requires_approval():
    ann = annotations_for_tool("clipboard_read")
    assert ann == {"readOnlyHint": False, "destructiveHint": False, "openWorldHint": True}
    assert execution_mode_for_tool("clipboard_read") is None


@pytest.mark.parametrize(
    "raw_tool",
    [
        "click",
        "double_click",
        "right_click",
        "drag",
        "scroll",
        "move_cursor",
        "type_text",
        "press_key",
        "hotkey",
        "set_value",
        "invoke_menu",
        "launch_app",
        "kill_app",
        "bring_to_front",
        "set_window_frame",
        "clipboard_write",
        "run_steps",
        "run_script",
        "browser_prepare",
        "browser_navigate",
        "browser_click",
        "browser_type",
        "set_recording",
    ],
)
def test_mutating_tools_require_approval_and_sequential_execution(raw_tool: str):
    ann = annotations_for_tool(raw_tool)
    assert ann == {"readOnlyHint": False, "destructiveHint": True, "openWorldHint": True}
    assert execution_mode_for_tool(raw_tool) == "sequential"


def test_unknown_tool_fails_closed():
    assert annotations_for_tool("future_unreviewed_tool") is None
    assert execution_mode_for_tool("future_unreviewed_tool") == "sequential"


def test_public_name_sanitizes_truncates_and_deduplicates():
    taken: set[str] = set()
    assert public_name("get_window_state", taken) == "cua_get_window_state"
    assert public_name("weird.tool/name", taken) == "cua_weird_tool_name"

    long_raw = "a" * 80
    first = public_name(long_raw, taken)
    second = public_name(long_raw, taken)
    assert len(first) <= NAME_LIMIT
    assert len(second) <= NAME_LIMIT
    assert first != second
    assert first.startswith("cua_")

    # Different long suffix strings must not collide silently
    third = public_name("b" * 70 + "_1", taken)
    fourth = public_name("b" * 70 + "_2", taken)
    assert third != fourth


def test_curated_tools_have_snippets_and_anchor_guidelines():
    for name in CURATED_CORE_TOOLS:
        assert prompt_snippet_for_tool(name)

    guidelines = prompt_guidelines_for_tool("get_window_state")
    assert any("background-first" in line for line in guidelines)
    assert any("delivery_mode='foreground'" in line for line in guidelines)
    assert any("passwords" in line for line in guidelines)
    assert prompt_guidelines_for_tool("click") == []
