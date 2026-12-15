#!/usr/bin/env python3
"""RM-5 measurements of ``pi-rust`` against ``pi-python`` (pi-rust v1 plan, M2.5).

Both agents are driven the same way: over stdio ACP, from this process, with the same inputs.
No real model is called: the turns use the mock model (``PI_USE_MOCK=1``) or a local fake
OpenAI-format server. The gates of the roadmap (section 4.1) that need a real model
(FrontierHarness 30) or other machines are not measured here.
JSONL write and the compaction slice have no ACP request of their own:
``scripts/rm5_io_bench.py`` measures them inside each engine.

Measured, each as the median of 5 runs unless the item says otherwise:

- ``startup_cold_ms``: process start to the ``initialize`` answer, after the page cache was
  dropped (``/proc/sys/vm/drop_caches``; the item says when that was not possible).
- ``startup_warm_ms``: the same, runs 2 to 6 of 6 in a row with no cache drop.
- ``session_list_5000_ms``: every page of ``session/list`` over 5,000 session files (both
  agents give 50 a page, so 100 requests); ``session_list_first_page_ms``: the first page.
- ``first_chunk_overhead_ms``: from the moment the fake server writes the first text chunk to
  the moment the first ``agent_message_chunk`` arrives here.
- ``rss_idle_mb``: after ``initialize`` and ``session/new`` (Linux only, ``VmRSS``).
- ``rss_long_session_mb``: after ``session/load`` of a 2,000-message session and one turn.
- ``rss_10_sessions_mb``: after 10 sessions each ran one turn, at the same time.
- ``jsonl_load_2000_ms``: ``session/load`` of the 2,000-message session.
- ``tool_grep_ms`` / ``tool_find_ms``: from ``tool_call`` to its completed update, over a tree
  of 10,000 files.
- ``binary_mb``: the size of the ``pi-rust`` file.

Usage (from the repository root, after ``cargo build --release -p zycode-pi``)::

    .venv/bin/python scripts/rm5_bench.py --rust crates/target/release/pi-rust \\
        --python .venv/bin/python --out rm5.json
"""

from __future__ import annotations

import argparse
import asyncio
import http.server
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from collections.abc import Callable
from pathlib import Path
from typing import Any

RUNS = 5
REPO = Path(__file__).resolve().parent.parent
LIMIT = 64 * 1024 * 1024


def ms(ns: int) -> float:
    return ns / 1e6


def median(values: list[float]) -> float:
    return round(statistics.median(values), 2)


def drop_caches() -> bool:
    try:
        subprocess.run(["sync"], check=False)
        Path("/proc/sys/vm/drop_caches").write_text("3\n")
        return True
    except OSError:
        return False


class Agent:
    """One agent process and its stdio ACP connection."""

    def __init__(self, argv: list[str], home: Path, env: dict[str, str] | None = None):
        self.argv = argv
        self.home = home
        self.env = {
            **os.environ,
            "ZYCODE_HOME": str(home),
            "PI_HOME": str(home),
            "NO_PROXY": "127.0.0.1,localhost",
            "no_proxy": "127.0.0.1,localhost",
            **(env or {}),
        }
        self.proc: asyncio.subprocess.Process | None = None
        self.pending: dict[int, asyncio.Future[Any]] = {}
        self.next_id = 0
        self.listeners: list[Callable[[str, dict[str, Any], int], None]] = []
        self.started_ns = 0

    async def start(self) -> None:
        self.home.mkdir(parents=True, exist_ok=True)
        self.started_ns = time.perf_counter_ns()
        self.proc = await asyncio.create_subprocess_exec(
            *self.argv,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
            env=self.env,
            cwd=self.home,
            limit=LIMIT,
        )
        self.reader = asyncio.create_task(self._read())

    async def _read(self) -> None:
        assert self.proc and self.proc.stdout
        while line := await self.proc.stdout.readline():
            now = time.perf_counter_ns()
            try:
                frame = json.loads(line)
            except ValueError:
                continue
            method = frame.get("method")
            if method is None:
                future = self.pending.pop(frame.get("id"), None)
                if future and not future.done():
                    if "error" in frame:
                        future.set_exception(RuntimeError(json.dumps(frame["error"])))
                    else:
                        future.set_result(frame.get("result"))
            elif "id" in frame:
                # The agent asks (permission): allow, so a bench never waits for a person.
                await self._send(
                    {
                        "jsonrpc": "2.0",
                        "id": frame["id"],
                        "result": {"outcome": {"outcome": "selected", "optionId": "allow_once"}},
                    }
                )
            else:
                for listener in list(self.listeners):
                    listener(method, frame.get("params") or {}, now)
        for future in self.pending.values():
            if not future.done():
                future.set_exception(RuntimeError("the agent ended"))

    async def _send(self, frame: dict[str, Any]) -> None:
        assert self.proc and self.proc.stdin
        self.proc.stdin.write((json.dumps(frame) + "\n").encode())
        await self.proc.stdin.drain()

    async def request(self, method: str, params: dict[str, Any], timeout: float = 120) -> Any:
        self.next_id += 1
        future: asyncio.Future[Any] = asyncio.get_running_loop().create_future()
        self.pending[self.next_id] = future
        await self._send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        return await asyncio.wait_for(future, timeout)

    async def initialize(self) -> Any:
        return await self.request(
            "initialize", {"protocolVersion": 1, "clientCapabilities": {}}, timeout=60
        )

    async def new_session(self, cwd: Path) -> str:
        result = await self.request("session/new", {"cwd": str(cwd), "mcpServers": []})
        return result["sessionId"]

    async def prompt(self, session_id: str, text: str) -> Any:
        return await self.request(
            "session/prompt",
            {"sessionId": session_id, "prompt": [{"type": "text", "text": text}]},
        )

    def rss_mb(self) -> float | None:
        assert self.proc
        try:
            for line in Path(f"/proc/{self.proc.pid}/status").read_text().splitlines():
                if line.startswith("VmRSS:"):
                    return round(int(line.split()[1]) / 1024, 1)
        except OSError:
            return None
        return None

    async def close(self) -> None:
        if not self.proc:
            return
        if self.proc.stdin:
            self.proc.stdin.close()
        try:
            await asyncio.wait_for(self.proc.wait(), 10)
        except TimeoutError:
            self.proc.kill()
            await self.proc.wait()
        self.reader.cancel()


# ------------------------------------------------------------------------------ inputs


def write_toml(home: Path, text: str) -> None:
    home.mkdir(parents=True, exist_ok=True)
    (home / "agent.toml").write_text(text)


def session_files(home: Path) -> list[Path]:
    return sorted((home / "sessions").rglob("*.jsonl"))


async def make_template(argv: list[str], root: Path, work: Path) -> Path:
    """One saved chat (a prompt and the mock's answer), written by the agent `argv`."""
    home = root / "template-home"
    write_toml(home, 'permission = "always-approve"\n')
    agent = Agent(argv, home, {"PI_USE_MOCK": "1"})
    await agent.start()
    await agent.initialize()
    session = await agent.new_session(work)
    await agent.prompt(session, "hello")
    await agent.close()
    files = session_files(home)
    assert len(files) == 1, files
    return files[0]


def copy_sessions(template: Path, template_home: Path, home: Path, count: int) -> None:
    """`count` copies of the template chat, each with its own id, in `home`."""
    lines = template.read_text().splitlines()
    header = json.loads(lines[0])
    old_id = header["id"]
    folder = home / template.parent.relative_to(template_home)
    folder.mkdir(parents=True, exist_ok=True)
    text = "\n".join(lines) + "\n"
    for _ in range(count):
        new_id = str(uuid.uuid4())
        (folder / template.name.replace(old_id, new_id)).write_text(text.replace(old_id, new_id))


def long_session(template: Path, template_home: Path, home: Path, messages: int) -> str:
    """A chat of `messages` messages: the template's user and assistant entries, repeated."""
    lines = [json.loads(line) for line in template.read_text().splitlines() if line.strip()]
    header, entries = lines[0], lines[1:]
    user = next(e for e in entries if e.get("type") == "message" and e["message"]["role"] == "user")
    reply = next(
        e for e in entries if e.get("type") == "message" and e["message"]["role"] == "assistant"
    )
    others = [e for e in entries if e.get("type") != "message"]
    session_id = str(uuid.uuid4())
    out = [dict(header, id=session_id)]
    parent = None
    for entry in others:
        entry = dict(entry, parentId=parent)
        out.append(entry)
        parent = entry["id"]
    filler = "lorem ipsum dolor sit amet " * 8
    for n in range(messages):
        base = user if n % 2 == 0 else reply
        entry = json.loads(json.dumps(base))
        entry["id"] = f"{n + 1:08x}"
        entry["parentId"] = parent
        for block in entry["message"].get("content", []):
            if isinstance(block, dict) and block.get("type") == "text":
                block["text"] = f"{n}: {filler}"
        out.append(entry)
        parent = entry["id"]
    folder = home / template.parent.relative_to(template_home)
    folder.mkdir(parents=True, exist_ok=True)
    name = template.name.replace(header["id"], session_id)
    (folder / name).write_text("".join(json.dumps(e) + "\n" for e in out))
    return session_id


def make_tree(root: Path, files: int) -> None:
    for n in range(files):
        folder = root / f"dir{n // 100:03d}"
        folder.mkdir(parents=True, exist_ok=True)
        body = "".join(f"line {k} of file {n}\n" for k in range(20))
        if n % 100 == 0:
            body += "the needle is here\n"
        (folder / f"file{n:05d}.txt").write_text(body)


# ------------------------------------------------------------------------- fake model


class FakeModel:
    """An OpenAI-format server that streams "Hello world" and notes when it wrote "Hello"."""

    def __init__(self) -> None:
        self.first_chunk_ns: list[int] = []
        bench = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.0"

            def log_message(self, *args: Any) -> None:
                pass

            def do_GET(self) -> None:
                self.send_response(404)
                self.end_headers()

            def do_POST(self) -> None:
                length = int(self.headers.get("Content-Length") or 0)
                self.rfile.read(length)
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                self.wfile.flush()
                time.sleep(0.02)

                def chunk(delta: dict[str, Any], finish: str | None = None) -> bytes:
                    body = {
                        "id": "chatcmpl-bench",
                        "object": "chat.completion.chunk",
                        "created": 0,
                        "model": "bench-model",
                        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
                    }
                    return f"data: {json.dumps(body)}\n\n".encode()

                first = chunk({"role": "assistant", "content": "Hello"})
                bench.first_chunk_ns.append(time.perf_counter_ns())
                self.wfile.write(first)
                self.wfile.flush()
                self.wfile.write(chunk({"content": " world"}))
                self.wfile.write(chunk({}, "stop"))
                self.wfile.write(b"data: [DONE]\n\n")
                self.wfile.flush()

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self) -> None:
        self.server.shutdown()


# ---------------------------------------------------------------------------- measures


async def startup_ms(argv: list[str], home: Path, cold: bool) -> float:
    if cold:
        drop_caches()
    agent = Agent(argv, home, {"PI_USE_MOCK": "1"})
    await agent.start()
    await agent.initialize()
    took = ms(time.perf_counter_ns() - agent.started_ns)
    await agent.close()
    return took


async def measure_startup(argv: list[str], home: Path) -> dict[str, Any]:
    can_drop = drop_caches()
    cold = [await startup_ms(argv, home, cold=True) for _ in range(RUNS)]
    warm = [await startup_ms(argv, home, cold=False) for _ in range(RUNS + 1)][1:]
    return {
        "startup_cold_ms": median(cold) if can_drop else None,
        "startup_first_ms_no_cache_drop": None if can_drop else median(cold),
        "startup_warm_ms": median(warm),
    }


async def measure_session_list(argv: list[str], home: Path, count: int) -> dict[str, Any]:
    agent = Agent(argv, home, {"PI_USE_MOCK": "1"})
    await agent.start()
    await agent.initialize()
    times, first_pages = [], []
    for _ in range(RUNS):
        start = time.perf_counter_ns()
        seen, cursor = 0, None
        while True:
            params: dict[str, Any] = {} if cursor is None else {"cursor": cursor}
            page = await agent.request("session/list", params)
            if cursor is None:
                first_pages.append(ms(time.perf_counter_ns() - start))
            seen += len(page["sessions"])
            cursor = page.get("nextCursor")
            if not cursor:
                break
        times.append(ms(time.perf_counter_ns() - start))
        assert seen == count, f"listed {seen} of {count}"
    await agent.close()
    return {
        "session_list_5000_ms": median(times),
        "session_list_first_page_ms": median(first_pages),
    }


async def measure_first_chunk(argv: list[str], home: Path, work: Path) -> dict[str, Any]:
    model = FakeModel()
    write_toml(
        home,
        'permission = "always-approve"\n[model]\nprovider = "openai"\nid = "bench-model"\n'
        f'base_url = "http://127.0.0.1:{model.port}/v1"\napi_key_env = "RM5_BENCH_KEY"\n',
    )
    agent = Agent(argv, home, {"RM5_BENCH_KEY": "not-a-key"})
    first_seen: list[int] = []

    def listen(method: str, params: dict[str, Any], now: int) -> None:
        update = params.get("update") or {}
        if method == "session/update" and update.get("sessionUpdate") == "agent_message_chunk":
            first_seen.append(now)

    agent.listeners.append(listen)
    await agent.start()
    await agent.initialize()
    session = await agent.new_session(work)
    overheads = []
    for run in range(RUNS + 1):
        model.first_chunk_ns.clear()
        first_seen.clear()
        await agent.prompt(session, f"question {run}")
        assert model.first_chunk_ns and first_seen, "no streamed answer"
        if run:  # the first prompt warms the agent's HTTP client
            overheads.append(ms(first_seen[0] - model.first_chunk_ns[0]))
    await agent.close()
    model.close()
    return {"first_chunk_overhead_ms": median(overheads)}


async def measure_memory(argv: list[str], home: Path, work: Path, long_id: str) -> dict[str, Any]:
    env = {"PI_USE_MOCK": "1"}
    agent = Agent(argv, home, env)
    await agent.start()
    await agent.initialize()
    await agent.new_session(work)
    await asyncio.sleep(1.0)
    idle = agent.rss_mb()
    await agent.close()

    loads = []
    long_rss = None
    for run in range(RUNS):
        agent = Agent(argv, home, env)
        await agent.start()
        await agent.initialize()
        start = time.perf_counter_ns()
        await agent.request(
            "session/load", {"sessionId": long_id, "cwd": str(work), "mcpServers": []}
        )
        loads.append(ms(time.perf_counter_ns() - start))
        if run == 0:
            await agent.prompt(long_id, "one more")
            long_rss = agent.rss_mb()
        await agent.close()

    agent = Agent(argv, home, env)
    await agent.start()
    await agent.initialize()
    sessions = [await agent.new_session(work) for _ in range(10)]
    await asyncio.gather(*(agent.prompt(s, "hello") for s in sessions))
    ten = agent.rss_mb()
    await agent.close()
    return {
        "rss_idle_mb": idle,
        "rss_long_session_mb": long_rss,
        "rss_10_sessions_mb": ten,
        "jsonl_load_2000_ms": median(loads),
    }


async def tool_ms(argv: list[str], home: Path, work: Path, call: dict[str, Any]) -> float:
    marks: dict[str, int] = {}

    def listen(method: str, params: dict[str, Any], now: int) -> None:
        update = params.get("update") or {}
        kind = update.get("sessionUpdate")
        if kind == "tool_call":
            marks.setdefault("start", now)
        elif kind == "tool_call_update" and update.get("status") in ("completed", "failed"):
            marks.setdefault("end", now)
            marks.setdefault("failed", update.get("status") == "failed")

    agent = Agent(argv, home, {"PI_USE_MOCK": "1", "PI_TEST_TOOL_CALL": json.dumps(call)})
    agent.listeners.append(listen)
    await agent.start()
    await agent.initialize()
    session = await agent.new_session(work)
    await agent.prompt(session, "run the tool")
    await agent.close()
    assert "start" in marks and "end" in marks, f"no tool call: {marks}"
    assert not marks["failed"], f"{call['name']} failed"
    return ms(marks["end"] - marks["start"])


async def measure_tools(argv: list[str], home: Path, tree: Path) -> dict[str, Any]:
    write_toml(home, 'permission = "always-approve"\n')
    calls = {
        "tool_grep_ms": {
            "name": "grep",
            "arguments": {"pattern": "needle", "path": str(tree), "limit": 1000},
            "id": "call_grep",
        },
        "tool_find_ms": {
            "name": "find",
            "arguments": {"pattern": "*.txt", "path": str(tree), "limit": 20000},
            "id": "call_find",
        },
    }
    out = {}
    for key, call in calls.items():
        out[key] = median([await tool_ms(argv, home, tree, call) for _ in range(RUNS)])
    return out


# --------------------------------------------------------------------------------- main


def describe_machine() -> dict[str, Any]:
    cpu = ""
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    except OSError:
        pass
    return {
        "os": f"{platform.system()} {platform.release()}",
        "machine": platform.machine(),
        "cpu": cpu,
        "cpus": os.cpu_count(),
        "python": platform.python_version(),
    }


async def run(args: argparse.Namespace) -> dict[str, Any]:
    agents = {
        # absolute(), not resolve(): a venv's python is a link that must stay a venv path.
        "pi-rust": [str(Path(args.rust).absolute())],
        "pi-python": [str(Path(args.python).absolute()), "-m", "pi_agent_cli"],
    }
    # The agent whose mock model calls the tool of PI_TEST_TOOL_CALL: pi-rust reads it itself;
    # for pi-python it is the test agent of the stdio tool tests (the same agent otherwise).
    tool_agents = {
        "pi-rust": agents["pi-rust"],
        "pi-python": [
            str(Path(args.python).absolute()),
            str(REPO / "packages" / "pi-agent-cli" / "tests" / "_tool_agent.py"),
        ],
    }
    root = Path(tempfile.mkdtemp(prefix="rm5-"))
    try:
        work = root / "work"
        work.mkdir()
        tree = root / "tree"
        make_tree(tree, 10_000)
        template = await make_template(agents["pi-python"], root, work)
        template_home = root / "template-home"
        list_home = root / "list-home"
        copy_sessions(template, template_home, list_home, 5000)
        long_home = root / "long-home"
        write_toml(long_home, 'permission = "always-approve"\n')
        long_id = long_session(template, template_home, long_home, 2000)

        results: dict[str, Any] = {"machine": describe_machine(), "agents": {}}
        for name, argv in agents.items():
            print(f"measuring {name}", file=sys.stderr)
            r: dict[str, Any] = {}
            r.update(await measure_startup(argv, root / f"{name}-start-home"))
            r.update(await measure_session_list(argv, list_home, 5000))
            r.update(await measure_first_chunk(argv, root / f"{name}-model-home", work))
            # Each agent loads its own copy: a turn appends to the file.
            home = root / f"{name}-long-home"
            shutil.copytree(long_home, home)
            r.update(await measure_memory(argv, home, work, long_id))
            r.update(await measure_tools(tool_agents[name], root / f"{name}-tool-home", tree))
            results["agents"][name] = r
        size = Path(args.rust).stat().st_size
        results["agents"]["pi-rust"]["binary_mb"] = round(size / 1024 / 1024, 1)
        return results
    finally:
        shutil.rmtree(root, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--rust", required=True, help="the pi-rust binary")
    parser.add_argument("--python", required=True, help="a Python that has pi_agent_cli")
    parser.add_argument("--out", help="write the results as JSON here")
    args = parser.parse_args()
    results = asyncio.run(run(args))
    text = json.dumps(results, indent=2)
    if args.out:
        Path(args.out).write_text(text + "\n")
    print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
