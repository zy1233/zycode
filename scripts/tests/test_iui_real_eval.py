"""Unit tests for ``scripts/iui_real_eval.py`` (Intelligent UI Step 2 benchmark gate)."""

from __future__ import annotations

import importlib.util
import os
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "iui_real_eval.py"


def _load_module():
    assert SCRIPT.is_file(), f"missing benchmark script: {SCRIPT}"
    spec = importlib.util.spec_from_file_location("iui_real_eval", SCRIPT)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules["iui_real_eval"] = mod
    spec.loader.exec_module(mod)
    return mod


def _node_is_missing() -> bool:
    return _load_module().node_with_types() is None


# The real parser of the extension grades the replies. CI has Node (``ci.yml``), so there a
# missing one is a failure and not a skip.
needs_node = pytest.mark.skipif(
    "GITHUB_ACTIONS" not in os.environ and _node_is_missing(),
    reason="Node 22.6 or later is not installed",
)


def test_benchmark_has_24_questions_split_evenly():
    mod = _load_module()
    pos = [q for q in mod.QUESTIONS if q.should_have_block]
    neg = [q for q in mod.QUESTIONS if not q.should_have_block]
    assert len(mod.QUESTIONS) == 24, f"expected 24 questions, got {len(mod.QUESTIONS)}"
    assert len(pos) == 12, f"expected 12 positive questions, got {len(pos)}"
    assert len(neg) == 12, f"expected 12 negative questions, got {len(neg)}"
    assert len({q.id for q in mod.QUESTIONS}) == 24


@needs_node
def test_valid_reply_with_matching_numbers_passes_all_checks():
    mod = _load_module()
    q = next(item for item in mod.QUESTIONS if item.should_have_block)
    reply = (
        "For 400 req/s at 80 ms each, Little's Law requires 32 concurrent workers "
        "(400 * 0.08 = 32). With 20% headroom you need 39 workers.\n\n"
        "```iui\n"
        "const [rps, setRps] = useState(400)\n"
        "const [latency, setLatency] = useState(80)\n"
        "const workers = Math.ceil((rps * latency) / 1000)\n"
        '<Card title="Worker Sizing">\n'
        '  <Metric label="Workers" value={`${workers} workers`} />\n'
        '  <Slider label="RPS" value={rps} min={50} max={2000} step={50} onChange={setRps} />\n'
        '  <Slider label="Latency ms" value={latency} '
        "min={10} max={500} step={10} onChange={setLatency} />\n"
        "</Card>\n"
        "```\n"
    )
    grade = mod.grade_reply(q, reply)
    assert grade.block_count == 1
    assert grade.has_valid_block is True
    assert grade.complete_markdown is True
    assert grade.unneeded_block is False
    assert grade.mismatched_numbers == []
    assert grade.error_keys == []


@needs_node
def test_mismatched_number_between_markdown_and_iui_snapshot_fails_check():
    mod = _load_module()
    q = next(item for item in mod.QUESTIONS if item.should_have_block)
    reply = (
        "For 7 bagels, total dough is 854 g and bread flour is 525 g.\n\n"
        "```iui\n"
        "const [bagels, setBagels] = useState(7)\n"
        '<Card title="Dough">\n'
        '  <Metric label="Total dough" value={`${bagels * 122 + 46} g`} />\n'
        '  <Slider label="Bagels" value={bagels} min={1} max={24} onChange={setBagels} />\n'
        "</Card>\n"
        "```\n"
    )
    grade = mod.grade_reply(q, reply)
    assert grade.has_valid_block is True
    assert grade.mismatched_numbers == ["900"]
    summary = mod.summarize_grades([grade])
    assert summary["mismatched_numbers_count"] == 1
    assert summary["passed"] is False


@needs_node
def test_unsupported_features_are_counted_by_code_and_feature():
    mod = _load_module()
    q = next(item for item in mod.QUESTIONS if item.should_have_block)
    map_reply = (
        "For 400 req/s at 80 ms each, you need 32 workers.\n\n"
        "```iui\n"
        "const items = [1, 2, 3]\n"
        "<Col>{items.map(x => <Text>{x}</Text>)}</Col>\n"
        "```\n"
    )
    style_reply = (
        "For 400 req/s at 80 ms each, you need 32 workers.\n\n"
        "```iui\n"
        '<div style="color:red">32 workers</div>\n'
        "```\n"
    )
    g1 = mod.grade_reply(q, map_reply)
    g2 = mod.grade_reply(q, style_reply)
    assert g1.has_valid_block is False
    assert g2.has_valid_block is False
    assert any(k.startswith("unsupported:") for k in g1.error_keys), g1.error_keys
    assert any(".map" in k for k in g1.error_keys), g1.error_keys
    assert g2.error_keys, g2.error_keys
    summary = mod.summarize_grades([g1, g2])
    assert summary["first_try_valid_rate"] == 0.0
    assert sum(summary["error_counts"].values()) == 2
    assert summary["passed"] is False


@needs_node
def test_stub_markdown_fails_complete_markdown_check():
    mod = _load_module()
    q = next(item for item in mod.QUESTIONS if item.should_have_block)
    reply = (
        "Use the view below:\n\n"
        "```iui\n"
        "const [n, setN] = useState(32)\n"
        '<Card title="Sizing"><Metric label="Workers" value={`${n}`} /></Card>\n'
        "```\n"
    )
    grade = mod.grade_reply(q, reply)
    assert grade.has_valid_block is True
    assert grade.complete_markdown is False
    summary = mod.summarize_grades([grade])
    assert summary["complete_markdown_rate"] == 0.0
    assert summary["passed"] is False


@needs_node
def test_unneeded_block_on_negative_question_fails_gate():
    mod = _load_module()
    q = next(item for item in mod.QUESTIONS if not item.should_have_block)
    reply = (
        "The CI lint job failed because a Python file had an unused import. "
        "Remove the unused import and re-run ruff check.\n\n"
        "```iui\n"
        '<Card title="CI"><Metric label="Failures" value="1" /></Card>\n'
        "```\n"
    )
    grade = mod.grade_reply(q, reply)
    assert grade.unneeded_block is True
    summary = mod.summarize_grades([grade])
    assert summary["unneeded_block_rate"] == 1.0
    assert summary["passed"] is False


@needs_node
def test_self_test_cli_passes_offline():
    proc = subprocess.run(
        [sys.executable, str(SCRIPT), "--self-test"],
        cwd=REPO,
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )
    assert proc.returncode == 0, f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
    assert "PASS" in proc.stdout
