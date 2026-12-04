#!/usr/bin/env python3
"""Run pi-rust (and, for comparison, the Python agent) against a real model over ACP.

The unit and contract tests use the mock model and fake servers. This script asks a real
model through an OpenAI-format endpoint (OpenRouter by default) and checks, over the wire,
what a client sees: tool calls, permission questions, files on disk, cancel, and the session
file. It drives each agent as a child process over stdio, as ``zypi`` and VS Code do.

    # one-time: a Python with pi_agent_cli, and a built pi-rust
    uv venv --python 3.12 .venv
    uv pip install --python .venv -e . -e ./packages/pi-agent-harness -e ./packages/pi-agent-cli
    cargo build --manifest-path crates/Cargo.toml -p zycode-acp

    # check the script and the machine with the built-in fake model (no key, no network)
    .venv/bin/python scripts/pi_rust_real_check.py --self-test

    # a real model (key only from the environment; never printed or written)
    export OPENROUTER_API_KEY=sk-or-...
    .venv/bin/python scripts/pi_rust_real_check.py --model openai/gpt-4.1-mini
    .venv/bin/python scripts/pi_rust_real_check.py --model deepseek/deepseek-r1 --thinking high

    # a provider's own API (the Python agent needs langchain-anthropic / langchain-google-genai)
    ANTHROPIC_API_KEY=... .venv/bin/python scripts/pi_rust_real_check.py --provider anthropic \
        --model claude-sonnet-4-5 --key-env ANTHROPIC_API_KEY --thinking high

Tasks (each agent gets a fresh home and a fresh project folder):

* ``tools``   read a file, write a file, run ``cat`` (``ask`` mode: the script allows each
              question), then report the number. Checks the file, the tools, the answer.
* ``edit``    change one line with ``edit``. Checks the file and the ``diff`` content block.
* ``resume``  a new agent process loads the ``tools`` session (``session/load``) and answers a
              question about it. Checks the replay and the answer.
* ``cancel``  start ``sleep 60`` and send ``session/cancel``. Checks the stop reason and time.
* ``cross``   (``--agent both``) each agent loads and continues the other agent's ``tools``
              session. Checks that a session with a real model's history moves both ways.

Output: a summary on stdout, and ``report.json``, ``report.md`` and the raw ACP traffic of
each run in ``--out`` (default: a new folder under the system temp folder, never in the
repository). Exit status: 0 every check passed, 1 a check failed, 2 the run could not start.

If the key comes from a proxy that adds it to each request (a "network secret" of a Claude
Code cloud environment), the key variable is empty: pi-rust then sends no ``Authorization``
header, and the Python agent gets a placeholder (LangChain needs a value). The report says
which of the two the proxy accepted.
"""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_BASE_URL = "https://openrouter.ai/api/v1"
DEFAULT_MODEL = "openai/gpt-4.1-mini"
DEFAULT_KEY_ENV = "OPENROUTER_API_KEY"
PLACEHOLDER_KEY = "key-added-by-proxy"
NOTES = "apple\nbanana\ncherry\ndate\nelderberry\nfig\ngrape\n"
NOTES_LINES = 7
APP_PY = 'GREETING = "hello"\n\n\ndef greet(name):\n    return f"{GREETING}, {name}"\n'

PROMPTS = {
    "tools": (
        "Read the file notes.txt. Then create a file count.txt that contains only the number "
        "of lines in notes.txt, written in digits. Then run the shell command `cat count.txt` "
        "and tell me its output."
    ),
    "edit": (
        'In app.py, change the value of GREETING from "hello" to "hi there". '
        "Use the edit tool. Change nothing else."
    ),
    "resume": "What number did you write to count.txt? Answer with the number only.",
    "cancel": "Run the shell command `sleep 60`, then say done.",
}


# --------------------------------------------------------------------------------------------
# ACP client


class AgentProcess:
    """One agent child process, spoken to with JSON-RPC lines. Answers permission questions."""

    def __init__(self, name: str, command: list[str], home: Path, cwd: Path, env: dict, log: Path):
        self.name = name
        self.log = log.open("a", encoding="utf-8")
        self.proc = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=(home / "agent.stderr.log").open("ab"),
            env=env,
            cwd=cwd,
            text=True,
            encoding="utf-8",
        )
        self.inbox: queue.Queue = queue.Queue()
        self.next_id = 0
        self.seen: list[dict] = []
        self.permissions: list[dict] = []
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self) -> None:
        for line in self.proc.stdout:
            line = line.strip()
            if not line:
                continue
            try:
                message = json.loads(line)
            except ValueError:
                continue
            self.log.write("<< " + line + "\n")
            self.inbox.put(message)
        self.inbox.put(None)

    def send(self, message: dict) -> None:
        text = json.dumps(message)
        self.log.write(">> " + text + "\n")
        self.proc.stdin.write(text + "\n")
        self.proc.stdin.flush()

    def _answer_permission(self, message: dict) -> None:
        options = message.get("params", {}).get("options", [])
        allow = next((o for o in options if o.get("kind") == "allow_once"), None)
        self.permissions.append(message.get("params", {}))
        outcome = (
            {"outcome": "selected", "optionId": allow["optionId"]}
            if allow
            else {"outcome": "cancelled"}
        )
        self.send({"jsonrpc": "2.0", "id": message["id"], "result": {"outcome": outcome}})

    def wait_for(self, predicate, timeout: float) -> dict | None:
        """Read messages until one matches; answer the agent's requests on the way."""
        deadline = time.monotonic() + timeout
        while True:
            left = deadline - time.monotonic()
            if left <= 0:
                return None
            try:
                message = self.inbox.get(timeout=left)
            except queue.Empty:
                return None
            if message is None:
                return None
            self.seen.append(message)
            if message.get("method") == "session/request_permission" and "id" in message:
                self._answer_permission(message)
                continue
            if predicate(message):
                return message

    def start(self, method: str, params: dict) -> int:
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        return self.next_id

    def call(self, method: str, params: dict, timeout: float = 60) -> dict:
        rid = self.start(method, params)
        reply = self.wait_for(lambda m: m.get("id") == rid and "method" not in m, timeout)
        if reply is None:
            raise TimeoutError(f"{self.name}: no answer to {method} in {timeout:.0f}s")
        return reply

    def notify(self, method: str, params: dict) -> None:
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def updates(self, since: int = 0, kind: str | None = None) -> list[dict]:
        out = []
        for message in self.seen[since:]:
            if message.get("method") != "session/update":
                continue
            update = message["params"]["update"]
            if kind is None or update.get("sessionUpdate") == kind:
                out.append(update)
        return out

    def close(self) -> int | None:
        with contextlib.suppress(OSError):
            self.proc.stdin.close()
        try:
            return self.proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            return None
        finally:
            self.log.close()


def text_of(updates: list[dict], kind: str) -> str:
    return "".join(
        u.get("content", {}).get("text", "") for u in updates if u.get("sessionUpdate") == kind
    )


# --------------------------------------------------------------------------------------------
# Runs and checks


@dataclass
class Check:
    name: str
    ok: bool
    detail: str = ""


@dataclass
class TaskResult:
    agent: str
    task: str
    seconds: float = 0.0
    stop_reason: str | None = None
    tools: list[str] = field(default_factory=list)
    permissions: int = 0
    thought_chars: int = 0
    answer: str = ""
    errors: list[str] = field(default_factory=list)
    checks: list[Check] = field(default_factory=list)
    session_id: str | None = None

    @property
    def ok(self) -> bool:
        return bool(self.checks) and all(c.ok for c in self.checks)

    def check(self, name: str, ok: bool, detail: str = "") -> None:
        self.checks.append(Check(name, bool(ok), detail))


@dataclass
class Setup:
    agents: dict[str, list[str]]
    provider: str
    base_url: str | None
    model: str
    thinking: str
    key_env: str
    key: str | None
    out: Path
    timeout: float


def write_home(home: Path, setup: Setup) -> None:
    home.mkdir(parents=True, exist_ok=True)
    (home / "agent.toml").write_text(
        "\n".join(
            [
                'permission = "ask"',
                f'thinking_level = "{setup.thinking}"',
                "max_turns = 12",
                "[model]",
                f"provider = {json.dumps(setup.provider)}",
                f"id = {json.dumps(setup.model)}",
                *([f"base_url = {json.dumps(setup.base_url)}"] if setup.base_url else []),
                f'api_key_env = "{setup.key_env}"',
                "",
            ]
        ),
        encoding="utf-8",
    )


def child_env(home: Path, setup: Setup, agent: str) -> dict:
    env = {k: v for k, v in os.environ.items() if k not in ("PI_USE_MOCK", "ZYCODE_HOME")}
    env["PI_HOME"] = str(home)
    env["PYTHONUTF8"] = "1"
    if setup.key:
        env[setup.key_env] = setup.key
    elif agent == "python":
        # LangChain refuses to start with no key; the proxy is expected to replace it.
        env[setup.key_env] = PLACEHOLDER_KEY
    else:
        env.pop(setup.key_env, None)
    return env


def spawn(agent: str, home: Path, cwd: Path, setup: Setup, label: str) -> AgentProcess:
    log = setup.out / f"{agent}-{label}.acp.log"
    return AgentProcess(agent, setup.agents[agent], home, cwd, child_env(home, setup, agent), log)


def open_session(proc: AgentProcess, cwd: Path) -> str:
    proc.call("initialize", {"protocolVersion": 1, "clientCapabilities": {}})
    reply = proc.call("session/new", {"cwd": str(cwd), "mcpServers": []})
    if "error" in reply:
        raise RuntimeError(f"session/new failed: {reply['error']}")
    return reply["result"]["sessionId"]


def prompt(proc: AgentProcess, session: str, text: str, result: TaskResult, timeout: float) -> dict:
    mark = len(proc.seen)
    asked = len(proc.permissions)
    started = time.monotonic()
    reply = proc.call(
        "session/prompt",
        {"sessionId": session, "prompt": [{"type": "text", "text": text}]},
        timeout=timeout,
    )
    result.seconds += time.monotonic() - started
    result.stop_reason = reply.get("result", {}).get("stopReason") or json.dumps(reply.get("error"))
    updates = proc.updates(mark)
    result.tools += [
        f"{u.get('title', '?')} [{u.get('kind', '?')}]"
        for u in updates
        if u.get("sessionUpdate") == "tool_call" and not u.get("_meta", {}).get("isReplay")
    ]
    result.permissions += len(proc.permissions) - asked
    result.thought_chars += len(text_of(updates, "agent_thought_chunk"))
    answer = text_of(updates, "agent_message_chunk")
    result.answer = answer.strip()
    result.errors += [line for line in answer.splitlines() if line.startswith("Error:")]
    return reply


def session_file(home: Path) -> Path | None:
    files = sorted((home / "sessions").glob("*.jsonl"))
    return files[-1] if files else None


def session_roles(path: Path | None) -> list[str]:
    if path is None:
        return []
    roles = []
    for line in path.read_text(encoding="utf-8").splitlines()[1:]:
        entry = json.loads(line)
        if entry.get("type") == "message":
            roles.append(entry["message"]["role"])
    return roles


def run_tools(agent: str, setup: Setup) -> tuple[TaskResult, Path, Path]:
    result = TaskResult(agent, "tools")
    home = setup.out / f"{agent}-home"
    project = setup.out / f"{agent}-project"
    write_home(home, setup)
    project.mkdir(parents=True, exist_ok=True)
    (project / "notes.txt").write_text(NOTES, encoding="utf-8")
    proc = spawn(agent, home, project, setup, "tools")
    try:
        result.session_id = open_session(proc, project)
        prompt(proc, result.session_id, PROMPTS["tools"], result, setup.timeout)
    except (TimeoutError, RuntimeError) as exc:
        result.check("finished", False, str(exc))
        proc.close()
        return result, home, project
    code = proc.close()
    count = project / "count.txt"
    written = count.read_text(encoding="utf-8").strip() if count.exists() else None
    result.check("stop reason end_turn", result.stop_reason == "end_turn", str(result.stop_reason))
    result.check("count.txt holds 7", written == str(NOTES_LINES), repr(written))
    kinds = " ".join(result.tools)
    used = all(k in kinds for k in ("[read]", "[edit]", "[execute]"))
    result.check("used read, write and bash", used, kinds)
    result.check("asked before write and bash", result.permissions >= 2, str(result.permissions))
    result.check("answer names 7", "7" in result.answer, result.answer[-200:])
    roles = session_roles(session_file(home))
    result.check(
        "session file has the turn",
        roles[:1] == ["user"] and "toolResult" in roles and roles[-1] == "assistant",
        " ".join(roles),
    )
    result.check("no error message", not result.errors, "; ".join(result.errors))
    result.check("exit code 0 on stdin EOF", code == 0, str(code))
    return result, home, project


def run_edit(agent: str, setup: Setup) -> TaskResult:
    result = TaskResult(agent, "edit")
    home = setup.out / f"{agent}-home-edit"
    project = setup.out / f"{agent}-project-edit"
    write_home(home, setup)
    project.mkdir(parents=True, exist_ok=True)
    (project / "app.py").write_text(APP_PY, encoding="utf-8")
    proc = spawn(agent, home, project, setup, "edit")
    try:
        result.session_id = open_session(proc, project)
        mark = len(proc.seen)
        prompt(proc, result.session_id, PROMPTS["edit"], result, setup.timeout)
        ends = proc.updates(mark, "tool_call_update")
    except (TimeoutError, RuntimeError) as exc:
        result.check("finished", False, str(exc))
        proc.close()
        return result
    proc.close()
    text = (project / "app.py").read_text(encoding="utf-8")
    result.check("stop reason end_turn", result.stop_reason == "end_turn", str(result.stop_reason))
    result.check(
        "app.py changed as asked",
        text == APP_PY.replace('"hello"', '"hi there"'),
        text.splitlines()[0] if text else "",
    )
    diffs = [c for u in ends for c in u.get("content") or [] if c.get("type") == "diff"]
    result.check(
        "edit result has a diff block with both texts",
        any("oldText" in d and "hi there" in d.get("newText", "") for d in diffs),
        f"{len(diffs)} diff block(s)",
    )
    result.check("no error message", not result.errors, "; ".join(result.errors))
    return result


def run_resume(
    agent: str, loader: str, setup: Setup, home: Path, project: Path, session: str
) -> TaskResult:
    """`loader` opens the session that `agent` wrote, in a new process, and continues it."""
    task = "resume" if loader == agent else f"cross ({agent} -> {loader})"
    result = TaskResult(loader, task, session_id=session)
    target_home = home if loader == agent else setup.out / f"{loader}-cross-home"
    if loader != agent:
        if target_home.exists():
            shutil.rmtree(target_home)
        shutil.copytree(home, target_home, ignore=shutil.ignore_patterns(".locks"))
    proc = spawn(loader, target_home, project, setup, task.split(" ")[0] + f"-{agent}")
    try:
        proc.call("initialize", {"protocolVersion": 1, "clientCapabilities": {}})
        mark = len(proc.seen)
        reply = proc.call(
            "session/load", {"sessionId": session, "cwd": str(project), "mcpServers": []}
        )
        replay = [u for u in proc.updates(mark) if u.get("_meta", {}).get("isReplay")]
        result.check("load answered", "result" in reply, json.dumps(reply.get("error")))
        result.check("history replayed", len(replay) >= 3, f"{len(replay)} replay updates")
        prompt(proc, session, PROMPTS["resume"], result, setup.timeout)
    except (TimeoutError, RuntimeError) as exc:
        result.check("finished", False, str(exc))
        proc.close()
        return result
    proc.close()
    result.check("stop reason end_turn", result.stop_reason == "end_turn", str(result.stop_reason))
    answer = result.answer.strip()
    result.check("answer is 7", answer.rstrip(".") == "7" or answer.startswith("7"), answer[:200])
    result.check("no error message", not result.errors, "; ".join(result.errors))
    return result


def run_cancel(agent: str, setup: Setup) -> TaskResult:
    result = TaskResult(agent, "cancel")
    home = setup.out / f"{agent}-home-cancel"
    project = setup.out / f"{agent}-project-cancel"
    write_home(home, setup)
    project.mkdir(parents=True, exist_ok=True)
    proc = spawn(agent, home, project, setup, "cancel")
    try:
        session = result.session_id = open_session(proc, project)
        rid = proc.start(
            "session/prompt",
            {"sessionId": session, "prompt": [{"type": "text", "text": PROMPTS["cancel"]}]},
        )
        started = proc.wait_for(
            lambda m: (
                m.get("method") == "session/update"
                and m["params"]["update"].get("sessionUpdate") == "tool_call"
            ),
            setup.timeout,
        )
        if started is None:
            result.check("the model started a tool", False, "no tool_call before the timeout")
            proc.close()
            return result
        result.tools.append(started["params"]["update"].get("title", "?"))
        time.sleep(1.0)  # the question is answered and sleep starts
        sent = time.monotonic()
        proc.notify("session/cancel", {"sessionId": session})
        reply = proc.wait_for(lambda m: m.get("id") == rid and "method" not in m, 20)
        result.seconds = time.monotonic() - sent
        result.stop_reason = (reply or {}).get("result", {}).get("stopReason")
    except (TimeoutError, RuntimeError) as exc:
        result.check("finished", False, str(exc))
        proc.close()
        return result
    proc.close()
    cancelled = result.stop_reason == "cancelled"
    result.check("stop reason cancelled", cancelled, str(result.stop_reason))
    result.check("ended within 10 s of the cancel", result.seconds < 10, f"{result.seconds:.1f}s")
    return result


# --------------------------------------------------------------------------------------------
# A scripted OpenAI-format model for --self-test


def _sse(chunks: list[dict]) -> bytes:
    body = "".join(f"data: {json.dumps(c)}\n\n" for c in chunks) + "data: [DONE]\n\n"
    return body.encode()


def _call(name: str, args: dict, n: int) -> list[dict]:
    function = {"name": name, "arguments": json.dumps(args)}
    call = {"index": 0, "id": f"call_selftest{n}", "function": function}
    usage = {"prompt_tokens": 50, "completion_tokens": 10, "total_tokens": 60}
    return [
        {"choices": [{"delta": {"tool_calls": [call]}}]},
        {"choices": [{"delta": {}, "finish_reason": "tool_calls"}]},
        {"choices": [], "usage": usage},
    ]


def _say(text: str, reasoning: bool) -> list[dict]:
    chunks = [{"choices": [{"delta": {"reasoning": "Let me think."}}]}] if reasoning else []
    usage = {"prompt_tokens": 50, "completion_tokens": 5, "total_tokens": 55}
    return [
        *chunks,
        {"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]},
        {"choices": [], "usage": usage},
    ]


def scripted_reply(request: dict) -> list[dict]:
    """The next step of each task, from the messages so far (what a good model would do)."""
    messages = request.get("messages", [])
    last_user = max(i for i, m in enumerate(messages) if m.get("role") == "user")
    prompt_text = messages[last_user]["content"]
    if isinstance(prompt_text, list):
        prompt_text = " ".join(p.get("text", "") for p in prompt_text)
    steps = sum(1 for m in messages[last_user:] if m.get("role") == "tool")
    reasoning = "reasoning_effort" in request
    if "count.txt" in prompt_text and "Read the file" in prompt_text:
        plan = [
            ("read", {"path": "notes.txt"}),
            ("write", {"path": "count.txt", "content": f"{NOTES_LINES}\n"}),
            ("bash", {"command": "cat count.txt"}),
        ]
        if steps < len(plan):
            return _call(*plan[steps], steps)
        return _say(f"The output is {NOTES_LINES}.", reasoning)
    if "GREETING" in prompt_text:
        if steps == 0:
            edit = {"oldText": 'GREETING = "hello"', "newText": 'GREETING = "hi there"'}
            return _call("edit", {"path": "app.py", "edits": [edit]}, 0)
        return _say("Done.", reasoning)
    if "sleep 60" in prompt_text:
        if steps == 0:
            return _call("bash", {"command": "sleep 60"}, 0)
        return _say("done", reasoning)
    if "What number" in prompt_text:
        return _say(str(NOTES_LINES), reasoning)
    return _say("I do not know this task.", reasoning)


class _FakeModel(BaseHTTPRequestHandler):
    def do_POST(self) -> None:  # the name http.server calls
        length = int(self.headers.get("content-length", "0"))
        request = json.loads(self.rfile.read(length) or b"{}")
        body = _sse(scripted_reply(request))
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args) -> None:
        pass


def start_fake_model() -> str:
    server = ThreadingHTTPServer(("127.0.0.1", 0), _FakeModel)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_address[1]}/v1"


# --------------------------------------------------------------------------------------------
# Report


def probe_auth(setup: Setup) -> str:
    """With no key variable: does the endpoint answer a request without our own key?"""
    if (setup.base_url or "").startswith("http://127.0.0.1"):
        return "fake model"
    if setup.key:
        return "key from the environment"
    if not setup.base_url:
        return "no key variable"
    import urllib.request

    request = urllib.request.Request(setup.base_url.rstrip("/") + "/models")
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return f"no key variable; GET /models answered {response.status}"
    except Exception as exc:  # any failure is the finding
        return f"no key variable; GET /models failed: {exc}"


def redact(text: str, key: str | None) -> str:
    return text.replace(key, "<key>") if key else text


def write_report(setup: Setup, results: list[TaskResult], auth: str) -> str:
    fingerprint = hashlib.sha256(setup.key.encode()).hexdigest()[:8] if setup.key else "-"
    lines = [
        "# pi-rust real-model check",
        "",
        f"- model: `{setup.provider}` / `{setup.model}` at `{setup.base_url or 'the default URL'}`,"
        f" thinking `{setup.thinking}`",
        f"- key: variable `{setup.key_env}`, sha256 prefix `{fingerprint}` ({auth})",
        f"- agents: {', '.join(setup.agents)}",
        f"- commit: `{git_head()}`",
        "",
        "| agent | task | result | stop | s | tools | asked | thought chars |",
        "|---|---|---|---|---|---|---|---|",
    ]
    for r in results:
        lines.append(
            f"| {r.agent} | {r.task} | {'PASS' if r.ok else 'FAIL'} | {r.stop_reason} | "
            f"{r.seconds:.1f} | {len(r.tools)} | {r.permissions} | {r.thought_chars} |"
        )
    lines.append("")
    for r in results:
        failed = [c for c in r.checks if not c.ok]
        if failed:
            lines.append(f"## {r.agent} / {r.task}: failed checks")
            lines += [f"- {c.name}: {c.detail}" for c in failed]
            if r.answer:
                lines.append(f"- answer: {r.answer[:300]!r}")
            lines.append("")
    text = redact("\n".join(lines), setup.key)
    (setup.out / "report.md").write_text(text, encoding="utf-8")
    data = [{**r.__dict__, "ok": r.ok, "checks": [c.__dict__ for c in r.checks]} for r in results]
    (setup.out / "report.json").write_text(
        redact(json.dumps(data, indent=2, ensure_ascii=False), setup.key), encoding="utf-8"
    )
    return text


def git_head() -> str:
    try:
        return subprocess.run(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "--short", "HEAD"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return "?"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--model", default=DEFAULT_MODEL, help=f"default {DEFAULT_MODEL}")
    parser.add_argument(
        "--provider",
        default="openai",
        help="provider of agent.toml: openai (default), anthropic, google_genai",
    )
    parser.add_argument(
        "--base-url", default=None, help=f"default {DEFAULT_BASE_URL} for openai, else none"
    )
    parser.add_argument("--key-env", default=DEFAULT_KEY_ENV, help="variable that holds the key")
    parser.add_argument("--thinking", default="off", help="thinking_level: off, low, high, …")
    parser.add_argument("--agent", choices=("both", "pi-rust", "python"), default="both")
    parser.add_argument("--tasks", default="tools,edit,resume,cancel,cross")
    parser.add_argument("--pi-rust", default=str(REPO_ROOT / "crates/target/debug/pi-rust"))
    parser.add_argument("--python", default=sys.executable, help="a Python with pi_agent_cli")
    parser.add_argument("--timeout", type=float, default=240, help="seconds for one prompt")
    parser.add_argument("--out", default=None, help="report folder (default: a new temp folder)")
    parser.add_argument("--self-test", action="store_true", help="use a built-in fake model")
    args = parser.parse_args()

    pi_rust = Path(args.pi_rust)
    if os.name == "nt" and pi_rust.suffix != ".exe":
        pi_rust = pi_rust.with_suffix(".exe")
    agents: dict[str, list[str]] = {}
    if args.agent in ("both", "pi-rust"):
        if not pi_rust.is_file():
            build = "cargo build --manifest-path crates/Cargo.toml -p zycode-acp"
            print(f"pi-rust not found at {pi_rust}; build it: {build}", file=sys.stderr)
            return 2
        agents["pi-rust"] = [str(pi_rust)]
    if args.agent in ("both", "python"):
        probe = subprocess.run([args.python, "-c", "import pi_agent_cli"], capture_output=True)
        if probe.returncode != 0:
            hint = "install it or pass --agent pi-rust"
            print(f"{args.python} cannot import pi_agent_cli; {hint}", file=sys.stderr)
            return 2
        agents["python"] = [args.python, "-m", "pi_agent_cli"]

    if args.self_test and args.provider != "openai":
        print("--self-test speaks the OpenAI format only", file=sys.stderr)
        return 2
    base_url = args.base_url or (DEFAULT_BASE_URL if args.provider == "openai" else None)
    if args.self_test:
        base_url = start_fake_model()
    model = "selftest-model" if args.self_test else args.model
    key = os.environ.get(args.key_env) or None
    if args.self_test:
        key = "selftest-key"
    out = Path(args.out) if args.out else Path(tempfile.mkdtemp(prefix="pi-rust-real-check-"))
    out = out.resolve()
    if REPO_ROOT in out.parents or out == REPO_ROOT:
        print("--out must be outside the repository", file=sys.stderr)
        return 2
    out.mkdir(parents=True, exist_ok=True)
    setup = Setup(
        agents, args.provider, base_url, model, args.thinking, args.key_env, key, out, args.timeout
    )
    tasks = {t.strip() for t in args.tasks.split(",") if t.strip()}

    auth = probe_auth(setup)
    print(f"report folder: {out}")
    print(f"model {args.provider}/{model} at {base_url or 'the default URL'}; {auth}")
    results: list[TaskResult] = []
    sessions: dict[str, tuple[Path, Path, str]] = {}
    for agent in agents:
        if tasks & {"tools", "resume", "cross"}:
            result, home, project = run_tools(agent, setup)
            results.append(result)
            print(f"  {agent:7} tools  {'PASS' if result.ok else 'FAIL'}")
            if result.session_id:
                sessions[agent] = (home, project, result.session_id)
        if "edit" in tasks:
            results.append(run_edit(agent, setup))
            print(f"  {agent:7} edit   {'PASS' if results[-1].ok else 'FAIL'}")
        if "resume" in tasks and agent in sessions:
            results.append(run_resume(agent, agent, setup, *sessions[agent]))
            print(f"  {agent:7} resume {'PASS' if results[-1].ok else 'FAIL'}")
        if "cancel" in tasks:
            results.append(run_cancel(agent, setup))
            print(f"  {agent:7} cancel {'PASS' if results[-1].ok else 'FAIL'}")
    if "cross" in tasks and len(sessions) == 2:
        for writer, reader in (("pi-rust", "python"), ("python", "pi-rust")):
            results.append(run_resume(writer, reader, setup, *sessions[writer]))
            print(f"  cross {writer} -> {reader} {'PASS' if results[-1].ok else 'FAIL'}")

    print()
    print(write_report(setup, results, auth))
    return 0 if results and all(r.ok for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
