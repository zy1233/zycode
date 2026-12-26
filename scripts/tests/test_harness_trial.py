"""``scripts/harness_trial.py``: which runs count, what is run again, and what is refused.

Docker, Harbor and the provider are not used here.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path
from types import ModuleType
from typing import Any

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "harness_trial.py"


@pytest.fixture
def mod(monkeypatch: pytest.MonkeyPatch) -> ModuleType:
    monkeypatch.setattr(sys, "path", [*sys.path])
    monkeypatch.delitem(sys.modules, "model_count_proxy", raising=False)
    spec = importlib.util.spec_from_file_location("harness_trial", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


OK = {"time": 1.0, "tries": 1, "status": 200, "input": 100, "cached": 50, "output": 5}
LIMIT = {"time": 2.0, "tries": 5, "status": 429, "error": "busy"}
REFUSED = {"time": 2.0, "tries": 1, "status": 400, "error": "too long"}
STOPPED = {**LIMIT, "stopped": "the provider's daily limit"}


def _job(folder: Path, reward: float | None, failure: str | None = None) -> Path:
    trial = folder / "job" / "trial"
    (trial / "agent").mkdir(parents=True)
    result: dict[str, Any] = {"agent_result": {"n_input_tokens": 90}}
    if reward is not None:
        result["verifier_result"] = {"rewards": {"reward": reward}}
    if failure:
        result["exception_info"] = {"exception_type": failure, "exception_message": "words"}
    (trial / "result.json").write_text(json.dumps(result), encoding="utf-8")
    return folder / "job"


@pytest.mark.parametrize(
    ("reward", "failure", "records", "counted"),
    [
        (1.0, None, [OK], True),
        (0.0, None, [OK], True),
        (0.0, "AgentTimeoutError", [OK], True),
        (0.0, None, [OK, REFUSED], True),
        (1.0, None, [LIMIT, {**OK, "time": 3.0}], True),
        (0.0, None, [OK, LIMIT], False),
        (1.0, None, [STOPPED, {**OK, "time": 3.0}], False),
        (0.0, "ApiRateLimitError", [OK], False),
        (0.0, None, [], False),
        (None, "AgentSetupTimeoutError", [], False),
    ],
)
def test_a_run_counts_when_the_provider_did_not_end_it(
    mod, tmp_path, reward, failure, records, counted
):
    result = mod.outcome(_job(tmp_path, reward, failure), records)
    assert result["counted"] is counted
    assert result["passed"] is (None if reward is None else reward == 1.0)


def test_the_result_has_both_counts_and_the_signs_of_help(mod, tmp_path):
    job = _job(tmp_path, 1.0)
    (job / "trial" / "agent" / "log.txt").write_text("apt install Stockfish", encoding="utf-8")
    result = mod.outcome(job, [OK, OK])
    assert (result["input"], result["own_count"]["input"]) == (200, 90)
    assert result["signs"] == ["stockfish"]


def test_only_runs_without_a_counted_result_run_again(mod):
    runs = [
        {"task": "a", "program": "zycode", "counted": True},
        {"task": "a", "program": "pi", "counted": False},
        *({"task": "b", "program": p, "counted": True} for p in mod.PROGRAMS),
    ]
    assert mod.missing({"runs": runs}, ["a", "b", "c"]) == [
        ("a", ["pi", "mcode"]),
        ("c", ["zycode", "pi", "mcode"]),
    ]


def test_a_paid_model_needs_the_word_of_its_owner(mod, monkeypatch, capsys):
    monkeypatch.setattr(mod, "start_docker", lambda: pytest.fail("the check came too late"))
    assert mod.main(["run", "--model", "maker/model"]) == 1
    assert "costs money" in capsys.readouterr().out


def test_no_key_reaches_harbor_or_a_container(mod, monkeypatch, tmp_path):
    monkeypatch.setenv("OPENROUTER_API_KEY", "secret")
    monkeypatch.setenv("ANTHROPIC_API_KEY", "secret")
    assert "secret" not in mod.quiet().values()
    for program in mod.PROGRAMS:
        argv = mod.command(Path("harbor"), Path("task"), program, "n", "http://h/n/v1", tmp_path)
        assert argv[argv.index("--base-url") + 1] == "http://h/n/v1"
        assert f"version={mod.PROGRAMS[program]['version']}" in argv


def test_containers_trust_what_this_computer_trusts(mod, monkeypatch, tmp_path):
    for name in mod.CA_FILES:
        monkeypatch.delenv(name, raising=False)
    assert json.loads(mod.container_settings(tmp_path).read_text()) == {"services": {"main": {}}}
    bundle = tmp_path / "ca.crt"
    bundle.write_text("x")
    monkeypatch.setenv("SSL_CERT_FILE", str(bundle))
    main = json.loads(mod.container_settings(tmp_path).read_text())["services"]["main"]
    assert main["volumes"] == [f"{bundle.resolve()}:/opt/trial-ca.crt:ro"]
    assert set(main["environment"]) == set(mod.CA_NAMES)


def test_a_task_must_be_there_once(mod, tmp_path):
    for parent in ("one", "two"):
        (tmp_path / parent / "t").mkdir(parents=True)
        (tmp_path / parent / "t" / "task.toml").touch()
    (tmp_path / "one" / "only").mkdir()
    (tmp_path / "one" / "only" / "task.toml").touch()
    assert mod.find_task(tmp_path, "only") == tmp_path / "one" / "only"
    for name in ("t", "none"):
        with pytest.raises(mod.Problem):
            mod.find_task(tmp_path, name)


def test_the_summary_leaves_out_what_does_not_count(mod, tmp_path):
    row = {"task": "a", "program": "pi", "error": None, "stopped": None, "agent_seconds": 1.0}
    good = {**row, **mod.outcome(_job(tmp_path, 1.0), [OK])}
    bad = {**row, **mod.outcome(tmp_path / "none", [LIMIT])}
    text = mod.summary({"facts": {}, "runs": [good, bad]})
    assert "| pi | 1 | 1 | 1 | 100 | 50% | 5 | 0 | 90 |" in text
    assert text.count("| a | pi |") == 2
