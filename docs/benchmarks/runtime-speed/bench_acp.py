"""End-to-end benchmark of the ACP agent process (python -m pi_agent_cli) with a fake LLM.

The agent's home holds an agent.toml whose model is the fake OpenAI-format server
(fake_openai.py) on 127.0.0.1, in always-approve mode. A raw NDJSON client sends initialize,
session/new and session/prompt, counts the session/update lines and times the prompt.

Usage: python bench_acp.py <scenario> [key=value ...]   (scenarios as in bench_inproc.py)

standby=1 starts the agent as zycode-daemon starts its warm standby (ZYCODE_WARM_STANDBY=1), and
idle=<seconds> waits that long between initialize and session/new, as a standby waits for a
session. langchain=1 sets PI_LANGCHAIN_STREAM=1 for the agent: the request then goes through
LangChain messages and astream(), not through openai_native.
"""

from __future__ import annotations

import asyncio
import json
import os
import resource
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCENARIO = sys.argv[1]
OPTS = dict(item.split("=", 1) for item in sys.argv[2:])
TOKENS = int(OPTS.get("tokens", "2000"))
TOOL_TURNS = int(OPTS.get("tool_turns", "20"))
TOOL_TURN_TOKENS = int(OPTS.get("tool_turn_tokens", "20"))
PROMPTS = int(OPTS.get("prompts", "1"))
REPEAT = int(OPTS.get("repeat", "3"))
AGENT_CMD = OPTS.get("agent", f"{sys.executable} -m pi_agent_cli").split()
PROFILE = OPTS.get("profile")
STANDBY = OPTS.get("standby") == "1"
IDLE = float(OPTS.get("idle", "0"))
LANGCHAIN_STREAM = OPTS.get("langchain") == "1"


def scenario_env() -> dict[str, str]:
    if SCENARIO == "stream":
        return {"FAKE_TOOL_TURNS": "0", "FAKE_FINAL_TOKENS": str(TOKENS)}
    if SCENARIO == "tools":
        return {
            "FAKE_TOOL_TURNS": str(TOOL_TURNS),
            "FAKE_TOOL_TURN_TOKENS": str(TOOL_TURN_TOKENS),
            "FAKE_FINAL_TOKENS": "50",
            "FAKE_TOOL_NAME": OPTS.get("tool", "ls"),
            "FAKE_TOOL_ARGS": OPTS.get("tool_args", '{"path": "."}'),
        }
    raise SystemExit(SCENARIO)


class Client:
    def __init__(self, proc: asyncio.subprocess.Process) -> None:
        self.proc = proc
        self.next_id = 0
        self.updates = 0
        self.update_bytes = 0
        self.pending: dict[int, asyncio.Future] = {}
        self.reader = asyncio.create_task(self._read())

    async def _read(self) -> None:
        assert self.proc.stdout is not None
        while True:
            line = await self.proc.stdout.readline()
            if not line:
                break
            # Only the responses are parsed; a notification is counted by its method name.
            if b'"method":"session/update"' in line:
                self.updates += 1
                self.update_bytes += len(line)
                continue
            msg = json.loads(line)
            if "id" in msg and "method" not in msg:
                fut = self.pending.pop(msg["id"], None)
                if fut is not None:
                    fut.set_result(msg)
            elif "id" in msg and "method" in msg:
                # A request from the agent (permission): allow once.
                reply = {"jsonrpc": "2.0", "id": msg["id"], "result": {}}
                self.proc.stdin.write((json.dumps(reply) + "\n").encode())

    async def call(self, method: str, params: dict) -> dict:
        self.next_id += 1
        fut = asyncio.get_running_loop().create_future()
        self.pending[self.next_id] = fut
        req = {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}
        self.proc.stdin.write((json.dumps(req) + "\n").encode())
        await self.proc.stdin.drain()
        msg = await asyncio.wait_for(fut, 600)
        if "error" in msg:
            raise RuntimeError(f"{method}: {msg['error']}")
        return msg["result"]


async def one_run(port: int) -> dict:
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp, "home")
        home.mkdir()
        work = Path(tmp, "work")
        work.mkdir()
        for i in range(10):
            Path(work, f"file{i}.txt").write_text("x\n")
        (home / "agent.toml").write_text(
            'permission = "always-approve"\nthinking_level = "off"\n'
            "[model]\n"
            'provider = "openai"\nid = "fake"\n'
            f'base_url = "http://127.0.0.1:{port}/v1"\n'
            'api_key_env = "FAKE_LLM_KEY"\n'
            "context_window = 128000\n"
        )
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("PI_", "ZYCODE_", "OPENAI", "ANTHROPIC"))
        }
        env.update({"PI_HOME": str(home), "FAKE_LLM_KEY": "sk-fake", "NO_PROXY": "127.0.0.1"})
        if STANDBY:
            env["ZYCODE_WARM_STANDBY"] = "1"
        if LANGCHAIN_STREAM:
            env["PI_LANGCHAIN_STREAM"] = "1"
        cmd = list(AGENT_CMD)
        if PROFILE:
            cmd = [sys.executable, "-m", "cProfile", "-o", PROFILE, "-m", "pi_agent_cli"]
        proc = await asyncio.create_subprocess_exec(
            *cmd,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=open(Path(tmp, "stderr.txt"), "wb"),
            env=env,
            cwd=str(work),
            limit=64 * 1024 * 1024,
        )
        client = Client(proc)
        t_start = time.perf_counter()
        await client.call(
            "initialize", {"protocolVersion": 1, "clientCapabilities": {}}
        )
        t_init = time.perf_counter()
        await asyncio.sleep(IDLE)
        t_idle = time.perf_counter()
        session = await client.call("session/new", {"cwd": str(work), "mcpServers": []})
        sid = session["sessionId"]
        t_new = time.perf_counter()
        prompt_walls = []
        for i in range(PROMPTS):
            t0 = time.perf_counter()
            result = await client.call(
                "session/prompt",
                {"sessionId": sid, "prompt": [{"type": "text", "text": f"go {i}"}]},
            )
            prompt_walls.append(time.perf_counter() - t0)
            assert result.get("stopReason") == "end_turn", result
        proc.stdin.close()
        try:
            await asyncio.wait_for(proc.wait(), 30)
        except TimeoutError:
            proc.kill()
            await proc.wait()
        client.reader.cancel()
        usage = resource.getrusage(resource.RUSAGE_CHILDREN)
        err = Path(tmp, "stderr.txt").read_text(errors="replace")
        if "Traceback" in err:
            print(err[-3000:], file=sys.stderr)
        return {
            "init": t_init - t_start,
            "new": t_new - t_idle,
            "prompt": sum(prompt_walls),
            "prompt_walls": [round(w, 4) for w in prompt_walls],
            "updates": client.updates,
            "update_bytes": client.update_bytes,
            "child_cpu_total": usage.ru_utime + usage.ru_stime,
        }


async def amain() -> None:
    env = {**os.environ, **scenario_env()}
    server = subprocess.Popen(
        [sys.executable, str(HERE / "fake_openai.py")], stdout=subprocess.PIPE, env=env
    )
    port = int(server.stdout.readline())
    try:
        runs = []
        for _ in range(REPEAT):
            runs.append(await one_run(port))
            if PROFILE:
                break
        best = min(runs, key=lambda r: r["prompt"])
        print(
            json.dumps(
                {
                    "scenario": SCENARIO,
                    "opts": OPTS,
                    "best": best,
                    "prompts": [round(r["prompt"], 4) for r in runs],
                }
            )
        )
    finally:
        server.kill()


if __name__ == "__main__":
    asyncio.run(amain())
