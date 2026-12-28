"""``scripts/arena_zycode_agent.py``: the Harbor agent that runs ``pi-rust`` in the Arena.

Harbor is not a dependency of this repository, so small stand-ins take the place of its modules.
The Bash client runs against a small ACP agent, on Linux only: the containers are Linux.
"""

from __future__ import annotations

import enum
import importlib.util
import json
import subprocess
import sys
import tomllib
from pathlib import Path
from types import ModuleType, SimpleNamespace
from typing import Any

import pytest
from pydantic import BaseModel

SCRIPT = Path(__file__).resolve().parents[1] / "arena_zycode_agent.py"
linux_only = pytest.mark.skipif(sys.platform != "linux", reason="the client is for containers")


class _Record(SimpleNamespace):
    def to_json_dict(self) -> dict[str, Any]:
        return json.loads(json.dumps(self, default=vars))


class _Step(_Record):
    observation: Any = None


class _ApiFormat(enum.Enum):
    OPENAI_CHAT_COMPLETIONS = "openai-completions"


HARBOR: dict[str, dict[str, Any]] = {
    "agents.agent_auth_resolution": {
        "ModelConnectionSpec": _Record,
        "require_model_api_key": lambda *_: None,
    },
    "agents.capabilities": {"AgentCapabilities": _Record},
    "agents.installed.base": {
        "BaseInstalledAgent": object,
        "with_prompt_template": lambda function: function,
    },
    "agents.options": {"InstalledAgentOptions": BaseModel},
    "environments.base": {"BaseEnvironment": object},
    "models.agent.context": {"AgentContext": _Record},
    "models.model_api_format": {"ModelApiFormat": _ApiFormat},
    "models.trajectories": {"Step": _Step}
    | dict.fromkeys(
        (
            "Agent",
            "FinalMetrics",
            "Metrics",
            "Observation",
            "ObservationResult",
            "ToolCall",
            "Trajectory",
        ),
        _Record,
    ),
}


@pytest.fixture
def mod(monkeypatch: pytest.MonkeyPatch) -> ModuleType:
    for name, members in HARBOR.items():
        parts = ["harbor", *name.split(".")]
        for end in range(1, len(parts) + 1):
            path = ".".join(parts[:end])
            if path not in sys.modules or end == len(parts):
                monkeypatch.setitem(sys.modules, path, ModuleType(path))
        vars(sys.modules[".".join(parts)]).update(members)
    spec = importlib.util.spec_from_file_location("arena_zycode_agent", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    monkeypatch.setitem(sys.modules, spec.name, module)  # pydantic reads the annotations there
    spec.loader.exec_module(module)
    return module


def _agent(mod: ModuleType, logs: Path, **options: Any) -> Any:
    agent = mod.ZycodeAgent()
    agent.options = mod.ZycodeOptions(**options)
    agent.logs_dir, agent.model_name, agent.version = logs, "provider/model-1", lambda: "1.2.3"
    return agent


def _usage(prompt: int, cached: int, output: int) -> dict[str, int]:
    return {"input": prompt, "cacheRead": cached, "output": output}


def _message(role: str, content: Any, **more: Any) -> str:
    return json.dumps({"type": "message", "message": {"role": role, "content": content, **more}})


SESSION = [
    json.dumps({"type": "session", "id": "s1"}),
    _message("user", [{"type": "text", "text": "do it"}]),
    _message(
        "assistant",
        [
            {"type": "thinking", "thinking": "hm"},
            {"type": "toolCall", "id": "c1", "name": "task", "arguments": {"prompt": "look"}},
        ],
        usage=_usage(1000, 0, 10),
    ),
    _message(
        "toolResult",
        [{"type": "text", "text": "found"}],
        toolCallId="c1",
        toolName="task",
        details={"usage": _usage(500, 400, 5)},
    ),
    _message("assistant", [{"type": "text", "text": "done"}], usage=_usage(1200, 1000, 20)),
]


def _save(logs: Path, lines: list[str]) -> None:
    folder = logs / "zycode" / "sessions" / "x"
    folder.mkdir(parents=True)
    (folder / "s.jsonl").write_text("\n".join(lines), encoding="utf-8")


def test_the_tokens_include_the_subagents_and_the_cached_part(mod, tmp_path):
    _save(tmp_path, SESSION)
    context = _Record()
    _agent(mod, tmp_path).populate_context_post_run(context)
    counted = (context.n_input_tokens, context.n_cache_tokens, context.n_output_tokens)
    assert counted == (2700, 1400, 35)
    usage = context.metadata["zycode"]
    assert usage["subagents"] == {"input": 500, "cached": 400, "output": 5}
    assert (usage["model_calls"], usage["usage_complete"]) == (2, True)

    steps = json.loads((tmp_path / "trajectory.json").read_text(encoding="utf-8"))["steps"]
    assert [(s["source"], s["message"]) for s in steps] == [
        ("user", "do it"),
        ("agent", ""),
        ("agent", "done"),
    ]
    assert steps[1]["reasoning_content"] == "hm"
    assert steps[1]["observation"]["results"] == [{"source_call_id": "c1", "content": "found"}]


def test_a_trial_that_ran_out_of_time_keeps_its_finished_calls(mod, tmp_path):
    _save(tmp_path, [*SESSION, '{"type":"message","message":{"role":"assis'])
    context = _Record()
    _agent(mod, tmp_path).populate_context_post_run(context)
    assert context.n_input_tokens == 2700


def test_a_compaction_marks_the_count_as_not_complete(mod, tmp_path):
    _save(tmp_path, [*SESSION, json.dumps({"type": "compaction", "summary": "s"})])
    context = _Record()
    _agent(mod, tmp_path).populate_context_post_run(context)
    usage = context.metadata["zycode"]
    assert (usage["compactions"], usage["usage_complete"]) == (1, False)


def test_no_session_file_gives_no_numbers(mod, tmp_path):
    context = _Record()
    _agent(mod, tmp_path).populate_context_post_run(context)
    assert vars(context) == {}


def test_the_configuration_is_toml_and_names_only_what_a_user_must_set(mod, tmp_path):
    agent = _agent(mod, tmp_path, reasoning_effort="max", context_window=1000, settings="[x]\ny=1")
    config = tomllib.loads(agent.agent_toml('m"1', "http://h/v1", "KEY_ENV"))
    assert config == {
        "permission": "always-approve",
        "thinking_level": "max",
        "model": {
            "provider": "openai",
            "id": 'm"1',
            "base_url": "http://h/v1",
            "api_key_env": "KEY_ENV",
            "context_window": 1000,
        },
        "x": {"y": 1},
    }
    plain = tomllib.loads(_agent(mod, tmp_path).agent_toml("m", "u", "K"))
    assert set(plain) == {"permission", "model"}


# An ACP agent: it saves each frame that it reads. MODE picks what a prompt does.
ACP_AGENT = r"""#!{python}
import json, os, sys
from pathlib import Path
home, mode = Path(os.environ["ZYCODE_HOME"]), os.environ["MODE"]
def send(**frame):  # compact, as pi-rust writes it
    print(json.dumps({"jsonrpc": "2.0", **frame}, separators=(",", ":")), flush=True)
def save(name, value):
    with (home / name).open("a", encoding="utf-8") as f: f.write(json.dumps(value) + "\n")
for line in sys.stdin:
    frame = json.loads(line)
    save("seen.jsonl", frame)
    method, number = frame.get("method"), frame["id"]
    if method == "initialize": send(id=number, result={"protocolVersion": 1})
    if method == "session/new": send(id=number, result={"sessionId": "abc"})
    if method == "session/prompt":
        if mode == "crash": sys.exit("no such model")
        send(method="session/update", params={"text": "x" * 300000, "id": 3})
        send(id="q1", method="session/request_permission", params={"options": []})
        save("seen.jsonl", json.loads(sys.stdin.readline()))
        failed = {"stopReason": "error", "errorMessage": 'HTTP 429: {"code":"slow down"} end'}
        message = {"role": "assistant", "content": [], **(failed if mode == "error" else {})}
        (home / "sessions").mkdir()
        entry = json.dumps({"type": "message", "message": message}, separators=(",", ":"))
        (home / "sessions" / "s.jsonl").write_text(entry + "\n")
        send(id=number, result={"stopReason": "end_turn"})
"""


@pytest.fixture
def drive(mod, tmp_path, monkeypatch):
    def run(mode: str, prompt: str = "go") -> tuple[subprocess.CompletedProcess[str], list[Any]]:
        folders = {n: tmp_path / n for n in ("home", "logs", "work", "tmp")}
        for folder in folders.values():
            folder.mkdir()
        program, client = tmp_path / "agent", tmp_path / "drive.sh"
        program.write_text(ACP_AGENT.replace("{python}", sys.executable), encoding="utf-8")
        program.chmod(0o755)
        client.write_text(mod.DRIVER, encoding="utf-8")
        text = tmp_path / "prompt.json"
        text.write_text(json.dumps([{"type": "text", "text": prompt}]), encoding="utf-8")
        monkeypatch.setenv("MODE", mode)
        monkeypatch.setenv("TMPDIR", str(folders["tmp"]))
        argv = ["bash", client, program, folders["home"], text, folders["logs"]]
        done = subprocess.run(
            argv, cwd=folders["work"], capture_output=True, text=True, timeout=15, check=False
        )
        assert list(folders["tmp"].iterdir()) == []  # the pipes are gone
        seen = (folders["home"] / "seen.jsonl").read_text(encoding="utf-8").splitlines()
        return done, [json.loads(line) for line in seen]

    return run


@linux_only
def test_the_client_sends_one_prompt_and_refuses_questions(drive, tmp_path):
    prompt = 'say "hi" \\ $HOME `x`\nline 2\t你好 %s'
    done, seen = drive("ok", prompt)
    assert (done.returncode, done.stderr) == (0, "")
    assert [frame.get("method") for frame in seen] == [
        "initialize",
        "session/new",
        "session/prompt",
        None,
    ]
    assert seen[1]["params"] == {
        "cwd": str((tmp_path / "work").resolve()),
        "mcpServers": [],
        "_meta": {"planMode": False},
    }
    assert seen[2]["params"] == {"sessionId": "abc", "prompt": [{"type": "text", "text": prompt}]}
    assert (seen[3]["id"], seen[3]["result"]) == ("q1", {"outcome": {"outcome": "cancelled"}})


@linux_only
def test_a_model_error_ends_the_client_with_the_whole_error_text(drive):
    done, _ = drive("error")
    assert done.returncode == 1
    assert r"HTTP 429: {\"code\":\"slow down\"} end" in done.stderr


@linux_only
def test_an_agent_that_ends_early_is_a_failure_with_its_own_words(drive):
    done, _ = drive("crash")
    assert done.returncode == 1
    assert "no such model" in done.stderr
