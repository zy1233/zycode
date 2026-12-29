"""``scripts/replay_check.py``: did the earlier thinking go back to the model?"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import replay_check


def saved(folder: Path, *, on_carries: int = 9, on_arrives: float = 1.0, off_carries: int = 0):
    """One round with a run of six requests for each side. The first thinking is in request 1."""
    folder.mkdir()
    runs, lines = [], []
    for program, carries, arrives in (("off", off_carries, 0.0), ("on", on_carries, on_arrives)):
        name = f"task--{program}--1"
        runs.append({"run": name, "counted": True})
        thought, held, tokens = 0, 0, 0.0
        for n in range(6):
            text = 400 * (n + 1) + 40 * n * n
            sends = 0 < n <= carries
            tokens = text / 4 + (arrives * thought if sends else 0)
            held = 4 * thought if sends else 0
            reasoning = 1500 + 370 * (n * 5 % 7)
            lines.append(
                {
                    "run": name,
                    "time": n,
                    "messages": 2 + 2 * n,
                    "characters": text + held,
                    "replayed_messages": n if sends else 0,
                    "replayed_characters": held,
                    "input": round(tokens),
                    "output": reasoning + 20,
                    "reasoning": reasoning,
                }
            )
            thought += reasoning
    (folder / "results.json").write_text(json.dumps({"runs": runs}), "utf-8")
    (folder / "requests.jsonl").write_text("\n".join(map(json.dumps, lines)), "utf-8")
    return str(folder)


def test_both_sides_are_as_they_should_be(tmp_path, capsys) -> None:
    assert replay_check.main([saved(tmp_path / "r")]) == 0
    said = capsys.readouterr().out
    assert "on: 1 runs, 5 of 5 later requests carry thinking" in said
    assert "token: 1.0" in said
    assert "off: 1 runs, 0 of 5 later requests" in said


@pytest.mark.parametrize(
    "wrong",
    [
        {"on_carries": 2},  # zycode gave up after a refusal
        {"on_arrives": 0.0},  # the provider drops the text
        {"off_carries": 9},  # the other side has it too
    ],
)
def test_a_side_that_is_not_what_it_says_is_a_problem(tmp_path, capsys, wrong) -> None:
    assert replay_check.main([saved(tmp_path / "r", **wrong)]) == 1
    assert "PROBLEM" in capsys.readouterr().out
