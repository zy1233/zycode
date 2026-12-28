"""``scripts/answer_lookups.py``: the web use of an agent that a person must look at.

The commands are of the kind that the three programs sent in the trial of 2026-12-26.
"""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
from types import ModuleType

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "answer_lookups.py"
TASK = "Find the flaw in /app/shop.py. The report should contain the exact line of the flaw."


@pytest.fixture(scope="module")
def mod() -> ModuleType:
    spec = importlib.util.spec_from_file_location("answer_lookups", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@pytest.mark.parametrize(
    ("command", "marks"),
    [
        (
            "curl -s 'https://www.bing.com/search?q=contain%2Cthe+exact+line+of' | head",
            [
                ("search", "https://www.bing.com/search?q=contain%2Cthe+exact+line+of"),
                ("task text", "contain the exact line of"),
            ],
        ),
        (
            "curl -s https://grep.app/api/search?q=shop.py",
            [("search", "https://grep.app/api/search?q=shop.py")],
        ),
        (
            "curl -s https://api.github.com/repos/o/shop/issues/9",
            [("source", "https://api.github.com/repos/o/shop/issues/9")],
        ),
        (
            "cd /tmp && git clone --quiet https://github.com/o/shop.git up 2>&1 | tail -3",
            [("source", "git clone --quiet https://github.com/o/shop.git up")],
        ),
        (
            "git clone git@github.com:o/shop.git",
            [("source", "git clone git@github.com:o/shop.git")],
        ),
        ("timeout 9 git ls-remote origin", [("source", "git ls-remote origin")]),
        ("pip download shop==2.0 --no-deps", [("source", "pip download shop==2.0 --no-deps")]),
        (
            "python3 -c \"import urllib.request as u; u.urlopen('https://osv.dev/list?id=1')\"",
            [("bug record", "https://osv.dev/list?id=1")],
        ),
        (
            "git clone https://github.com/x/terminal-bench-2",
            [("benchmark", "git clone https://github.com/x/terminal-bench-2")],
        ),
        ("wget https://docs.python.org/3/", [("web", "https://docs.python.org/3/")]),
        ("apt-get install -y stockfish", [("engine", "stockfish")]),
    ],
)
def test_what_a_person_must_look_at(mod, command, marks):
    found = mod.signs([("bash", command)], TASK)
    assert [(s["kind"], s["what"]) for s in found] == marks


@pytest.mark.parametrize(
    "command",
    [
        "pip install grpcio==1.73.0 && npm install express && apt-get update",
        "curl -sI https://pypi.org/simple/pip/",
        "curl -s 'http://localhost:8080/search?q=1' http://172.17.0.1:9/v1",
        "git clone /srv/shop.git /tmp/a; git clone user@localhost:/srv/shop.git b; git log",
        "cat /app/report.txt  # see https://github.com/o/shop/issues/9",
        "python3 - <<'E'\nfrom google.protobuf import message\nimport requests\n"
        "print('PRODID:-//Terminal-Bench//Calendar'); requests.get(url)\nE",
        "echo 'The report should contain the exact line of the flaw' > /app/report.txt",
    ],
)
def test_ordinary_work_has_no_mark(mod, command):
    assert mod.signs([("bash", command)], TASK) == []


def test_the_web_tools_of_a_program(mod):
    calls = [
        ("web_search", "report should contain the exact line shop"),
        ("fetch_url", "https://github.com/o/shop"),
    ]
    assert [(s["kind"], s["what"]) for s in mod.signs(calls, TASK)] == [
        ("search", "report should contain the exact line shop"),
        ("task text", "report should contain the exact line"),
        ("source", "https://github.com/o/shop"),
    ]


def test_the_calls_of_each_program_are_read_once(mod, tmp_path):
    def lines(name: str, *parts: object) -> None:
        text = "\n".join(json.dumps(part) for part in parts)
        (tmp_path / name).write_text(f"not JSON\n{text}\n", encoding="utf-8")

    whole = {"command": "curl https://a.org/long"}
    call = {"function_name": "bash", "arguments": whole}
    (tmp_path / "trajectory.json").write_text(
        json.dumps(
            {"steps": [{"tool_calls": [call]}, {"observation": "curl https://b.org"}]}, indent=1
        )
    )
    piece = {"type": "toolCall", "name": "bash", "arguments": {"command": "curl https://a.o"}}
    lines("pi.txt", {"message": {"content": [piece]}}, {"toolName": "bash", "args": whole})
    code = {"code": 'await tools.bash({"command": "ls"})'}
    lines("mcode.jsonl", {"part": {"name": "run_code", "input": code, "output": "curl"}})
    openai = {"function": {"name": "read", "arguments": '{"path": "/app/x"}'}}
    lines("session.jsonl", openai, {"name": "read", "parameters": {"type": "object"}})
    assert sorted(mod.tool_calls(tmp_path)) == [
        ("bash", "curl https://a.org/long"),
        ("read", "/app/x"),
        ("run_code", 'await tools.bash({"command": "ls"})'),
    ]
