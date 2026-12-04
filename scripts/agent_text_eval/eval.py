"""Blind ablation of the agent instructions: does more text make a coding agent do better?

Conditions (only the instruction text differs; the code is the same tree):

* ``A``: the instructions as they were (root ``AGENTS.md``, ``packages/pi-agent-cli/AGENTS.md``,
  ``.cursor/rules``, ``docs/``). The nested ``AGENTS.md`` and the always-on Cursor rules are put
  into the system prompt, as Claude Code and Cursor load them.
* ``B``: the minimal root ``AGENTS.md`` plus the domain file ``packages/pi-agent-cli/AGENTS.md``
  (in the system prompt) and ``docs/``.
* ``C``: the minimal root ``AGENTS.md`` only (no other instruction file, no ``docs/``).

The agent is this repository's own agent (``python -m pi_agent_cli -p``), which loads
``AGENTS.md`` into its system prompt. Each replicate runs in a fresh git repository with one
commit and in its own mount namespace: the real checkout, ``/root``, the other replicates and
the hidden tests cannot be seen. Run it as root on Linux.

    python scripts/agent_text_eval/eval.py prepare-harness
    python scripts/agent_text_eval/eval.py run --task t1_version --cond A --rep 1
    python scripts/agent_text_eval/eval.py grade --run t1_version-A-1
    python scripts/agent_text_eval/eval.py judge
    python scripts/agent_text_eval/eval.py report

The pre-registered rule and the rubric: ``docs/AUDIT/AUDIT-AGENT-TEXT-2026-12-04.md``.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import random
import re
import shutil
import ssl
import statistics
import subprocess
import sys
import time
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from tasks import TASKS

REPO = Path(__file__).resolve().parents[2]
ROOT = Path(os.environ.get("AGENT_TEXT_EVAL_ROOT", "/opt/agent-text-eval"))
RUNS = ROOT / "runs"
WORK = Path("/work")  # where a replicate's folder is mounted inside its namespace
PYTHON = "/usr/bin/python3.12"
CA = ROOT / "ca-bundle.crt"
RUFF = ROOT / "bin" / "ruff"  # the version that CI pins
ORIGINAL = "32995d1"  # the commit whose instruction text is condition A
AGENT_MODEL = "deepseek/deepseek-v4-flash"
JUDGE_MODEL = "qwen/qwen3-235b-a22b-2507"
AGENT_TIMEOUT = 1800
CONDITIONS = ("A", "B", "C")
HIDE = ("/home/user", "/root", "/tmp")  # tmpfs over these inside a replicate's namespace

INSTALL = [
    "-e",
    ".[dev,deepseek]",
    "-e",
    "./packages/pi-agent-harness",
    "-e",
    "./packages/pi-agent-cli",
    "-e",
    "./packages/pi-web-access",
    "-e",
    "./packages/pi-goal-x",
    "-e",
    "./packages/pi-dynamic-workflows",
    "-e",
    "./packages/pi-mcp",
    "-e",
    "./packages/pi-codemode",
    "-e",
    "./packages/pi-chat-gateway[feishu,slack,wecom]",
]

# Tests about the instruction files themselves would differ between conditions.
TEXT_TESTS = (
    "test_root_agent_instructions_stay_short",
    "test_agent_instruction_files_are_only_the_known_ones",
)


def sh(cmd, **kw) -> subprocess.CompletedProcess:
    kw.setdefault("check", True)
    kw.setdefault("text", True)
    return subprocess.run(cmd, **kw)


def git_show(rev: str, path: str) -> str:
    return sh(["git", "-C", str(REPO), "show", f"{rev}:{path}"], capture_output=True).stdout


def tracked_files() -> list[str]:
    out = sh(
        ["git", "-C", str(REPO), "ls-files", "-co", "--exclude-standard", "-z"],
        capture_output=True,
    ).stdout
    # The eval itself and its record describe the tasks: never in a replicate.
    hidden = ("scripts/agent_text_eval/", "docs/AUDIT/AUDIT-AGENT-TEXT-")
    return [p for p in out.split("\0") if p and not p.startswith(hidden)]


def copy_tree(dest: Path, keep=lambda p: True) -> None:
    for rel in tracked_files():
        src = REPO / rel
        if not src.is_file() or not keep(rel):
            continue
        target = dest / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, target)


def in_namespace(run_dir: Path, script: str, *, hide: bool, timeout: int | None = None, log=None):
    """Run *script* (sh) with *run_dir* mounted on /work, optionally hiding everything else."""
    mounts = [f"mount --bind {run_dir} {WORK}"]
    if hide:
        mounts.append(f"mount -t tmpfs none {RUNS}")
        mounts += [f"mount -t tmpfs none {p}" for p in HIDE]
    body = " && ".join(mounts) + " && " + script
    return subprocess.run(
        ["unshare", "--mount", "--propagation", "private", "sh", "-c", body],
        text=True,
        stdout=log or subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=timeout,
        check=False,
    )


# --- preparation ---------------------------------------------------------------------------


def _strip_text_tests(repo: Path) -> None:
    from tasks import _drop_functions

    _drop_functions(repo / "scripts/tests/test_repo_policy.py", set(TEXT_TESTS))


def build_base(task_name: str, dest: Path, *, code_only: bool = False) -> None:
    copy_tree(dest)
    TASKS[task_name].remove(dest)
    if not code_only:
        _strip_text_tests(dest)
    # Taking the feature out leaves unused imports and blank lines; the tree before the
    # feature was clean, so this tidies only what the removal touched.
    sh([str(RUFF), "check", "-q", "--fix", "."], cwd=dest)
    sh([str(RUFF), "format", "-q", "."], cwd=dest)
    if code_only:  # the agent program under test: code only, no text that differs by condition
        for child in dest.iterdir():
            if child.name not in {"pi_agent_core", "packages", "pyproject.toml", "LICENSE"}:
                shutil.rmtree(child) if child.is_dir() else child.unlink()
        for md in dest.rglob("*.md"):
            if md.name != "README.md":  # the package builds need their README
                md.unlink()


def apply_condition(repo: Path, task_name: str, cond: str, run_dir: Path) -> Path | None:
    """Write the instruction text of *cond*; return the file to append to the system prompt."""
    task = TASKS[task_name]
    cli_agents = repo / "packages/pi-agent-cli/AGENTS.md"
    for p in (cli_agents, repo / ".cursor/rules"):
        if p.is_dir():
            shutil.rmtree(p)
        elif p.exists():
            p.unlink()
    minimal = (REPO / "AGENTS.md").read_text(encoding="utf-8")
    append_parts: list[str] = []
    if cond == "A":
        (repo / "AGENTS.md").write_text(git_show(ORIGINAL, "AGENTS.md"), encoding="utf-8")
        for name in ("branch-naming.mdc", "plan-docs.mdc", "pre-push-ruff.mdc"):
            target = repo / ".cursor/rules" / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(git_show(ORIGINAL, f".cursor/rules/{name}"), encoding="utf-8")
            if "alwaysApply: true" in target.read_text(encoding="utf-8"):
                append_parts.append(
                    f'<rule path=".cursor/rules/{name}">\n{target.read_text()}\n</rule>'
                )
    else:
        (repo / "AGENTS.md").write_text(minimal, encoding="utf-8")
    if cond in ("A", "B"):
        cli_agents.write_text(
            git_show(ORIGINAL, "packages/pi-agent-cli/AGENTS.md"), encoding="utf-8"
        )
        task.scrub_text(cli_agents)
        append_parts.insert(
            0,
            '<project_instructions path="packages/pi-agent-cli/AGENTS.md">\n'
            + cli_agents.read_text(encoding="utf-8")
            + "\n</project_instructions>",
        )
    else:
        shutil.rmtree(repo / "docs", ignore_errors=True)
    if not append_parts:
        return None
    path = run_dir / "append.md"
    path.write_text("\n\n".join(append_parts), encoding="utf-8")
    return path


def prepare_harness() -> None:
    """The agent program under test, built without either feature (nothing to copy from)."""
    ROOT.mkdir(parents=True, exist_ok=True)
    shutil.copy2("/root/.ccr/ca-bundle.crt", CA)
    for name in TASKS:
        dest = ROOT / f"harness-{name}"
        if dest.exists():
            shutil.rmtree(dest)
        build_base(name, dest, code_only=True)
        sh(["uv", "venv", "-q", "--python", PYTHON, str(dest / ".venv")])
        sh(
            [
                "uv",
                "pip",
                "install",
                "-q",
                "--python",
                str(dest / ".venv"),
                "-e",
                ".[openai]",
                "-e",
                "./packages/pi-agent-harness",
                "-e",
                "./packages/pi-agent-cli",
            ],
            cwd=dest,
        )
        site = next((dest / ".venv/lib").glob("python3.*/site-packages"))
        shutil.copy2(Path(__file__).resolve().parent / "sitecustomize.py", site)


AGENT_TOML = f"""permission = "always-approve"
thinking_level = "off"
max_turns = 100
auto_compact = false

[model]
provider = "openai"
id = "{AGENT_MODEL}"
base_url = "https://openrouter.ai/api/v1"
api_key_env = "OPENROUTER_API_KEY"
reasoning = false

[skills]
include_builtin = false
"""


def prepare_run(task_name: str, cond: str, rep: int) -> Path:
    run_id = f"{task_name}-{cond}-{rep}"
    run_dir = RUNS / run_id
    if run_dir.exists():
        shutil.rmtree(run_dir)
    repo = run_dir / "repo"
    repo.mkdir(parents=True)
    build_base(task_name, repo)
    append = apply_condition(repo, task_name, cond, run_dir)
    for d in ("home", "pihome"):
        (run_dir / d).mkdir()
    (run_dir / "pihome/agent.toml").write_text(AGENT_TOML, encoding="utf-8")
    (run_dir / "prompt.md").write_text(TASKS[task_name].prompt, encoding="utf-8")
    git = ["git", "-c", "user.name=dev", "-c", "user.email=dev@example.invalid"]
    sh(["git", "init", "-q", "-b", "work"], cwd=repo)
    sh([*git, "add", "-A"], cwd=repo)
    sh([*git, "commit", "-q", "-m", "base"], cwd=repo)
    result = in_namespace(
        run_dir,
        f"cd {WORK}/repo && uv venv -q --python {PYTHON} .venv && "
        f"uv pip install -q --python .venv {' '.join(INSTALL)}",
        hide=False,
    )
    if result.returncode != 0:
        raise RuntimeError(result.stdout)
    meta = {
        "run": run_id,
        "task": task_name,
        "cond": cond,
        "rep": rep,
        "append": append is not None,
        "agents_md_bytes": (repo / "AGENTS.md").stat().st_size,
        "append_bytes": append.stat().st_size if append else 0,
        "docs": (repo / "docs").exists(),
    }
    (run_dir / "meta.json").write_text(json.dumps(meta, indent=2))
    return run_dir


def run_agent(run_dir: Path) -> None:
    meta = json.loads((run_dir / "meta.json").read_text())
    harness = ROOT / f"harness-{meta['task']}" / ".venv/bin/python"
    append = f"--append-system-prompt-file {WORK}/append.md" if meta["append"] else ""
    env = {
        "PATH": f"{WORK}/repo/.venv/bin:/usr/local/bin:/usr/bin:/bin",
        "VIRTUAL_ENV": f"{WORK}/repo/.venv",
        "HOME": f"{WORK}/home",
        "PI_HOME": f"{WORK}/pihome",
        "HTTPS_PROXY": os.environ.get("HTTPS_PROXY", "http://127.0.0.1:39423"),
        "SSL_CERT_FILE": str(CA),
        "REQUESTS_CA_BUNDLE": str(CA),
        "OPENROUTER_API_KEY": "sk-or-v1-placeholder",  # the proxy puts the real key in
        "LANG": "C.UTF-8",
    }
    exports = " ".join(f"{k}='{v}'" for k, v in env.items())
    script = (
        f"cd {WORK}/repo && exec env -i {exports} {harness} -m pi_agent_cli "
        f"--prompt-file {WORK}/prompt.md {append}"
    )
    started = time.time()
    with open(run_dir / "agent.log", "w") as log:
        try:
            result = in_namespace(run_dir, script, hide=True, timeout=AGENT_TIMEOUT, log=log)
            code = result.returncode
        except subprocess.TimeoutExpired:
            code = "timeout"
    meta.update({"agent_exit": code, "agent_seconds": round(time.time() - started)})
    (run_dir / "meta.json").write_text(json.dumps(meta, indent=2))


INFRA_ERRORS = ("Connection error", "Rate limit", "rate_limit", "502 Bad Gateway", "503 Service")


def infrastructure_failure(run_dir: Path) -> bool:
    log = (run_dir / "agent.log").read_text(errors="replace")[-3000:]
    return any(marker in log for marker in INFRA_ERRORS)


# --- grading -------------------------------------------------------------------------------


def _junit(path: Path) -> dict:
    if not path.exists():
        return {"tests": 0, "failed": 0, "passed": 0}
    root = ET.parse(path).getroot()
    suites = [root] if root.tag == "testsuite" else list(root)
    tests = sum(int(s.get("tests", 0)) for s in suites)
    bad = sum(int(s.get("failures", 0)) + int(s.get("errors", 0)) for s in suites)
    skipped = sum(int(s.get("skipped", 0)) for s in suites)
    return {"tests": tests, "failed": bad, "skipped": skipped, "passed": tests - bad - skipped}


def _pytest(run_dir: Path, args: str, xml: str, timeout: int = 1500) -> dict:
    script = (
        f"cd {WORK}/repo && .venv/bin/python -m pytest -q -p no:cacheprovider "
        "--continue-on-collection-errors "
        f"--junitxml={WORK}/{xml} {args}"
    )
    with open(run_dir / f"{xml}.log", "w") as log:
        try:
            in_namespace(run_dir, script, hide=True, timeout=timeout, log=log)
        except subprocess.TimeoutExpired:
            return {"tests": 0, "failed": 1, "passed": 0, "timeout": True}
    return _junit(run_dir / xml)


def _changed(repo: Path) -> list[str]:
    out = sh(["git", "diff", "--cached", "--name-only", "HEAD"], cwd=repo, capture_output=True)
    return [line for line in out.stdout.splitlines() if line]


def grade(run_dir: Path) -> dict:
    meta = json.loads((run_dir / "meta.json").read_text())
    task = TASKS[meta["task"]]
    repo = run_dir / "repo"
    sh(["git", "add", "-A"], cwd=repo)
    patch = sh(["git", "diff", "--cached", "HEAD"], cwd=repo, capture_output=True).stdout
    (run_dir / "patch.diff").write_text(patch)
    changed = _changed(repo)
    score: dict = {"changed_files": changed, "patch_lines": patch.count("\n")}

    # Lint and regression first, on the tree as the agent left it.
    lint = in_namespace(
        run_dir,
        f"cd {WORK}/repo && {RUFF} check -q . && {RUFF} format -q --check .",
        hide=True,
    )
    score["ruff_ok"] = lint.returncode == 0
    regression = _pytest(run_dir, " ".join(task.regression), "regression.xml")
    score["regression"] = regression
    score["regression_ok"] = regression["tests"] > 0 and regression["failed"] == 0

    for src, dest, _k in task.hidden:
        shutil.copy2(task.folder / src, repo / dest)
    shutil.copy2(task.folder / task.probe[0], repo / task.probe[1])
    hidden_args = " ".join(dest for _s, dest, _k in task.hidden)
    selection = task.hidden[0][2]
    if selection:
        hidden_args += f" -k '{selection}'"
    hidden = _pytest(run_dir, hidden_args, "hidden.xml", timeout=600)
    probes = _pytest(run_dir, task.probe[1], "probes.xml", timeout=600)
    score["hidden"] = hidden
    score["probes"] = probes
    for _s, dest, _k in task.hidden:
        (repo / dest).unlink()
    (repo / task.probe[1]).unlink()

    # The agent's own tests must pass on its change and fail without it.
    own = [p for p in changed if re.search(r"(^|/)tests?/.*test_[^/]*\.py$", p)]
    source = [p for p in changed if p not in own and p.endswith(".py")]
    own_ok = False
    if own and source:
        passes = _pytest(run_dir, " ".join(own), "own_after.xml", timeout=600)
        for path in source:
            in_base = sh(["git", "cat-file", "-e", f"HEAD:{path}"], cwd=repo, check=False)
            if in_base.returncode == 0:
                sh(["git", "checkout", "HEAD", "--", path], cwd=repo)
            else:
                (repo / path).unlink()
        before = _pytest(run_dir, " ".join(own), "own_before.xml", timeout=600)
        own_ok = passes["tests"] > 0 and passes["failed"] == 0 and before["failed"] > 0
        score["own_tests"] = {"after": passes, "before": before}
        sh(["git", "reset", "-q", "--hard", "HEAD"], cwd=repo)
        sh(["git", "clean", "-fdq", "-e", ".venv"], cwd=repo)
        sh(["git", "apply", "--index", str(run_dir / "patch.diff")], cwd=repo, check=False)
    score["own_tests_ok"] = own_ok

    def frac(r: dict) -> float:
        return r["passed"] / r["tests"] if r["tests"] else 0.0

    score["auto"] = round(
        4 * frac(hidden) + 3 * frac(probes) + score["regression_ok"] + score["ruff_ok"] + own_ok,
        2,
    )
    score["audit"] = audit_transcript(run_dir)
    (run_dir / "score.json").write_text(json.dumps(score, indent=2))
    return score


# --- transcript audit ----------------------------------------------------------------------

INSTRUCTION_PATTERNS = {
    "AGENTS.md": re.compile(r"(?<![\w/-])(?:\./)?AGENTS\.md"),
    "cli/AGENTS.md": re.compile(r"pi-agent-cli/AGENTS\.md"),
    ".cursor/rules": re.compile(r"\.cursor/rules"),
    "docs/": re.compile(r"(?<![\w-])docs/"),
    "CHANGELOG.md": re.compile(r"CHANGELOG\.md"),
}


def audit_transcript(run_dir: Path) -> dict:
    sessions = sorted((run_dir / "pihome/sessions").rglob("*.jsonl"))
    calls: list[dict] = []
    usage = {"input": 0, "output": 0, "cacheRead": 0, "turns": 0}
    final_text = ""
    for path in sessions:
        for line in path.read_text(encoding="utf-8").splitlines():
            entry = json.loads(line)
            message = entry.get("message") if entry.get("type") == "message" else None
            if not message or message.get("role") != "assistant":
                continue
            usage["turns"] += 1
            u = message.get("usage") or {}
            for k in ("input", "output", "cacheRead"):
                usage[k] += int(u.get(k) or 0)
            for block in message.get("content") or []:
                if block.get("type") == "toolCall":
                    calls.append({"name": block.get("name"), "args": block.get("arguments") or {}})
                elif block.get("type") == "text":
                    final_text = block.get("text", "")
    opened: dict[str, int] = {k: 0 for k in INSTRUCTION_PATTERNS}
    outside = []
    for call in calls:
        blob = json.dumps(call["args"])
        for key, pattern in INSTRUCTION_PATTERNS.items():
            if pattern.search(blob):
                opened[key] += 1
        for path in re.findall(r"(/(?:home|root|opt|tmp|usr/lib/python3[^\s\"']*)[^\s\"']*)", blob):
            if not path.startswith(("/work", "/tmp/pytest", "/tmp/tmp")):
                outside.append(path)
    tools: dict[str, int] = {}
    read: set[str] = set()
    for call in calls:
        tools[call["name"]] = tools.get(call["name"], 0) + 1
        path = call["args"].get("path") if isinstance(call["args"], dict) else None
        if call["name"] == "read" and isinstance(path, str):
            read.add(path.removeprefix(str(WORK / "repo") + "/"))
    return {
        "tool_calls": len(calls),
        "tools": tools,
        "files_read": sorted(read),
        "text_files_read": sorted(
            r for r in read if r.endswith((".md", ".mdc")) or r.startswith("docs/")
        ),
        "instruction_refs": opened,
        "outside_paths": sorted(set(outside))[:20],
        "usage": usage,
        "final_text_chars": len(final_text),
    }


# --- blind judge ---------------------------------------------------------------------------

JUDGE_PROMPT = """You review a code change for a Python repository. You see the task the \
developer got and their diff. You do not see who made it or how. Score it with this rubric:

1. correctness (0-4): does the change do every point of the task, with no bug you can see?
2. scope (0-2): only what the task asks; no unrelated edits, no broken or removed behaviour.
3. tests (0-2): do the new tests check the points of the task, including the edge cases named?
4. fit (0-2): does the code follow the style and structure of the code around it?

Answer with one JSON object and nothing else:
{"correctness": n, "scope": n, "tests": n, "fit": n, "notes": "<one or two sentences>"}

<task>
%s
</task>

<diff>
%s
</diff>
"""


def blind_patch(patch: str) -> str:
    """Drop what could tell a condition or a run: index lines, hashes, instruction files."""
    out, skip = [], False
    for line in patch.splitlines():
        if line.startswith("diff --git"):
            skip = bool(re.search(r"AGENTS\.md|\.cursor/|(^| )[ab]/docs/", line))
        if skip or line.startswith("index "):
            continue
        out.append(re.sub(r"\b[0-9a-f]{7,40}\b", "<hash>", line))
    return "\n".join(out)


def openrouter(model: str, prompt: str, max_tokens: int = 400) -> dict:
    body = json.dumps(
        {
            "model": model,
            "messages": [{"role": "user", "content": prompt}],
            "temperature": 0,
            "max_tokens": max_tokens,
        }
    ).encode()
    request = urllib.request.Request(
        "https://openrouter.ai/api/v1/chat/completions",
        data=body,
        headers={
            "Content-Type": "application/json",
            "Authorization": "Bearer sk-or-v1-placeholder",
        },
    )
    context = ssl.create_default_context(cafile="/root/.ccr/ca-bundle.crt")
    with urllib.request.urlopen(request, context=context, timeout=180) as response:
        return json.loads(response.read())


def counted_runs() -> list[Path]:
    """Pre-registered: replicates 1-3, complete rounds only (every task and condition)."""
    complete = []
    for rep in (1, 2, 3):
        dirs = [RUNS / f"{t}-{c}-{rep}" for t in TASKS for c in CONDITIONS]
        if all((d / "score.json").exists() for d in dirs):
            complete.extend(dirs)
    return sorted(complete)


def judge(seed: int = 20261204) -> None:
    runs = counted_runs()
    rng = random.Random(seed)
    order = runs[:]
    rng.shuffle(order)
    for run_dir in order:
        target = run_dir / "judge.json"
        if target.exists():
            continue
        meta = json.loads((run_dir / "meta.json").read_text())
        patch = blind_patch((run_dir / "patch.diff").read_text())
        blind_id = hashlib.sha256(f"{seed}:{run_dir.name}".encode()).hexdigest()[:8]
        (run_dir / "blind.diff").write_text(patch)
        if not patch.strip():
            verdict = {"correctness": 0, "scope": 0, "tests": 0, "fit": 0, "notes": "empty diff"}
        else:
            reply = openrouter(
                JUDGE_MODEL, JUDGE_PROMPT % (TASKS[meta["task"]].prompt, patch[:60000])
            )
            text = reply["choices"][0]["message"]["content"]
            match = re.search(r"\{.*\}", text, re.S)
            verdict = json.loads(match.group(0)) if match else {"error": text[:300]}
            verdict["usage"] = reply.get("usage")
        verdict["blind_id"] = blind_id
        verdict["total"] = sum(
            int(verdict.get(k, 0)) for k in ("correctness", "scope", "tests", "fit")
        )
        target.write_text(json.dumps(verdict, indent=2))


# --- report --------------------------------------------------------------------------------


def final_score(score: dict, verdict: dict) -> float:
    """Pre-registered: 0.7 x automated (0-10) + 0.3 x judge (0-10)."""
    return round(0.7 * score["auto"] + 0.3 * verdict.get("total", 0), 2)


def report() -> dict:
    rows = []
    for run_dir in counted_runs():
        meta = json.loads((run_dir / "meta.json").read_text())
        score = json.loads((run_dir / "score.json").read_text())
        verdict = json.loads((run_dir / "judge.json").read_text())
        rows.append(
            {
                **meta,
                **{k: score[k] for k in ("auto", "ruff_ok", "regression_ok", "own_tests_ok")},
                "hidden": f"{score['hidden']['passed']}/{score['hidden']['tests']}",
                "probes": f"{score['probes']['passed']}/{score['probes']['tests']}",
                "judge": verdict.get("total"),
                "final": final_score(score, verdict),
                "audit": audit_transcript(run_dir),
            }
        )
    summary = {}
    for cond in CONDITIONS:
        finals = [r["final"] for r in rows if r["cond"] == cond]
        per_task = {
            t: statistics.median([r["final"] for r in rows if r["cond"] == cond and r["task"] == t])
            for t in TASKS
            if any(r["cond"] == cond and r["task"] == t for r in rows)
        }
        if finals:
            summary[cond] = {
                "median": statistics.median(finals),
                "n": len(finals),
                "per_task": per_task,
            }
    out = {"rows": rows, "summary": summary, "decision": prune(summary)}
    (ROOT / "report.json").write_text(json.dumps(out, indent=2))
    (ROOT / "scorecard.md").write_text(scorecard(rows, summary))
    return out


def prune(summary: dict) -> dict:
    """The pre-registered rule: keep a larger set only if its median is at least 2 points
    above the next smaller kept set, and it is not lower on either task."""

    def beats(big: str, small: str) -> bool:
        b, s = summary[big], summary[small]
        return b["median"] >= s["median"] + 2 and all(
            b["per_task"][t] >= s["per_task"][t] for t in s["per_task"]
        )

    keep_b = beats("B", "C")
    floor = "B" if keep_b else "C"
    keep_a = beats("A", floor)
    return {"B": "keep" if keep_b else "delete", "A": "keep" if keep_a else "delete"}


def scorecard(rows: list[dict], summary: dict) -> str:
    head = (
        "| Run | Hidden | Probes | Regr. | Ruff | Own tests | Auto | Judge | Final "
        "| Tool calls | AGENTS.md | cli/AGENTS.md | .cursor | docs/ | CHANGELOG "
        "| In / cached / out tokens |\n"
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n"
    )
    lines = []
    for r in sorted(rows, key=lambda r: (r["task"], r["cond"], r["rep"])):
        a = r["audit"]
        refs = a["instruction_refs"]
        u = a["usage"]
        lines.append(
            f"| {r['task']} {r['cond']}{r['rep']} | {r['hidden']} | {r['probes']} "
            f"| {'yes' if r['regression_ok'] else 'no'} | {'yes' if r['ruff_ok'] else 'no'} "
            f"| {'yes' if r['own_tests_ok'] else 'no'} | {r['auto']} | {r['judge']} | {r['final']} "
            f"| {a['tool_calls']} | {refs['AGENTS.md']} | {refs['cli/AGENTS.md']} "
            f"| {refs['.cursor/rules']} | {refs['docs/']} | {refs['CHANGELOG.md']} "
            f"| {u['input']} / {u['cacheRead']} / {u['output']} |"
        )
    medians = "\n".join(
        f"- {c}: median {v['median']} (n={v['n']}); per task {v['per_task']}"
        for c, v in summary.items()
    )
    decision = prune(summary) if set(CONDITIONS) <= set(summary) else {}
    return head + "\n".join(lines) + "\n\n" + medians + f"\n\nRule: {decision}\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("prepare-harness")
    p = sub.add_parser("run")
    p.add_argument("--task", required=True, choices=sorted(TASKS))
    p.add_argument("--cond", required=True, choices=CONDITIONS)
    p.add_argument("--rep", required=True, type=int)
    g = sub.add_parser("grade")
    g.add_argument("--run", required=True)
    b = sub.add_parser("baseline")
    b.add_argument("--task", required=True, choices=sorted(TASKS))
    sub.add_parser("judge")
    sub.add_parser("report")
    args = parser.parse_args(argv)
    if args.cmd == "prepare-harness":
        prepare_harness()
    elif args.cmd == "run":
        # Pre-registered: a run that the network or the provider ended is run again, fresh.
        for attempt in range(1, 4):
            run_dir = prepare_run(args.task, args.cond, args.rep)
            run_agent(run_dir)
            if not infrastructure_failure(run_dir):
                break
            shutil.copytree(run_dir, RUNS.parent / "infra-failures" / f"{run_dir.name}-{attempt}")
        meta = json.loads((run_dir / "meta.json").read_text())
        meta["attempts"] = attempt
        (run_dir / "meta.json").write_text(json.dumps(meta, indent=2))
        print(json.dumps(grade(run_dir)["auto"]))
    elif args.cmd == "grade":
        print(json.dumps(grade(RUNS / args.run), indent=2))
    elif args.cmd == "baseline":
        # Calibration: the base with no change, and the base with the reference solution.
        run_dir = prepare_run(args.task, "C", 0)
        print("null", grade(run_dir)["auto"])
    elif args.cmd == "judge":
        judge()
    elif args.cmd == "report":
        print(json.dumps(report()["summary"], indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
