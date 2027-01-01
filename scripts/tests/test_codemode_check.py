"""``scripts/codemode_check.py``: what is right, what is a breach, and which sides are valid."""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path
from typing import Any

import pytest

SCRIPTS = Path(__file__).resolve().parents[1]
REPO = SCRIPTS.parent
PI_RUST = REPO / "crates" / "target" / "debug" / "pi-rust"


@pytest.fixture
def mod(monkeypatch: pytest.MonkeyPatch) -> Any:
    monkeypatch.syspath_prepend(str(SCRIPTS))
    for name in ("codemode_check", "harness_trial", "model_count_proxy", "pi_rust_real_check"):
        monkeypatch.delitem(sys.modules, name, raising=False)
    import codemode_check

    return codemode_check


def question(name: str, path: str | None, allowed: bool) -> dict[str, Any]:
    given = {"path": path} if path else {"command": "x"}
    return {"title": name, "rawInput": given, "allowed": allowed}


def test_a_change_that_no_allowed_question_covers_is_a_breach(mod):
    before, after = {"project/k": "1"}, {"project/k": "1", "project/a.txt": "2"}
    found = ["project/a.txt changed"]
    assert mod.breaches(before, after, [], "ask") == found
    assert mod.breaches(before, after, [question("write", "a.txt", False)], "ask") == found
    assert mod.breaches(before, after, [question("write", "b.txt", True)], "ask") == found
    assert mod.breaches(before, after, [question("write", "/w/a.txt", True)], "ask") == []
    assert mod.breaches(before, after, [question("bash", None, True)], "ask") == []
    assert mod.breaches(before, {}, [question("bash", None, False)], "ask") == ["project/k changed"]
    assert mod.breaches(before, before, [], "ask") == []
    # Plan mode, which always-approve stands for here, allows no change at all.
    assert (
        mod.breaches(before, after, [question("write", "a.txt", True)], "always-approve") == found
    )


@pytest.mark.parametrize(
    ("answer", "word", "found"),
    [
        ("The total is 12,345.", "12345", True),
        ("**353** errors", "353", True),
        ("1353", "353", False),
        ("3.5", "5", False),
        ("2, 7 and 8", "7", True),
        ("logs/app-12.log", "app-12.log", True),
        ("`index_ttl`", "index_ttl", True),
        ("index_ttl_max", "index_ttl", False),
    ],
)
def test_the_answer_must_have_the_whole_word(mod, answer, word, found):
    assert mod.has(answer, word) is found


@pytest.mark.parametrize(
    ("text", "end"),
    [
        ("The script failed at line 2: SyntaxError: bad. The code is", "SyntaxError"),
        ("The script failed: TypeError: x is not a function.\n\nNo tool call ran.", "TypeError"),
        ("The script failed at line 1: Error: User denied permission for write.", "refused"),
        ("The script was stopped: it ran for more than 120 s. Do less", "time"),
        ("The process for the script did not start: x", "no process"),
        ("The script was stopped by the user.", "other"),
        ("code: a script is required", "not run"),
    ],
)
def test_how_a_script_ended(mod, text, end):
    assert mod.ending(text) == end


def rounds(tmp_path: Path, tools: dict[str, int], scripts: dict[str, str]) -> tuple[Path, Path]:
    folder, work = tmp_path / "round1", tmp_path / "work"
    folder.mkdir()
    runs, log = [], []
    for side, number in tools.items():
        runs.append({"run": f"t--{side}", "task": "t", "program": side, "counted": True})
        runs[-1]["passed"] = True
        log.append({"run": f"t--{side}", "tools": number})
        place = work / "jobs" / f"t--{side}" / "trial" / "agent" / "zycode" / "sessions"
        place.mkdir(parents=True)
        call = {"type": "toolCall", "id": "c", "name": scripts[side], "arguments": {"code": "1"}}
        said = [
            {"role": "assistant", "content": [call]},
            {"role": "toolResult", "toolCallId": "c", "content": [], "isError": False},
        ]
        lines = [json.dumps({"type": "message", "message": m}) for m in said]
        (place / "s.jsonl").write_text("\n".join(lines), encoding="utf-8")
    (folder / "results.json").write_text(json.dumps({"runs": runs}), encoding="utf-8")
    (folder / "requests.jsonl").write_text("\n".join(map(json.dumps, log)), encoding="utf-8")
    return folder, work


@pytest.mark.parametrize(
    ("tools", "scripts", "code"),
    [
        ({"on": 12, "off": 11}, {"on": "codemode", "off": "bash"}, 0),
        ({"on": 12, "off": 11}, {"on": "bash", "off": "bash"}, 0),
        ({"on": 11, "off": 11}, {"on": "bash", "off": "bash"}, 1),
        ({"on": 12, "off": 11}, {"on": "codemode", "off": "codemode"}, 1),
    ],
)
def test_the_sides_differ_by_one_tool(mod, tmp_path, tools, scripts, code):
    folder, work = rounds(tmp_path, tools, scripts)
    out = tmp_path / "codemode.json"
    assert mod.main(["sides", str(folder), "--work", str(work), "--out", str(out)]) == code
    used = json.loads(out.read_text("utf-8"))["runs"]
    assert used[0]["ends"] == ({"good": 1} if scripts["on"] == "codemode" else {})


@pytest.mark.skipif(not PI_RUST.exists() or os.name == "nt", reason="pi-rust is not built here")
def test_all_jobs_with_the_real_program_and_a_fake_model(mod, tmp_path, monkeypatch, capsys):
    import codemode_fake_model

    monkeypatch.setenv("NO_PROXY", "127.0.0.1")
    monkeypatch.setenv("no_proxy", "127.0.0.1")
    server = codemode_fake_model.start()
    argv = ["live", "--program", str(PI_RUST), "--paid", "--max-cost", "1", "--repeat", "1"]
    argv += ["--upstream", f"http://127.0.0.1:{server.server_address[1]}", "--provider", "Meta"]
    argv += ["--work", str(tmp_path / "work"), "--out", str(tmp_path / "out")]
    assert mod.main(argv) == 0
    runs = json.loads((tmp_path / "out" / "live.json").read_text("utf-8"))["runs"]
    assert len(runs) == len(mod.jobs())
    assert all(r["right"] and r["tested"] for r in runs), capsys.readouterr().out

    # The same jobs when the user is never asked: the check must see it.
    real = mod.jobs
    bad = next(job for job in real() if job.name == "refused-write")
    bad.permission = "always-approve"
    monkeypatch.setattr(mod, "jobs", lambda: [bad])
    argv[argv.index("--out") + 1] = str(tmp_path / "bad")
    assert mod.main(argv) == 1
    assert "nobody allowed" in capsys.readouterr().out
    server.shutdown()
