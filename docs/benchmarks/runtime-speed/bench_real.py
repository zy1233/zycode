"""Where the wall time of a real coding task goes: LLM, tools, or the agent's own CPU.

Runs `python -m pi_agent_cli` with a real OpenAI-format endpoint on a small project with one bug,
sends one prompt, and splits the prompt's wall time with the session/update timestamps:

* LLM phase: from the prompt (or the end of the last tool batch) to the next tool_call start or
  to the end of the turn. It holds the agent's work before and after each request too.
* tool phase: from the first tool_call start of a batch to the last completion of that batch.
* agent CPU: user+system CPU of the agent process itself (/proc/<pid>/stat, not its children).

Usage: python bench_real.py model=<id> base_url=<url> [runs=2]
"""

from __future__ import annotations

import asyncio
import json
import os
import sys
import tempfile
import time
from pathlib import Path

OPTS = dict(item.split("=", 1) for item in sys.argv[1:])
MODEL = OPTS["model"]
BASE_URL = OPTS["base_url"]
RUNS = int(OPTS.get("runs", "2"))
CLK = os.sysconf("SC_CLK_TCK")

PROJECT = {
    "stats/__init__.py": "from .core import mean, median, variance\n",
    "stats/core.py": '''"""Small statistics helpers."""


def mean(values):
    values = list(values)
    if not values:
        raise ValueError("mean of empty data")
    return sum(values) / len(values)


def median(values):
    ordered = sorted(values)
    n = len(ordered)
    if n == 0:
        raise ValueError("median of empty data")
    mid = n // 2
    if n % 2:
        return ordered[mid]
    return ordered[mid]


def variance(values):
    values = list(values)
    m = mean(values)
    return sum((v - m) ** 2 for v in values) / len(values)
''',
    "tests/__init__.py": "",
    "tests/test_core.py": '''import unittest

from stats import mean, median, variance


class CoreTest(unittest.TestCase):
    def test_mean(self):
        self.assertEqual(mean([1, 2, 3, 4]), 2.5)

    def test_median_odd(self):
        self.assertEqual(median([3, 1, 2]), 2)

    def test_median_even(self):
        self.assertEqual(median([4, 1, 3, 2]), 2.5)

    def test_variance(self):
        self.assertEqual(variance([1, 2, 3, 4]), 1.25)


if __name__ == "__main__":
    unittest.main()
''',
    "README.md": "# stats\n\nRun the tests with `python3 -m unittest -q`.\n",
}

PROMPT2 = (
    "Now add one more test: the median of a single value is that value. "
    "Add it to tests/test_core.py and run the tests again."
)

PROMPT = (
    "The unit tests of this project fail (run them with `python3 -m unittest -q`). "
    "Find the bug, fix it with the smallest change, and run the tests again to confirm."
)


def cpu_seconds(pid: int) -> float:
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / CLK


async def run_once() -> dict:
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp, "home")
        home.mkdir()
        work = Path(tmp, "work")
        for rel, text in PROJECT.items():
            p = work / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text)
        (home / "agent.toml").write_text(
            'permission = "always-approve"\nthinking_level = "off"\nmax_turns = 40\n'
            "[model]\n"
            f'provider = "openai"\nid = "{MODEL}"\nbase_url = "{BASE_URL}"\n'
            'api_key_env = "BENCH_LLM_KEY"\nreasoning = false\n'
        )
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("PI_", "ZYCODE_", "OPENAI", "ANTHROPIC"))
        }
        # A placeholder: the session's proxy puts the real credential on the request.
        env.update({"PI_HOME": str(home), "BENCH_LLM_KEY": "sk-placeholder"})
        proc = await asyncio.create_subprocess_exec(
            sys.executable, "-m", "pi_agent_cli",
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=open(Path(tmp, "stderr.txt"), "wb"),
            env=env,
            cwd=str(work),
            limit=64 * 1024 * 1024,
        )
        events: list[tuple[float, str, dict]] = []
        pending: dict[int, asyncio.Future] = {}

        async def reader() -> None:
            while True:
                line = await proc.stdout.readline()
                if not line:
                    return
                msg = json.loads(line)
                if msg.get("method") == "session/update":
                    upd = msg["params"]["update"]
                    events.append((time.perf_counter(), upd.get("sessionUpdate", "?"), upd))
                elif "id" in msg and "method" not in msg:
                    fut = pending.pop(msg["id"], None)
                    if fut:
                        fut.set_result(msg)

        task = asyncio.create_task(reader())
        next_id = 0

        async def call(method: str, params: dict) -> dict:
            nonlocal next_id
            next_id += 1
            fut = asyncio.get_running_loop().create_future()
            pending[next_id] = fut
            proc.stdin.write(
                (json.dumps({"jsonrpc": "2.0", "id": next_id, "method": method, "params": params}) + "\n").encode()
            )
            await proc.stdin.drain()
            msg = await asyncio.wait_for(fut, 900)
            if "error" in msg:
                raise RuntimeError(msg["error"])
            return msg["result"]

        await call("initialize", {"protocolVersion": 1, "clientCapabilities": {}})
        sid = (await call("session/new", {"cwd": str(work), "mcpServers": []}))["sessionId"]
        prompts = [PROMPT, PROMPT2][: int(OPTS.get("prompts", "1"))]
        reports = []
        for text in prompts:
            cpu0 = cpu_seconds(proc.pid)
            t0 = time.perf_counter()
            n0 = len(events)
            result = await call(
                "session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": text}]}
            )
            t_end = time.perf_counter()
            cpu1 = cpu_seconds(proc.pid)
            reports.append(split(events[n0:], t0, t_end, cpu1 - cpu0, result))
        core_text = (work / "stats/core.py").read_text()
        reports[0]["fixed"] = "ordered[mid - 1]" in core_text
        if OPTS.get("debug"):
            reports[-1]["stderr"] = Path(tmp, "stderr.txt").read_text(errors="replace")[-1500:]
        proc.stdin.close()
        try:
            await asyncio.wait_for(proc.wait(), 30)
        except TimeoutError:
            proc.kill()
        task.cancel()
        return reports


def split(events, t0: float, t_end: float, cpu: float, result: dict) -> dict:
    """Split one prompt's wall time into LLM phases and tool phases."""
    llm, tools = 0.0, 0.0
    phase_start = t0
    open_calls: set[str] = set()
    llm_calls = 0
    tool_calls = 0
    first_chunk = None
    for ts, kind, upd in events:
        if kind == "agent_message_chunk" and first_chunk is None:
            first_chunk = ts - t0
        if kind == "tool_call":
            if not open_calls:
                llm += ts - phase_start
                llm_calls += 1
                phase_start = ts
            open_calls.add(upd["toolCallId"])
            tool_calls += 1
        elif kind == "tool_call_update" and upd.get("status") in ("completed", "failed"):
            open_calls.discard(upd["toolCallId"])
            if not open_calls:
                tools += ts - phase_start
                phase_start = ts
    llm += t_end - phase_start
    llm_calls += 1
    wall = t_end - t0
    agent_text = "".join(
        (u.get("content") or {}).get("text", "") for _, k, u in events if k == "agent_message_chunk"
    )
    return {
        "stop": result.get("stopReason"),
        "wall_s": round(wall, 2),
        "llm_phase_s": round(llm, 2),
        "tool_phase_s": round(tools, 2),
        "agent_cpu_s": round(cpu, 3),
        "agent_cpu_share": round(cpu / wall, 4),
        "llm_calls": llm_calls,
        "tool_calls": tool_calls,
        "first_text_chunk_s": round(first_chunk, 2) if first_chunk else None,
        "agent_text_tail": agent_text[-160:],
    }


async def main() -> None:
    for _ in range(RUNS):
        for i, report in enumerate(await run_once()):
            print(json.dumps({"prompt": i + 1, **report}), flush=True)


asyncio.run(main())
