"""``scripts/harness_trial.py``: which runs count, what is run again, and what is refused.

Docker, Harbor and the provider are not used here.
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import sys
from pathlib import Path
from types import ModuleType, SimpleNamespace
from typing import Any

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "harness_trial.py"


@pytest.fixture
def mod(monkeypatch: pytest.MonkeyPatch) -> ModuleType:
    monkeypatch.setattr(sys, "path", [*sys.path])
    for name in ("model_count_proxy", "answer_lookups"):
        monkeypatch.delitem(sys.modules, name, raising=False)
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
    call = {"name": "bash", "input": {"command": "curl 'https://grep.app/x?q=do+it+all+by+hand'"}}
    (job / "trial" / "agent" / "log.jsonl").write_text(json.dumps(call), encoding="utf-8")
    (tmp_path / "instruction.md").write_text("Do it all by hand.", encoding="utf-8")
    result = mod.outcome(job, [OK, OK], tmp_path)
    assert (result["input"], result["own_count"]["input"]) == (200, 90)
    assert [s["kind"] for s in result["signs"]] == ["search", "task text"]
    assert mod.notes(result) == "look at: search 1, task text 1"


def test_a_transcript_that_nobody_could_read_is_not_called_clean(mod, tmp_path):
    result = mod.outcome(_job(tmp_path, 1.0), [OK])
    assert result["signs"] == []
    assert "not checked for lookups" in mod.notes(result)


def test_the_requests_of_a_run_end_with_it(mod, monkeypatch, tmp_path):
    done: list[str] = []

    class Proxy:
        def url(self, run: str, host: str) -> str:
            return "u"

        def end(self, run: str) -> None:
            done.append("end")

        def settle(self, run: str, limit: float) -> list[dict[str, Any]]:
            done.append(f"settle {limit}")
            return [OK]

    monkeypatch.setattr(
        mod, "run", lambda *a, **k: done.append("run") or SimpleNamespace(returncode=0)
    )
    args = SimpleNamespace(work=tmp_path, limit=9, settle=7)
    limits = {"context_window": 1, "max_output_tokens": 1}
    mod.one_run(Path("harbor"), tmp_path, "pi", Proxy(), "h", args, limits)
    assert done == ["run", "end", "settle 7"]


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


def test_a_paid_model_needs_the_word_of_its_owner_and_a_limit(mod, monkeypatch, capsys):
    monkeypatch.setattr(mod, "start_docker", lambda: pytest.fail("the check came too late"))
    for more in ([], ["--paid"], ["--max-cost", "1"]):
        assert mod.main(["run", "--model", "maker/model", *more]) == 1
        assert "costs money" in capsys.readouterr().out


PRICE = {"prompt": "0.00000007", "completion": "0.00000035", "input_cache_read": "0.000000002"}
OFFERS = [
    {"provider_name": "First", "tag": "one/fast", "context_length": 9, "pricing": PRICE},
    {"provider_name": "Big Two", "tag": "two", "context_length": 5, "pricing": PRICE},
]


def test_the_facts_are_those_of_the_wanted_provider(mod, monkeypatch):
    monkeypatch.setattr(mod, "ask", lambda url, key: {"endpoints": OFFERS})
    args = SimpleNamespace(upstream="u", key_env="K", model="m", provider="big two")
    facts = mod.provider_facts(args)
    assert (facts["tags"], facts["context"]) == (["two"], 5)
    assert facts["price"] == [{"input": 0.07, "cached": 0.002, "output": 0.35}]
    args.provider = "one"
    assert mod.provider_facts(args)["tags"] == ["one/fast"]
    args.provider = "three"
    with pytest.raises(mod.Problem, match="three does not offer m"):
        mod.provider_facts(args)


def test_the_limit_goes_by_the_highest_price_of_a_day(mod):
    night = {**PRICE, "overrides": [{"completion": "0.0000007", "utc_start": "01:00"}]}
    assert mod.highest_price([mod.prices(PRICE), mod.prices(night)]) == (0.07, 0.7)
    assert mod.highest_price([{}]) == (0.0, 0.0)


def test_the_limit_holds_for_every_start_together(mod, monkeypatch, tmp_path):
    lines = [{"run": "check", "cost": 0.1}, {"run": "a", "cost": None, "cost_at_most": 0.05}, {}]
    (tmp_path / "requests.jsonl").write_text("\n".join(map(json.dumps, lines)), encoding="utf-8")
    seen: list[Any] = []

    def proxy(settings: Any, host: str) -> None:
        seen.append(settings)
        raise mod.Problem("far enough")

    ready = {
        "start_docker": lambda: None,
        "bridge_address": lambda: "h",
        "install_harbor": lambda work: work,
        "web_from_a_container": lambda compose, image: [],
        "download_tasks": lambda harbor, work: work,
        "find_task": lambda folder, task: folder,
        "ask": lambda url, key: {"endpoints": OFFERS} if url.endswith("/endpoints") else {},
        "CountProxy": proxy,
    }
    for name, stand_in in ready.items():
        monkeypatch.setattr(mod, name, stand_in)
    argv = ["check", "--model", "m", "--paid", "--max-cost", "0.5", "--provider", "Big Two"]
    assert mod.main([*argv, "--out", str(tmp_path), "--work", str(tmp_path)]) == 1
    (settings,) = seen
    assert (settings.max_cost, settings.spent, settings.price) == (0.5, 0.15, (0.07, 0.35))
    assert settings.more == {"provider": {"only": ["two"], "allow_fallbacks": False}}
    assert (settings.provider, settings.free, settings.per_minute) == ("Big Two", False, 300)


def test_the_table_says_what_was_spent(mod, tmp_path):
    row = {"run": "r1", "task": "a", "program": "pi"}
    records = [{**OK, "cost": 0.02}, {**OK, "cost": 0.01, "looked_up": True}]
    run = {**row, **mod.outcome(_job(tmp_path, 1.0), records)}
    lines = [json.dumps({**r, "run": "r1"}) for r in records] + ['{"run": "check", "cost": 0.004}']
    (tmp_path / "requests.jsonl").write_text("\n".join(lines), encoding="utf-8")
    mod.save(tmp_path, {"facts": {"max_cost": 0.5}, "runs": [run]}, push=False)
    text = (tmp_path / "summary.md").read_text(encoding="utf-8")
    assert "| 90 | 0.0300 |" in text
    assert "Spent in all: $0.0340 of $0.5" in text
    assert "1 cut off, counted from the provider's record" in text


def test_no_key_reaches_harbor_or_a_container(mod, monkeypatch, tmp_path):
    monkeypatch.setenv("OPENROUTER_API_KEY", "secret")
    monkeypatch.setenv("ANTHROPIC_API_KEY", "secret")
    assert "secret" not in mod.quiet().values()
    for program in mod.PROGRAMS:
        argv = _command(mod, program, tmp_path)
        assert argv[argv.index("--base-url") + 1] == "http://h/n/v1"
        assert f"version={mod.PROGRAMS[program]['version']}" in argv


def _command(mod, program: str, work: Path) -> list[str]:
    limits = {"context_window": 262_144, "max_output_tokens": 65_536}
    return mod.command(Path("harbor"), Path("task"), program, "n", "http://h/n/v1", work, limits)


def test_every_program_gets_the_real_size_of_the_context(mod, monkeypatch, tmp_path):
    for program in mod.PROGRAMS:
        argv = _command(mod, program, tmp_path)
        assert "context_window=262144" in argv
        assert not [a for a in argv if a.startswith("limits=")]
        assert ("max_output_tokens=65536" in argv) is (program != "zycode")
    offers = [
        {"context_length": 1_000_000, "max_completion_tokens": None, "supported_parameters": []},
        {"context_length": 262_144, "max_completion_tokens": 9, "supported_parameters": ["tools"]},
    ]
    monkeypatch.setattr(mod, "ask", lambda url, key: {"endpoints": offers})
    args = SimpleNamespace(upstream="u", key_env="K", model="m", provider=None)
    facts = mod.provider_facts(args)
    assert (facts["context"], facts["max_output"], facts["tools"]) == (262_144, 9, False)


def test_a_request_that_ends_late_is_counted_afterwards(mod, tmp_path):
    late = {**OK, "run": "r1", "time": 2.0}
    waiting = {"run": "r1", "time": 2.0, "tries": 1}
    run = {
        "run": "r1",
        "task": "a",
        "program": "pi",
        **mod.outcome(_job(tmp_path, 1.0), [OK, waiting]),
    }
    other = {**run, "run": "r2"}
    assert (run["counted"], run["requests"], run["input"], run["not_counted"]) == (True, 2, 100, 1)
    assert "1 without a token count" in mod.notes(run)
    lines = [{**OK, "run": "r1"}, late, {**OK, "run": "r2"}]
    (tmp_path / "requests.jsonl").write_text("\n".join(map(json.dumps, lines)), encoding="utf-8")
    mod.recount({"runs": [run, other]}, tmp_path)
    assert (run["requests"], run["input"], run["not_counted"]) == (2, 200, 0)
    assert (other["requests"], other["input"]) == (2, 100)  # one line is not in the log


def test_results_of_two_models_do_not_mix(mod, monkeypatch, tmp_path, capsys):
    monkeypatch.setattr(mod, "start_docker", lambda: pytest.fail("the check came too late"))
    text = json.dumps({"facts": {"model": "one:free"}, "runs": []})
    (tmp_path / "results.json").write_text(text, encoding="utf-8")
    assert mod.main(["run", "--model", "two:free", "--out", str(tmp_path)]) == 1
    assert "results of one:free" in capsys.readouterr().out


def test_a_report_changes_no_saved_result(mod, tmp_path, capsys):
    run = {"run": "r1", "task": "a", "program": "pi", **mod.outcome(_job(tmp_path, 1.0), [OK])}
    text = json.dumps({"facts": {}, "runs": [{**run, "signs": ["tbench.ai"]}]})
    (tmp_path / "results.json").write_text(text, encoding="utf-8")
    assert mod.main(["report", "--out", str(tmp_path), "--work", str(tmp_path / "none")]) == 0
    assert "sign: tbench.ai" in capsys.readouterr().out
    assert (tmp_path / "results.json").read_text(encoding="utf-8") == text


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
    assert "| pi | 1 | 1 | 1 | 100 | 50% | 5 | 0 | 90 | 0.0000 |" in text
    assert text.count("| a | pi |") == 2


def test_local_builds_take_the_place_of_the_programs(mod, tmp_path, capsys):
    files = [tmp_path / name for name in ("a", "b")]
    for file in files:
        file.write_text(file.name, encoding="utf-8")
    chosen = mod.local_builds([f"old={files[0]}", f"new={files[1]}"])
    assert list(chosen) == ["old", "new"]
    for wrong in (["old=/no/file"], [f"old={files[0]}"], [f"old={files[0]}", f"old={files[1]}"]):
        with pytest.raises(mod.Problem):
            mod.local_builds(wrong)
    mod.PROGRAMS.clear()
    mod.PROGRAMS.update(chosen)
    argv = _command(mod, "new", tmp_path)
    assert f"program={files[1]}" in argv
    assert f"sha256={hashlib.sha256(b'b').hexdigest()}" in argv
    assert argv[argv.index("--agent") + 1] == "arena_zycode_agent:CustomAgent"
    assert mod.missing({"runs": []}, ["t"]) == [("t", ["old", "new"])]
    assert mod.main(["check", "--model", "m", "--build", "old=/no/file"]) == 1
    assert "PROBLEM: --build needs" in capsys.readouterr().out


def test_one_build_can_get_another_setting(mod, tmp_path):
    file = tmp_path / "a"
    file.write_text("a", encoding="utf-8")
    both = [f"off={file}", f"on={file}"]
    chosen = mod.local_builds(both, ["on:replay_reasoning=true"])
    mod.PROGRAMS.clear()
    mod.PROGRAMS.update(chosen)
    assert "replay_reasoning=true" in _command(mod, "on", tmp_path)
    assert not [a for a in _command(mod, "off", tmp_path) if "replay" in a]
    said = mod.described_builds()
    assert said["on"] == said["off"] + " replay_reasoning=true"
    mod.PROGRAMS["zycode"] = {}
    for wrong in ("x:replay_reasoning=true", "on:other=true", "on:replay_reasoning=1", "on"):
        with pytest.raises(mod.Problem):
            mod.local_builds(both, [wrong])


def _thinks(*entries: dict) -> bytes:
    """A streamed answer with a tool call, and its thinking in ``entries``."""
    call = {"index": 0, "id": "c", "function": {"name": "shell", "arguments": "{}"}}
    deltas = [{"reasoning_details": [e]} for e in entries] + [{"tool_calls": [call]}]
    return b"".join(f"data: {json.dumps({'choices': [{'delta': d}]})}\n\n".encode() for d in deltas)


@pytest.mark.parametrize(
    ("thoughts", "encrypted", "arrives"),
    [
        ([2000], True, True),
        ([300, 2000], True, True),
        ([2000], False, False),
        ([300] * 3, True, None),
    ],
    ids=["arrives", "the second question", "only a summary", "no long thought"],
)
def test_the_checks_see_whether_a_thought_of_the_model_comes_back(
    mod, monkeypatch, thoughts, encrypted, arrives
):
    pieces = [{"type": "reasoning.summary", "summary": s, "index": 0} for s in ("a ", "b")]
    whole = {"type": "reasoning.summary", "summary": "a b", "index": 0}
    blob = [{"type": "reasoning.encrypted", "data": "x" * 50, "index": 0}] if encrypted else []
    left, sent = list(thoughts), []

    def send(proxy, body):
        sent.append(body["messages"])
        return _thinks(*pieces, *blob)

    def settle(run, limit):
        if len(sent[-1]) == 1:
            return [{"input": 50, "reasoning": left.pop(0)}]
        back = sent[-1][1].get("reasoning_details")
        assert back in (None, [whole, *blob])
        return [{"input": 100 + (thoughts[-1] if back and blob else 5 if back else 0)}]

    monkeypatch.setattr(mod, "send", send)
    found = mod.try_the_thinking(SimpleNamespace(settle=settle))
    if arrives is None:
        assert "arrived" not in found
    else:
        assert (found["arrived"] >= mod.THINKING_ARRIVED) is arrives
        assert sent[-1][2] == {"role": "tool", "tool_call_id": "c", "content": "ok"}
        assert found["encrypted"] == (50 if encrypted else 0)
