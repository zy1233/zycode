"""The sums and intervals over several rounds of the harness comparison."""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import harness_rounds as rounds


def run(task: str, program: str, passed: bool = True, cost: float = 1.0, **more: Any) -> dict:
    return {
        "run": f"{task}--{program}--1",
        "task": task,
        "program": program,
        "counted": True,
        "passed": passed,
        "error": None,
        "cost": cost,
        "cost_at_most": 0,
        "requests": 2,
        "input": 100,
        "cached": 60,
        "output": 10,
        "agent_seconds": 30.0,
        **more,
    }


def trio(task: str, costs: tuple[float, float, float], **more: Any) -> list[dict]:
    return [run(task, p, cost=c, **more) for p, c in zip(rounds.PROGRAMS, costs, strict=True)]


def saved(folder: Path, runs: list[dict]) -> Path:
    folder.mkdir()
    (folder / "results.json").write_text(json.dumps({"runs": runs}), "utf-8")
    return folder


def test_a_failed_run_costs_and_gives_no_pass(tmp_path: Path) -> None:
    one = saved(tmp_path / "one", trio("a", (1, 2, 4)) + trio("b", (3, 2, 4), passed=False))
    found = rounds.summed_up([one], [], [])
    assert found["programs"]["zycode"]["cost_per_pass"] == 4
    assert found["programs"]["zycode"]["pass_rate"] == 0.5
    assert found["pairs"]["zycode/mcode"]["cost_per_pass"]["value"] == 0.5
    assert found["all_passed"] == {"runs_each": 1, "cost": {"zycode": 1, "pi": 2, "mcode": 4}}


def test_the_rounds_add_up_and_a_task_that_is_not_complete_is_named(tmp_path: Path) -> None:
    one = saved(tmp_path / "one", trio("a", (1, 1, 1)) + trio("b", (1, 1, 1)))
    two = saved(tmp_path / "two", trio("a", (2, 1, 1)) + trio("b", (9, 9, 9))[:2])
    found = rounds.summed_up([one, two], [], [])
    assert found["not_complete"] == ["round 2: b"]
    assert found["programs"]["zycode"]["cost"] == 4
    assert found["programs"]["zycode"]["by_round"][2] == {"passes": 1, "runs": 1, "cost": 2}
    assert found["tasks"]["a"]["zycode"]["runs"] == 2
    assert found["tasks"]["a"]["zycode"]["cost"] == 1.5
    assert found["tasks"]["b"]["zycode"]["runs"] == 1


def test_only_the_first_counted_result_of_a_round_stays(tmp_path: Path) -> None:
    broken = run("a", "zycode", cost=7, counted=False)
    again = run("a", "zycode", cost=8)
    one = saved(tmp_path / "one", [broken, *trio("a", (1, 1, 1)), again])
    assert rounds.summed_up([one], [], [])["programs"]["zycode"]["cost"] == 1


def test_a_run_that_the_provider_cut_off_does_not_count(tmp_path: Path) -> None:
    one = saved(tmp_path / "one", trio("a", (1, 1, 1)) + trio("b", (1, 1, 1)))
    records = [
        {"run": "a--pi--1", "status": 400, "error": "too long"},
        {"run": "a--zycode--1", "status": 200},
        {"run": "b--pi--1", "status": 403, "error": "Key limit exceeded (weekly limit)"},
    ]
    (one / "requests.jsonl").write_text("\n".join(map(json.dumps, records)), "utf-8")
    found = rounds.summed_up([one], [], [])
    assert list(found["tasks"]) == ["a"]
    assert found["not_complete"] == ["round 1: b"]


def test_a_task_can_be_left_out_for_every_program(tmp_path: Path) -> None:
    one = saved(tmp_path / "one", trio("a", (1, 1, 1)) + trio("b", (5, 5, 5)))
    found = rounds.summed_up([one], ["b"], [])
    assert list(found["tasks"]) == ["a"]
    assert found["left_out"] == ["b"]
    with pytest.raises(rounds.Problem, match="no such task: c"):
        rounds.summed_up([one], ["c"], [])


def test_a_pass_that_is_taken_away_keeps_its_cost(tmp_path: Path) -> None:
    one = saved(tmp_path / "one", trio("a", (1, 1, 1)) + trio("b", (1, 1, 1)))
    two = saved(tmp_path / "two", trio("a", (1, 1, 1)) + trio("b", (1, 1, 1)))
    found = rounds.summed_up([one, two], [], ["2:a:pi"])
    assert found["passes_taken_away"] == ["round 2: a, pi"]
    assert found["programs"]["pi"]["passes"] == 3
    assert found["programs"]["pi"]["cost"] == 4
    assert found["programs"]["zycode"]["passes"] == 4
    every = rounds.summed_up([one, two], [], ["*:b:*"])
    assert [p["passes"] for p in every["programs"].values()] == [2, 2, 2]
    with pytest.raises(rounds.Problem, match="no pass to take away for 1:c:pi"):
        rounds.summed_up([one], [], ["1:c:pi"])


def test_the_interval_is_narrow_when_every_task_agrees_and_wide_when_not(tmp_path: Path) -> None:
    same = [r for i in range(12) for r in trio(f"t{i}", (1 + i, 1 + i, 2 + 2 * i))]
    pair = rounds.summed_up([saved(tmp_path / "same", same)], [], [])["pairs"]["zycode/mcode"]
    assert pair["cost"]["interval"] == pytest.approx((0.5, 0.5))
    assert pair["verdict"] == "better"

    mixed = [r for i in range(12) for r in trio(f"t{i}", (1, 1, 4) if i % 2 else (4, 1, 1))]
    pair = rounds.summed_up([saved(tmp_path / "mixed", mixed)], [], [])["pairs"]["zycode/mcode"]
    low, high = pair["cost"]["interval"]
    assert 0.3 < low < 0.6
    assert 1.7 < high < 3
    assert pair["cost"]["value"] == 1
    assert pair["verdict"] == "no difference shown"


def test_fewer_passes_make_a_pass_dearer(tmp_path: Path) -> None:
    runs = trio("a", (1, 1, 1)) + trio("b", (1, 1, 1))
    runs[5]["passed"] = False
    pair = rounds.summed_up([saved(tmp_path / "one", runs)], [], [])["pairs"]["zycode/mcode"]
    assert pair["cost"]["value"] == 1
    assert pair["cost_per_pass"]["value"] == 0.5
    assert pair["weighted_per_pass"]["value"] == 0.5
    assert pair["pass_rate_gap"]["value"] == 0.5
    assert pair["pass_rate_gap"]["interval"] == (0, 1)


def test_the_gap_of_the_passes_is_exact() -> None:
    # Two tasks, one pass more in one of them: the draws give 0, 1, 1 and 2 passes, a quarter each.
    assert rounds.exact_gap([1, 0], runs=1) == (0, 1)
    # 200 draws of 200 tasks that all agree leave no doubt.
    assert rounds.exact_gap([-1] * 200, runs=4) == (-0.25, -0.25)
    # The gaps of 2026-12-28 (24 tasks, 4 runs): zycode less pi. The upper limit is exactly 0
    # (chance of 0 or more: 0.0251), where 10,000 draws gave 0 or -1.0 points by chance.
    gaps = [-1, -2, -1, 1, -2, -2] + [0] * 18
    low, high = rounds.exact_gap(gaps, runs=4)
    assert (round(low * 96), high) == (-14, 0)


def test_the_interval_of_the_gap_does_not_hang_on_the_start_value(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    lost = {"zycode": {0: 1, 1: 2, 2: 1, 4: 2, 5: 2}, "pi": {3: 1}, "mcode": {}}
    folders = []
    for number in range(4):
        runs = [r for i in range(24) for r in trio(f"t{i:02}", (1, 1, 1))]
        for r in runs:
            r["passed"] = number >= lost[r["program"]].get(int(r["task"][1:]), 0)
        folders.append(saved(tmp_path / str(number), runs))
    seen = set()
    for seed in range(6):
        monkeypatch.setattr(rounds, "SEED", seed)
        pair = rounds.summed_up(folders, [], [])["pairs"]["zycode/pi"]
        seen.add(pair["pass_rate_gap"]["interval"])
    assert seen == {(-14 / 96, 0.0)}


def test_the_runs_of_one_task_stay_together(tmp_path: Path) -> None:
    # One task in ten rounds is still one task: nothing to resample, so no narrow interval from it.
    folders = [
        saved(tmp_path / str(n), trio("a", (1, 1, 1)) + trio("b", (3, 1, 1))) for n in range(10)
    ]
    pair = rounds.summed_up(folders, [], [])["pairs"]["zycode/mcode"]
    assert pair["cost"]["interval"] == (1, 3)


def test_the_numbers_are_the_same_each_time(tmp_path: Path) -> None:
    runs = [r for i in range(9) for r in trio(f"t{i}", (1 + i % 3, 2, 1 + i % 4))]
    one = saved(tmp_path / "one", runs)
    assert rounds.summed_up([one], [], []) == rounds.summed_up([one], [], [])


@pytest.mark.parametrize(
    ("price", "gap", "said"),
    [
        ((0.7, 0.9), (-0.04, 0.1), "better"),
        ((0.7, 0.9), (-0.06, 0.1), "cheaper, equal quality not shown"),
        ((0.7, 1.1), (0.01, 0.1), "no difference shown"),
        ((1.1, 1.4), (0.01, 0.1), "worse"),
        ((0.7, 0.9), (-0.3, -0.06), "worse"),
    ],
)
def test_the_verdict_follows_the_table_of_the_plan(
    price: tuple[float, float], gap: tuple[float, float], said: str
) -> None:
    assert rounds.verdict(price, gap) == said


def test_a_program_that_never_passes_has_no_price(tmp_path: Path) -> None:
    runs = trio("a", (1, 1, 1)) + trio("b", (1, 1, 1))
    for r in runs:
        r["passed"] = r["program"] != "mcode"
    found = rounds.summed_up([saved(tmp_path / "one", runs)], [], [])
    assert found["programs"]["mcode"]["cost_per_pass"] is None
    assert found["pairs"]["zycode/mcode"]["cost_per_pass"]["value"] == 0
    assert "| mcode | 0/2 | 0.0% | 2.0000 | - |" in rounds.text(found)


def test_the_weighted_tokens_follow_the_report_of_minimax_code() -> None:
    # 40 not cached, 60 cached x 0.2, 10 output x 4.
    assert rounds.weighted(run("a", "pi")) == 92


def test_the_weighted_tokens_are_compared_for_each_pass(tmp_path: Path) -> None:
    runs = trio("a", (5, 1, 1)) + trio("b", (5, 1, 1))
    for r in runs:
        r["output"] = 33 if r["program"] == "mcode" else 10  # 184 weighted tokens against 92
    pair = rounds.summed_up([saved(tmp_path / "one", runs)], [], [])["pairs"]["zycode/mcode"]
    assert pair["weighted_per_pass"] == {"value": 0.5, "interval": (0.5, 0.5)}


def test_the_task_with_the_most_influence_comes_first(tmp_path: Path) -> None:
    runs = [r for i in range(4) for r in trio(f"t{i}", (1, 1, 1))] + trio("big", (9, 1, 1))
    found = rounds.summed_up([saved(tmp_path / "one", runs)], [], [])
    assert found["pairs"]["zycode/mcode"]["influence"][0] == ("big", 1)


def test_the_command_prints_the_tables_and_writes_the_numbers(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    one = saved(tmp_path / "one", trio("a", (1, 1, 1)) + trio("b", (1, 1, 1)))
    out = tmp_path / "all.json"
    assert rounds.main([str(one), "--no-pass", "1:b:mcode", "--json", str(out)]) == 0
    shown = capsys.readouterr().out
    assert "Pass taken away: round 1: b, mcode" in shown
    assert "| a | 1/1, $1.0000, 2 req. |" in shown
    assert json.loads(out.read_text("utf-8"))["programs"]["mcode"]["passes"] == 1
    assert rounds.main([str(tmp_path / "none")]) == 1
    assert "harness_rounds:" in capsys.readouterr().err


def test_two_builds_are_compared_by_their_requests(tmp_path, monkeypatch, capsys) -> None:
    monkeypatch.setattr(rounds, "PROGRAMS", rounds.PROGRAMS)
    monkeypatch.setattr(rounds, "PAIRS", rounds.PAIRS)
    rows = [run(t, "old", requests=20) for t in "ab"] + [run(t, "new", requests=15) for t in "ab"]
    one, out = saved(tmp_path / "one", rows), tmp_path / "out.json"
    assert rounds.main([str(one), "--programs", "new", "old", "--json", str(out)]) == 0
    pair = json.loads(out.read_text("utf-8"))["pairs"]["new/old"]
    assert pair["requests"] == {"value": 0.75, "interval": [0.75, 0.75]}
    assert pair["cost"]["value"] == 1
    assert "- Requests new/old: 0.75 (95%: 0.75 to 0.75)." in capsys.readouterr().out
