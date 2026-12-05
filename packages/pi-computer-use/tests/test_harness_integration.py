"""Integration tests for ``pi_computer_use`` inside ``AgentHarness``."""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import pi_codemode
import pytest
from fake_cua_driver import make_fake_driver_wrapper

import pi_computer_use
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import ToolCallContent
from pi_agent_core.tests.mock_stream import _base_partial, mock_text_stream
from pi_agent_core.types import DoneEvent, Model, StartEvent
from pi_agent_harness import AgentHarness, LocalExecutionEnv, MemorySessionStorage, Session


async def _make_harness(
    tmp_path: Path,
    *,
    driver_path: Path,
    stream_fn: Any = mock_text_stream,
    with_codemode: bool = True,
    exposure: str = "curated",
    max_screenshots_in_context: int = 4,
) -> AgentHarness:
    home = tmp_path / "home"
    cwd = tmp_path / "project"
    home.mkdir(parents=True, exist_ok=True)
    cwd.mkdir(parents=True, exist_ok=True)

    session = Session(await MemorySessionStorage.create(session_id="cu-harness"))
    exts = [pi_computer_use.activate]
    if with_codemode:
        exts.insert(0, pi_codemode.activate)

    harness = AgentHarness(
        session=session,
        model=Model(provider="mock", model_id="mock-vlm", supports_images=True),
        stream_fn=stream_fn,
        env=LocalExecutionEnv(str(cwd)),
        home=home,
        auto_discover_extensions=False,
        extensions=exts,
    )
    harness.set_extension_settings(
        "pi-computer-use",
        {
            "enabled": True,
            "command": str(driver_path),
            "exposure": exposure,
            "max_screenshots_in_context": max_screenshots_in_context,
        },
    )
    if with_codemode:
        harness.set_extension_settings("pi-codemode", {"enabled": True, "mode": "hybrid"})
    await harness.load_extensions()
    return harness


@pytest.mark.asyncio
async def test_harness_exposure_curated_vs_without_discovery(tmp_path: Path):
    driver = make_fake_driver_wrapper(tmp_path)

    # With pi-codemode active, curated activates core tools and defers non-core tools.
    h_curated = await _make_harness(
        tmp_path, driver_path=driver, with_codemode=True, exposure="curated"
    )
    try:
        await h_curated.prompt("hello")
        active = set(h_curated.active_tool_names)
        deferred = set(h_curated.deferred_tool_names)
        assert {"cua_list_apps", "cua_get_window_state", "cua_click", "cua_run_steps"} <= active
        assert {"cua_zoom", "cua_set_window_frame", "cua_clipboard_read"} <= deferred
        assert "cua_zoom" not in active
    finally:
        await h_curated.close()

    # Without codemode/tool_search, curated never strands non-core tools in deferred state.
    h_plain = await _make_harness(
        tmp_path / "plain", driver_path=driver, with_codemode=False, exposure="curated"
    )
    try:
        await h_plain.prompt("hello")
        active = set(h_plain.active_tool_names)
        assert {"cua_list_apps", "cua_zoom", "cua_set_window_frame", "cua_clipboard_read"} <= active
        assert not any(name.startswith("cua_") for name in h_plain.deferred_tool_names)
    finally:
        await h_plain.close()


@pytest.mark.asyncio
async def test_harness_executes_mutating_cua_calls_sequentially(tmp_path: Path):
    driver = make_fake_driver_wrapper(tmp_path)

    async def two_clicks_stream(model: Model, context: Any, options: Any = None):
        tool_results = [m for m in context.messages if getattr(m, "role", None) == "toolResult"]
        if tool_results:
            return await mock_text_stream(model, context, options)
        events = AssistantMessageEventStream()
        calls: list[ToolCallContent] = [
            {
                "type": "toolCall",
                "id": "c1",
                "name": "cua_click",
                "arguments": {"x": 10, "y": 20},
            },
            {
                "type": "toolCall",
                "id": "c2",
                "name": "cua_type_text",
                "arguments": {"text": "abc"},
            },
        ]
        partial = _base_partial(model, calls)
        partial.stopReason = "toolUse"
        events.push(StartEvent(partial=partial.model_copy(deep=True)))
        events.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
        events.set_final_message(partial)
        events.end()
        return events

    harness = await _make_harness(
        tmp_path, driver_path=driver, stream_fn=two_clicks_stream, with_codemode=False
    )
    trace: list[tuple[str, str]] = []
    harness.subscribe(
        lambda evt, _sig=None: (
            trace.append((evt.type, evt.tool_call_id))
            if evt.type in ("tool_execution_start", "tool_execution_end")
            else None
        )
    )
    try:
        await harness.prompt("click then type")
        # Sequential mode: first call ends completely before second starts.
        assert trace == [
            ("tool_execution_start", "c1"),
            ("tool_execution_end", "c1"),
            ("tool_execution_start", "c2"),
            ("tool_execution_end", "c2"),
        ]
    finally:
        await harness.close()


@pytest.mark.asyncio
async def test_harness_context_hook_prunes_older_cua_screenshots(tmp_path: Path):
    driver = make_fake_driver_wrapper(tmp_path)
    seen_image_counts: list[int] = []

    async def multi_shot_stream(model: Model, context: Any, options: Any = None):
        img_count = 0
        for msg in context.messages:
            content = getattr(msg, "content", None)
            if isinstance(content, list):
                img_count += sum(
                    1
                    for block in content
                    if isinstance(block, dict) and block.get("type") == "image"
                )
        seen_image_counts.append(img_count)

        cua_results = [
            m
            for m in context.messages
            if getattr(m, "role", None) == "toolResult"
            and getattr(m, "toolName", "") == "cua_get_window_state"
        ]
        if len(cua_results) >= 3:
            return await mock_text_stream(model, context, options)

        call_id = f"shot_{len(cua_results) + 1}"
        events = AssistantMessageEventStream()
        calls: list[ToolCallContent] = [
            {
                "type": "toolCall",
                "id": call_id,
                "name": "cua_get_window_state",
                "arguments": {"pid": 1, "window_id": len(cua_results) + 1},
            }
        ]
        partial = _base_partial(model, calls)
        partial.stopReason = "toolUse"
        events.push(StartEvent(partial=partial.model_copy(deep=True)))
        events.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
        events.set_final_message(partial)
        events.end()
        return events

    harness = await _make_harness(
        tmp_path,
        driver_path=driver,
        stream_fn=multi_shot_stream,
        with_codemode=False,
        max_screenshots_in_context=1,
    )
    try:
        await asyncio.wait_for(harness.prompt("observe 3 times"), timeout=15.0)
        # Turn 1: 0 images -> captures shot_1 (1)
        # Turn 2: 1 image  -> captures shot_2 (2, pruned to 1 on next turn)
        # Turn 3: 1 image  -> captures shot_3 (pruned to 1 on final turn)
        # Turn 4: 1 image! Never grows past max_screenshots_in_context=1.
        assert seen_image_counts == [0, 1, 1, 1]
    finally:
        await harness.close()
