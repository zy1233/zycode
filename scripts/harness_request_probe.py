#!/usr/bin/env python3
"""What each agent program sends to the model: the fixed part of a request, and its prefix.

A model bills the whole request on every turn. Two things decide the cost of a program before
the work starts: how large the fixed part is (system prompt and tool definitions), and whether
each request begins with the bytes of the one before it (only then can the provider answer it
from its prompt cache). This script measures both with no model and no network:

* a server on 127.0.0.1 plays the model over ``/v1/chat/completions``. Its script is fixed: for
  ``--turns`` turns it calls the program's shell tool with ``echo turn-N``, then it answers
  "done". A program whose shell is reached through a ``run_code`` tool gets it called there;
* each program runs once with its default settings, in a new home and a new empty git
  repository, as the Harbor adapters of the FrontierHarness Arena start it;
* every request is saved (``requests.jsonl``), and ``summary.json`` / ``summary.md`` hold the
  numbers.

Requests of a run are of two kinds. The *main* requests are those with tools whose messages go on
from the task text. All others are *side* requests (a title, a summary, a sub-agent): they are
listed, because they cost tokens too.

Prefix: for each main request after the first, the messages of the request before it must be the
first messages of this one, and the tool definitions must be the same. ``kept`` is the share of
the earlier request (tools, then messages, as JSON text) that this one repeats from its start.
The provider's own cache works on tokens and in blocks, so this is the upper limit of what it can
reuse, not a hit rate.

Tokens: ``--tokenizer`` names the folder of the npm package ``gpt-tokenizer``; the count is that
of ``o200k_base`` over the JSON text. Every model has its own tokenizer, so use the numbers to
compare the programs, not to work out a bill. Without the option, only characters are given.

Usage (any of the three programs may be left out)::

    python3 scripts/harness_request_probe.py --out OUT \\
        --zycode PATH/pi-rust --pi PATH/bin/pi --mcode PATH/bin/mcode [--tokenizer PATH]
"""

from __future__ import annotations

import argparse
import http.server
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable
from itertools import pairwise
from pathlib import Path
from typing import Any

MODEL = "probe-model"
TASK = "Run the shell command `echo hello` and tell me what it prints."
KEY_ENV = "OPENAI_API_KEY"
SHELL_NAMES = ("bash", "shell", "exec", "run_command", "terminal", "execute")


class FakeModel:
    """The scripted model: ``turns`` shell calls, then the final text."""

    def __init__(self, turns: int):
        self.turns = turns
        self.requests: list[dict[str, Any]] = []
        self.lock = threading.Lock()
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args: Any) -> None:
                pass

            def do_GET(self) -> None:
                self.answer(200, {"object": "list", "data": [{"id": MODEL, "object": "model"}]})

            def do_POST(self) -> None:
                raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                if not self.path.split("?")[0].endswith("/chat/completions"):
                    self.answer(404, {"error": {"message": f"no route {self.path}"}})
                    return
                body = json.loads(raw)
                with fake.lock:
                    fake.requests.append(body)
                    number = len(fake.requests)
                message = fake.reply(body)
                if body.get("stream"):
                    self.stream(number, message, body)
                else:
                    choice = {"index": 0, "message": message, "finish_reason": finish(message)}
                    self.answer(200, {**head(number, ""), "choices": [choice], "usage": usage(raw)})

            def answer(self, status: int, payload: dict[str, Any]) -> None:
                data = json.dumps(payload).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def stream(self, number: int, message: dict[str, Any], body: dict[str, Any]) -> None:
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                calls = [{"index": i, **c} for i, c in enumerate(message.get("tool_calls") or [])]
                delta = {**message, **({"tool_calls": calls} if calls else {})}
                chunks: list[dict[str, Any]] = [
                    {"choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
                    {"choices": [{"index": 0, "delta": {}, "finish_reason": finish(message)}]},
                    {"choices": [], "usage": usage(json.dumps(body).encode())},
                ]
                for chunk in chunks:
                    line = json.dumps({**head(number, ".chunk"), **chunk})
                    self.wfile.write(f"data: {line}\n\n".encode())
                self.wfile.write(b"data: [DONE]\n\n")

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}/v1"

    def reply(self, body: dict[str, Any]) -> dict[str, Any]:
        done = sum(1 for m in body.get("messages") or [] if m.get("role") == "tool")
        call = shell_call(body.get("tools") or [], f"echo turn-{done + 1}")
        if call is None or done >= self.turns:
            return {"role": "assistant", "content": "done"}
        name, arguments = call
        function = {"name": name, "arguments": json.dumps(arguments)}
        return {
            "role": "assistant",
            "content": None,
            "tool_calls": [{"id": f"call_{done + 1}", "type": "function", "function": function}],
        }

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


def head(number: int, suffix: str) -> dict[str, Any]:
    kind = f"chat.completion{suffix}"
    return {"id": f"probe-{number}", "object": kind, "created": 0, "model": MODEL}


def finish(message: dict[str, Any]) -> str:
    return "tool_calls" if message.get("tool_calls") else "stop"


def usage(raw: bytes) -> dict[str, int]:
    size = max(1, len(raw) // 4)
    return {"prompt_tokens": size, "completion_tokens": 10, "total_tokens": size + 10}


def shell_call(tools: list[dict[str, Any]], command: str) -> tuple[str, dict[str, Any]] | None:
    """The program's shell tool and arguments that run *command*, from its own definitions."""
    named = {str((t.get("function") or {}).get("name")): t.get("function") or {} for t in tools}
    if "run_code" in named:  # MiniMax Code: the shell is a function inside a JavaScript program
        code = f"return await tools.bash({json.dumps({'command': command})});"
        return "run_code", {"code": code, "description": "probe"}
    for wanted in SHELL_NAMES:
        for name, function in named.items():
            if wanted not in name.lower():
                continue
            schema = function.get("parameters") or {}
            fields = schema.get("properties") or {}
            key = next((k for k in ("command", "cmd", "script") if k in fields), None)
            if key is None:
                continue
            arguments = {key: command}
            for field in schema.get("required") or []:
                arguments.setdefault(field, "probe")
            return name, arguments
    return None


# --- the programs -------------------------------------------------------------------------


def run_acp(argv: list[str], cwd: Path, env: dict[str, str], limit: float, log: Path) -> None:
    """One prompt to an ACP agent on stdio (``pi-rust`` has no other way in).

    ``planMode: false``: nobody is there to approve a plan. The headless mode of ``pi-python``
    has no Plan tools either, and the other two programs run in their own headless modes.
    """
    with log.open("wb") as stderr:
        proc = subprocess.Popen(
            argv, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr
        )
    assert proc.stdin and proc.stdout
    timer = threading.Timer(limit, proc.kill)
    timer.start()

    def request(number: int, method: str, params: dict[str, Any]) -> dict[str, Any]:
        assert proc.stdin and proc.stdout
        frame = {"jsonrpc": "2.0", "id": number, "method": method, "params": params}
        proc.stdin.write(json.dumps(frame).encode() + b"\n")
        proc.stdin.flush()
        for line in proc.stdout:
            answer = json.loads(line)
            if answer.get("id") == number and "method" not in answer:
                if "error" in answer:
                    raise RuntimeError(f"{method}: {answer['error']}")
                return dict(answer.get("result") or {})
        raise RuntimeError(f"{method}: the agent ended (see {log})")

    try:
        request(1, "initialize", {"protocolVersion": 1, "clientCapabilities": {}})
        new = {"cwd": str(cwd), "mcpServers": [], "_meta": {"planMode": False}}
        session = request(2, "session/new", new)["sessionId"]
        prompt = [{"type": "text", "text": TASK}]
        request(3, "session/prompt", {"sessionId": session, "prompt": prompt})
        proc.stdin.close()
        proc.wait(10)
    finally:
        timer.cancel()
        proc.kill()
        proc.wait()


def run_cli(argv: list[str], cwd: Path, env: dict[str, str], limit: float, log: Path) -> None:
    with log.open("ab") as out:
        done = subprocess.run(
            argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=out, timeout=limit
        )
    if done.returncode:
        raise RuntimeError(f"{argv[0]} ended with {done.returncode} (see {log})")


def zycode(program: Path, url: str, home: Path, cwd: Path, limit: float, log: Path) -> None:
    config = home / "zycode"
    config.mkdir()
    (config / "agent.toml").write_text(
        'permission = "always-approve"\n\n[model]\nprovider = "openai"\n'
        f'id = "{MODEL}"\nbase_url = "{url}"\napi_key_env = "{KEY_ENV}"\n',
        encoding="utf-8",
    )
    env = {**environment(home), "ZYCODE_HOME": str(config), "PI_HOME": str(config)}
    run_acp([str(program)], cwd, env, limit, log)


def pi(program: Path, url: str, home: Path, cwd: Path, limit: float, log: Path) -> None:
    config = home / "pi"
    config.mkdir()
    provider = {
        "baseUrl": url,
        "apiKey": f"${KEY_ENV}",
        "api": "openai-completions",
        "models": [{"id": MODEL}],
    }
    (config / "models.json").write_text(json.dumps({"providers": {"probe": provider}}), "utf-8")
    env = {**environment(home), "PI_CODING_AGENT_DIR": str(config)}
    arguments = ["--print", "--mode", "json", "--provider", "probe", "--model", MODEL, TASK]
    run_cli([str(program), *arguments], cwd, env, limit, log)


def mcode(program: Path, url: str, home: Path, cwd: Path, limit: float, log: Path) -> None:
    """As Harbor's ``mcode`` agent: a custom provider that is also the default model (else the
    program asks for a login), and web search off (it needs a login)."""
    data = home / "mcode"
    env = {**environment(home), "MINIMAX_DATA_DIR": str(data)}
    add = ["provider", "add", "--name", "Probe", "--base-url", url, "--model", MODEL]
    add += ["--api-format", "openai-completions", "--api-key-env", KEY_ENV]
    run_cli([str(program), *add], cwd, env, limit, log)
    model = f"custom_provider:probe/{MODEL}"
    config = data / "probe-config.yaml"
    policy = "\nagents:\n  default:\n    features:\n      webSearch: false\n"
    written = (data / "config.yaml").read_text("utf-8")
    written = re.sub(r"(?m)^defaultModel:.*$", f"defaultModel: {model}", written)
    for path, text in ((data / "config.yaml", written), (config, written + policy)):
        path.write_text(text, encoding="utf-8")
    arguments = ["exec", "--model", model, "--config", str(config), "--permission", "full"]
    run_cli(
        [str(program), *arguments, "--output-format", "stream-json", TASK], cwd, env, limit, log
    )


PROGRAMS: dict[str, Callable[[Path, str, Path, Path, float, Path], None]] = {
    "zycode": zycode,
    "pi": pi,
    "mcode": mcode,
}


def environment(home: Path) -> dict[str, str]:
    """The caller's variables less everything that names a model, a key or another home."""
    dropped = ("OPENAI", "ANTHROPIC", "MINIMAX", "ZYCODE", "PI_", "DEEPSEEK", "GEMINI", "XDG_")
    env = {k: v for k, v in os.environ.items() if not k.startswith(dropped)}
    local = "127.0.0.1,localhost"
    return {**env, "HOME": str(home), KEY_ENV: "probe-key", "NO_PROXY": local, "no_proxy": local}


# --- the numbers --------------------------------------------------------------------------


def text_of(content: Any) -> str:
    if isinstance(content, str):
        return content
    return "".join(str(part.get("text", "")) for part in content or [] if isinstance(part, dict))


def is_main(body: dict[str, Any]) -> bool:
    users = [text_of(m.get("content")) for m in body.get("messages") or [] if m["role"] == "user"]
    return bool(body.get("tools")) and any(TASK in text for text in users)


def fixed_part(body: dict[str, Any]) -> tuple[str, str, str]:
    """The system text, the tool definitions (JSON) and what the program adds to the task."""
    messages = body["messages"]
    system = "\n".join(
        text_of(m["content"]) for m in messages if m["role"] in ("system", "developer")
    )
    users = "\n".join(text_of(m["content"]) for m in messages if m["role"] == "user")
    tools = json.dumps(body.get("tools") or [], ensure_ascii=False, separators=(",", ":"))
    return system, tools, users.replace(TASK, "", 1).strip()


def kept_share(before: dict[str, Any], after: dict[str, Any]) -> float:
    """How much of *before* (tools, then messages) *after* repeats from its start."""

    def flat(body: dict[str, Any]) -> str:
        messages = [json.dumps(m, ensure_ascii=False, sort_keys=True) for m in body["messages"]]
        return json.dumps(body.get("tools") or [], ensure_ascii=False) + "\n" + "\n".join(messages)

    old, new = flat(before), flat(after)
    return len(os.path.commonprefix([old, new])) / len(old)


def measure(requests: list[dict[str, Any]], count: Callable[[str], int]) -> dict[str, Any]:
    main = [r for r in requests if is_main(r)]
    if not main:
        raise RuntimeError(f"no main request among {len(requests)}")
    system, tools, added = fixed_part(main[0])
    kept = [round(kept_share(a, b), 4) for a, b in pairwise(main)]
    parts = {"system": count(system), "tools": count(tools), "added": count(added)}
    side = [r for r in requests if not is_main(r)]
    return {
        "fixed": {**parts, "sum": sum(parts.values())},
        "chars": {"system": len(system), "tools": len(tools), "added": len(added)},
        "tools": {
            t["function"]["name"]: count(json.dumps(t, ensure_ascii=False, separators=(",", ":")))
            for t in main[0].get("tools") or []
        },
        "main_requests": len(main),
        "side_requests": [
            {"tools": len(r.get("tools") or []), "size": count(json.dumps(r["messages"]))}
            for r in side
        ],
        "kept": kept,
        "stable": all(share == 1.0 for share in kept),
        "request_keys": sorted(k for k in main[0] if k not in ("messages", "tools")),
    }


def counter(tokenizer: Path | None) -> tuple[str, Callable[[str], int]]:
    if tokenizer is None:
        return "characters", len
    script = (
        "const {countTokens}=require(process.argv[1]);let s='';"
        "process.stdin.on('data',d=>s+=d).on('end',()=>console.log(countTokens(s)))"
    )

    def count(text: str) -> int:
        if not text:
            return 0
        argv = ["node", "-e", script, str(tokenizer.resolve())]
        done = subprocess.run(argv, input=text, capture_output=True, text=True, check=True)
        return int(done.stdout)

    return "o200k_base tokens", count


def report(unit: str, results: dict[str, dict[str, Any]]) -> str:
    lines = [
        f"Unit: {unit}.",
        "",
        "| Program | System prompt | Tools (number) | Added to the task | Sum | Prefix kept |",
        "| --- | ---: | ---: | ---: | ---: | --- |",
    ]
    for name, r in results.items():
        fixed = r["fixed"]
        shares = ", ".join(f"{share:.1%}" for share in r["kept"]) or "one request only"
        lines.append(
            f"| {name} | {fixed['system']:,} | {fixed['tools']:,} ({len(r['tools'])}) "
            f"| {fixed['added']:,} | {fixed['sum']:,} | {shares} |"
        )
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    parser.add_argument("--out", type=Path, required=True)
    for name in PROGRAMS:
        parser.add_argument(f"--{name}", type=Path, help=f"the {name} program")
    parser.add_argument("--turns", type=int, default=3, help="shell calls before the end")
    parser.add_argument("--timeout", type=float, default=120)
    parser.add_argument("--tokenizer", type=Path, help="the folder of the npm gpt-tokenizer")
    args = parser.parse_args(argv)
    chosen = {name: getattr(args, name) for name in PROGRAMS if getattr(args, name)}
    if not chosen:
        parser.error("name at least one program")
    unit, count = counter(args.tokenizer)
    results: dict[str, dict[str, Any]] = {}
    for name, program in chosen.items():
        out = args.out / name
        out.mkdir(parents=True, exist_ok=True)
        root = Path(tempfile.mkdtemp(prefix=f"probe-{name}-"))
        home, cwd = root / "home", root / "work"
        home.mkdir()
        cwd.mkdir()
        subprocess.run(["git", "init", "-q", str(cwd)], check=True)
        model = FakeModel(args.turns)
        start = time.perf_counter()
        try:
            PROGRAMS[name](program.resolve(), model.url, home, cwd, args.timeout, out / "log.txt")
        finally:
            model.close()
            shutil.rmtree(root, ignore_errors=True)
            lines = [json.dumps(r, ensure_ascii=False) for r in model.requests]
            (out / "requests.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")
        results[name] = measure(model.requests, count)
        print(f"{name}: {len(model.requests)} requests in {time.perf_counter() - start:.1f} s")
    summary = {"unit": unit, "turns": args.turns, "programs": results}
    (args.out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    table = report(unit, results)
    (args.out / "summary.md").write_text(table, encoding="utf-8")
    print(table)
    return 0


if __name__ == "__main__":
    sys.exit(main())
