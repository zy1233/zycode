#!/usr/bin/env python3
"""Sum up several rounds of ``harness_trial.py`` and compare the programs.

    python3 scripts/harness_rounds.py ROUND1 ROUND2 ... --leave-out TASK --json OUT.json

Each ROUND is an ``--out`` folder of ``harness_trial.py``. The rules are the ones that the plan
fixed before the runs:

- Cost for each pass = the cost of all runs / the number of passes. A failed run costs too.
- The intervals (95%) resample the tasks in pairs, 10,000 times. All runs of one task stay together,
  because runs of the same task are alike. The gap of the pass rates is a whole number of passes,
  so its interval is worked out exactly when every task has as many runs: at a limit such as 0,
  random draws would answer differently from one start value to the next.
- A run that the provider cut off, because the key had no money left, does not count, even when
  the results say so: those of 2026-12-27 do.
- A task counts in a round only when every program has a counted result there. The others are
  listed, not guessed.

``--no-pass ROUND:TASK:PROGRAM`` takes a pass away (a lookup of the answer): its cost stays. ROUND
counts from 1, and ``*`` stands for every round, or for every program. ``--leave-out`` drops a
task for every program. Use them again with other rules to see whether a decision changes the
result.

``--programs new old`` compares other programs, such as the builds of ``harness_trial.py --build``.
The first one stands before the "/" in the pairs. ``requests`` in the JSON file is the ratio of
the model requests, with its interval.

An interval that contains 1 (ratio) or 0 (difference) shows no difference between the programs.
"""

from __future__ import annotations

import argparse
import json
import random
import sys
from collections.abc import Callable, Iterable
from itertools import combinations
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
from model_count_proxy import account_refused

PROGRAMS: tuple[str, ...] = ("zycode", "pi", "mcode")
PAIRS: tuple[tuple[str, str], ...] = (("zycode", "mcode"), ("zycode", "pi"), ("pi", "mcode"))
SUMS = ("cost", "requests", "input", "cached", "output", "agent_seconds")
SAMPLES = 10_000
SEED = 20261227
# The limit of the plan for "not worse": 5 percentage points.
MARGIN = -0.05
# The numbers of one program in a row of ``compare``; those of the other one follow.
SIDE = 5

Run = dict[str, Any]
Table = dict[str, dict[str, list[Run]]]  # task -> program -> the runs of all rounds


class Problem(RuntimeError):
    """The input cannot be summed up."""


def cut_off(folder: Path) -> set[str]:
    """The runs with a request that the provider refused because of the key."""
    log = folder / "requests.jsonl"
    lines = log.read_text("utf-8").splitlines() if log.exists() else []
    records = [json.loads(line) for line in lines]
    return {r["run"] for r in records if account_refused(r.get("status"), r.get("error") or "")}


def load(folders: list[Path], leave_out: Iterable[str] = ()) -> tuple[Table, list[str]]:
    """The counted runs by task and program, and what was left out because a result is missing."""
    table: Table = {}
    dropped: list[str] = []
    skip = set(leave_out)
    seen: set[str] = set()
    for number, folder in enumerate(folders, 1):
        rounds: dict[str, dict[str, Run]] = {}
        refused = cut_off(folder)
        for run in json.loads((folder / "results.json").read_text("utf-8"))["runs"]:
            seen.add(run["task"])
            if run["counted"] and run["task"] not in skip and run["run"] not in refused:
                # The first counted result stays, as in harness_trial.py.
                rounds.setdefault(run["task"], {}).setdefault(
                    run["program"], {**run, "round": number}
                )
        for task, runs in rounds.items():
            if set(runs) != set(PROGRAMS):
                dropped.append(f"round {number}: {task}")
                continue
            for program, run in runs.items():
                table.setdefault(task, {p: [] for p in PROGRAMS})[program].append(run)
    if unknown := skip - seen:
        raise Problem(f"no such task: {', '.join(sorted(unknown))}")
    return dict(sorted(table.items())), dropped


def take_away(table: Table, rules: Iterable[str]) -> list[str]:
    """Turn passes into failures. A rule that meets no pass is a mistake, so it stops the script."""
    taken = []
    for rule in rules:
        number, task, program = rule.split(":")
        hits = [
            run
            for name in PROGRAMS
            if program in ("*", name)
            for run in table.get(task, {}).get(name, [])
            if number in ("*", str(run["round"])) and run["passed"]
        ]
        if not hits:
            raise Problem(f"no pass to take away for {rule}")
        for run in hits:
            run["passed"] = False
            taken.append(f"round {run['round']}: {task}, {run['program']}")
    return taken


def passes(runs: Iterable[Run]) -> int:
    return sum(bool(run["passed"]) for run in runs)


def interval(values: list[float]) -> tuple[float, float]:
    ordered = sorted(values)
    last = len(ordered) - 1
    return ordered[round(0.025 * last)], ordered[round(0.975 * last)]


def exact_gap(gaps: list[int], runs: int) -> tuple[float, float]:
    """The interval of the pass rate gap over every way to draw the tasks, not a sample of them.

    ``gaps``: for each task, the passes of one program less those of the other. ``runs``: of one
    program, for each task.
    """
    chances = {0: 1.0}
    for _ in gaps:
        after: dict[int, float] = {}
        for total, chance in chances.items():
            for gap in gaps:
                after[total + gap] = after.get(total + gap, 0.0) + chance / len(gaps)
        chances = after
    limits = []
    for level in (0.025, 0.975):
        below = 0.0
        for total in sorted(chances):
            below += chances[total]
            if below >= level:
                limits.append(total / (runs * len(gaps)))
                break
    return limits[0], limits[1]


def compare(table: Table, a: str, b: str, samples: int = SAMPLES) -> dict[str, Any]:
    """``a`` against ``b``: the ratios of cost and weighted tokens, and the gap in passes."""
    rows = [
        tuple(
            float(value)
            for program in (a, b)
            for value in (
                sum(run["cost"] for run in runs[program]),
                passes(runs[program]),
                len(runs[program]),
                sum(weighted(run) for run in runs[program]),
                sum(run["requests"] for run in runs[program]),
            )
        )
        for runs in table.values()
    ]

    def cost(s: list[float]) -> float:
        return s[0] / s[SIDE]

    def requests(s: list[float]) -> float:
        return s[4] / s[SIDE + 4]

    def for_each_pass(s: list[float], what: int) -> float:
        # Without a pass there is no finite price: worst for the one that never passes.
        if not s[1]:
            return float("inf")
        return (s[what] / s[1]) / (s[SIDE + what] / s[SIDE + 1]) if s[SIDE + 1] else 0.0

    def cost_per_pass(s: list[float]) -> float:
        return for_each_pass(s, 0)

    def weighted_per_pass(s: list[float]) -> float:
        return for_each_pass(s, 3)

    def gap(s: list[float]) -> float:
        return s[1] / s[2] - s[SIDE + 1] / s[SIDE + 2]

    measures: dict[str, Callable[[list[float]], float]] = {
        "cost": cost,
        "requests": requests,
        "cost_per_pass": cost_per_pass,
        "weighted_per_pass": weighted_per_pass,
        "pass_rate_gap": gap,
    }
    chance = random.Random(SEED)
    drawn: dict[str, list[float]] = {name: [] for name in measures}
    for _ in range(samples):
        picked = [sum(column) for column in zip(*chance.choices(rows, k=len(rows)), strict=True)]
        for name, measure in measures.items():
            drawn[name].append(measure(picked))
    whole = [sum(column) for column in zip(*rows, strict=True)]
    found: dict[str, Any] = {
        name: {"value": measure(whole), "interval": interval(drawn[name])}
        for name, measure in measures.items()
    }
    sizes = {len(runs[program]) for runs in table.values() for program in (a, b)}
    if len(sizes) == 1:
        gaps = [passes(runs[a]) - passes(runs[b]) for runs in table.values()]
        found["pass_rate_gap"]["interval"] = exact_gap(gaps, sizes.pop())
    found["verdict"] = verdict(
        found["cost_per_pass"]["interval"], found["pass_rate_gap"]["interval"]
    )
    return found


def verdict(price: tuple[float, float], gap: tuple[float, float]) -> str:
    """The table of the plan. "worse" wins when two lines fit."""
    if price[0] > 1 or gap[1] < MARGIN:
        return "worse"
    if price[1] < 1:
        return "better" if gap[0] > MARGIN else "cheaper, equal quality not shown"
    return "no difference shown"


def weighted(run: Run) -> float:
    """The weighted tokens of the MiniMax Code report: input + 0.2 cached + 4 output."""
    return run["input"] - run["cached"] + 0.2 * run["cached"] + 4 * run["output"]


def programs(table: Table) -> dict[str, dict[str, Any]]:
    found = {}
    for program in PROGRAMS:
        runs = [run for by_program in table.values() for run in by_program[program]]
        won = passes(runs)
        sums = {name: sum(run[name] or 0 for run in runs) for name in SUMS}
        rounds = sorted({run["round"] for run in runs})
        found[program] = {
            "runs": len(runs),
            "passes": won,
            "pass_rate": won / len(runs),
            "cost_per_pass": sums["cost"] / won if won else None,
            "weighted_tokens": sum(weighted(run) for run in runs),
            "upper_limits": sum(run.get("cost_at_most") or 0 for run in runs),
            "timeouts": sum("Timeout" in (run["error"] or "") for run in runs),
            "by_round": {
                number: {
                    "passes": passes(r for r in runs if r["round"] == number),
                    "runs": sum(r["round"] == number for r in runs),
                    "cost": sum(r["cost"] for r in runs if r["round"] == number),
                }
                for number in rounds
            },
            **sums,
        }
    return found


def influence(table: Table, a: str, b: str) -> list[tuple[str, float]]:
    """The ratio of the costs without one task, for the two tasks that move it most."""

    def ratio(tasks: Iterable[str]) -> float:
        kept = list(tasks)
        one, two = (sum(r["cost"] for t in kept for r in table[t][p]) for p in (a, b))
        return one / two

    if len(table) < 2:
        return []
    whole = ratio(table)
    without = [(task, ratio(t for t in table if t != task)) for task in table]
    return sorted(without, key=lambda item: -abs(item[1] - whole))[:2]


def all_passed(table: Table) -> dict[str, Any]:
    """The cost of the runs where all programs passed the same task in the same round."""
    cost = dict.fromkeys(PROGRAMS, 0.0)
    count = 0
    for runs in table.values():
        for trio in zip(*(runs[p] for p in PROGRAMS), strict=True):
            if all(run["passed"] for run in trio):
                count += 1
                for run in trio:
                    cost[run["program"]] += run["cost"]
    return {"runs_each": count, "cost": cost}


def summed_up(folders: list[Path], leave_out: list[str], no_pass: list[str]) -> dict[str, Any]:
    table, dropped = load(folders, leave_out)
    if not table:
        raise Problem("no task has a counted result for every program")
    taken = take_away(table, no_pass)
    return {
        "rounds": [folder.name for folder in folders],
        "left_out": leave_out,
        "passes_taken_away": taken,
        "not_complete": dropped,
        "programs": programs(table),
        "pairs": {
            f"{a}/{b}": {**compare(table, a, b), "influence": influence(table, a, b)}
            for a, b in PAIRS
        },
        "all_passed": all_passed(table),
        "tasks": {
            task: {
                program: {
                    "passes": passes(rows),
                    "runs": len(rows),
                    "passed": [bool(row["passed"]) for row in rows],
                    **{name: sum(row[name] or 0 for row in rows) / len(rows) for name in SUMS},
                }
                for program, rows in runs.items()
            }
            for task, runs in table.items()
        },
    }


def text(found: dict[str, Any]) -> str:
    """The tables of the report, in Markdown."""
    by_program = found["programs"]
    lines = [
        f"Rounds: {', '.join(found['rounds'])}. Tasks: {len(found['tasks'])}.",
        *(f"Left out: {task}" for task in found["left_out"]),
        *(f"Pass taken away: {what}" for what in found["passes_taken_away"]),
        *(f"Not complete, so not counted: {what}" for what in found["not_complete"]),
        "",
        "| Program | Passed | Rate | Cost, $ | Cost per pass, $ | Requests | Input not cached "
        "| Cached | Output | Weighted tokens | Time, min | Timeouts |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for name, p in by_program.items():
        per_pass = "-" if p["cost_per_pass"] is None else f"{p['cost_per_pass']:.5f}"
        lines.append(
            f"| {name} | {p['passes']}/{p['runs']} | {p['pass_rate']:.1%} | {p['cost']:.4f} "
            f"| {per_pass} | {p['requests']:,} | {p['input'] - p['cached']:,} | {p['cached']:,} "
            f"| {p['output']:,} | {p['weighted_tokens']:,.0f} | {p['agent_seconds'] / 60:.0f} "
            f"| {p['timeouts']} |"
        )
    rounds = list(next(iter(by_program.values()))["by_round"])
    line = "| --- |" + " ---: |" * len(by_program)
    lines += [
        "",
        "| Round | " + " | ".join(by_program) + " |",
        line,
    ]
    for number in rounds:
        cells = [p["by_round"][number] for p in by_program.values()]
        lines.append(
            f"| {number} | "
            + " | ".join(f"{c['passes']}/{c['runs']}, ${c['cost']:.4f}" for c in cells)
            + " |"
        )
    lines += [
        "",
        "| Pair | Cost per pass | 95% | Cost | 95% | Weighted tokens per pass | 95% "
        "| Pass rate gap | 95% | Verdict |",
        "| --- | ---: | --- | ---: | --- | ---: | --- | ---: | --- | --- |",
    ]
    for name, pair in found["pairs"].items():
        cells = []
        for measure in ("cost_per_pass", "cost", "weighted_per_pass"):
            low, high = pair[measure]["interval"]
            cells += [f"{pair[measure]['value']:.2f}", f"{low:.2f} to {high:.2f}"]
        low, high = pair["pass_rate_gap"]["interval"]
        cells += [
            f"{pair['pass_rate_gap']['value']:+.1%}",
            f"{low:+.1%} to {high:+.1%}",
            pair["verdict"],
        ]
        lines.append(f"| {name} | " + " | ".join(cells) + " |")
    lines += [""]
    for name, pair in found["pairs"].items():
        low, high = pair["requests"]["interval"]
        ratio = pair["requests"]["value"]
        lines.append(f"- Requests {name}: {ratio:.2f} (95%: {low:.2f} to {high:.2f}).")
    for name, pair in found["pairs"].items() if len(found["tasks"]) > 1 else ():
        told = ", ".join(f"{ratio:.2f} without {task}" for task, ratio in pair["influence"])
        lines.append(f"- Cost {name}: {told}.")
    same = found["all_passed"]
    costs = ", ".join(f"{name} ${cost:.4f}" for name, cost in same["cost"].items())
    lines += [f"- All passed the same task in {same['runs_each']} cases: {costs}."]
    lines += [
        "",
        "| Task | " + " | ".join(by_program) + " |",
        line,
    ]
    for task, cells_of in found["tasks"].items():
        lines.append(
            f"| {task} | "
            + " | ".join(
                f"{c['passes']}/{c['runs']}, ${c['cost']:.4f}, {c['requests']:.0f} req."
                for c in cells_of.values()
            )
            + " |"
        )
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    global PROGRAMS, PAIRS
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    parser.add_argument("rounds", nargs="+", type=Path, help="the --out folders, first round first")
    parser.add_argument("--leave-out", action="append", default=[], metavar="TASK")
    parser.add_argument("--no-pass", action="append", default=[], metavar="ROUND:TASK:PROGRAM")
    parser.add_argument("--programs", nargs="+", metavar="NAME", help="in place of the three")
    parser.add_argument("--json", type=Path, help="write the numbers to this file as well")
    args = parser.parse_args(argv)
    if args.programs:
        PROGRAMS = tuple(args.programs)
        PAIRS = tuple(combinations(PROGRAMS, 2))
    try:
        found = summed_up(args.rounds, args.leave_out, args.no_pass)
    except (Problem, OSError) as error:
        print(f"harness_rounds: {error}", file=sys.stderr)
        return 1
    if args.json:
        args.json.write_text(json.dumps(found, indent=1, ensure_ascii=False) + "\n", "utf-8")
    print(text(found), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
