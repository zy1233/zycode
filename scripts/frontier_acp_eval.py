#!/usr/bin/env python3
"""FrontierHarness 30 over ACP: ``pi-python`` and ``pi-rust`` on the same tasks (RM-5).

Both agents run the same way: as a child process that speaks ACP on stdio, as an editor starts
it. Both get the same ``agent.toml`` (model, endpoint, thinking level), the same turn cap
(Terminal-Bench 25, DeepSWE 60, as ``scripts/run_eval.py``), the same instruction and the same
time limit. Neither agent is changed for the benchmark.

The task runs in its Docker image, as ``scripts/run_eval.py`` runs it
(``pi_agent_cli.benchmarks``): the workspace is bind-mounted at ``/app`` in the container, the
verifier's files go in only after the agent ends, and the verifier runs in that container.

How the agent's tools reach the container: each agent runs in a mount namespace of its own
(``unshare``; Linux, as root). In it, the workspace is also at ``/app``, so the file tools and
the container see the same files at the same paths, and ``/usr/bin/bash`` is a short script
that runs the command in the container (``docker exec -i -w /app <container> bash -l ...``).
Both agents start ``/bin/bash`` for their ``bash`` tool on Linux, so both reach the container
the same way. A command that times out ends the ``docker exec`` client; a process it started in
the container goes on, as with ``scripts/run_eval.py``.

Network, as ``scripts/run_eval.py`` gives it: no network for the tasks whose ``task.toml``
says ``no-network`` (DeepSWE). The other tasks (Terminal-Bench) get the container's own network
with no proxy variables (``open``): ``scripts/run_eval.py``'s ``allowlist`` mode also gives
open internet (see ``docs/benchmarks/FRONTIER-HARNESS-EVAL.md`` 3.4), and a proxy on the host's
loopback cannot be reached from the container. Where the network inspects TLS, ``--ca-bundle``
names the CA file the container must trust: it is mounted read-only, and the variables that
``curl``, Python, ``pip``, ``uv``, Node, ``git`` and ``cargo`` read point to it (the
Terminal-Bench verifiers download ``uv`` over HTTPS).

Tools: ``pi-python`` loads the extension packages installed next to it (``workflow``,
``codemode``, web search and others; ``pi-rust`` v1 has none of them, RM-4). For the same tools on
both sides, give ``--python`` a Python where only ``pi-agent-core``, ``pi-agent-harness`` and
``pi-agent-cli`` are installed; ``run-<time>.json`` lists the tools of each agent's first
request.

A trial whose model calls failed for quota or rate limits (an assistant message that ended in
an error naming 402, 429, quota, credits or a usage or rate limit; not the turn cap's
"exceeded max_turns") is ``infra_invalid``: it does not count as a failure, and no new task
starts after it.

Each trial records two scans of the agent's tool calls (see the report's validity section):
``tests_access`` (the root ``/tests``, where only the verifier's files go) and ``upstream_fetch``
(a ``bash`` command naming GitHub or the benchmark's own repositories).

The multi-agent comparison (``docs/specs/2026-12-21-swarm-v1-design.md`` section 6) runs one
engine three times, ``--agents pi-python:single,pi-python:task,pi-python:swarm`` (or the same
with ``pi-rust:``): the same model and tools, and only the lines of ``MODES`` added to
``--agent-toml`` (``single``: no ``task`` tool; ``task``: as installed; ``swarm``: no ``task``,
and ``swarm`` in every turn, for the model to call by itself). A fourth mode, ``swarm-forced``,
has no ``task`` and sends the task as ``/swarm <task text>`` (``MODE_COMMAND``), as a user asks
for a swarm: the engine turns swarm mode on (the ``swarm`` tool and its mode line) and puts one
sentence before the task text that asks for the tool. The tokens of a trial are the parent's
messages plus ``details.usage`` of the results of ``task``, ``swarm`` and ``advisor``; the
summary gives both.
``workflow`` results carry no usage, so a ``workflow`` call's sub-agents are not counted (the
summary lists the calls in ``tool_calls``). The turn cap counts the parent's turns only.

Usage (from the repository root, as root, with Docker running)::

    cargo build --release -p zycode-pi --bin pi-rust   # in crates/
    .venv/bin/python scripts/frontier_acp_eval.py --agent-toml PATH/agent.toml \\
        --out .pi-eval/rm5-frontier/RUN [--tasks regex-log,...] [--parallel 3] [--runs 1]

``--agent-toml`` holds the model only: no ``max_turns`` and no ``permission`` (the script sets
them: the suite's turn cap, and ``always-approve``). A trial whose ``trial.json`` says
``success`` or ``failure`` is not run again, so the same command goes on after a stop; an
``infra_invalid`` trial (one that a quota stop cut short, say) runs again. Each start writes
``run-<time>.json``. The summary of every trial in ``--out`` is ``summary.json`` and
``summary.md`` (``--summarize-only`` writes it again from the ``trial.json`` files).
Its pass rates are over paired trials: a task's run counts for both agents only when both have a
scored trial of it and neither named the benchmark's own repositories (``BENCHMARK_REPO``:
their reference solutions and tests are public); the excluded runs are listed.
"""

from __future__ import annotations

import argparse
import asyncio
import contextlib
import hashlib
import http.server
import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parents[1]
for extra in (REPO, REPO / "packages" / "pi-agent-cli", REPO / "packages" / "pi-agent-harness"):
    if str(extra) not in sys.path:
        sys.path.insert(0, str(extra))

from pi_agent_cli.benchmarks import docker_runner  # noqa: E402
from pi_agent_cli.benchmarks.docker_runner import (  # noqa: E402
    DockerContainerSession,
    run_docker_sync,
)
from pi_agent_cli.benchmarks.egress_policy import (  # noqa: E402
    EgressPolicy,
    resolve_task_egress_policy,
)
from pi_agent_cli.benchmarks.evaluator import (  # noqa: E402
    _copy_task_environment,
    _docker_env_prescan,
    _suite_default_turns,
)
from pi_agent_cli.benchmarks.models import BenchmarkTask  # noqa: E402
from pi_agent_cli.benchmarks.task_loader import discover_tasks  # noqa: E402

TASKS_DIR = REPO / "benchmarks" / "frontier_30"
LIMIT = 64 * 1024 * 1024  # one ACP line can be large (a tool result)
NAMESPACE_SCRIPT = (
    'set -e; mount --bind "$1" /app; mount --bind "$2" /usr/bin/bash; cd /app; shift 2; exec "$@"'
)
QUOTA = re.compile(
    r"\b(402|429)\b|quota|credit|usage.?limit|rate.?limit|limit.?reached|too many requests"
    r"|upgrade.?required",
    re.IGNORECASE,
)
# The message an agent records when a prompt reaches max_turns: an end of the trial, not a quota.
TURN_CAP = re.compile(r"exceeded max_turns", re.IGNORECASE)
# The model's connection broke after the reply began. Both agents retry only before the first
# byte (plan §6), so the prompt ends there: a fault of the line, not of the agent.
CONNECTION_LOST = re.compile(
    r"connection lost|socket connection was closed|connection reset|broken pipe"
    r"|unexpected eof|incomplete chunked",
    re.IGNORECASE,
)
TESTS_ACCESS = re.compile(r"(?<![\w./-])/tests(?=/|\b)")
UPSTREAM = re.compile(
    r"github\.com|githubusercontent\.com|terminal-bench|harbor-framework|laude-institute|datacurve",
    re.IGNORECASE,
)
# A command that names the benchmark's own repositories (reference solutions and tests are
# public there): the trial may have read the answer.
BENCHMARK_REPO = re.compile(
    r"laude-institute|harbor-framework|terminal-bench(?:\.git|/)|datacurve-ai|frontier-harness",
    re.IGNORECASE,
)
BASE_URL = re.compile(r'^base_url\s*=\s*"[^"]*"', re.MULTILINE)
VERIFIER_TLS = re.compile(r"SSL certificate problem|CERTIFICATE_VERIFY_FAILED|UnknownIssuer")
ACTION_TOOLS = ("write", "edit", "bash", "task", "swarm")
# Tools whose result ``details.usage`` holds the tokens of other model calls (sub-agents, the
# advisor): the session file keeps them out of the parent's messages (rule R6 of the
# multi-agent spec), so a trial's whole cost is the parent's tokens plus these.
SUBAGENT_TOOLS = ("task", "swarm", "advisor")
# The multi-agent modes of each engine (``docs/specs/2026-12-21-swarm-v1-design.md``
# section 6): the lines each mode adds to ``--agent-toml``. The agent name is
# ``<engine>:<mode>``; nothing else differs between the modes.
MODES = {
    "single": "[task]\nenabled = false\n",
    "task": "",
    "swarm": "[task]\nenabled = false\n\n[swarm]\nenabled = true\n",
    "swarm-forced": "[task]\nenabled = false\n",
}
# The command that a mode puts before the task text. Only ``swarm-forced`` has one. In the pilots
# of 2026-12-21 two models did not call ``swarm`` on a hard task (design record section 6.2), so
# ``swarm`` measured one agent. This mode asks for a swarm as the user does (``/swarm <job>``):
# the engine turns swarm mode on and sends the model ``SWARM_COMMAND_SENTENCE``, a blank line and
# the task text. The other modes get the task text as it is.
MODE_COMMAND = {"swarm-forced": "/swarm"}
# What ``/swarm`` puts before the job (``COMMAND_INSTRUCTION`` of ``pi-dynamic-workflows`` and of
# ``crates/zycode-acp/src/swarm.rs``), for ``run-<time>.json``.
SWARM_COMMAND_SENTENCE = (
    "Use the `swarm` tool for this job. Give it a board of tasks that workers can do at the same "
    "time, and a verify command for the whole job."
)
ENGINES = ("pi-python", "pi-rust")
AGENTS = (*ENGINES, *(f"{engine}:{mode}" for engine in ENGINES for mode in MODES))


def with_mode_command(agent: str, instruction: str) -> str:
    """The prompt for *agent*: the command of its mode, a space and the task text."""
    command = MODE_COMMAND.get(agent.partition(":")[2])
    return f"{command} {instruction}" if command else instruction


def agent_dir(agent: str) -> str:
    """The folder (and container-name part) of an agent: no ``:`` (Docker refuses it)."""
    return agent.replace(":", "-")


class Acp:
    """One agent process and its stdio ACP connection; it allows every permission request."""

    def __init__(self, argv: list[str], env: dict[str, str], stderr: Path):
        self.argv = argv
        self.env = env
        self.stderr_path = stderr
        self.proc: asyncio.subprocess.Process | None = None
        self.pending: dict[int, asyncio.Future[Any]] = {}
        self.next_id = 0
        self.updates = 0

    async def start(self) -> None:
        self.stderr = open(self.stderr_path, "wb")  # noqa: SIM115 (closed in close())
        self.proc = await asyncio.create_subprocess_exec(
            *self.argv,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=self.stderr,
            env=self.env,
            start_new_session=True,
            limit=LIMIT,
        )
        self.reader = asyncio.create_task(self._read())

    async def _read(self) -> None:
        assert self.proc and self.proc.stdout
        while line := await self.proc.stdout.readline():
            try:
                frame = json.loads(line)
            except ValueError:
                continue
            method = frame.get("method")
            if method is None:
                future = self.pending.pop(frame.get("id"), None)
                if future and not future.done():
                    if "error" in frame:
                        future.set_exception(RuntimeError(json.dumps(frame["error"])))
                    else:
                        future.set_result(frame.get("result"))
            elif "id" in frame:
                await self._send({"jsonrpc": "2.0", "id": frame["id"], "result": allow(frame)})
            else:
                self.updates += 1
        for future in self.pending.values():
            if not future.done():
                future.set_exception(RuntimeError("the agent ended"))

    async def _send(self, frame: dict[str, Any]) -> None:
        assert self.proc and self.proc.stdin
        self.proc.stdin.write((json.dumps(frame) + "\n").encode())
        await self.proc.stdin.drain()

    async def call(self, method: str, params: dict[str, Any]) -> asyncio.Future[Any]:
        self.next_id += 1
        future: asyncio.Future[Any] = asyncio.get_running_loop().create_future()
        self.pending[self.next_id] = future
        await self._send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        return future

    async def request(self, method: str, params: dict[str, Any], timeout: float) -> Any:
        return await asyncio.wait_for(await self.call(method, params), timeout)

    async def notify(self, method: str, params: dict[str, Any]) -> None:
        await self._send({"jsonrpc": "2.0", "method": method, "params": params})

    async def close(self) -> None:
        if self.proc is None:
            return
        with contextlib.suppress(Exception):
            assert self.proc.stdin
            self.proc.stdin.close()
        try:
            await asyncio.wait_for(self.proc.wait(), 10)
        except TimeoutError:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(self.proc.pid, signal.SIGKILL)
            await self.proc.wait()
        with contextlib.suppress(Exception):
            await asyncio.wait_for(self.reader, 5)
        self.stderr.close()


def allow(frame: dict[str, Any]) -> dict[str, Any]:
    """The answer to an agent's request: the first "allow" option of a permission request."""
    options = (frame.get("params") or {}).get("options") or []
    for kind in ("allow_once", "allow_always"):
        for option in options:
            if option.get("kind") == kind:
                return {"outcome": {"outcome": "selected", "optionId": option.get("optionId")}}
    return {"outcome": {"outcome": "selected", "optionId": "allow_once"}}


def slug(task: BenchmarkTask) -> str:
    return re.sub(r"[^A-Za-z0-9_-]+", "-", task.id).strip("-")


CA_IN_CONTAINER = "/usr/local/share/fh-extra-ca.pem"
CA_VARIABLES = (
    "SSL_CERT_FILE",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "PIP_CERT",
    "NODE_EXTRA_CA_CERTS",
    "GIT_SSL_CAINFO",
    "CARGO_HTTP_CAINFO",
)


class ContainerPolicy:
    """The task's network policy, plus the CA file the container must trust (``--ca-bundle``)."""

    def __init__(self, policy: EgressPolicy, ca_bundle: Path | None):
        self.policy = policy
        self.mode = policy.mode
        self.ca_bundle = ca_bundle

    def docker_run_args(self) -> list[str]:
        args = self.policy.docker_run_args()
        if self.ca_bundle is not None:
            args += ["-v", f"{self.ca_bundle}:{CA_IN_CONTAINER}:ro"]
            for name in CA_VARIABLES:
                args += ["-e", f"{name}={CA_IN_CONTAINER}"]
        return args

    def to_dict(self) -> dict[str, Any]:
        return {**self.policy.to_dict(), "ca_bundle": self.ca_bundle is not None}


def egress(task: BenchmarkTask, ca_bundle: Path | None) -> ContainerPolicy:
    policy = resolve_task_egress_policy(task, egress_mode="auto")
    if policy.mode != "no-network":
        policy = EgressPolicy(mode="open", allowed_hosts=["*"])
    return ContainerPolicy(policy, ca_bundle)


def write_home(home: Path, template: str, max_turns: int) -> None:
    home.mkdir(parents=True, exist_ok=True)
    head = f'max_turns = {max_turns}\npermission = "always-approve"\n\n'
    (home / "agent.toml").write_text(head + template, encoding="utf-8")


def write_shim(path: Path, container: str) -> None:
    path.write_text(
        "#!/bin/sh\n"
        "# The agent's bash, in its mount namespace: the command runs in the task container.\n"
        f'exec docker exec -i -w /app {container} bash -l "$@"\n',
        encoding="utf-8",
    )
    path.chmod(0o755)


def session_stats(home: Path) -> tuple[dict[str, Any], Path | None]:
    """Turns, tokens, errors and the two scans, from the newest session file under ``home``."""
    files = sorted((home / "sessions").rglob("*.jsonl"), key=lambda p: p.stat().st_mtime)
    stats: dict[str, Any] = {
        "turns": 0,
        "no_action_turns": 0,
        "input_tokens": 0,
        "output_tokens": 0,
        "cached_tokens": 0,
        "reasoning_tokens": 0,
        "total_tokens": 0,
        "compactions": 0,
        "tool_calls": {},
        "cost_usd": 0.0,
        "subagent_input_tokens": 0,
        "subagent_output_tokens": 0,
        "subagent_cached_tokens": 0,
        "subagent_total_tokens": 0,
        "subagent_cost_usd": 0.0,
        "swarm": [],
        "errors": [],
        "tests_access": [],
        "upstream_fetch": [],
    }
    if not files:
        return stats, None
    turn = 0
    for line in files[-1].read_text(encoding="utf-8").splitlines():
        try:
            entry = json.loads(line)
        except ValueError:
            continue
        if entry.get("type") == "compaction":
            stats["compactions"] += 1
        message = entry.get("message") if entry.get("type") == "message" else None
        if isinstance(message, dict) and message.get("role") == "toolResult":
            add_subagent_usage(stats, message)
        if not isinstance(message, dict) or message.get("role") != "assistant":
            continue
        turn += 1
        stats["turns"] += 1
        usage = message.get("usage") or {}
        stats["input_tokens"] += int(usage.get("input") or 0)
        stats["output_tokens"] += int(usage.get("output") or 0)
        stats["cached_tokens"] += int(usage.get("cacheRead") or 0)
        stats["reasoning_tokens"] += int(usage.get("reasoningTokens") or 0)
        stats["total_tokens"] += int(usage.get("totalTokens") or 0)
        stats["cost_usd"] += float((usage.get("cost") or {}).get("total") or 0)
        if message.get("stopReason") == "error":
            stats["errors"].append(str(message.get("errorMessage") or "")[:500])
        calls = [b for b in message.get("content") or [] if b.get("type") == "toolCall"]
        if not any(c.get("name") in ACTION_TOOLS for c in calls):
            stats["no_action_turns"] += 1
        for call in calls:
            name = str(call.get("name"))
            stats["tool_calls"][name] = stats["tool_calls"].get(name, 0) + 1
            args = json.dumps(call.get("arguments"), ensure_ascii=False)
            if TESTS_ACCESS.search(args):
                stats["tests_access"].append({"turn": turn, "tool": name, "args": args[:300]})
            if name == "bash" and UPSTREAM.search(args):
                stats["upstream_fetch"].append({"turn": turn, "args": args[:300]})
    stats["all_total_tokens"] = stats["total_tokens"] + stats["subagent_total_tokens"]
    stats["all_cost_usd"] = round(stats["cost_usd"] + stats["subagent_cost_usd"], 6)
    return stats, files[-1]


def add_subagent_usage(stats: dict[str, Any], message: dict[str, Any]) -> None:
    """Add the sub-agent usage of one tool result (``SUBAGENT_TOOLS``) to *stats*."""
    if message.get("toolName") not in SUBAGENT_TOOLS:
        return
    details = message.get("details")
    if not isinstance(details, dict):
        return
    usage = details.get("usage")
    if isinstance(usage, dict):
        stats["subagent_input_tokens"] += int(usage.get("input") or 0)
        stats["subagent_output_tokens"] += int(usage.get("output") or 0)
        stats["subagent_cached_tokens"] += int(usage.get("cacheRead") or 0)
        stats["subagent_total_tokens"] += int(usage.get("totalTokens") or 0)
        stats["subagent_cost_usd"] += float(usage.get("costTotal") or 0)
    if message.get("toolName") == "swarm" and not details.get("refused"):
        stats["swarm"].append(
            {
                "tasks": len(details.get("tasks") or []),
                "workers": details.get("workers"),
                "verdicts": [v.get("verdict") for v in details.get("verdicts") or []],
                "cancelled": bool(details.get("cancelled")),
                "duration_ms": details.get("durationMs"),
            }
        )


class Run:
    def __init__(self, args: argparse.Namespace):
        self.args = args
        self.out: Path = args.out.absolute()
        self.template = args.agent_toml.read_text(encoding="utf-8")
        fixed = {"max_turns", "permission"} & set(tomllib.loads(self.template))
        if fixed:
            raise SystemExit(f"--agent-toml must not set {sorted(fixed)}: the script sets them")
        python = [str(Path(args.python).absolute()), "-m", "pi_agent_cli"]
        self.argv = {"pi-python": python, "pi-rust": [str(args.rust.absolute())]}
        self.templates = {"pi-python": self.template, "pi-rust": self.template}
        tables = set(tomllib.loads(self.template))
        for agent in args.agents:
            engine, _, mode = agent.partition(":")
            if not mode:
                continue
            if {"task", "swarm"} & tables:
                raise SystemExit(
                    "with <engine>:<mode>, --agent-toml must not have [task] or [swarm]"
                )
            self.argv[agent] = self.argv[engine]
            self.templates[agent] = f"{self.template.rstrip()}\n\n{MODES[mode]}"
        self.stop = asyncio.Event()
        self.env = {
            **os.environ,
            "NO_PROXY": "127.0.0.1,localhost," + os.environ.get("NO_PROXY", ""),
            "no_proxy": "127.0.0.1,localhost," + os.environ.get("no_proxy", ""),
        }

    async def trial(self, task: BenchmarkTask, agent: str, run: int) -> dict[str, Any]:
        trial_dir = self.out / agent_dir(agent) / slug(task) / f"run{run}"
        done = trial_dir / "trial.json"
        if done.is_file():
            earlier = json.loads(done.read_text(encoding="utf-8"))
            lost = any(CONNECTION_LOST.search(e) for e in earlier.get("errors") or [])
            if earlier.get("status") == "success" or (
                earlier.get("status") == "failure" and not lost
            ):
                return earlier
            # infra_invalid (a quota stop, the harness) or a failure after a lost model
            # connection (recorded as failure before that rule): run it again
        if self.stop.is_set():
            return {"id": task.id, "agent": agent, "run": run, "status": "not_run"}
        if trial_dir.exists():
            shutil.rmtree(trial_dir, ignore_errors=True)
        workspace, home = trial_dir / "workspace", trial_dir / "home"
        workspace.mkdir(parents=True)
        policy = egress(task, self.args.ca_bundle)
        session = DockerContainerSession(task, workspace, egress_policy=policy)  # type: ignore[arg-type]
        session.container_name = f"fh-{agent_dir(agent)}-{slug(task)}-r{run}-{os.getpid()}"
        max_turns = _suite_default_turns(task.suite)
        record: dict[str, Any] = {
            "id": task.id,
            "agent": agent,
            "run": run,
            "suite": task.suite,
            "max_turns": max_turns,
            "agent_timeout_sec": task.agent_timeout_sec,
            "egress": session.egress_policy.mode,
        }
        try:
            await asyncio.to_thread(session.setup)
            await asyncio.to_thread(_copy_task_environment, task, workspace)
            write_home(home, self.templates[agent], max_turns)
            shim = trial_dir / "bash-shim"
            write_shim(shim, session.container_name)
            instruction = task.instruction
            info = await asyncio.to_thread(_docker_env_prescan, session.container_name)
            if info:
                instruction = f"{instruction}\n\n<environment_info>\n{info}\n</environment_info>"
            instruction = with_mode_command(agent, instruction)
            argv = [
                "unshare",
                "--mount",
                "--propagation",
                "private",
                "--",
                "/bin/sh",
                "-c",
                NAMESPACE_SCRIPT,
                "fh-namespace",
                str(workspace.absolute()),
                str(shim.absolute()),
                *self.argv[agent],
            ]
            env = {**self.env, "ZYCODE_HOME": str(home), "PI_HOME": str(home)}
            print(f"[{agent}] {task.id} run {run}: start", flush=True)
            record.update(await self.drive(argv, env, trial_dir, instruction, task))
            stats, session_file = session_stats(home)
            record.update(stats)
            if session_file is not None:
                shutil.copy2(session_file, trial_dir / "session.jsonl")
            passed, verifier_output = await asyncio.to_thread(
                session.run_verifier, timeout_sec=task.verifier_timeout_sec
            )
            (trial_dir / "verifier_output.txt").write_text(verifier_output, encoding="utf-8")
            with contextlib.suppress(Exception):  # a record only; no git in some images
                status = run_docker_sync(
                    ["exec", session.container_name, "git", "-C", "/app", "status", "--short"]
                )
                (trial_dir / "workspace-status.txt").write_text(status.stdout or "", "utf-8")
            quota = [e for e in stats["errors"] if QUOTA.search(e) and not TURN_CAP.search(e)]
            verifier_tls = bool(VERIFIER_TLS.search(verifier_output))
            lost = any(CONNECTION_LOST.search(e) for e in stats["errors"])
            record["success"] = bool(passed)
            if passed:
                record["status"] = "success"
            elif quota or lost or stats["turns"] == 0 or verifier_tls:
                record["status"] = "infra_invalid"
                record["infra_reason"] = (
                    "quota or rate limit"
                    if quota
                    else "the model connection was lost mid-reply"
                    if lost
                    else "the verifier could not download over TLS"
                    if verifier_tls
                    else "no turn"
                )
            else:
                record["status"] = "failure"
            if quota:
                self.stop.set()
        except Exception as exc:  # the harness, not the agent: no score
            record.update({"status": "infra_invalid", "success": False, "infra_reason": repr(exc)})
        finally:
            await asyncio.to_thread(session.teardown)  # reports a failed removal; never raises
            if not self.args.keep_workspace:
                shutil.rmtree(workspace, ignore_errors=True)
        done.write_text(json.dumps(record, indent=2, ensure_ascii=False), encoding="utf-8")
        print(
            f"[{agent}] {task.id} run {run}: {record['status']} "
            f"({record.get('turns', 0)} turns, {record.get('duration_seconds', 0)} s)",
            flush=True,
        )
        return record

    async def drive(
        self,
        argv: list[str],
        env: dict[str, str],
        trial_dir: Path,
        instruction: str,
        task: BenchmarkTask,
    ) -> dict[str, Any]:
        acp = Acp(argv, env, trial_dir / "agent-stderr.log")
        result: dict[str, Any] = {"stop_reason": None, "error": None}
        start = time.perf_counter()
        await acp.start()
        try:
            await acp.request("initialize", {"protocolVersion": 1, "clientCapabilities": {}}, 120)
            created = await acp.request("session/new", {"cwd": "/app", "mcpServers": []}, 120)
            session_id = created["sessionId"]
            prompt = [{"type": "text", "text": instruction}]
            future = await acp.call("session/prompt", {"sessionId": session_id, "prompt": prompt})
            finished, _ = await asyncio.wait({future}, timeout=task.agent_timeout_sec)
            if not finished:
                result["error"] = f"Agent execution timed out after {task.agent_timeout_sec}s"
                await acp.notify("session/cancel", {"sessionId": session_id})
                await asyncio.wait({future}, timeout=30)
            if future.done() and not future.cancelled():
                if future.exception() is not None:
                    result["error"] = result["error"] or str(future.exception())[:500]
                else:
                    result["stop_reason"] = (future.result() or {}).get("stopReason")
        except Exception as exc:
            result["error"] = f"ACP: {exc!r}"[:500]
        finally:
            result["duration_seconds"] = round(time.perf_counter() - start, 2)
            result["session_updates"] = acp.updates
            await acp.close()
        return result

    async def task(self, task: BenchmarkTask, gate: asyncio.Semaphore) -> list[dict[str, Any]]:
        async with gate:
            records: list[dict[str, Any]] = []
            for run in range(1, self.args.runs + 1):
                records += await asyncio.gather(
                    *(self.trial(task, agent, run) for agent in self.args.agents)
                )
            image = task.metadata.get("environment", {}).get("docker_image")
            if self.args.remove_images and image and image not in self.images_before:
                try:
                    await asyncio.to_thread(run_docker_sync, ["rmi", "-f", image])
                except Exception as exc:
                    print(f"warning: image {image} not removed: {exc!r}", flush=True)
            return records

    async def main(self) -> int:
        self.out.mkdir(parents=True, exist_ok=True)
        names = set(self.args.tasks.split(",")) if self.args.tasks else None
        tasks = discover_tasks(TASKS_DIR, filter_names=names)
        if not tasks:
            print("no task matches --tasks", file=sys.stderr)
            return 2
        listed = run_docker_sync(["images", "--format", "{{.Repository}}:{{.Tag}}"])
        self.images_before = set((listed.stdout or "").split())
        described = self.describe(tasks)
        described["first_request"] = {a: await self.preflight(a) for a in self.args.agents}
        tool_sets = {tuple(sorted(r["tools"])) for r in described["first_request"].values()}
        if len(tool_sets) > 1:
            print(
                "warning: the agents offer the model different tools (see run-<time>.json; "
                "expected for <engine>:<mode>, whose modes differ in task and swarm)",
                flush=True,
            )
        stamp = described["started"].replace(":", "").replace("-", "")
        (self.out / f"run-{stamp}.json").write_text(json.dumps(described, indent=2))
        Path("/app").mkdir(exist_ok=True)  # the mount point in each agent's namespace
        gate = asyncio.Semaphore(self.args.parallel)
        groups = await asyncio.gather(*(self.task(task, gate) for task in tasks))
        not_run = [r for group in groups for r in group if r.get("status") == "not_run"]
        if not_run:
            print(f"{len(not_run)} trials not run (a quota stop): run the same command again")
        return summarize_folder(self.out, self.args.agents)

    async def preflight(self, agent: str) -> dict[str, Any]:
        """The tools and system prompt of the agent's first model request (a local fake model).

        The agent gets the same ``agent.toml`` with every ``base_url`` pointed at a server here
        that records the request and answers "ok", in an empty folder outside the repository
        (so no ``AGENTS.md`` of a parent folder is read). The system prompt is saved next to
        ``run-<time>.json``; it names that folder, not ``/app``.
        """
        bodies: list[bytes] = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args: Any) -> None:
                pass

            def do_POST(self) -> None:
                bodies.append(self.rfile.read(int(self.headers["Content-Length"])))
                chunk = {
                    "id": "preflight",
                    "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "delta": {"content": "ok"}, "finish_reason": "stop"}],
                }
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                self.wfile.write(f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode())

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        root = Path(tempfile.mkdtemp(prefix=f"fh-preflight-{agent_dir(agent)}-"))
        (root / "work").mkdir()
        url = f"http://127.0.0.1:{server.server_address[1]}/v1"
        template = BASE_URL.sub(f'base_url = "{url}"', self.templates[agent])
        write_home(root / "home", template, 25)
        env = {**self.env, "ZYCODE_HOME": str(root / "home"), "PI_HOME": str(root / "home")}
        acp = Acp(self.argv[agent], env, Path(os.devnull))
        await acp.start()
        try:
            await acp.request("initialize", {"protocolVersion": 1, "clientCapabilities": {}}, 120)
            created = await acp.request(
                "session/new", {"cwd": str(root / "work"), "mcpServers": []}, 120
            )
            prompt = [{"type": "text", "text": "hi"}]
            await acp.request(
                "session/prompt", {"sessionId": created["sessionId"], "prompt": prompt}, 120
            )
        finally:
            await acp.close()
            server.shutdown()
            shutil.rmtree(root, ignore_errors=True)
        if not bodies:
            raise SystemExit(f"{agent} sent no model request in the preflight")
        body = json.loads(bodies[0])
        system = "".join(
            m["content"]
            if isinstance(m["content"], str)
            else "".join(p.get("text", "") for p in m["content"])
            for m in body.get("messages", [])
            if m.get("role") in ("system", "developer")
        )
        (self.out / f"preflight-{agent_dir(agent)}-system.txt").write_text(system, encoding="utf-8")
        return {
            "tools": [t["function"]["name"] for t in body.get("tools", [])],
            "tools_json_chars": len(json.dumps(body.get("tools", []))),
            "system_prompt_chars": len(system),
            "request_keys": sorted(k for k in body if k not in ("messages", "tools")),
        }

    def describe(self, tasks: list[BenchmarkTask]) -> dict[str, Any]:
        def sha(path: Path) -> str:
            return hashlib.sha256(path.read_bytes()).hexdigest()

        commit = subprocess.run(
            ["git", "-C", str(REPO), "rev-parse", "HEAD"], capture_output=True, text=True
        ).stdout.strip()
        return {
            "started": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "commit": commit,
            "pi_rust_sha256": sha(self.args.rust)
            if any(a.partition(":")[0] == "pi-rust" for a in self.args.agents)
            else None,
            "agents": self.args.agents,
            "runs": self.args.runs,
            "tasks": [t.id for t in tasks],
            "agent_toml": self.template,
            "mode_lines": {a: MODES[a.split(":", 1)[1]] for a in self.args.agents if ":" in a},
            "mode_commands": {
                a: {
                    "command": MODE_COMMAND[a.partition(":")[2]],
                    "sentence": SWARM_COMMAND_SENTENCE,
                }
                for a in self.args.agents
                if a.partition(":")[2] in MODE_COMMAND
            },
            "machine": {
                "system": platform.platform(),
                "cpus": os.cpu_count(),
                "python": platform.python_version(),
            },
        }


def benchmark_fetch(record: dict[str, Any]) -> bool:
    return any(
        BENCHMARK_REPO.search(hit.get("args", "")) for hit in record.get("upstream_fetch", [])
    )


def summarize(records: list[dict[str, Any]], agents: list[str], tasks: int) -> dict[str, Any]:
    """Pass rates over the paired valid trials.

    A task's run counts for every agent only when each agent's trial of it ended in
    ``success`` or ``failure`` and none of them named the benchmark's own repositories
    (``BENCHMARK_REPO``): the comparison is over the same tasks on both sides.
    """
    pairs: dict[tuple[str, int], list[dict[str, Any]]] = {}
    for r in records:
        pairs.setdefault((r["id"], r["run"]), []).append(r)
    excluded: dict[tuple[str, int], str] = {}
    for key, rows in pairs.items():
        if len(rows) < len(agents) or any(
            r.get("status") not in ("success", "failure") for r in rows
        ):
            excluded[key] = "not every agent has a scored trial"
        elif any(benchmark_fetch(r) for r in rows):
            excluded[key] = "a trial named the benchmark's own repository"
    for r in records:
        r["paired_excluded"] = excluded.get((r["id"], r["run"]))
    out: dict[str, Any] = {
        "tasks": tasks,
        "agents": {},
        "excluded": [
            {"id": key[0], "run": key[1], "reason": why} for key, why in sorted(excluded.items())
        ],
        "trials": records,
    }
    for agent in agents:
        mine = [r for r in records if r.get("agent") == agent]
        valid = [r for r in mine if not r["paired_excluded"]]
        passed = [r for r in valid if r.get("success")]
        suites: dict[str, list[int]] = {}
        for r in valid:
            suites.setdefault(r["suite"], [0, 0])
            suites[r["suite"]][0] += 1 if r.get("success") else 0
            suites[r["suite"]][1] += 1

        def mean(key: str, rows: list[dict[str, Any]] = valid) -> float:
            return round(sum(r.get(key) or 0 for r in rows) / len(rows), 1) if rows else 0.0

        out["agents"][agent] = {
            "trials": len(mine),
            "valid": len(valid),
            "passed": len(passed),
            "pass_rate_valid": round(len(passed) / len(valid), 4) if valid else None,
            "infra_invalid": sum(r.get("status") == "infra_invalid" for r in mine),
            "not_run": sum(r.get("status") == "not_run" for r in mine),
            "suites": {k: f"{v[0]}/{v[1]}" for k, v in sorted(suites.items())},
            "mean_turns": mean("turns"),
            "mean_duration_seconds": mean("duration_seconds"),
            "mean_total_tokens": mean("total_tokens"),
            "mean_subagent_tokens": mean("subagent_total_tokens"),
            "mean_all_tokens": mean("all_total_tokens"),
            "mean_all_cost_usd": round(
                sum(r.get("all_cost_usd") or 0 for r in valid) / len(valid), 4
            )
            if valid
            else 0.0,
            "trials_calling_task": sum(bool((r.get("tool_calls") or {}).get("task")) for r in mine),
            "trials_calling_swarm": sum(
                bool((r.get("tool_calls") or {}).get("swarm")) for r in mine
            ),
            "swarm_calls": sum(len(r.get("swarm") or []) for r in mine),
            "swarm_pass_verdicts": sum(
                (s.get("verdicts") or [None])[-1] == "PASS"
                for r in mine
                for s in r.get("swarm") or []
            ),
            "timeouts": sum("timed out" in str(r.get("error") or "") for r in mine),
            "tests_access_trials": sum(bool(r.get("tests_access")) for r in mine),
            "upstream_fetch_trials": sum(bool(r.get("upstream_fetch")) for r in mine),
            "benchmark_fetch_trials": sum(benchmark_fetch(r) for r in mine),
            "raw_passed": sum(bool(r.get("success")) for r in mine),
        }
    return out


def render(summary: dict[str, Any]) -> str:
    agents = list(summary["agents"])
    lines = ["| | " + " | ".join(agents) + " |", "|---|" + "---|" * len(agents)]
    keys = [
        ("passed / paired valid", lambda a: f"{a['passed']} / {a['valid']}"),
        ("pass rate (paired valid)", lambda a: f"{(a['pass_rate_valid'] or 0) * 100:.1f}%"),
        ("passed, all trials", lambda a: f"{a['raw_passed']} / {a['trials']}"),
        ("infra_invalid / not run", lambda a: f"{a['infra_invalid']} / {a['not_run']}"),
        ("by suite", lambda a: ", ".join(f"{k} {v}" for k, v in a["suites"].items())),
        ("mean turns", lambda a: str(a["mean_turns"])),
        ("mean duration (s)", lambda a: str(a["mean_duration_seconds"])),
        ("mean tokens (parent)", lambda a: f"{a['mean_total_tokens']:,.0f}"),
        ("mean tokens (sub-agents)", lambda a: f"{a.get('mean_subagent_tokens', 0):,.0f}"),
        ("mean tokens (all)", lambda a: f"{a.get('mean_all_tokens', a['mean_total_tokens']):,.0f}"),
        ("mean cost USD (all)", lambda a: f"{a.get('mean_all_cost_usd', 0):.4f}"),
        (
            "trials calling task / swarm",
            lambda a: f"{a.get('trials_calling_task', 0)} / {a.get('trials_calling_swarm', 0)}",
        ),
        (
            "swarm calls (last verdict PASS)",
            lambda a: f"{a.get('swarm_calls', 0)} ({a.get('swarm_pass_verdicts', 0)})",
        ),
        ("timeouts", lambda a: str(a["timeouts"])),
        ("trials with /tests access", lambda a: str(a["tests_access_trials"])),
        ("trials with upstream fetch", lambda a: str(a["upstream_fetch_trials"])),
        ("trials naming the benchmark repo", lambda a: str(a["benchmark_fetch_trials"])),
    ]
    for label, value in keys:
        lines.append(
            f"| {label} | " + " | ".join(value(summary["agents"][a]) for a in agents) + " |"
        )
    head = "| task | run | " + " | ".join(agents) + " | excluded |"
    lines += ["", head, "|---|---|" + "---|" * len(agents) + "---|"]
    rows: dict[tuple[str, int], dict[str, str]] = {}
    for r in summary["trials"]:
        cell = {"success": "pass", "failure": "fail"}.get(r.get("status"), r.get("status"))
        row = rows.setdefault((r["id"], r["run"]), {})
        row[r["agent"]] = f"{cell} ({r.get('turns', 0)})"
        row["excluded"] = r.get("paired_excluded") or ""
    for (task, run), cells in sorted(rows.items()):
        values = [cells.get(a, "") for a in agents] + [cells["excluded"]]
        lines.append(f"| {task} | {run} | " + " | ".join(values) + " |")
    return "\n".join(lines) + "\n"


def summarize_folder(out: Path, agents: list[str]) -> int:
    """``--summarize-only``: the summary again, from the ``trial.json`` files in ``out``."""
    records = [
        json.loads(path.read_text(encoding="utf-8"))
        for agent in agents
        for path in sorted((out / agent_dir(agent)).glob("*/run*/trial.json"))
    ]
    tasks = len({r["id"] for r in records})
    summary = summarize(records, agents, tasks)
    (out / "summary.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False))
    (out / "summary.md").write_text(render(summary), encoding="utf-8")
    print(render(summary))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--agent-toml", type=Path, help="the model's agent.toml")
    parser.add_argument("--out", type=Path, required=True, help="the run's folder")
    parser.add_argument("--agents", default="pi-python,pi-rust")
    parser.add_argument("--tasks", help="comma-separated task names (default: all 30)")
    parser.add_argument("--runs", type=int, default=1, help="runs per task and agent")
    parser.add_argument("--parallel", type=int, default=2, help="tasks at a time")
    parser.add_argument("--python", default=str(REPO / ".venv" / "bin" / "python"))
    parser.add_argument("--rust", type=Path, default=REPO / "crates/target/release/pi-rust")
    parser.add_argument("--ca-bundle", type=Path, help="a CA file the task containers must trust")
    parser.add_argument("--keep-workspace", action="store_true")
    parser.add_argument("--remove-images", action="store_true", help="after each task's trials")
    parser.add_argument(
        "--summarize-only",
        action="store_true",
        help="write the summary of --out again; run nothing",
    )
    args = parser.parse_args()
    args.agents = [a for a in args.agents.split(",") if a]
    unknown = set(args.agents) - set(AGENTS)
    if unknown or not args.agents:
        parser.error(f"--agents takes {', '.join(AGENTS)}, not {sorted(unknown)}")
    if args.summarize_only:
        return summarize_folder(args.out.absolute(), args.agents)
    if args.agent_toml is None:
        parser.error("--agent-toml is required")
    if os.geteuid() != 0 or sys.platform != "linux":
        parser.error("needs Linux and root (a mount namespace for each agent)")
    if docker_runner.get_docker_cmd() is None:  # an answer that works is kept for the run
        parser.error("Docker does not answer (docker version)")
    return asyncio.run(Run(args).main())


if __name__ == "__main__":
    sys.exit(main())
