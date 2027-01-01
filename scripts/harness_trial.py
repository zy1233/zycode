#!/usr/bin/env python3
"""A small trial of the harness comparison: zycode, pi and MiniMax Code on a few Arena tasks.

The trial checks the chain (Docker, Harbor, the three programs, the token count, the limits of
the provider). It is too small to say which program is better.

    python3 scripts/harness_trial.py check --model MODEL     # needs: Docker, a key, web access
    python3 scripts/harness_trial.py start --model MODEL     # in the background; go on after a stop
    python3 scripts/harness_trial.py wait                    # up to 9 minutes; run it again
    python3 scripts/harness_trial.py report                  # the table so far

``start`` runs the checks first. They ask the provider how many free requests are left today and
send two short requests to the model. Then each task runs with the three programs side by side,
one Harbor job for each run, all through the proxy of ``model_count_proxy.py``. After each task
the results are saved in ``--out`` (and pushed with ``--push``). ``start`` again goes on with the
runs that have no counted result: a run counts when the task's own test gave a grade and neither
the provider's limit nor a broken installation got in its way. The first counted result stays.

A model whose name does not end in ``:free`` costs money: the script refuses it without
``--paid`` and a limit in ``--max-cost`` (USD). The limit holds for all starts with the same
``--out`` together, checks included, and the script does not send a request that could pass it.
With a free model it stops at the first request that has a price. ``--provider`` keeps all
requests at one provider; without it OpenRouter may choose another one for each request.

The context of the three programs is what the provider gives for the model. A run is summed up
after its last request has ended (``--settle`` seconds at most), and the table says how many
requests have no token count. ``report`` counts again from the log of the requests and, where the
transcripts are still in ``--work``, looks for lookups again. It changes no saved result.

``--build NAME=FILE`` (twice or more) compares local builds of zycode in place of the three
programs, for example with the old and the new text of a prompt. They run in the order given, so
give them the other way round in the next round. ``--set NAME:replay_reasoning=true`` turns that
setting on for one of them: the earlier thinking of the model goes back to it. The checks then ask
the provider first if the model gets that text, and stop when it does not. ``--set
NAME:codemode=false`` turns code mode off for one of them.

The marks of ``answer_lookups.py`` stand beside each run ("look at"). They are the same check for
every program and no verdict: a person reads them and decides, before a pass counts.

Saved for publication: numbers, versions, error texts without account ids, and the addresses and
commands of the marks. The transcripts stay in ``--work``, outside the repository.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from collections import Counter
from collections.abc import Sequence
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
from answer_lookups import signs, tool_calls
from model_count_proxy import TRY_AGAIN, CountProxy, Settings, cost_of, scrubbed, total

REPO = Path(__file__).resolve().parents[1]
HARBOR = "0.31.0"
DATASET = "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0"
# Short tasks that most programs of the Arena pass, so that a failure points at the chain.
# kv-store-grpc needs a server that lives on after the program has ended.
TASKS = (
    "fix-git",
    "log-summary-date-ranges",
    "constraints-scheduling",
    "fix-code-vulnerability",
    "kv-store-grpc",
)
OUTPUT = 131_072
# The released versions of 2026-12-26, with the settings of the Arena's own runs. ``limits``: what
# the program is told about the model, from the provider's facts.
PROGRAMS: dict[str, dict[str, Any]] = {
    "zycode": {
        "agent": "arena_zycode_agent:CustomAgent",
        "version": "1.10.0",
        "sha256": "048c7a88300f77e20b32875a429a47affe0d29df04c8ee3229b1d2a51f03ba26",
        "reasoning_effort": "max",
        "limits": ("context_window",),
    },
    "pi": {
        "agent": "pi",
        "version": "1.12.0",
        "model_api": "openai-completions",
        "reasoning_effort": "max",
        "limits": ("context_window", "max_output_tokens"),
    },
    "mcode": {
        "agent": "mcode",
        "version": "0.9.2",
        "api_format": "openai-completions",
        "limits": ("context_window", "max_output_tokens"),
    },
}


# Settings of zycode (``arena_zycode_agent.py``) that ``--set`` may change for one build.
SWITCHES = ("replay_reasoning", "codemode")


def local_builds(given: list[str], switches: Sequence[str] = ()) -> dict[str, dict[str, Any]]:
    """The programs of ``--build NAME=FILE``: zycode with a file in place of the release."""
    found: dict[str, dict[str, Any]] = {}
    for word in given:
        name, _, file = word.partition("=")
        path = Path(file).resolve()
        if not re.fullmatch(r"[a-z0-9]+", name) or name in found or not path.is_file():
            raise Problem(f"--build needs a new NAME (a-z, 0-9) and a file: {word}")
        checksum = hashlib.sha256(path.read_bytes()).hexdigest()
        more = {"version": name, "sha256": checksum, "program": str(path)}
        found[name] = {**PROGRAMS["zycode"], **more}
    if len(found) == 1:
        raise Problem("one --build compares nothing; give two")
    for word in switches:
        name, _, rest = word.partition(":")
        key, _, value = rest.partition("=")
        if name not in found or key not in SWITCHES or value not in ("true", "false"):
            raise Problem(f"--set needs NAME:KEY=true or false, with a KEY of {SWITCHES}: {word}")
        found[name][key] = value
    return found


# Failures of the set-up or of the provider, by the names that Harbor gives them.
NOT_THE_PROGRAM = re.compile(r"RateLimit|Setup|Build|EnvironmentStart|Overloaded|Connection")
CA_FILES = ("SSL_CERT_FILE", "REQUESTS_CA_BUNDLE", "CURL_CA_BUNDLE", "NODE_EXTRA_CA_CERTS")
CA_NAMES = (*CA_FILES, "PIP_CERT", "GIT_SSL_CAINFO")
WEB = (
    "https://github.com",
    "https://raw.githubusercontent.com/nvm-sh/nvm/master/README.md",
    "https://nodejs.org/dist/index.json",
    "https://registry.npmjs.org/semver",
    "https://pypi.org/simple/pip/",
)


class Problem(RuntimeError):
    """A reason to stop that a person must read."""


def run(argv: list[Any], limit: float = 600, **more: Any) -> subprocess.CompletedProcess[str]:
    argv = [str(a) for a in argv]
    return subprocess.run(argv, capture_output=True, text=True, timeout=limit, check=False, **more)


def last_words(done: subprocess.CompletedProcess[str]) -> str:
    return scrubbed((done.stderr or done.stdout)[-1500:])


# --- what the trial needs -----------------------------------------------------------------


def start_docker() -> None:
    if run(["docker", "info"]).returncode == 0:
        return
    if not shutil.which("dockerd"):
        raise Problem("Docker does not run here, and there is no dockerd to start")
    with open("/tmp/harness-trial-dockerd.log", "ab") as log:
        subprocess.Popen(["dockerd"], stdout=log, stderr=log, start_new_session=True)
    for _ in range(60):
        if run(["docker", "info"]).returncode == 0:
            return
        time.sleep(0.5)
    raise Problem("dockerd did not start: see /tmp/harness-trial-dockerd.log")


def install_harbor(work: Path) -> Path:
    program = work / "harbor" / "bin" / "harbor"
    if not program.exists():
        if sys.version_info < (3, 12):
            raise Problem(f"Harbor needs Python 3.12, this is {sys.version.split()[0]}")
        done = run([sys.executable, "-m", "venv", work / "harbor"])
        pip = [program.with_name("python"), "-m", "pip", "install", "-q", f"harbor=={HARBOR}"]
        done = done if done.returncode else run(pip, 900)
        if done.returncode:
            raise Problem(f"Harbor did not install: {last_words(done)}")
    return program


def container_settings(work: Path) -> Path:
    """The compose file for every container: the certificates that this computer trusts.

    A cloud computer may read all web traffic, so its own certificate must be known inside the
    containers too. Without such a certificate the file changes nothing.
    """
    bundle = next((os.environ[n] for n in CA_FILES if Path(os.environ.get(n, "")).is_file()), None)
    main: dict[str, Any] = {}
    if bundle:
        inside = "/opt/trial-ca.crt"
        main = {
            "environment": dict.fromkeys(CA_NAMES, inside),
            "volumes": [f"{Path(bundle).resolve()}:{inside}:ro"],
        }
    path = work / "compose.json"  # JSON is YAML
    path.write_text(json.dumps({"services": {"main": main}}, indent=1), encoding="utf-8")
    return path


def web_from_a_container(compose: Path, image: str) -> list[str]:
    """The addresses that a container cannot read; the programs are installed from them."""
    main = json.loads(compose.read_text(encoding="utf-8"))["services"]["main"]
    argv: list[Any] = ["docker", "run", "--rm"]
    for key, value in (main.get("environment") or {}).items():
        argv += ["-e", f"{key}={value}"]
    for volume in main.get("volumes") or []:
        argv += ["-v", volume]
    script = 'for u in "$@"; do curl -fsSL -o /dev/null -m 20 "$u" || echo "FAIL $u"; done'
    done = run([*argv, image, "bash", "-c", script, "-", *WEB], 900)
    if done.returncode:
        raise Problem(f"no container started: {last_words(done)}")
    return [line[5:] for line in done.stdout.splitlines() if line.startswith("FAIL ")]


def bridge_address() -> str:
    layout = "{{(index .IPAM.Config 0).Gateway}}"
    done = run(["docker", "network", "inspect", "bridge", "-f", layout])
    if done.returncode or not done.stdout.strip():
        raise Problem(f"Docker has no bridge network: {last_words(done)}")
    return done.stdout.strip()


def download_tasks(harbor: Path, work: Path) -> Path:
    folder = work / "tasks"
    if not any(folder.glob("**/task.toml")):
        done = run([harbor, "download", DATASET, "-o", folder], 900, env=quiet())
        if done.returncode:
            raise Problem(f"the tasks did not download: {last_words(done)}")
    return folder


def find_task(folder: Path, name: str) -> Path:
    found = [p.parent for p in folder.glob("**/task.toml") if p.parent.name == name]
    if len(found) != 1:
        raise Problem(f"{len(found)} folders for the task {name} in {folder}")
    return found[0]


def quiet() -> dict[str, str]:
    """The environment of Harbor: no telemetry, no real key."""
    dropped = ("OPENAI_", "OPENROUTER_", "ANTHROPIC_")
    env = {k: v for k, v in os.environ.items() if not k.startswith(dropped)}
    path = f"{Path(__file__).resolve().parent}"
    return {**env, "HARBOR_TELEMETRY": "0", "OPENAI_API_KEY": "no-key", "PYTHONPATH": path}


# --- the provider -------------------------------------------------------------------------


def ask(url: str, key_env: str) -> dict[str, Any]:
    key = os.environ.get(key_env)
    headers = {"Authorization": f"Bearer {key}"} if key else {}
    try:
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as a:
            return dict(json.load(a).get("data") or {})
    except urllib.error.HTTPError as error:
        text = scrubbed(error.read().decode("utf-8", "replace"))
        raise Problem(f"{url} answered {error.code}: {text}") from error
    except (urllib.error.URLError, TimeoutError) as error:
        raise Problem(f"{url} cannot be reached: {error}") from error


def provider_facts(args: argparse.Namespace) -> dict[str, Any]:
    """What the provider says about the account's free requests and the model. No quota used."""
    left = ask(f"{args.upstream}/key", args.key_env).get("free_model_daily_requests") or {}
    offers = ask(f"{args.upstream}/models/{args.model}/endpoints", args.key_env).get("endpoints")
    if not offers:
        raise Problem(f"nobody offers {args.model} now")
    if args.provider:
        names = [(o.get("provider_name"), o.get("tag") or "") for o in offers]
        wanted = args.provider.lower()
        offers = [
            o
            for o, (name, tag) in zip(offers, names, strict=True)
            if wanted in (str(name).lower(), tag.lower(), tag.lower().partition("/")[0])
        ]
        if not offers:
            raise Problem(f"{args.provider} does not offer {args.model}; there are {names}")

    def least(key: str) -> int | None:
        """The provider may send a request to each of its offers, so the smallest one holds."""
        return min((o[key] for o in offers if o.get(key)), default=None)

    return {
        "free_requests_left_today": left.get("remaining"),
        "free_requests_per_day": left.get("limit"),
        "providers": [o.get("provider_name") for o in offers],
        "tags": [o.get("tag") for o in offers],
        "price": [prices(o.get("pricing") or {}) for o in offers],
        "context": least("context_length"),
        "max_output": least("max_completion_tokens"),
        "quantization": offers[0].get("quantization"),
        "tools": all("tools" in (o.get("supported_parameters") or []) for o in offers),
    }


def prices(pricing: dict[str, Any]) -> dict[str, Any]:
    """USD per million tokens. ``overrides`` are other prices for some hours or lengths."""
    names = {"prompt": "input", "input_cache_read": "cached", "input_cache_write": "cache_write"}
    names |= {"completion": "output", "internal_reasoning": "reasoning"}
    found: dict[str, Any] = {
        new: round(float(pricing[old]) * 1e6, 6) for old, new in names.items() if pricing.get(old)
    }
    if pricing.get("overrides"):
        found["overrides"] = [prices(o) for o in pricing["overrides"]]
    return found


def highest_price(offers: list[dict[str, Any]]) -> tuple[float, float]:
    every = [p for offer in offers for p in (offer, *offer.get("overrides", []))]
    both = [("input", "cache_write"), ("output", "reasoning")]
    dearest = [max((p.get(k) or 0.0 for p in every for k in keys), default=0.0) for keys in both]
    return dearest[0], dearest[1]


def described_builds() -> dict[str, str]:
    """The checksum of each build, with its changed settings."""
    return {
        name: " ".join([p["sha256"], *(f"{key}={p[key]}" for key in SWITCHES if key in p)])
        for name, p in PROGRAMS.items()
    }


def send(proxy: CountProxy, body: dict[str, Any]) -> bytes:
    """One request of the checks through the proxy, as a program would send it."""
    request = urllib.request.Request(
        f"{proxy.url('check', proxy.server.server_address[0])}/chat/completions",
        json.dumps({"model": "x", "stream": True, **body}).encode(),
        {"Content-Type": "application/json"},
    )
    direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with direct.open(request, timeout=900) as answer:
            return bytes(answer.read())
    except urllib.error.HTTPError as error:
        text = scrubbed(error.read().decode("utf-8", "replace"))
        raise Problem(f"the model answered {error.code}: {text}") from error


# Questions that take a long thought. The next one is for a model that thought too little.
QUESTIONS = (
    "In how many ways can a 4 by 9 board be tiled with 1 by 2 dominoes?",
    "How many permutations of 1 to 8 have exactly 3 descents and no fixed point?",
    "How many integers from 1 to 5000 are the sum of two squares and have an odd digit sum?",
)
# So many tokens of thinking stand out from everything else in the request.
LONG_THOUGHT = 1000
# The part of that thinking that has to be in the next input.
THINKING_ARRIVED = 0.5


def answer_of(raw: bytes) -> dict[str, Any]:
    """The assistant message of a streamed answer, as a program sends it back."""
    text, calls, entries = "", {}, []
    for line in raw.decode("utf-8", "replace").splitlines():
        if not line.startswith("data: {"):
            continue
        for choice in json.loads(line[6:]).get("choices") or []:
            delta = choice.get("delta") or {}
            text += delta.get("content") or ""
            for piece in delta.get("tool_calls") or []:
                call = calls.setdefault(piece.get("index", 0), {"id": "", "name": "", "args": ""})
                function = piece.get("function") or {}
                call["id"] = piece.get("id") or call["id"]
                call["name"] = function.get("name") or call["name"]
                call["args"] += function.get("arguments") or ""
            for entry in delta.get("reasoning_details") or []:
                joined = {"reasoning.summary": "summary", "reasoning.text": "text"}
                field = joined.get(entry.get("type"))
                last = entries[-1] if entries else {}
                if field and all(last.get(k) == entry.get(k) for k in ("type", "index")):
                    last[field] += entry.get(field) or ""
                else:
                    entries.append(dict(entry))
    message: dict[str, Any] = {"role": "assistant", "content": text}
    if calls:
        message["tool_calls"] = [
            {
                "id": call["id"],
                "type": "function",
                "function": {"name": call["name"], "arguments": call["args"]},
            }
            for _, call in sorted(calls.items())
        ]
    if entries:
        message["reasoning_details"] = entries
    return message


def try_the_thinking(proxy: CountProxy) -> dict[str, Any]:
    """Does the model get its earlier thinking? A thought of its own, sent back and left out.

    A text of ours would show only that the provider takes the field: some models show a summary
    of their thinking, and the thinking itself comes encrypted in ``reasoning_details``.
    """
    parameters = {"type": "object", "properties": {"command": {"type": "string"}}}
    tool = {"type": "function", "function": {"name": "shell", "parameters": parameters}}
    found: dict[str, Any] = {"thinking": 0}
    for question in QUESTIONS:
        ask = f"{question} Work it out in your head, with no program. Then call `shell` once with "
        messages = [{"role": "user", "content": ask + "`echo` and the number."}]
        message = answer_of(send(proxy, {"messages": messages, "tools": [tool]}))
        found = {"thinking": proxy.settle("check", 60)[-1].get("reasoning") or 0}
        entries = message.pop("reasoning_details", [])
        found["entries"] = [e.get("type") for e in entries]
        found["encrypted"] = sum(len(str(e.get("data") or "")) for e in entries)
        if found["thinking"] >= LONG_THOUGHT and message.get("tool_calls"):
            break
    else:
        return found
    results = [
        {"role": "tool", "tool_call_id": call["id"], "content": "ok"}
        for call in message["tool_calls"]
    ]
    for name, back in (("input_without", {}), ("input_with", {"reasoning_details": entries})):
        history = [*messages, {**message, **back}, *results]
        send(proxy, {"messages": history, "tools": [tool]})
        found[name] = proxy.settle("check", 60)[-1].get("input") or 0
    found["arrived"] = (found["input_with"] - found["input_without"]) / found["thinking"]
    return found


def try_the_model(proxy: CountProxy) -> dict[str, Any]:
    """Two equal requests: does the model call a tool, and does the answer name cached tokens?"""
    rules = " ".join(f"Rule {n}: answer with one call of the tool `shell`." for n in range(400))
    parameters = {"type": "object", "properties": {"command": {"type": "string"}}}
    tool = {"type": "function", "function": {"name": "shell", "parameters": parameters}}
    messages = [
        {"role": "system", "content": rules},
        {"role": "user", "content": "Print the word hello with echo."},
    ]
    called = False
    for _ in range(2):
        called = b'"tool_calls"' in send(proxy, {"messages": messages, "tools": [tool]}) or called
    seen = proxy.settle("check", 60)[-2:]
    return {
        "calls_tools": called,
        "input": [r.get("input") for r in seen],
        "cached": [r.get("cached") for r in seen],
        "seconds": [r["seconds"] for r in seen],
        "provider": seen[-1].get("provider"),
    }


# --- the runs -----------------------------------------------------------------------------


def command(
    harbor: Path, task: Path, program: str, name: str, url: str, work: Path, limits: dict[str, int]
) -> list[str]:
    settings = dict(PROGRAMS[program])
    settings |= {key: limits[key] for key in settings.pop("limits")}
    argv = [harbor, "run", "-p", task, "--agent", settings["agent"], "-m", "openai/" + SERVED]
    argv += ["--base-url", url, "--extra-docker-compose", work / "compose.json"]
    argv += ["--jobs-dir", work / "jobs", "--job-name", name, "-k", 1, "-n", 1, "-y", "-q"]
    if "codemode" in settings:
        # The agent has no option for it: lines for agent.toml.
        settings["settings"] = f"[codemode]\nenabled = {settings.pop('codemode')}"
    for key, value in settings.items():
        if key != "agent":
            argv += ["--ak", f"{key}={value}"]
    return [str(a) for a in argv]


# The name of the model inside the containers. The proxy puts the real one in its place.
SERVED = "model-under-test"


def seconds(part: dict[str, Any] | None) -> float | None:
    if not part or not part.get("started_at") or not part.get("finished_at"):
        return None
    ends = [datetime.fromisoformat(part[k]) for k in ("started_at", "finished_at")]
    return round((ends[1] - ends[0]).total_seconds(), 1)


def looked_at(job: Path, task: Path | None) -> dict[str, Any]:
    """What a person must look at. No tool call at all: the transcript was not understood."""
    folder = next(iter(job.glob("*/agent")), None)
    calls = tool_calls(folder) if folder else []
    text = task / "instruction.md" if task else None
    words = text.read_text("utf-8") if text and text.exists() else ""
    return {"tool_calls": len(calls), "signs": signs(calls, words)}


def outcome(job: Path, records: list[dict[str, Any]], task: Path | None = None) -> dict[str, Any]:
    """The result of one run, from Harbor's result file and the lines of the proxy.

    A grade does not count when the provider ended the run: the test stopped, or the last request
    failed after all tries. A request that the model refused (400) is the program's own failure.
    """
    files = list(job.glob("*/result.json"))
    data = json.loads(files[0].read_text("utf-8")) if files else {}
    rewards = (data.get("verifier_result") or {}).get("rewards") or {}
    reward = rewards.get("reward")
    failure = data.get("exception_info") or {}
    kind = failure.get("exception_type")
    usage = total(records)
    stopped = next((r["stopped"] for r in records if r.get("stopped")), None)
    last = max(records, key=lambda r: r["time"], default={})
    cut = not records or stopped or last.get("status") in TRY_AGAIN
    counted = reward is not None and not cut
    if kind and NOT_THE_PROGRAM.search(kind):
        counted = False
    own = data.get("agent_result") or {}
    return {
        "counted": counted,
        "passed": reward == 1.0 if reward is not None else None,
        "error": kind,
        "error_text": scrubbed(str(failure.get("exception_message") or "")) if kind else None,
        "stopped": stopped,
        "agent_seconds": seconds(data.get("agent_execution")),
        "setup_seconds": seconds(data.get("agent_setup")),
        **usage,
        "own_count": {
            "input": own.get("n_input_tokens"),
            "cached": own.get("n_cache_tokens"),
            "output": own.get("n_output_tokens"),
        },
        **looked_at(job, task),
    }


def one_run(
    harbor: Path,
    task: Path,
    program: str,
    proxy: CountProxy,
    host: str,
    args: argparse.Namespace,
    limits: dict[str, int],
) -> dict[str, Any]:
    started = time.strftime("%Y%m%d-%H%M%S")
    name = f"{task.name}--{program}--{started}"
    argv = command(harbor, task, program, name, proxy.url(name, host), args.work, limits)
    begin = time.time()
    try:
        done = run(argv, args.limit, env=quiet())
        words = last_words(done) if done.returncode else None
    except subprocess.TimeoutExpired:
        words = f"Harbor did not end in {args.limit:.0f} s"
    proxy.end(name)
    result = outcome(args.work / "jobs" / name, proxy.settle(name, args.settle), task)
    if words and not result["error"]:
        result.update(error="HarborFailed", error_text=words, counted=False)
    version = PROGRAMS[program]["version"]
    whole = round(time.time() - begin, 1)
    return {"run": name, "task": task.name, "program": program, "version": version, **result} | {
        "whole_seconds": whole
    }


# --- the results --------------------------------------------------------------------------


def load(out: Path) -> dict[str, Any]:
    path = out / "results.json"
    empty: dict[str, Any] = {"facts": {}, "runs": []}
    return json.loads(path.read_text("utf-8")) if path.exists() else empty


def recount(state: dict[str, Any], out: Path) -> None:
    """Take the tokens from the log: it also has the requests that ended after a run was saved."""
    log = out / "requests.jsonl"
    rows: dict[str, list[dict[str, Any]]] = {}
    for line in log.read_text("utf-8").splitlines() if log.exists() else []:
        record = json.loads(line)
        rows.setdefault(record["run"], []).append(record)
    for r in state["runs"]:
        if len(rows.get(r["run"], [])) >= max(r["requests"], 1):  # else the log is not complete
            r.update(total(rows[r["run"]]))


def spent_in(out: Path) -> float:
    """USD of all requests in the log: of every start, the checks and the runs without a grade."""
    log = out / "requests.jsonl"
    lines = log.read_text("utf-8").splitlines() if log.exists() else []
    return round(sum(cost_of(json.loads(line)) for line in lines), 6)


def missing(state: dict[str, Any], tasks: list[str]) -> list[tuple[str, list[str]]]:
    done = {(r["task"], r["program"]) for r in state["runs"] if r["counted"]}
    left = [(task, [p for p in PROGRAMS if (task, p) not in done]) for task in tasks]
    return [(task, programs) for task, programs in left if programs]


def share(part: int | None, whole: int) -> str:
    return "not known" if part is None else f"{part / whole:.0%}" if whole else "-"


def notes(r: dict[str, Any]) -> str:
    said = [r["error"], r["stopped"]]
    if r["not_counted"]:
        said.append(f"{r['not_counted']} without a token count")
    if r.get("looked_up"):
        said.append(f"{r['looked_up']} cut off, counted from the provider's record")
    if r.get("cost_at_most"):
        said.append(f"cost of {r['cost_at_most']} is an upper limit")
    if r["requests"] and r.get("tool_calls") == 0:
        said.append("no tool call found in the transcript, so not checked for lookups")
    kinds = Counter(s["kind"] for s in r["signs"] if isinstance(s, dict))
    if kinds:
        said.append("look at: " + ", ".join(f"{kind} {n}" for kind, n in kinds.items()))
    # Results of the first trial (2026-12-26) have plain words here.
    said += [f"sign: {s}" for s in r["signs"] if isinstance(s, str)]
    return "; ".join(filter(None, said))


def summary(state: dict[str, Any]) -> str:
    counted = [r for r in state["runs"] if r["counted"]]
    lines = [
        "# Trial of the harness comparison",
        "",
        "A check of the chain with one attempt for each task. It does not compare the programs.",
        "",
        "```json",
        json.dumps(state["facts"], indent=1, ensure_ascii=False),
        "```",
        "",
        "| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a "
        "token count | Own input count | Cost, $ |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for program in PROGRAMS:
        rows = [r for r in counted if r["program"] == program]
        sums = {k: sum(r[k] for r in rows) for k in ("requests", "input", "output", "not_counted")}
        known = [r["cached"] for r in rows if r["cached"] is not None]
        cached = share(sum(known) if known else None, sums["input"])
        said = [r["own_count"]["input"] for r in rows if r["own_count"]["input"] is not None]
        own = f"{sum(said):,}" if said else "not known"
        lines.append(
            f"| {program} | {len(rows)} | {sum(bool(r['passed']) for r in rows)} "
            f"| {sums['requests']} | {sums['input']:,} | {cached} | {sums['output']:,} "
            f"| {sums['not_counted']} | {own} | {sum(r['cost'] for r in rows):.4f} |"
        )
    if state["facts"].get("max_cost") is not None:
        lines += [
            "",
            f"Spent in all: ${state.get('spent', 0):.4f} of ${state['facts']['max_cost']:g}, with "
            "the checks and the runs that do not count.",
        ]
    lines += [
        "",
        "| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ "
        "| Time, s | Note |",
        "| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    for r in state["runs"]:
        lines.append(
            f"| {r['task']} | {r['program']} | {'yes' if r['counted'] else 'no'} "
            f"| {r['passed']} | {r['requests']} | {r['failed']} | {r['input']:,} "
            f"| {r['output']:,} | {r['cost']:.4f} | {r['agent_seconds']} | {notes(r)} |"
        )
    marked = [r for r in state["runs"] if any(isinstance(s, dict) for s in r["signs"])]
    if marked:
        lines += ["", "To look at, before a pass counts (a mark is no verdict):", ""]
    for r in marked:
        lines.append(f"- {r['task']}, {r['program']}, pass: {r['passed']}")
        lines += [f"  - {s['kind']}: `{s['what'].replace('`', ' ')}`" for s in r["signs"]]
    return "\n".join(lines) + "\n"


def save(out: Path, state: dict[str, Any], push: bool) -> None:
    out.mkdir(parents=True, exist_ok=True)
    state["spent"] = spent_in(out)
    text = json.dumps(state, indent=1, ensure_ascii=False) + "\n"
    (out / "results.json").write_text(text, encoding="utf-8")
    (out / "summary.md").write_text(summary(state), encoding="utf-8")
    if push:
        git = ["git", "-C", REPO]
        run([*git, "add", "--", out])
        run([*git, "commit", "-q", "-m", "Harness trial: results so far", "--", out])
        done = run([*git, "push", "-q", "origin", "HEAD"], 120)
        if done.returncode:
            print(f"the push failed, the results are in {out}: {last_words(done)}", flush=True)


# --- the commands -------------------------------------------------------------------------


def prepare(args: argparse.Namespace) -> tuple[Path, CountProxy, str, dict[str, Any]]:
    """All the checks. The order puts those that cost no quota first."""
    if not args.model.endswith(":free") and not (args.paid and args.max_cost):
        raise Problem(
            f"{args.model} costs money; --paid and --max-cost say what its owner agreed to"
        )
    saved = load(args.out)["facts"]
    before = saved.get("model", args.model)
    if before != args.model:
        raise Problem(f"{args.out} has results of {before}; give a new folder with --out")
    builds = described_builds() if args.build else None
    if saved and saved.get("builds") != builds:
        raise Problem(f"{args.out} has results of other programs; give a new folder with --out")
    args.work.mkdir(parents=True, exist_ok=True)

    def say(text: str) -> None:
        print(text, flush=True)

    start_docker()
    host = bridge_address()
    say(f"Docker runs; containers find this computer at {host}")
    harbor = install_harbor(args.work)
    compose = container_settings(args.work)
    blocked = web_from_a_container(compose, args.image)
    if blocked:
        raise Problem(f"a container cannot read {', '.join(blocked)}")
    say(f"Harbor {HARBOR} is ready; containers can read the web")
    folder = args.tasks_folder or download_tasks(harbor, args.work)
    for task in args.tasks:
        find_task(folder, task)
    say(f"the {len(args.tasks)} tasks are here")
    facts = provider_facts(args)
    say(f"the provider says: {json.dumps(facts)}")
    if not facts["context"]:
        raise Problem("the provider does not say how large the context of the model is")
    left = facts["free_requests_left_today"]
    if not args.paid and left is not None and left < args.least:
        raise Problem(f"{left} free requests are left today, the trial wants {args.least} or more")
    budget = args.budget if args.paid or left is None else min(args.budget, left)
    settings = Settings(
        upstream=args.upstream,
        model=args.model,
        log=args.out / "requests.jsonl",
        max_output=min(OUTPUT, facts["max_output"] or OUTPUT),
        per_minute=args.per_minute or (300 if args.paid else 18),
        budget=budget,
        free=not args.paid,
        key_env=args.key_env,
        max_cost=args.max_cost,
        price=highest_price(facts["price"]),
        spent=spent_in(args.out),
    )
    if args.provider:
        settings.provider = facts["providers"][0]
        settings.more = {"provider": {"only": facts["tags"], "allow_fallbacks": False}}
    if args.max_cost and min(settings.price) <= 0:
        raise Problem("the provider does not say what the model costs, so no limit can hold")
    proxy = CountProxy(settings, host)
    facts["model_check"] = try_the_model(proxy)
    say(f"the model says: {json.dumps(facts['model_check'])}")
    if not facts["model_check"]["calls_tools"]:
        raise Problem("the model did not call a tool")
    if any(p.get("replay_reasoning") == "true" for p in PROGRAMS.values()):
        facts["thinking_check"] = found = try_the_thinking(proxy)
        say(f"earlier thinking: {json.dumps(found)}")
        if "arrived" not in found:
            raise Problem("the model gave no long thought with a tool call, so nothing is known")
        if found["arrived"] < THINKING_ARRIVED:
            raise Problem("the model does not get the earlier thinking, so there is no difference")
    facts |= {"model": args.model, "effort": settings.effort, "output_limit": settings.max_output}
    facts |= {"one_provider": bool(args.provider), "max_cost": args.max_cost}
    if args.build:
        facts["builds"] = builds
    return harbor, proxy, host, {**facts, "harbor": HARBOR, "tasks": DATASET, "budget": budget}


def work_through(args: argparse.Namespace) -> None:
    harbor, proxy, host, facts = prepare(args)
    state = load(args.out)
    state["facts"] = facts
    save(args.out, state, args.push)
    folder = args.tasks_folder or args.work / "tasks"
    limits = {"context_window": facts["context"], "max_output_tokens": facts["output_limit"]}
    for task, programs in missing(state, args.tasks):
        if proxy.stopped:
            break
        path = find_task(folder, task)
        print(f"{time.strftime('%H:%M:%S')} {task}: {', '.join(programs)}", flush=True)
        with ThreadPoolExecutor(args.parallel) as pool:
            jobs = [
                pool.submit(one_run, harbor, path, p, proxy, host, args, limits) for p in programs
            ]
            for job in jobs:
                r = job.result()
                state["runs"].append(r)
                words = f"{r['error'] or ''} {r['error_text'] or ''}".strip()
                print(
                    f"  {r['program']}: counted={r['counted']} passed={r['passed']} "
                    f"requests={r['requests']} input={r['input']} output={r['output']} {words}",
                    flush=True,
                )
        save(args.out, state, args.push)
    recount(state, args.out)
    save(args.out, state, args.push)
    left = missing(state, args.tasks)
    if proxy.stopped:
        print(f"stopped: {proxy.stopped}. Start again later for the rest.", flush=True)
    print("the trial is complete" if not left else f"no counted result yet: {left}", flush=True)


def report(args: argparse.Namespace) -> str:
    state = load(args.out)
    recount(state, args.out)
    state["spent"] = spent_in(args.out)
    folder = args.tasks_folder or args.work / "tasks"
    for r in state["runs"]:
        job = args.work / "jobs" / r["run"]
        if job.is_dir():
            task = next((p.parent for p in folder.glob(f"**/{r['task']}/task.toml")), None)
            r.update(looked_at(job, task))
    return summary(state)


def alive(work: Path) -> int | None:
    try:
        number = int((work / "pid").read_text())
        os.kill(number, 0)
        state = Path(f"/proc/{number}/stat").read_text().rpartition(")")[2].split()[0]
        return None if state == "Z" else number
    except (OSError, ValueError):
        return None


def start(args: argparse.Namespace, argv: list[str]) -> int:
    if alive(args.work):
        print("the trial runs already")
        return 0
    args.work.mkdir(parents=True, exist_ok=True)
    with (args.work / "trial.log").open("ab") as log:
        child = subprocess.Popen(
            [sys.executable, "-u", __file__, "run", *argv],
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=log,
            start_new_session=True,
        )
    (args.work / "pid").write_text(str(child.pid))
    print(f"started; the log is {args.work / 'trial.log'}")
    return 0


def wait(args: argparse.Namespace) -> int:
    """0: the process has ended. 3: it still runs, call again."""
    end = time.monotonic() + args.minutes * 60
    while alive(args.work) and time.monotonic() < end:
        time.sleep(2)
    log = args.work / "trial.log"
    print("\n".join(log.read_text("utf-8", "replace").splitlines()[-25:]) if log.exists() else "")
    if alive(args.work):
        print("STILL RUNNING: run `wait` again")
        return 3
    print("ENDED")
    return 0


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    parser.add_argument("command", choices=["check", "start", "run", "wait", "report"])
    parser.add_argument("--model", default="", help="the provider's name of the model")
    parser.add_argument("--upstream", default="https://openrouter.ai/api/v1")
    parser.add_argument("--key-env", default="OPENROUTER_API_KEY")
    parser.add_argument("--paid", action="store_true", help="the owner agreed to a paid model")
    parser.add_argument("--max-cost", type=float, help="USD, for a paid model")
    parser.add_argument("--provider", help="the only provider to use: its name or its tag")
    parser.add_argument(
        "--build", action="append", default=[], metavar="NAME=FILE", help="a local zycode build"
    )
    parser.add_argument(
        "--set", action="append", default=[], metavar="NAME:KEY=VALUE", help="for one --build"
    )
    parser.add_argument("--tasks", nargs="+", default=list(TASKS))
    parser.add_argument("--tasks-folder", type=Path, help="local tasks in place of the download")
    parser.add_argument("--out", type=Path, default=REPO / "benchmarks" / "harness_trial")
    parser.add_argument("--work", type=Path, default=Path.home() / "harness-trial")
    parser.add_argument("--parallel", type=int, default=3, help="programs side by side")
    parser.add_argument("--per-minute", type=int, help="requests; 18 for a free model, else 300")
    parser.add_argument("--budget", type=int, default=950, help="requests in one start, at most")
    parser.add_argument("--least", type=int, default=100, help="free requests to begin with")
    parser.add_argument("--limit", type=float, default=7200, help="seconds for one run, all in")
    parser.add_argument(
        "--settle", type=float, default=300, help="seconds to wait for a run's last request"
    )
    parser.add_argument("--image", default="node:22-bookworm", help="for the check of the web")
    parser.add_argument("--minutes", type=float, default=9, help="how long `wait` waits")
    parser.add_argument("--push", action="store_true", help="commit and push after each task")
    args = parser.parse_args(argv)
    if args.command == "wait":
        return wait(args)
    if args.build or args.set:
        try:
            chosen = local_builds(args.build, args.set)
        except Problem as problem:
            print(f"PROBLEM: {problem}", flush=True)
            return 1
        PROGRAMS.clear()
        PROGRAMS.update(chosen)
    if args.command == "report":
        print(report(args))
        return 0
    if not args.model:
        parser.error("--model is needed")
    if args.command == "start":
        return start(args, argv[1:] if argv[0] == "start" else [a for a in argv if a != "start"])
    try:
        if args.command == "check":
            prepare(args)[1].close()
            print("all checks passed")
        else:
            work_through(args)
    except Problem as problem:
        print(f"PROBLEM: {problem}", flush=True)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
