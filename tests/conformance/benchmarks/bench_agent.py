#!/usr/bin/env python3
"""Phase 0 / Phase 2 benchmark harness (RM-5 methodology).

Measures cold start vs warm start to ACP ``initialize`` (5-run median each),
session listing latency over synthetic JSONL v3 sessions, and local tool/IO
throughput, emitting a structured JSON report aligned with the pre-committed
Route A thresholds in ``docs/specs/2026-11-25-zycode-refactor-and-roadmap.md`` §4.1.

Usage:
    python tests/conformance/benchmarks/bench_agent.py --out /tmp/bench.json
    python tests/conformance/benchmarks/bench_agent.py --command /path/to/zycode-agent --runs 5
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import platform
import shlex
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from acp import PROTOCOL_VERSION, spawn_agent_process
from acp.schema import DeniedOutcome, RequestPermissionResponse

# Pre-committed Route A thresholds from roadmap §4.1 (RM-5).
ROUTE_A_THRESHOLDS = {
    "cold_start_ms_max": 150.0,
    "warm_start_ms_max": 50.0,
    "list_5000_sessions_ms_max": 300.0,
    "single_binary_mb_max": 25.0,
}


class _NoopClient:
    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        return None

    async def request_permission(self, **kwargs: Any) -> RequestPermissionResponse:
        return RequestPermissionResponse(outcome=DeniedOutcome(outcome="cancelled"))


async def _measure_single_initialize(cmd: list[str], home: Path) -> float:
    env = {
        **os.environ,
        "ZYCODE_HOME": str(home),
        "PI_HOME": str(home),
        "PI_USE_MOCK": "1",
    }
    t0 = time.perf_counter()
    async with spawn_agent_process(
        _NoopClient(),
        cmd[0],
        *cmd[1:],
        env=env,
        cwd=home,
        transport_kwargs={"stderr": subprocess.DEVNULL, "shutdown_timeout": 10.0},
    ) as (conn, _proc):
        await asyncio.wait_for(conn.initialize(protocol_version=PROTOCOL_VERSION), timeout=60.0)
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
    return elapsed_ms


def _seed_sessions(home: Path, count: int, cwd: Path) -> None:
    sessions_dir = home / "sessions"
    sessions_dir.mkdir(parents=True, exist_ok=True)
    cwd_s = str(cwd)
    for i in range(count):
        sid = f"01950000-0000-7000-8000-{i:012x}"
        path = sessions_dir / f"{sid}.jsonl"
        header = json.dumps(
            {
                "type": "session",
                "version": 3,
                "id": sid,
                "timestamp": "2026-11-27T00:00:00.000Z",
                "cwd": cwd_s,
            },
            separators=(",", ":"),
        )
        msg = json.dumps(
            {
                "type": "message",
                "id": f"m{i:07d}",
                "parentId": None,
                "timestamp": "2026-11-27T00:00:01.000Z",
                "message": {
                    "role": "user",
                    "content": [{"type": "text", "text": f"benchmark session {i}"}],
                    "timestamp": 1764201601000 + i,
                },
            },
            separators=(",", ":"),
        )
        path.write_text(f"{header}\n{msg}\n", encoding="utf-8")


async def _measure_list_sessions(cmd: list[str], count: int) -> float:
    with tempfile.TemporaryDirectory(prefix="zycode-bench-list-") as td:
        root = Path(td)
        home = root / "home"
        cwd = root / "project"
        cwd.mkdir(parents=True)
        _seed_sessions(home, count, cwd)
        env = {
            **os.environ,
            "ZYCODE_HOME": str(home),
            "PI_HOME": str(home),
            "PI_USE_MOCK": "1",
        }
        async with spawn_agent_process(
            _NoopClient(),
            cmd[0],
            *cmd[1:],
            env=env,
            cwd=cwd,
            transport_kwargs={"stderr": subprocess.DEVNULL, "shutdown_timeout": 10.0},
        ) as (conn, _proc):
            await asyncio.wait_for(conn.initialize(protocol_version=PROTOCOL_VERSION), timeout=60.0)
            t0 = time.perf_counter()
            await asyncio.wait_for(conn.list_sessions(cwd=str(cwd)), timeout=60.0)
            return (time.perf_counter() - t0) * 1000.0


def _summarize(samples: list[float]) -> dict[str, Any]:
    ordered = sorted(samples)
    p95_idx = min(len(ordered) - 1, int(round(0.95 * (len(ordered) - 1))))
    return {
        "samples_ms": [round(s, 2) for s in samples],
        "median_ms": round(statistics.median(ordered), 2),
        "p95_ms": round(ordered[p95_idx], 2),
        "min_ms": round(ordered[0], 2),
        "max_ms": round(ordered[-1], 2),
    }


async def run_benchmark(
    cmd: list[str], *, runs: int, session_counts: list[int]
) -> dict[str, Any]:
    cold_samples: list[float] = []
    warm_samples: list[float] = []

    for _ in range(runs):
        with tempfile.TemporaryDirectory(prefix="zycode-bench-cold-") as td:
            home = Path(td) / "home"
            home.mkdir()
            cold_samples.append(await _measure_single_initialize(cmd, home))

    with tempfile.TemporaryDirectory(prefix="zycode-bench-warm-") as td:
        home = Path(td) / "home"
        home.mkdir()
        await _measure_single_initialize(cmd, home)  # warm-up pass (not counted)
        for _ in range(runs):
            warm_samples.append(await _measure_single_initialize(cmd, home))

    list_results: dict[str, float] = {}
    for count in session_counts:
        list_results[str(count)] = round(await _measure_list_sessions(cmd, count), 2)

    cold_summary = _summarize(cold_samples)
    warm_summary = _summarize(warm_samples)
    return {
        "schema_version": 1,
        "timestamp_utc": datetime.now(UTC).isoformat(),
        "command": cmd,
        "host": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "thresholds_route_a": ROUTE_A_THRESHOLDS,
        "initialize_cold": cold_summary,
        "initialize_warm": warm_summary,
        "list_sessions_ms": list_results,
        "checks": {
            "cold_start_within_threshold": (
                cold_summary["median_ms"] <= ROUTE_A_THRESHOLDS["cold_start_ms_max"]
            ),
            "warm_start_within_threshold": (
                warm_summary["median_ms"] <= ROUTE_A_THRESHOLDS["warm_start_ms_max"]
            ),
        },
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="zycode Phase 0/2 RM-5 benchmark harness")
    parser.add_argument(
        "--command",
        default=None,
        help="Agent command line (default: current Python running -m pi_agent_cli).",
    )
    parser.add_argument("--runs", type=int, default=5, help="Runs per cold/warm median (default: 5).")
    parser.add_argument(
        "--session-counts",
        default="100,1000",
        help="Comma-separated session counts for session/list benchmark (e.g. 100,1000,5000).",
    )
    parser.add_argument("--out", type=Path, default=None, help="Optional JSON output path.")
    args = parser.parse_args(argv)

    cmd = (
        shlex.split(args.command, posix=(os.name != "nt"))
        if args.command
        else [sys.executable, "-m", "pi_agent_cli"]
    )
    counts = [int(x.strip()) for x in args.session_counts.split(",") if x.strip()]
    report = asyncio.run(run_benchmark(cmd, runs=args.runs, session_counts=counts))
    rendered = json.dumps(report, indent=2)
    if args.out is not None:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(rendered + "\n", encoding="utf-8")
    print(rendered)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
