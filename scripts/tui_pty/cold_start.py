"""Cold start of zypi: in-process pi-rust against the `pi-rust` ACP child process.

The Phase 3 exit gate asks for this comparison (spec 2026-12-15, section 6.5). Each run starts
zypi in a pseudo terminal with the mock model (`PI_USE_MOCK=1`) in a new scratch home, and
measures three things:

- ``welcome``: the time from the start of zypi until the welcome page is on the screen.
- ``reply``: the time from the start of zypi until the first mock reply is on the screen. The
  script types ``hello`` as soon as the welcome page shows, so this includes the start of the
  agent, a new session and one turn.
- ``rss``: the resident memory of zypi and all its child processes after that reply (Linux
  ``/proc``; the sum of ``VmRSS``).

Usage::

    python3 scripts/tui_pty/cold_start.py --zypi tui/target/release-dist/zypi \\
        --pi-rust crates/target/release/pi-rust --runs 15

The runs of the two modes alternate, so a change in the load of the machine touches both. The
first run of each mode is a warm-up of the file cache and is not counted. The script prints one
line for each run and, at the end, the median and the range of each mode.
"""

from __future__ import annotations

import argparse
import re
import statistics
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import pty_term as pt
import zypi_env as env

WELCOME = r"Thanks for trying zypi"
REPLY = r"Hello from mock"


def wait_fine(term: pt.Term, pattern: str, timeout: float) -> bool:
    """``Term.wait_for`` reads for 0.1 s before each look; this one looks every 2 ms."""
    regex = re.compile(pattern)
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        term.pump(0.002)
        if regex.search(term.text()):
            return True
        if term.eof and term.proc.poll() is not None:
            break
    return bool(regex.search(term.text()))


def rss_kib(pid: int) -> int:
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1])
    except OSError:
        pass
    return 0


def one_run(zypi: str, mode: str, pi_rust: str) -> dict[str, float]:
    root = env.scratch("pi-cold-")
    (root / "home" / "agent.toml").write_text(
        '[model]\nprovider = "mock"\nid = "mock-a"\n', encoding="utf-8"
    )
    extra = {"PI_USE_MOCK": "1", "ZYCODE_ENGINE": "rust"}
    if mode == "in-process":
        extra["ZYCODE_AGENT_TRANSPORT"] = "in-process"
    else:
        extra["ZYCODE_AGENT_TRANSPORT"] = "acp"
        extra["ZYCODE_RUST_AGENT_BIN"] = pi_rust
    run_env = env.base_env(root, **extra)
    start = time.monotonic()
    term = pt.Term([zypi], run_env, cwd=str(root / "work"))
    try:
        if not wait_fine(term, WELCOME, 30):
            raise RuntimeError(f"{mode}: no welcome page\n{term.text()}")
        welcome = time.monotonic() - start
        term.type("hello\r", delay=0)
        if not wait_fine(term, REPLY, 30):
            raise RuntimeError(f"{mode}: no mock reply\n{term.text()}")
        reply = time.monotonic() - start
        pids = [term.proc.pid, *pt.descendants(term.proc.pid)]
        if mode == "in-process" and len(pids) != 1:
            raise RuntimeError(f"in-process run has child processes: {pids}")
        if mode == "acp" and not any("pi-rust" in pt.cmdline(p) for p in pids[1:]):
            raise RuntimeError(f"ACP run has no pi-rust child: {pids}")
        rss = sum(rss_kib(p) for p in pids) / 1024
        return {"welcome": welcome, "reply": reply, "rss": rss, "procs": len(pids)}
    finally:
        term.kill_group()
        term.wait_exit(5)
        pt.kill_marked(env.marker(root))
        env.remove(root)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--zypi", help="the zypi program (default: as find_zypi)")
    ap.add_argument("--pi-rust", required=True, help="the pi-rust program for the ACP mode")
    ap.add_argument("--runs", type=int, default=15, help="counted runs of each mode")
    args = ap.parse_args()
    zypi = env.find_zypi(args.zypi)
    pi_rust = str(Path(args.pi_rust).resolve())
    modes = ("in-process", "acp")
    results: dict[str, list[dict[str, float]]] = {m: [] for m in modes}
    for i in range(args.runs + 1):
        for mode in modes:
            r = one_run(zypi, mode, pi_rust)
            tag = "warm-up" if i == 0 else f"run {i}"
            print(
                f"{tag:>8} {mode:>10}: welcome {r['welcome'] * 1000:6.0f} ms  "
                f"reply {r['reply'] * 1000:6.0f} ms  rss {r['rss']:6.1f} MiB  "
                f"procs {r['procs']:.0f}",
                flush=True,
            )
            if i:
                results[mode].append(r)
    print()
    for mode in modes:
        rows = results[mode]
        parts = []
        for key, unit, scale in (("welcome", "ms", 1000), ("reply", "ms", 1000), ("rss", "MiB", 1)):
            values = [r[key] * scale for r in rows]
            parts.append(
                f"{key} median {statistics.median(values):.1f} {unit} "
                f"(min {min(values):.1f}, max {max(values):.1f})"
            )
        print(f"{mode:>10} ({len(rows)} runs): " + "; ".join(parts))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
