"""``scripts/harness_request_probe.py``: the fixed part of a request and the kept prefix."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path
from types import ModuleType
from typing import Any

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "harness_request_probe.py"


@pytest.fixture(scope="module")
def mod() -> ModuleType:
    spec = importlib.util.spec_from_file_location("harness_request_probe", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _tool(name: str, *fields: str) -> dict[str, Any]:
    schema = {"type": "object", "properties": {f: {} for f in fields}, "required": list(fields)}
    return {"type": "function", "function": {"name": name, "parameters": schema}}


def _run(mod: ModuleType) -> list[dict[str, Any]]:
    """Two requests of one session: the second goes on from the first."""
    first = [
        {"role": "system", "content": "be good"},
        {"role": "user", "content": [{"type": "text", "text": f"<env>x</env>{mod.TASK}"}]},
    ]
    more = [{"role": "assistant", "content": "a"}, {"role": "tool", "content": "b"}]
    tools = [_tool("bash", "command")]
    return [{"tools": tools, "messages": m} for m in (first, [*first, *more])]


def test_the_fixed_part_is_the_system_text_the_tools_and_what_the_program_adds(mod):
    result = mod.measure(_run(mod), len)
    tools = len(json.dumps([_tool("bash", "command")], separators=(",", ":")))
    assert result["fixed"] == {"system": 7, "tools": tools, "added": 12, "sum": 19 + tools}
    assert (result["kept"], result["stable"], result["side_requests"]) == ([1.0], True, [])


@pytest.mark.parametrize("part", ["system text", "tools"])
def test_a_change_of_the_earlier_part_is_seen(mod, part):
    requests = json.loads(json.dumps(_run(mod)))  # no shared parts
    if part == "tools":
        requests[1]["tools"].insert(0, _tool("late", "x"))
    else:
        requests[1]["messages"][0]["content"] = "be good, it is 10:01"
    result = mod.measure(requests, len)
    assert result["stable"] is False
    assert result["kept"][0] < 0.9


def test_a_request_without_the_task_or_without_tools_is_a_side_request(mod):
    title = {"messages": [{"role": "user", "content": f"Name this: {mod.TASK}"}]}
    helper = {"tools": [_tool("read", "path")], "messages": [{"role": "user", "content": "look"}]}
    result = mod.measure([title, *_run(mod), helper], len)
    assert (result["main_requests"], [s["tools"] for s in result["side_requests"]]) == (2, [0, 1])


def test_the_shell_call_fits_the_definitions_of_the_program(mod):
    tools = [_tool("read", "path"), _tool("Bash", "command", "description")]
    call = mod.shell_call(tools, "ls")
    assert call == ("Bash", {"command": "ls", "description": "probe"})
    name, arguments = mod.shell_call([_tool("run_code", "code")], "echo 'a'")
    assert (name, arguments["code"]) == (
        "run_code",
        """return await tools.bash({"command": "echo 'a'"});""",
    )
    assert mod.shell_call([_tool("read", "path")], "ls") is None


# A program that takes the place of `pi`: it asks the server until no tool call comes back.
PROGRAM = r"""#!{python}
import json, os, sys, urllib.request
from pathlib import Path
config = json.loads(Path(os.environ["PI_CODING_AGENT_DIR"], "models.json").read_text())
url = config["providers"]["probe"]["baseUrl"] + "/chat/completions"
bash = {"name": "bash", "parameters": {"properties": {"command": {}}, "required": ["command"]}}
messages = [{"role": "system", "content": "sys"}, {"role": "user", "content": sys.argv[-1]}]
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
while True:
    body = {"messages": messages, "tools": [{"type": "function", "function": bash}]}
    reply = json.load(opener.open(url, json.dumps(body).encode()))["choices"][0]["message"]
    messages.append(reply)
    if not reply.get("tool_calls"): break
    for call in reply["tool_calls"]:
        said = json.loads(call["function"]["arguments"])["command"]
        messages.append({"role": "tool", "tool_call_id": call["id"], "content": said})
"""


@pytest.mark.skipif(sys.platform == "win32", reason="the stand-in program starts by its #! line")
def test_a_whole_run_saves_the_requests_and_the_table(mod, tmp_path):
    program = tmp_path / "pi"
    program.write_text(PROGRAM.replace("{python}", sys.executable), encoding="utf-8")
    program.chmod(0o755)
    out = tmp_path / "out"
    assert mod.main(["--out", str(out), "--pi", str(program), "--turns", "2"]) == 0
    result = json.loads((out / "summary.json").read_text(encoding="utf-8"))["programs"]["pi"]
    assert (result["main_requests"], result["kept"]) == (3, [1.0, 1.0])
    last = json.loads((out / "pi" / "requests.jsonl").read_text("utf-8").splitlines()[-1])
    assert [m["content"] for m in last["messages"] if m["role"] == "tool"] == [
        "echo turn-1",
        "echo turn-2",
    ]
    assert "| pi | 3 |" in (out / "summary.md").read_text(encoding="utf-8")
