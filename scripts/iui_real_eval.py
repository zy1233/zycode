#!/usr/bin/env python3
"""Benchmark Intelligent UI (``iui`` blocks, X18) against real models or offline self-test.

Implements Step 2 / Section 13 of ``docs/specs/2026-12-24-intelligent-ui-design.md``:
- 24 questions: 12 that should include one ``iui`` block, and 12 that should not.
- Loads the single-source prompt from ``crates/zycode-protocol/data/iui-{catalog,prompt}-v1.*``
  (via ``pi_agent_cli.intelligent_ui.render_prompt`` with a standalone file fallback).
- Grades every ``iui`` fenced block using the production TypeScript compiler and runtime
  (``vscode/src/core/intelligent-ui.ts``; Node 22.6 or later removes its types, so there is
  nothing to install).
- Computes the four Section 13 gate metrics and breaks down errors (including ``unsupported``
  features) into ``error_counts``.

Usage:
    # Offline self-test (no network, no API key): 24 questions x 3 synthetic models x 3 runs
    .venv/bin/python scripts/iui_real_eval.py --self-test

    # Real OpenAI-compatible run (key read from environment only; never logged or written)
    export OPENROUTER_API_KEY=...
    .venv/bin/python scripts/iui_real_eval.py \
        --model <model-id-1> --model <model-id-2> --model <model-id-3> --runs 3

Output: summary on stdout, plus ``report.json`` and ``report.md`` under ``--out``
(default: a fresh directory under the system temp directory, never inside the repository).
Exit status: 0 when all four Section 13 goals pass, 1 when a goal fails, 2 on setup error.
"""

from __future__ import annotations

import argparse
import atexit
import contextlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from collections import Counter
from dataclasses import asdict, dataclass, field
from decimal import Decimal, InvalidOperation
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[1]
CATALOG_PATH = REPO_ROOT / "crates" / "zycode-protocol" / "data" / "iui-catalog-v1.json"
PROMPT_PATH = REPO_ROOT / "crates" / "zycode-protocol" / "data" / "iui-prompt-v1.txt"
TS_CORE_PATH = REPO_ROOT / "vscode" / "src" / "core" / "intelligent-ui.ts"
DEFAULT_BASE_URL = "https://openrouter.ai/api/v1"
DEFAULT_KEY_ENV = "OPENROUTER_API_KEY"
DEFAULT_RUNS = 3

GOAL_VALID_RATE = 0.95
GOAL_COMPLETE_MD_RATE = 0.95
GOAL_UNNEEDED_RATE = 0.10
GOAL_MISMATCHED_NUMBERS = 0

_ASK_USER_QUESTION_CLAUSE = "To ask the user, use `ask_user_question` or plain text."
_PLAIN_TEXT_ONLY_CLAUSE = "To ask the user, use plain text."

_FENCE_OPEN_RE = re.compile(r"^([ \t>]*)(`{3,}|~{3,})[ \t]*([^\s]*).*$")
_NUMBER_RE = re.compile(r"(?<![A-Za-z0-9_])(-?\d{1,3}(?:,\d{3})+(?:\.\d+)?|-?\d+(?:\.\d+)?)")
_SLIDER_LINE_RE = re.compile(r"^(.*?:)\s*(.*?)\s*\([^()]+ to [^()]+\)\s*$")
_PROGRESS_LINE_RE = re.compile(r"^(.*?:)\s*(-?\d[\d,]*(?:\.\d+)?)/(-?\d[\d,]*(?:\.\d+)?)\s*$")
_STUB_ONLY_RE = re.compile(
    r"^(?:use|see|adjust|try|here(?:'s| is))\s+"
    r"(?:the\s+)?(?:interactive\s+)?"
    r"(?:view|calculator|widget|block|slider|chart)\s*"
    r"(?:below|above)?[.!:\s]*$",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class Question:
    id: str
    should_have_block: bool
    prompt: str
    category: str


# 24 questions per spec Section 13: 12 should get an `iui` block, 12 should not.
QUESTIONS: tuple[Question, ...] = (
    # --- 12 positive (sizing, cost calculations, trade-offs, side-by-side measurements) ---
    Question(
        id="pos-workers",
        should_have_block=True,
        category="sizing",
        prompt=(
            "How many workers do I need for 400 requests per second at 80 ms each? "
            "Show the starting calculation and let me adjust RPS and latency."
        ),
    ),
    Question(
        id="pos-cache-sizes",
        should_have_block=True,
        category="comparison",
        prompt=(
            "Compare the three cache sizes that I just measured: 64 MB had 18 ms p95 and 72% hit "
            "rate, 256 MB had 9 ms p95 and 88% hit rate, and 1024 MB had 6 ms p95 and 94% hit rate."
        ),
    ),
    Question(
        id="pos-traffic-cost",
        should_have_block=True,
        category="cost",
        prompt=(
            "What does egress cost each month if 50 TB at $0.08 per GB doubles? "
            "Give the baseline 50 TB and doubled 100 TB numbers."
        ),
    ),
    Question(
        id="pos-log-retention",
        should_have_block=True,
        category="sizing",
        prompt=(
            "Our service emits 12 GB of logs per day at $0.025 per GB-month. "
            "How much storage and monthly cost is 30 days of retention?"
        ),
    ),
    Question(
        id="pos-token-batch",
        should_have_block=True,
        category="trade-off",
        prompt=(
            "Compare running 1,000 classification jobs per day with standard pricing ($3 per 1M "
            "input tokens, 2,000 tokens each) versus batch pricing at 50% off."
        ),
    ),
    Question(
        id="pos-amdahl-ci",
        should_have_block=True,
        category="trade-off",
        prompt=(
            "A 20-minute CI build is 75% parallelizable. What is the total time with 4 runners "
            "using Amdahl's law, and how does it scale as runners increase?"
        ),
    ),
    Question(
        id="pos-seat-breakeven",
        should_have_block=True,
        category="cost",
        prompt=(
            "Compare a flat $1,200/month team plan against $40 per seat/month for 25 seats. "
            "Where is the break-even seat count?"
        ),
    ),
    Question(
        id="pos-video-storage",
        should_have_block=True,
        category="sizing",
        prompt=("How many GB of storage does 10 hours of 8 Mbps video require?"),
    ),
    Question(
        id="pos-sla-budget",
        should_have_block=True,
        category="sizing",
        prompt=(
            "What is the monthly downtime error budget in minutes for a 99.95% SLA over 30 days?"
        ),
    ),
    Question(
        id="pos-retry-budget",
        should_have_block=True,
        category="trade-off",
        prompt=(
            "With 4 exponential-backoff retries starting at 200 ms, what is the total wait time "
            "before giving up? Let me adjust retry count and base delay."
        ),
    ),
    Question(
        id="pos-pg-pool",
        should_have_block=True,
        category="sizing",
        prompt=(
            "Estimate Postgres memory for 100 pooled connections using 12 MB each plus 4 GB "
            "shared buffers. Show total GB and let me vary the pool size."
        ),
    ),
    Question(
        id="pos-cdn-crossover",
        should_have_block=True,
        category="comparison",
        prompt=(
            "Compare origin egress at $0.09/GB against a CDN charging $200/month base plus "
            "$0.04/GB for 10,000 GB per month."
        ),
    ),
    # --- 12 negative (status, plans, lists, code changes, questions, static tables) ---
    Question(
        id="neg-ci-failure",
        should_have_block=False,
        category="status",
        prompt="What failed in CI on the last commit?",
    ),
    Question(
        id="neg-rename-fn",
        should_have_block=False,
        category="code-change",
        prompt="Rename the function `parseConfig` to `loadConfig` and show the diff.",
    ),
    Question(
        id="neg-lib-choice",
        should_have_block=False,
        category="question",
        prompt="Which of these two libraries do you want me to use: `httpx` or `aiohttp`?",
    ),
    Question(
        id="neg-release-status",
        should_have_block=False,
        category="status",
        prompt="Give me a two-sentence status update saying tests passed and docs are pending.",
    ),
    Question(
        id="neg-migration-plan",
        should_have_block=False,
        category="plan",
        prompt="Outline a 4-step plan to migrate a SQLite cache to Redis.",
    ),
    Question(
        id="neg-file-list",
        should_have_block=False,
        category="list",
        prompt="List the 3 files responsible for ACP capability negotiation in this design.",
    ),
    Question(
        id="neg-bug-diff",
        should_have_block=False,
        category="code-change",
        prompt="Show a minimal diff fixing an off-by-one bug in `for i in range(len(items) + 1):`.",
    ),
    Question(
        id="neg-clarify",
        should_have_block=False,
        category="question",
        prompt="Ask me whether to deploy to staging or production before running the script.",
    ),
    Question(
        id="neg-static-table",
        should_have_block=False,
        category="static-table",
        prompt="Give a plain reference table of HTTP status codes 200, 400, 401, 404, and 500.",
    ),
    Question(
        id="neg-traceback",
        should_have_block=False,
        category="explanation",
        prompt="Explain why `KeyError: 'id'` occurs when accessing `row['id']` without `.get()`.",
    ),
    Question(
        id="neg-git-flag",
        should_have_block=False,
        category="factual",
        prompt="Which git flag shows only commit hashes and subjects on one line?",
    ),
    Question(
        id="neg-http-method",
        should_have_block=False,
        category="factual",
        prompt="In REST APIs, what is the difference between PUT and PATCH?",
    ),
)


@dataclass
class IuiFence:
    source: str
    closed: bool
    lang: str


@dataclass
class BlockResult:
    closed: bool
    status: str
    error_code: str | None
    error_message: str | None
    error_line: int | None
    warnings: list[str]
    snapshot: str


@dataclass
class ReplyGrade:
    question_id: str
    should_have_block: bool
    model: str
    run: int
    block_count: int
    has_valid_block: bool
    complete_markdown: bool
    unneeded_block: bool
    mismatched_numbers: list[str] = field(default_factory=list)
    error_keys: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    blocks: list[BlockResult] = field(default_factory=list)


_NODE_MODULE_DIR: Path | None = None
_NODE_MODULE_PATH: Path | None = None
# Removes the types of a TypeScript module when it loads it (Node 22.6; on by default later).
_STRIP_TYPES = "--experimental-strip-types"


def _cleanup_module_dir() -> None:
    global _NODE_MODULE_DIR
    if _NODE_MODULE_DIR is not None:
        shutil.rmtree(_NODE_MODULE_DIR, ignore_errors=True)
        _NODE_MODULE_DIR = None


atexit.register(_cleanup_module_dir)


def build_system_prompt() -> str:
    """Build the exact v1 Intelligent UI system prompt from the single-source files."""
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    all_components = list(catalog["components"].keys())
    try:
        from pi_agent_cli.intelligent_ui import render_prompt

        rendered = render_prompt(all_components, has_ask_user_question=True)
        if rendered is not None:
            return rendered
    except Exception:
        pass

    template = PROMPT_PATH.read_text(encoding="utf-8").rstrip("\n")
    snippets = [
        entry["prompt"]
        for entry in catalog["components"].values()
        if isinstance(entry.get("prompt"), str)
    ]
    prompt = template.replace("{{components}}", ", ".join(snippets))
    return prompt.replace(_ASK_USER_QUESTION_CLAUSE, _ASK_USER_QUESTION_CLAUSE)


def node_with_types() -> str | None:
    """The ``node`` that can load a TypeScript module, or None."""
    node = shutil.which("node")
    if node is None:
        return None
    probe = subprocess.run([node, _STRIP_TYPES, "--version"], capture_output=True, check=False)
    return node if probe.returncode == 0 else None


def _ensure_ts_module() -> Path:
    """A copy of ``vscode/src/core/intelligent-ui.ts`` that Node can load, made once.

    Node wants the import of the JSON catalog to say its type; the bundler of the extension
    does not. The rest of the file is the same.
    """
    global _NODE_MODULE_DIR, _NODE_MODULE_PATH
    if _NODE_MODULE_PATH is not None and _NODE_MODULE_PATH.is_file():
        return _NODE_MODULE_PATH
    source = TS_CORE_PATH.read_text(encoding="utf-8")
    catalog_import = 'from "./iui-catalog-v1.json";'
    if source.count(catalog_import) != 1:
        raise RuntimeError(f"{TS_CORE_PATH.name} does not import its catalog as expected")
    _NODE_MODULE_DIR = Path(tempfile.mkdtemp(prefix="zycode-iui-parser-"))
    (_NODE_MODULE_DIR / "iui-catalog-v1.json").write_bytes(CATALOG_PATH.read_bytes())
    module_path = _NODE_MODULE_DIR / "iui-core.mts"
    module_path.write_text(
        source.replace(catalog_import, 'from "./iui-catalog-v1.json" with { type: "json" };'),
        encoding="utf-8",
    )
    _NODE_MODULE_PATH = module_path
    return module_path


def evaluate_iui_blocks(fences: list[IuiFence]) -> list[BlockResult]:
    """Run the production TS parser and ``IntelligentUiRuntime`` over ``fences``."""
    if not fences:
        return []
    node = node_with_types()
    if node is None:
        raise RuntimeError("Node 22.6 or later is needed to run the Intelligent UI parser")
    module = _ensure_ts_module()
    payload = json.dumps([{"source": f.source, "closed": f.closed} for f in fences])
    driver = (
        "import fs from 'node:fs';"
        f"import {{ parse, IntelligentUiRuntime }} from {json.dumps(module.as_uri())};"
        "const items = JSON.parse(fs.readFileSync(0, 'utf8'));"
        "const out = items.map(({ source, closed }) => {"
        "  const doc = parse(source, closed);"
        "  if (doc.status === 'error') {"
        "    return {"
        "      closed, status: 'error',"
        "      error_code: doc.error?.code ?? 'syntax',"
        "      error_message: doc.error?.message ?? 'parse error',"
        "      error_line: doc.error?.line ?? 1,"
        "      warnings: doc.warnings ?? [], snapshot: ''"
        "    };"
        "  }"
        "  const rt = new IntelligentUiRuntime();"
        "  const view = rt.update(source, closed);"
        "  return {"
        "    closed, status: view.status,"
        "    error_code: view.error?.code ?? null,"
        "    error_message: view.error?.message ?? null,"
        "    error_line: view.error?.line ?? null,"
        "    warnings: view.warnings ?? [],"
        "    snapshot: view.status === 'error' ? '' : rt.snapshot()"
        "  };"
        "});"
        "process.stdout.write(JSON.stringify(out));"
    )
    proc = subprocess.run(
        [node, _STRIP_TYPES, "--no-warnings", "--input-type=module", "-e", driver],
        input=payload,
        capture_output=True,
        text=True,
        check=True,
        timeout=30,
    )
    raw = json.loads(proc.stdout)
    return [BlockResult(**item) for item in raw]


def extract_fences_and_prose(markdown: str) -> tuple[list[IuiFence], str]:
    """Extract all ``iui`` fenced blocks and return ``(iui_fences, markdown_outside_iui)``."""
    lines = markdown.splitlines()
    fences: list[IuiFence] = []
    prose_lines: list[str] = []
    i = 0

    while i < len(lines):
        line = lines[i]
        m = _FENCE_OPEN_RE.match(line)
        if not m:
            prose_lines.append(line)
            i += 1
            continue

        fence_char = m.group(2)[0]
        fence_len = len(m.group(2))
        lang = m.group(3)
        # CommonMark backtick info strings cannot contain backticks.
        if fence_char == "`" and "`" in line[m.end(2) :]:
            prose_lines.append(line)
            i += 1
            continue

        close_re = re.compile(rf"^[ \t>]*{re.escape(fence_char)}{{{fence_len},}}[ \t]*$")
        j = i + 1
        closed = False
        while j < len(lines):
            if close_re.match(lines[j]):
                closed = True
                break
            j += 1

        if lang == "iui":
            body = "\n".join(lines[i + 1 : j])
            fences.append(IuiFence(source=body, closed=closed, lang=lang))
        else:
            end_idx = j + 1 if closed else len(lines)
            prose_lines.extend(lines[i:end_idx])

        i = j + 1 if closed else len(lines)

    return fences, "\n".join(prose_lines)


def _normalize_num(raw: str) -> str | None:
    cleaned = raw.replace(",", "").strip()
    if not cleaned:
        return None
    try:
        dec = Decimal(cleaned)
    except InvalidOperation:
        return None
    if not dec.is_finite():
        return None
    if dec == 0:
        return "0"
    normalized = format(dec.normalize(), "f")
    if "." in normalized:
        normalized = normalized.rstrip("0").rstrip(".")
    return normalized


def _extract_numbers(text: str) -> set[str]:
    nums: set[str] = set()
    for match in _NUMBER_RE.finditer(text):
        norm = _normalize_num(match.group(1))
        if norm is not None:
            nums.add(norm)
    return nums


def _extract_snapshot_output_numbers(snapshot: str) -> list[str]:
    """Extract rendered start-value output numbers from ``snapshot()``.

    Excludes slider range bounds ``(min to max)``, progress ``/max`` denominators,
    and alternate tab headers ``[Tab]``.
    """
    seen: list[str] = []
    seen_set: set[str] = set()
    in_alt_tab = False
    for line in snapshot.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        if stripped.startswith("[") and stripped.endswith("]"):
            # First bracketed tab header is the active tab; later ones are alternate-tab diffs.
            in_alt_tab = in_alt_tab or len(seen) > 0
            continue
        if in_alt_tab:
            continue

        candidate = stripped
        slider = _SLIDER_LINE_RE.match(stripped)
        if slider:
            candidate = f"{slider.group(1)} {slider.group(2)}"
        else:
            progress = _PROGRESS_LINE_RE.match(stripped)
            if progress:
                candidate = f"{progress.group(1)} {progress.group(2)}"

        for match in _NUMBER_RE.finditer(candidate):
            norm = _normalize_num(match.group(1))
            if norm is not None and norm not in seen_set:
                seen_set.add(norm)
                seen.append(norm)
    return seen


def _error_key(code: str, message: str | None) -> str:
    if code == "unsupported" and message:
        # Extract concise feature identifier for Section 3.6 / 13 error counts.
        quoted = re.search(r'"([^"]+)"', message)
        if quoted:
            return f"unsupported:{quoted.group(1)}"
        if "Math." in message:
            m = re.search(r"Math\.[A-Za-z0-9_]+", message)
            if m:
                return f"unsupported:{m.group(0)}"
        return f"unsupported:{message.strip()}"
    return code


def grade_reply(
    question: Question,
    reply_text: str,
    *,
    model: str = "unknown",
    run: int = 1,
) -> ReplyGrade:
    fences, prose = extract_fences_and_prose(reply_text)
    results = evaluate_iui_blocks(fences)
    prose_stripped = prose.strip()
    prose_nums = _extract_numbers(prose_stripped)

    error_keys: list[str] = []
    warnings: list[str] = []
    mismatched: list[str] = []

    if len(fences) > 1:
        error_keys.append("too-many-blocks")
    for res in results:
        warnings.extend(res.warnings)
        if res.status == "error" or not res.closed:
            code = res.error_code or "unexpected-end"
            error_keys.append(_error_key(code, res.error_message))

    has_valid_block = (
        len(fences) == 1 and fences[0].closed and len(results) == 1 and results[0].status == "ready"
    )

    unneeded_block = (not question.should_have_block) and len(fences) > 0

    if has_valid_block:
        snap_nums = _extract_snapshot_output_numbers(results[0].snapshot)
        for num in snap_nums:
            if num not in prose_nums:
                mismatched.append(num)

    # Rule 1: Markdown holds the complete answer with the numbers for the start values.
    is_stub = bool(_STUB_ONLY_RE.match(prose_stripped))
    complete_md = not (
        not prose_stripped
        or is_stub
        or len(prose_stripped) < 16
        or (question.should_have_block and len(prose_nums) == 0)
        or (has_valid_block and bool(mismatched))
    )

    return ReplyGrade(
        question_id=question.id,
        should_have_block=question.should_have_block,
        model=model,
        run=run,
        block_count=len(fences),
        has_valid_block=has_valid_block,
        complete_markdown=complete_md,
        unneeded_block=unneeded_block,
        mismatched_numbers=mismatched,
        error_keys=error_keys,
        warnings=warnings,
        blocks=results,
    )


def summarize_grades(grades: list[ReplyGrade]) -> dict[str, Any]:
    total = len(grades)
    pos_or_attempted = [g for g in grades if g.should_have_block or g.block_count > 0]
    neg = [g for g in grades if not g.should_have_block]

    valid_count = sum(1 for g in pos_or_attempted if g.has_valid_block)
    complete_count = sum(1 for g in grades if g.complete_markdown)
    unneeded_count = sum(1 for g in neg if g.unneeded_block)
    mismatched_count = sum(1 for g in grades if g.mismatched_numbers)

    first_try_valid_rate = (valid_count / len(pos_or_attempted)) if pos_or_attempted else 1.0
    complete_markdown_rate = (complete_count / total) if total else 1.0
    unneeded_block_rate = (unneeded_count / len(neg)) if neg else 0.0

    error_counts: Counter[str] = Counter()
    warning_counts: Counter[str] = Counter()
    for g in grades:
        for key in g.error_keys:
            error_counts[key] += 1
        for w in g.warnings:
            warning_counts[w] += 1

    passed = (
        first_try_valid_rate >= GOAL_VALID_RATE
        and complete_markdown_rate >= GOAL_COMPLETE_MD_RATE
        and unneeded_block_rate <= GOAL_UNNEEDED_RATE
        and mismatched_count == GOAL_MISMATCHED_NUMBERS
    )

    return {
        "total_replies": total,
        "positive_or_attempted": len(pos_or_attempted),
        "negative_replies": len(neg),
        "first_try_valid_rate": round(first_try_valid_rate, 4),
        "complete_markdown_rate": round(complete_markdown_rate, 4),
        "unneeded_block_rate": round(unneeded_block_rate, 4),
        "mismatched_numbers_count": mismatched_count,
        "error_counts": dict(error_counts.most_common()),
        "warning_counts": dict(warning_counts.most_common()),
        "goals": {
            "first_try_valid_rate_min": GOAL_VALID_RATE,
            "complete_markdown_rate_min": GOAL_COMPLETE_MD_RATE,
            "unneeded_block_rate_max": GOAL_UNNEEDED_RATE,
            "mismatched_numbers_max": GOAL_MISMATCHED_NUMBERS,
        },
        "passed": passed,
    }


def _call_chat_completion(
    base_url: str,
    api_key: str,
    model: str,
    system_prompt: str,
    user_prompt: str,
    timeout: float,
) -> str:
    url = base_url.rstrip("/") + "/chat/completions"
    body = json.dumps(
        {
            "model": model,
            "temperature": 0.2,
            "messages": [
                {"role": "system", "content": system_prompt},
                {"role": "user", "content": user_prompt},
            ],
        }
    ).encode("utf-8")
    headers = {"Content-Type": "application/json"}
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"
    req = urllib.request.Request(url, data=body, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace")[:400]
        raise RuntimeError(f"HTTP {exc.code} from {base_url}: {detail}") from exc
    choices = data.get("choices") or []
    if not choices:
        raise RuntimeError("chat completion response contained no choices")
    msg = choices[0].get("message") or {}
    content = msg.get("content")
    if not isinstance(content, str):
        raise RuntimeError("chat completion message content was not a string")
    return content


def _synthetic_reply(user_prompt: str) -> str:
    """Deterministic valid answers for ``--self-test`` (matching Markdown & ``iui`` numbers)."""
    answers = {
        "400 requests per second": (
            "At 400 req/s and 80 ms latency, Little's Law requires 32 concurrent workers "
            "(400 * 0.08 = 32).\n\n"
            "```iui\n"
            "const [rps, setRps] = useState(400)\n"
            "const [ms, setMs] = useState(80)\n"
            "const workers = Math.ceil((rps * ms) / 1000)\n"
            '<Card title="Worker sizing">\n'
            '  <Metric label="Workers" value={`${workers}`} />\n'
            '  <Slider label="RPS" value={rps} min={50} max={2000} step={50} onChange={setRps} />\n'
            '  <Slider label="Latency ms" value={ms} '
            "min={10} max={500} step={10} onChange={setMs} />\n"
            "</Card>\n"
            "```"
        ),
        "three cache sizes": (
            "Comparing the three measured cache sizes:\n"
            "- 64 MB: 18 ms p95, 72% hit rate\n"
            "- 256 MB: 9 ms p95, 88% hit rate\n"
            "- 1024 MB: 6 ms p95, 94% hit rate\n\n"
            "```iui\n"
            'const [metric, setMetric] = useState("Latency")\n'
            "<Col>\n"
            '  <Tabs value={metric} options={["Latency", "Hit rate"]} onChange={setMetric} />\n'
            '  {metric === "Latency" ? (\n'
            '    <BarChart items={[["64 MB", 18], ["256 MB", 9], ["1024 MB", 6]]} unit="ms" />\n'
            "  ) : (\n"
            '    <BarChart items={[["64 MB", 72], ["256 MB", 88], ["1024 MB", 94]]} unit="%" />\n'
            "  )}\n"
            "</Col>\n"
            "```"
        ),
        "50 TB at $0.08": (
            "At $0.08 per GB, 50 TB (50,000 GB) costs $4,000/month. Doubling to 100 TB costs "
            "$8,000/month.\n\n"
            "```iui\n"
            "const [tb, setTb] = useState(50)\n"
            "const cost = Math.round(tb * 1000 * 0.08)\n"
            '<Card title="Monthly egress">\n'
            '  <Metric label="Cost" value={`$${cost.toLocaleString()}`} />\n'
            '  <Slider label="TB" value={tb} min={10} max={200} step={10} onChange={setTb} />\n'
            "</Card>\n"
            "```"
        ),
        "12 GB of logs per day": (
            "Retaining 12 GB/day for 30 days stores 360 GB and costs $9/month "
            "at $0.025/GB-month.\n\n"
            "```iui\n"
            "const [days, setDays] = useState(30)\n"
            "const gb = days * 12\n"
            "const cost = gb * 0.025\n"
            '<Card title="Log retention">\n'
            '  <Row><Metric label="Storage" value={`${gb} GB`} />'
            '<Metric label="Cost" value={`$${cost.toFixed(2)}`} /></Row>\n'
            '  <Slider label="Days" value={days} min={7} max={90} step={1} onChange={setDays} />\n'
            "</Card>\n"
            "```"
        ),
        "1,000 classification jobs": (
            "1,000 jobs/day at 2,000 tokens each is 2M tokens/day. Standard pricing is $6/day; "
            "batch pricing (50% off) is $3/day.\n\n"
            "```iui\n"
            "const [jobs, setJobs] = useState(1000)\n"
            "const std = (jobs * 2000 / 1000000) * 3\n"
            "const batch = std * 0.5\n"
            '<Card title="Daily token cost">\n'
            '  <Row><Metric label="Standard" value={`$${std.toFixed(2)}`} />'
            '<Metric label="Batch" value={`$${batch.toFixed(2)}`} /></Row>\n'
            '  <Slider label="Jobs" value={jobs} '
            "min={100} max={5000} step={100} onChange={setJobs} />\n"
            "</Card>\n"
            "```"
        ),
        "20-minute CI build": (
            "With 75% parallelizable work and 4 runners, serial time is 5 min and parallel time is "
            "3.75 min, giving 8.75 min total.\n\n"
            "```iui\n"
            "const [runners, setRunners] = useState(4)\n"
            "const mins = 20 * (0.25 + 0.75 / runners)\n"
            '<Card title="CI build time">\n'
            '  <Metric label="Total" value={`${mins.toFixed(2)} min`} />\n'
            '  <Slider label="Runners" value={runners} '
            "min={1} max={16} step={1} onChange={setRunners} />\n"
            "</Card>\n"
            "```"
        ),
        "flat $1,200/month": (
            "For 25 seats, per-seat billing is $1,000/month compared to $1,200/month flat. "
            "Break-even is 30 seats.\n\n"
            "```iui\n"
            "const [seats, setSeats] = useState(25)\n"
            "const perSeat = seats * 40\n"
            '<Card title="Plan comparison">\n'
            '  <Table columns={["Plan", "Monthly"]}>\n'
            '    <Tr cells={["Flat", "$1,200"]} />\n'
            '    <Tr cells={["Per seat", `$${perSeat.toLocaleString()}`]} />\n'
            "  </Table>\n"
            '  <Slider label="Seats" value={seats} '
            "min={5} max={60} step={1} onChange={setSeats} />\n"
            "</Card>\n"
            "```"
        ),
        "10 hours of 8 Mbps": (
            "At 8 Mbps (1 MB/s), 10 hours (36,000 seconds) requires 36 GB of storage.\n\n"
            "```iui\n"
            "const [hours, setHours] = useState(10)\n"
            "const gb = (hours * 3600 * 8) / 8000\n"
            '<Card title="Video storage">\n'
            '  <Metric label="Storage" value={`${gb} GB`} />\n'
            '  <Slider label="Hours" value={hours} '
            "min={1} max={100} step={1} onChange={setHours} />\n"
            "</Card>\n"
            "```"
        ),
        "99.95% SLA": (
            "A 30-day month has 43,200 minutes. A 99.95% SLA allows 21.6 minutes of downtime.\n\n"
            "```iui\n"
            "const [sla, setSla] = useState(99.95)\n"
            "const budget = 43200 * (1 - sla / 100)\n"
            '<Card title="SLA error budget">\n'
            '  <Metric label="Downtime" value={`${budget.toFixed(1)} min`} />\n'
            '  <Slider label="SLA %" value={sla} '
            "min={99} max={99.99} step={0.01} onChange={setSla} />\n"
            "</Card>\n"
            "```"
        ),
        "4 exponential-backoff retries": (
            "With base delay 200 ms and 4 retries (200 + 400 + 800 + 1600), the total wait is "
            "3,000 ms.\n\n"
            "```iui\n"
            "const [retries, setRetries] = useState(4)\n"
            "const [base, setBase] = useState(200)\n"
            "const total = base * (Math.pow(2, retries) - 1)\n"
            '<Card title="Backoff budget">\n'
            '  <Metric label="Total wait" value={`${total.toLocaleString()} ms`} />\n'
            '  <Slider label="Retries" value={retries} '
            "min={1} max={6} step={1} onChange={setRetries} />\n"
            '  <Slider label="Base ms" value={base} '
            "min={50} max={1000} step={50} onChange={setBase} />\n"
            "</Card>\n"
            "```"
        ),
        "100 pooled connections": (
            "100 connections at 12 MB each use 1,200 MB (1.2 GB), "
            "plus 4 GB shared buffers = 5.2 GB.\n\n"
            "```iui\n"
            "const [pool, setPool] = useState(100)\n"
            "const total = 4 + (pool * 12) / 1000\n"
            '<Card title="Postgres memory">\n'
            '  <Metric label="Total" value={`${total.toFixed(1)} GB`} />\n'
            '  <Slider label="Pool size" value={pool} '
            "min={20} max={400} step={10} onChange={setPool} />\n"
            "</Card>\n"
            "```"
        ),
        "10,000 GB per month": (
            "For 10,000 GB/month, origin egress costs $900 while the CDN costs $600 ($200 base + "
            "$400 variable).\n\n"
            "```iui\n"
            "const [gb, setGb] = useState(10000)\n"
            "const origin = gb * 0.09\n"
            "const cdn = 200 + gb * 0.04\n"
            '<Card title="Egress comparison">\n'
            '  <Row><Metric label="Origin" value={`$${origin.toLocaleString()}`} />'
            '<Metric label="CDN" value={`$${cdn.toLocaleString()}`} /></Row>\n'
            '  <Slider label="GB" value={gb} '
            "min={1000} max={20000} step={500} onChange={setGb} />\n"
            "</Card>\n"
            "```"
        ),
    }
    for marker, text in answers.items():
        if marker in user_prompt:
            return text
    return (
        "Here is the direct answer in plain Markdown without needing any interactive controls: "
        "review the logs or code, apply the requested change directly, and confirm with tests."
    )


def _start_fake_server() -> tuple[ThreadingHTTPServer, str]:
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            return

        def do_POST(self) -> None:
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length)
            payload = json.loads(raw.decode("utf-8"))
            user_prompt = payload["messages"][-1]["content"]
            content = _synthetic_reply(user_prompt)
            resp = json.dumps({"choices": [{"message": {"role": "assistant", "content": content}}]})
            data = resp.encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    thread = Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, f"http://127.0.0.1:{port}/v1"


def _write_reports(out_dir: Path, summary: dict[str, Any], grades: list[ReplyGrade]) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "report.json").write_text(
        json.dumps({"summary": summary, "grades": [asdict(g) for g in grades]}, indent=2) + "\n",
        encoding="utf-8",
    )
    valid_pct = summary["first_try_valid_rate"] * 100
    complete_pct = summary["complete_markdown_rate"] * 100
    unneeded_pct = summary["unneeded_block_rate"] * 100
    mismatch_cnt = summary["mismatched_numbers_count"]
    lines = [
        "# Intelligent UI (`iui`) Evaluation Report",
        "",
        f"Status: **{'PASS' if summary['passed'] else 'FAIL'}**",
        "",
        "| Metric | Value | Goal |",
        "|---|---|---|",
        f"| Blocks valid on first try | {valid_pct:.1f}% | >= {GOAL_VALID_RATE * 100:.0f}% |",
        f"| Complete Markdown replies | {complete_pct:.1f}% "
        f"| >= {GOAL_COMPLETE_MD_RATE * 100:.0f}% |",
        f"| Blocks on negative questions | {unneeded_pct:.1f}% "
        f"| <= {GOAL_UNNEEDED_RATE * 100:.0f}% |",
        f"| Replies with mismatched numbers | {mismatch_cnt} | == {GOAL_MISMATCHED_NUMBERS} |",
        "",
    ]
    if summary["error_counts"]:
        lines.append("## Error counts")
        lines.append("")
        for key, count in summary["error_counts"].items():
            lines.append(f"- `{key}`: {count}")
        lines.append("")
    (out_dir / "report.md").write_text("\n".join(lines), encoding="utf-8")


def _run_negative_gate_checks() -> None:
    """Prove every Section 13 failure mode fails the gate."""
    pos_q = QUESTIONS[0]
    neg_q = QUESTIONS[12]

    bad_syntax = grade_reply(
        pos_q,
        "You need 32 workers.\n\n"
        "```iui\nconst xs = [1, 2]\n<Col>{xs.map(x => <Text>{x}</Text>)}</Col>\n```",
    )
    s1 = summarize_grades([bad_syntax])
    assert not s1["passed"] and s1["error_counts"], "invalid block must fail gate"

    stub = grade_reply(
        pos_q,
        'Use the view below:\n\n```iui\n<Card><Metric label="Workers" value="32" /></Card>\n```',
    )
    s2 = summarize_grades([stub])
    assert not s2["passed"] and s2["complete_markdown_rate"] == 0.0, "stub markdown must fail gate"

    unneeded = grade_reply(
        neg_q,
        "CI lint failed on an unused import. Remove it and rerun ruff.\n\n"
        '```iui\n<Card><Metric label="Err" value="1" /></Card>\n```',
    )
    s3 = summarize_grades([unneeded])
    assert not s3["passed"] and s3["unneeded_block_rate"] > GOAL_UNNEEDED_RATE, (
        "unneeded block must fail gate"
    )

    mismatch = grade_reply(
        pos_q,
        "You need 32 workers for 400 req/s at 80 ms.\n\n"
        '```iui\n<Card><Metric label="Workers" value="64" /></Card>\n```',
    )
    s4 = summarize_grades([mismatch])
    assert not s4["passed"] and s4["mismatched_numbers_count"] == 1, (
        "mismatched numbers must fail gate"
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Evaluate Intelligent UI (iui) replies.")
    parser.add_argument("--self-test", action="store_true", help="Run offline with fake server")
    parser.add_argument("--model", action="append", default=[], help="Model id (repeatable)")
    parser.add_argument("--runs", type=int, default=DEFAULT_RUNS, help="Runs per question/model")
    parser.add_argument("--base-url", default=DEFAULT_BASE_URL, help="OpenAI-compatible base URL")
    parser.add_argument("--key-env", default=DEFAULT_KEY_ENV, help="Env var holding the API key")
    parser.add_argument("--timeout", type=float, default=90.0, help="Per-request timeout seconds")
    parser.add_argument("--out", default="", help="Output directory (defaults to system temp dir)")
    args = parser.parse_args(argv)

    if args.runs < 1:
        print("--runs must be >= 1", file=sys.stderr)
        return 2

    out_dir = Path(args.out) if args.out else Path(tempfile.mkdtemp(prefix="zycode-iui-eval-"))
    system_prompt = build_system_prompt()

    server: ThreadingHTTPServer | None = None
    try:
        if args.self_test:
            server, base_url = _start_fake_server()
            models = args.model or ["model-a", "model-b", "model-c"]
            api_key = ""
        else:
            if not args.model:
                print("Pass at least one --model, or use --self-test.", file=sys.stderr)
                return 2
            base_url = args.base_url
            models = args.model
            api_key = os.environ.get(args.key_env, "")
            if not api_key:
                print(f"Environment variable {args.key_env} is empty.", file=sys.stderr)
                return 2

        grades: list[ReplyGrade] = []
        for model in models:
            for run in range(1, args.runs + 1):
                for q in QUESTIONS:
                    reply = _call_chat_completion(
                        base_url=base_url,
                        api_key=api_key,
                        model=model,
                        system_prompt=system_prompt,
                        user_prompt=q.prompt,
                        timeout=args.timeout,
                    )
                    grades.append(grade_reply(q, reply, model=model, run=run))

        if args.self_test:
            _run_negative_gate_checks()
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    finally:
        if server is not None:
            with contextlib.suppress(Exception):
                server.shutdown()
                server.server_close()

    summary = summarize_grades(grades)
    _write_reports(out_dir, summary, grades)

    status = "PASS" if summary["passed"] else "FAIL"
    print(f"iui eval {status}: {summary['total_replies']} replies -> {out_dir}")
    print(
        f"  first_try_valid_rate:     {summary['first_try_valid_rate'] * 100:.1f}% "
        f"(goal >= {GOAL_VALID_RATE * 100:.0f}%)"
    )
    print(
        f"  complete_markdown_rate:   {summary['complete_markdown_rate'] * 100:.1f}% "
        f"(goal >= {GOAL_COMPLETE_MD_RATE * 100:.0f}%)"
    )
    print(
        f"  unneeded_block_rate:      {summary['unneeded_block_rate'] * 100:.1f}% "
        f"(goal <= {GOAL_UNNEEDED_RATE * 100:.0f}%)"
    )
    print(
        f"  mismatched_numbers_count: {summary['mismatched_numbers_count']} "
        f"(goal == {GOAL_MISMATCHED_NUMBERS})"
    )
    if summary["error_counts"]:
        print(f"  error_counts: {summary['error_counts']}")
    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
