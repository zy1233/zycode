"""Fake ``cua-driver`` binary speaking real MCP over stdio plus ``--version`` and ``doctor``."""

from __future__ import annotations

import asyncio
import json
import os
import stat
import sys
from pathlib import Path
from typing import Any

import anyio
import mcp.types as types
from mcp.server.lowlevel import NotificationOptions, Server
from mcp.server.stdio import stdio_server

# Valid 1x1 PNG image (base64).
TINY_PNG_B64 = (
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
)


def make_fake_driver_wrapper(
    directory: Path,
    *,
    name: str = "fake-cua-driver",
    record_file: Path | None = None,
    sleep_seconds: float = 0.0,
) -> Path:
    """Create an executable wrapper around :mod:`fake_cua_driver` inside *directory*."""
    script_path = Path(__file__).resolve()
    extra_args: list[str] = []
    if record_file is not None:
        extra_args.extend(["--record-file", str(record_file)])
    if sleep_seconds > 0:
        extra_args.extend(["--startup-delay", str(sleep_seconds)])
    joined = " ".join(f'"{arg}"' for arg in extra_args)

    if sys.platform == "win32":
        wrapper = directory / f"{name}.cmd"
        wrapper.write_text(
            f'@echo off\r\n"{sys.executable}" "{script_path}" {joined} %*\r\n',
            encoding="utf-8",
        )
        return wrapper

    wrapper = directory / name
    wrapper.write_text(
        f'#!/bin/sh\nexec "{sys.executable}" "{script_path}" {joined} "$@"\n',
        encoding="utf-8",
    )
    wrapper.chmod(wrapper.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return wrapper


def _tool(name: str, description: str, properties: dict[str, Any] | None = None) -> types.Tool:
    return types.Tool(
        name=name,
        description=description,
        inputSchema={
            "type": "object",
            "properties": properties or {},
        },
    )


def _tool_catalog() -> list[types.Tool]:
    return [
        _tool("list_apps", "List running and installed apps."),
        _tool("list_windows", "List top-level windows.", {"pid": {"type": "integer"}}),
        _tool(
            "get_window_state",
            "Snapshot window accessibility tree and screenshot.",
            {
                "pid": {"type": "integer"},
                "window_id": {"type": "integer"},
                "include_screenshot": {"type": "boolean"},
            },
        ),
        _tool("get_desktop_state", "Capture primary desktop state."),
        _tool(
            "click",
            "Click element_token or pixel coordinates.",
            {
                "target": {"type": "object"},
                "element_token": {"type": "string"},
                "x": {"type": "number"},
                "y": {"type": "number"},
                "delivery_mode": {"type": "string"},
            },
        ),
        _tool(
            "type_text",
            "Type text into target element or focus.",
            {"target": {"type": "object"}, "text": {"type": "string"}},
        ),
        _tool("press_key", "Press a named key.", {"key": {"type": "string"}}),
        _tool("hotkey", "Press a key combination.", {"keys": {"type": "array"}}),
        _tool("scroll", "Scroll target.", {"direction": {"type": "string"}}),
        _tool(
            "run_steps",
            "Run ordered steps batch.",
            {"steps": {"type": "array"}, "observe": {"type": "object"}},
        ),
        _tool(
            "verify_state",
            "Verify bounded predicates.",
            {"pid": {"type": "integer"}, "window_id": {"type": "integer"}},
        ),
        _tool("get_guide", "Return topic guidance.", {"topic": {"type": "string"}}),
        _tool("zoom", "Zoom cropped window region.", {"window_id": {"type": "integer"}}),
        _tool("set_window_frame", "Set window geometry.", {"pid": {"type": "integer"}}),
        _tool("move_cursor", "Move cursor.", {"x": {"type": "number"}, "y": {"type": "number"}}),
        _tool("clipboard_read", "Read system clipboard."),
        _tool("start_session", "Start named session.", {"session": {"type": "string"}}),
        _tool("health_report", "Return structured diagnostic health report."),
        _tool("future_unknown_tool", "Uncatalogued future tool for fail-closed tests."),
    ]


def _record_invocation(record_file: Path | None, argv: list[str]) -> None:
    if record_file is None:
        return
    record_file.parent.mkdir(parents=True, exist_ok=True)
    entries: list[dict[str, Any]] = []
    if record_file.is_file():
        try:
            existing = json.loads(record_file.read_text(encoding="utf-8"))
            if isinstance(existing, list):
                entries = existing
        except Exception:
            entries = []
    entries.append({"argv": argv, "env": dict(os.environ)})
    record_file.write_text(json.dumps(entries), encoding="utf-8")


async def _serve_mcp(*, text_only: bool, startup_delay: float) -> None:
    if startup_delay > 0:
        await asyncio.sleep(startup_delay)

    server = Server("fake-cua-driver", version="0.73.0-fake")

    @server.list_tools()
    async def list_tools() -> list[types.Tool]:
        return _tool_catalog()

    @server.call_tool(validate_input=False)
    async def call_tool(name: str, arguments: dict[str, Any]) -> types.CallToolResult:
        if arguments.get("crash_now"):
            os._exit(1)

        if arguments.get("fail_error"):
            return types.CallToolResult(
                content=[
                    types.TextContent(type="text", text="simulated refusal: stale_element_token")
                ],
                isError=True,
            )

        if name == "get_window_state":
            blocks: list[types.ContentBlock] = [
                types.TextContent(
                    type="text",
                    text=json.dumps(
                        {
                            "snapshot_id": "s0000002c",
                            "pid": arguments.get("pid", 101),
                            "window_id": arguments.get("window_id", 202),
                            "tree_markdown": (
                                '  [1] AXButton "OK"\n  [5] AXButton "Seven"\n  [6] AXButton "Plus"'
                            ),
                            "elements": [
                                {"element_token": "tok-1", "role": "button", "label": "OK"}
                            ],
                        }
                    ),
                )
            ]
            include_ss = arguments.get("include_screenshot", True)
            if include_ss and not text_only:
                blocks.append(
                    types.ImageContent(type="image", data=TINY_PNG_B64, mimeType="image/png")
                )
            elif text_only:
                blocks.append(
                    types.TextContent(type="text", text="[screenshot omitted: --text-only]")
                )
            return types.CallToolResult(content=blocks, isError=False)

        if name == "get_desktop_state":
            if text_only:
                return types.CallToolResult(
                    content=[
                        types.TextContent(type="text", text="[desktop image omitted: --text-only]")
                    ],
                    isError=False,
                )
            return types.CallToolResult(
                content=[
                    types.TextContent(type="text", text="desktop=1440x900"),
                    types.ImageContent(type="image", data=TINY_PNG_B64, mimeType="image/jpeg"),
                ],
                isError=False,
            )

        if name == "verify_state":
            return types.CallToolResult(
                content=[],
                structuredContent={"status": "satisfied", "checks": 1},
                isError=False,
            )

        if name == "run_steps":
            if arguments.get("long_text"):
                return types.CallToolResult(
                    content=[
                        types.TextContent(type="text", text="X" * 100_000),
                        types.ImageContent(type="image", data=TINY_PNG_B64, mimeType="image/png"),
                    ],
                    isError=False,
                )
            return types.CallToolResult(
                content=[
                    types.TextContent(
                        type="text",
                        text=json.dumps({"ok": True, "steps": len(arguments.get("steps") or [])}),
                    )
                ],
                isError=False,
            )

        if name == "health_report":
            return types.CallToolResult(
                content=[
                    types.TextContent(
                        type="text",
                        text="overall=ok\nbinary_version=0.73.0-fake\nax_capability=ok",
                    )
                ],
                isError=False,
            )

        return types.CallToolResult(
            content=[
                types.TextContent(
                    type="text",
                    text=json.dumps({"tool": name, "args": arguments, "effect": "confirmed"}),
                )
            ],
            isError=False,
        )

    async with stdio_server() as (read_stream, write_stream):
        await server.run(
            read_stream,
            write_stream,
            server.create_initialization_options(
                notification_options=NotificationOptions(),
                experimental_capabilities={},
            ),
        )


def main(argv: list[str] | None = None) -> int:
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    record_file: Path | None = None
    startup_delay = 0.0
    cleaned: list[str] = []

    idx = 0
    while idx < len(raw_argv):
        tok = raw_argv[idx]
        if tok == "--record-file" and idx + 1 < len(raw_argv):
            record_file = Path(raw_argv[idx + 1])
            idx += 2
        elif tok == "--startup-delay" and idx + 1 < len(raw_argv):
            startup_delay = float(raw_argv[idx + 1])
            idx += 2
        else:
            cleaned.append(tok)
            idx += 1

    _record_invocation(record_file, cleaned)

    if cleaned == ["--version"]:
        print("cua-driver 0.73.0-fake")
        return 0

    if cleaned and cleaned[0] == "doctor":
        print("cua-driver doctor: ok (fake)")
        return 0

    if cleaned and cleaned[0] == "mcp":
        text_only = "--text-only" in cleaned
        anyio.run(lambda: _serve_mcp(text_only=text_only, startup_delay=startup_delay))
        return 0

    print(f"Unsupported fake cua-driver command: {cleaned}", file=sys.stderr)
    return 64


if __name__ == "__main__":
    raise SystemExit(main())
