"""Time the built-in coding tools against native commands on a real tree.

Usage: python bench_tools.py <root>
"""

from __future__ import annotations

import asyncio
import subprocess
import sys
import time

ROOT = sys.argv[1]


async def timed(label: str, coro_fn, n: int = 3) -> float:
    best = float("inf")
    out = None
    for _ in range(n):
        t0 = time.perf_counter()
        out = await coro_fn()
        best = min(best, time.perf_counter() - t0)
    size = 0
    if out is not None and hasattr(out, "content"):
        size = sum(len(b.get("text", "")) for b in out.content if isinstance(b, dict))
    print(f"{label:55s} {best * 1000:9.1f} ms  ({size} chars)")
    return best


def native(label: str, cmd: list[str], n: int = 3) -> float:
    best = float("inf")
    out = b""
    for _ in range(n):
        t0 = time.perf_counter()
        out = subprocess.run(cmd, cwd=ROOT, capture_output=True).stdout
        best = min(best, time.perf_counter() - t0)
    print(f"{label:55s} {best * 1000:9.1f} ms  ({len(out)} bytes)")
    return best


async def main() -> None:
    from pi_agent_core.coding_tools import create_all_tools

    tools = create_all_tools(ROOT)

    async def call(name: str, **args):
        tool = tools[name]
        params = tool.parameters(**args)
        return await tool.execute("call_1", params, None, None)

    print(f"root: {ROOT}")
    await timed("grep tool  'def main' (rg path)", lambda: call("grep", pattern="def main"))
    native("rg -n 'def main' (native)", ["rg", "-n", "--no-heading", "def main"])
    await timed("find tool  '**/*.py'", lambda: call("find", pattern="**/*.py"))
    native("rg --files -g '*.py' (native)", ["rg", "--files", "-g", "*.py"])
    native("find . -name '*.py' (native, no ignore)", ["find", ".", "-name", "*.py"])
    await timed("ls tool  '.'", lambda: call("ls", path="."))
    await timed("read tool  README.md", lambda: call("read", path="README.md"))
    await timed("bash tool  'echo hi'", lambda: call("bash", command="echo hi"))
    native("bash -c 'echo hi' (native)", ["bash", "-c", "echo hi"])
    await timed("bash tool  'git status --short | head'", lambda: call("bash", command="git status --short | head -5"))
    native("git status (native)", ["bash", "-c", "git status --short | head -5"])


asyncio.run(main())
