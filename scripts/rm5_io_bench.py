#!/usr/bin/env python3
"""RM-5 IO measurements, in process: JSONL v3 write and compaction slicing.

``scripts/rm5_bench.py`` drives both agents over ACP. Two IO gates of the roadmap (section 4.1)
have no ACP request of their own: writing a JSONL v3 session and the compaction slice. This
script measures them inside each engine instead, with the same input and the same steps:

- ``pi-python``: this file, ``python-run`` (``pi_agent_harness``).
- ``pi-rust``: ``crates/zycode-harness/examples/rm5_io.rs`` (``zycode_harness``).

The input is one session file of ``--messages`` messages (default 2,000), made here before the
runs: turns of a user message, an assistant message with a ``read`` or ``edit`` tool call, its
tool result (about 1,600 characters) and an assistant answer. Both programs read the same file.

Measured, each as the median of ``--runs`` processes (default 5); each process runs each step
once untimed first:

- ``write_each_ms``: append all messages, one by one, to a new session file
  (``Session.append_message``: each append holds the file, takes in what another process wrote,
  checks the file and appends one line). The messages are message objects before the clock
  starts.
- ``write_turn_ms``: the same inside one hold of the file (``Session.writing`` / ``hold``), as a
  turn of the agent does.
- ``slice_ms``: the branch of the input (``get_branch`` / ``branch``) and ``prepare_compaction``
  with the default settings (keep 20,000 tokens). The file is opened before the clock starts.
- ``prompt_ms``: ``build_compaction_prompt`` of that preparation (reference, not a gate item).

Neither engine syncs the file to disk (no ``fsync``): a write ends in the page cache.

Usage (from the repository root)::

    cd crates && cargo build --release -p zycode-pi-harness --example rm5_io && cd ..
    .venv/bin/python scripts/rm5_io_bench.py \\
        --rust crates/target/release/examples/rm5_io --python .venv/bin/python --out io.json
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

RUNS = 5
MESSAGES = 2000
STEPS = ("write_each_ms", "write_turn_ms", "slice_ms", "prompt_ms")
# What both engines must agree on: the same cut of the same input.
SAME = ("messages", "first_kept_entry_id", "summarized_messages", "kept_messages", "tokens_before")

# ------------------------------------------------------------------------------------ input

CODE_LINE = "    value = compute(items[index], factor=2)  # keep the order of the items\n"


def _ts(n: int) -> str:
    seconds = n * 3
    return f"2026-12-15T{seconds // 3600 % 24:02d}:{seconds // 60 % 60:02d}:{seconds % 60:02d}.000Z"


def _usage(n: int, output: int) -> dict[str, Any]:
    tokens = 2000 + n * 450
    return {
        "input": tokens,
        "output": output,
        "cacheRead": 0,
        "cacheWrite": 0,
        "totalTokens": tokens + output,
        "reasoningTokens": 0,
        "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0},
    }


def _turn(n: int) -> list[dict[str, Any]]:
    """The four messages of turn *n*, as ``model_dump(exclude_none=True)`` writes them."""
    path = f"src/module_{n % 50}.py"
    tool = "read" if n % 3 else "edit"
    arguments: dict[str, Any] = {"path": path}
    if tool == "edit":
        arguments["edits"] = [{"oldText": f"def f{n}(x):", "newText": f"def f{n}(x, y=0):"}]
    stamp = 1_765_800_000_000 + n * 4000
    assistant = {"api": "openai-completions", "provider": "bench", "model": "bench-model"}
    return [
        {
            "role": "user",
            "content": [
                {
                    "type": "text",
                    "text": f"Turn {n}: look at {path} and fix function f{n}. "
                    + "The tests in tests/test_module.py fail after the last change. " * 3,
                }
            ],
            "timestamp": stamp,
        },
        {
            "role": "assistant",
            "content": [
                {"type": "text", "text": f"I will {tool} {path} first."},
                {"type": "toolCall", "id": f"call_{n:05d}", "name": tool, "arguments": arguments},
            ],
            **assistant,
            "usage": _usage(n, 60),
            "stopReason": "toolUse",
            "timestamp": stamp + 1000,
        },
        {
            "role": "toolResult",
            "toolCallId": f"call_{n:05d}",
            "toolName": tool,
            "content": [{"type": "text", "text": f"# {path}\n" + CODE_LINE * 22}],
            "isError": False,
            "timestamp": stamp + 2000,
        },
        {
            "role": "assistant",
            "content": [
                {
                    "type": "text",
                    "text": f"Fixed f{n}: the second argument now has a default. "
                    + "The other callers keep working; I ran the tests again. " * 4,
                }
            ],
            **assistant,
            "usage": _usage(n, 120),
            "stopReason": "stop",
            "timestamp": stamp + 3000,
        },
    ]


def make_input(path: Path, messages: int) -> None:
    """One pi v3 session file: a header and *messages* message entries in one branch."""
    lines = [
        {
            "type": "session",
            "version": 3,
            "id": "019b2000-0000-7000-8000-000000000000",
            "timestamp": _ts(0),
            "cwd": "/work",
        }
    ]
    parent: str | None = None
    count = 0
    turn = 0
    while count < messages:
        for message in _turn(turn):
            if count == messages:
                break
            entry_id = f"{count + 1:08x}"
            lines.append(
                {
                    "type": "message",
                    "id": entry_id,
                    "parentId": parent,
                    "timestamp": _ts(count + 1),
                    "message": message,
                }
            )
            parent = entry_id
            count += 1
        turn += 1
    text = "".join(
        json.dumps(line, ensure_ascii=False, separators=(",", ":")) + "\n" for line in lines
    )
    path.write_text(text, encoding="utf-8", newline="\n")


# ------------------------------------------------------------------------- pi-python run


async def python_run(input_path: Path, work: Path) -> dict[str, Any]:
    from pi_agent_core.messages import AssistantMessage, ToolResultMessage, UserMessage
    from pi_agent_harness.compaction.compaction import build_compaction_prompt
    from pi_agent_harness.compaction.utils import prepare_compaction
    from pi_agent_harness.session.jsonl_storage import JsonlSessionStorage
    from pi_agent_harness.session.session import Session
    from pi_agent_harness.session.uuid7 import uuid7
    from pi_agent_harness.types import CompactionSettings

    models = {"user": UserMessage, "assistant": AssistantMessage, "toolResult": ToolResultMessage}
    raw = [json.loads(line) for line in input_path.read_text(encoding="utf-8").splitlines()[1:]]
    messages = [
        models[e["message"]["role"]].model_validate(e["message"])
        for e in raw
        if e.get("type") == "message"
    ]
    work.mkdir(parents=True, exist_ok=True)

    async def write(name: str, turn: bool) -> float:
        session_id = uuid7()
        storage = await JsonlSessionStorage.create_path(
            work / f"{name}_{session_id}.jsonl", cwd=str(work), session_id=session_id
        )
        session = Session(storage)
        start = time.perf_counter_ns()
        if turn:
            async with session.writing():
                for message in messages:
                    await session.append_message(message)
        else:
            for message in messages:
                await session.append_message(message)
        return (time.perf_counter_ns() - start) / 1e6

    await write("warm-each", False)
    write_each_ms = await write("each", False)
    await write("warm-turn", True)
    write_turn_ms = await write("turn", True)

    session = Session(await JsonlSessionStorage.open_path(input_path))
    settings = CompactionSettings()

    async def slice_() -> Any:
        preparation = prepare_compaction(await session.get_branch(), settings)
        assert preparation is not None
        return preparation

    await slice_()
    start = time.perf_counter_ns()
    preparation = await slice_()
    slice_ms = (time.perf_counter_ns() - start) / 1e6

    build_compaction_prompt(preparation)
    start = time.perf_counter_ns()
    prompt = build_compaction_prompt(preparation)
    prompt_ms = (time.perf_counter_ns() - start) / 1e6

    return {
        "messages": len(messages),
        "write_each_ms": write_each_ms,
        "write_turn_ms": write_turn_ms,
        "slice_ms": slice_ms,
        "prompt_ms": prompt_ms,
        "first_kept_entry_id": preparation.firstKeptEntryId,
        "summarized_messages": len(preparation.messages),
        "kept_messages": len(preparation.keptMessages),
        "tokens_before": preparation.tokensBefore,
        "prompt_chars": len(prompt),
    }


# ------------------------------------------------------------------------------ driver


def describe_machine() -> dict[str, Any]:
    cpu = ""
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    except OSError:
        cpu = platform.processor()
    return {
        "os": f"{platform.system()} {platform.release()}",
        "machine": platform.machine(),
        "cpu": cpu,
        "cpus": os.cpu_count(),
        "python": platform.python_version(),
    }


def run_once(argv: list[str]) -> dict[str, Any]:
    done = subprocess.run(argv, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"{argv[0]} failed ({done.returncode}):\n{done.stderr}")
    result: dict[str, Any] = json.loads(done.stdout.strip().splitlines()[-1])
    return result


def drive(args: argparse.Namespace) -> dict[str, Any]:
    root = Path(tempfile.mkdtemp(prefix="rm5-io-"))
    try:
        input_path = root / "input.jsonl"
        make_input(input_path, args.messages)
        programs = {
            "pi-rust": [str(Path(args.rust).absolute())],
            # absolute(), not resolve(): a venv's python is a link that must stay a venv path.
            "pi-python": [
                str(Path(args.python).absolute()),
                str(Path(__file__).absolute()),
                "python-run",
            ],
        }
        runs: dict[str, list[dict[str, Any]]] = {name: [] for name in programs}
        # Take turns, so a slow moment of the machine does not fall on one engine only.
        for n in range(args.runs):
            for name, argv in programs.items():
                print(f"{name} run {n + 1}", file=sys.stderr)
                work = root / f"{name}-{n}"
                runs[name].append(run_once([*argv, str(input_path), str(work)]))
                shutil.rmtree(work, ignore_errors=True)
        agents: dict[str, Any] = {}
        for name, results in runs.items():
            agents[name] = {
                **{step: round(statistics.median(r[step] for r in results), 2) for step in STEPS},
                **{key: results[0][key] for key in (*SAME, "prompt_chars")},
                "runs": {step: [round(r[step], 2) for r in results] for step in STEPS},
            }
        rust, python = agents["pi-rust"], agents["pi-python"]
        return {
            "machine": describe_machine(),
            "input": {"messages": args.messages, "bytes": input_path.stat().st_size},
            "agents": agents,
            "ratio": {step: round(rust[step] / python[step], 3) for step in STEPS},
            "same_slice": all(rust[key] == python[key] for key in SAME),
        }
    finally:
        shutil.rmtree(root, ignore_errors=True)


def main() -> int:
    if len(sys.argv) == 4 and sys.argv[1] == "python-run":
        result = asyncio.run(python_run(Path(sys.argv[2]), Path(sys.argv[3])))
        print(json.dumps(result))
        return 0
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument(
        "--rust", required=True, help="the rm5_io example program of zycode-harness"
    )
    parser.add_argument("--python", required=True, help="a Python that has pi_agent_harness")
    parser.add_argument("--messages", type=int, default=MESSAGES)
    parser.add_argument("--runs", type=int, default=RUNS)
    parser.add_argument("--out", help="write the results as JSON here")
    args = parser.parse_args()
    results = drive(args)
    text = json.dumps(results, indent=2)
    if args.out:
        Path(args.out).write_text(text + "\n")
    print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
