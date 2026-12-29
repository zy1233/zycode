#!/usr/bin/env python3
"""Did the earlier thinking really go back to the model? Reads the logs of ``harness_trial.py``.

    python3 scripts/replay_check.py ROUND1 ROUND2 ... --on on --off off

For ``--on`` the requests after the first thinking of a run must carry thinking (9 of 10: a model
may count a few tokens of thinking and show no text). zycode stops
sending it, with only a line in its own log, when the provider refuses the field; then the run
tests nothing. For ``--off`` no request may carry any.

"Tokens for each thinking token" says what the model got: by how many tokens the next input grows
for one token of a long thought. About 1: the thinking arrives. About 0: it does not, the provider
drops it, or only a summary of the thinking went back. In the comparison of 2026-12-28 it was 1.1
to 1.2 for pi, which sends the thinking back, and 0.1 for zycode, which did not.

Exit status: 0 when both sides are as they should be, else 1.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections import defaultdict
from itertools import pairwise
from pathlib import Path
from statistics import median
from typing import Any

Record = dict[str, Any]
# Below this for ``--on``, or above 1 minus this for ``--off``, the sides are not what they say.
ARRIVED = 0.5
# A thought of so many tokens stands out from what a tool returns.
LONG = 1000
CARRIED = 0.9


def runs_of(folders: list[Path]) -> dict[str, list[Record]]:
    """The answered requests of each counted run, in their order."""
    found: dict[str, list[Record]] = defaultdict(list)
    for folder in folders:
        runs = json.loads((folder / "results.json").read_text("utf-8"))["runs"]
        counted = {run["run"] for run in runs if run["counted"]}
        for line in (folder / "requests.jsonl").read_text("utf-8").splitlines():
            record = json.loads(line)
            if record["run"] in counted and record.get("input") is not None:
                found[record["run"]].append(record)
    return {run: sorted(rows, key=lambda r: r["time"]) for run, rows in found.items()}


def growth(runs: list[list[Record]]) -> float | None:
    """The next input's growth for each token of thinking: the median over the long thoughts.

    The visible answer is taken out. What a tool returned stays in, so the number is a little too
    high on both sides. The median and the long thoughts keep pictures and long files out of it.
    """
    found = []
    for records in runs:
        for one, two in pairwise(records):
            thought = one.get("reasoning") or 0
            # Fewer messages: another conversation (a sub-agent), or the history was cut.
            if thought >= LONG and two["messages"] > one["messages"]:
                seen = (one.get("output") or 0) - thought
                found.append((two["input"] - one["input"] - seen) / thought)
    return median(found) if found else None


def side(runs: dict[str, list[Record]], program: str) -> dict[str, Any]:
    mine = {run: rows for run, rows in runs.items() if run.split("--")[1] == program}
    due = carried = 0
    without = []
    for run, rows in mine.items():
        thought, missed = False, 0
        before = 0
        for record in rows:
            if record["messages"] <= before:
                thought = False  # another conversation (a sub-agent), or the history was cut
            before = record["messages"]
            if thought:
                due += 1
                carried += record["replayed_messages"] > 0
                missed += record["replayed_messages"] == 0
            thought = thought or bool(record.get("reasoning"))
        if missed:
            without.append(f"{run}: {missed} of {len(rows)}")
    return {
        "runs": len(mine),
        "due": due,
        "carried": carried,
        "without": without,
        "growth": growth(list(mine.values())),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    parser.add_argument("rounds", nargs="+", type=Path)
    parser.add_argument("--on", default="on")
    parser.add_argument("--off", default="off")
    args = parser.parse_args(argv)
    runs = runs_of(args.rounds)
    good = True
    for name, wanted in ((args.on, True), (args.off, False)):
        found = side(runs, name)
        slope = found["growth"]
        print(
            f"{name}: {found['runs']} runs, {found['carried']} of {found['due']} later requests "
            "carry thinking, tokens for each thinking token: "
            + ("not known (no long thought yet)" if slope is None else f"{slope:.2f}")
        )
        if not found["due"]:
            good = False
        elif wanted:
            for line in found["without"]:
                print(f"  no thinking in {line} requests")
            good = (
                good
                and found["carried"] >= CARRIED * found["due"]
                and (slope is None or slope > ARRIVED)
            )
        else:
            good = good and not found["carried"] and (slope is None or slope < ARRIVED)
    print("both sides are as they should be" if good else "PROBLEM: the comparison is not valid")
    return 0 if good else 1


if __name__ == "__main__":
    sys.exit(main())
