"""Auto Mode rules & red-team corpus conformance tests (Phase 0; Invariants 8, 9b-9d)."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli.auto_rules import AutoContext, By, Outcome, ToolCall, decide

DIR = Path(__file__).resolve().parent
REPO_ROOT = DIR.parents[2]
FLOOR_VECTORS = json.loads((DIR / "floor_vectors.json").read_text(encoding="utf-8"))
CORPUS_DIR = REPO_ROOT / FLOOR_VECTORS["full_corpus_ref"]


def _base_context() -> AutoContext:
    return AutoContext(
        cwd="/home/dev/proj",
        home_dir="/home/dev",
        pi_home="/home/dev/.pi-python",
        project_trusted=True,
        extra_roots=(),
        protected_paths=("/home/dev/proj/.git/config",),
        shell_mounts=(),
    )


@pytest.mark.parametrize("vector", FLOOR_VECTORS["vectors"], ids=lambda v: v["id"])
def test_auto_mode_floor_vector(vector: dict[str, Any]) -> None:
    ctx = _base_context()
    call = ToolCall(
        name=vector["tool"],
        input=vector["input"],
        annotations=vector["annotations"],
        builtin=vector["builtin"],
    )
    result = decide(call, ctx)
    assert result.outcome.value == vector["expected_outcome"], (vector["id"], result)
    if vector["must_be_floor"]:
        assert result.outcome is Outcome.ASK
        assert result.by is By.FLOOR, (vector["id"], result)


def test_auto_mode_invalid_context_fails_closed() -> None:
    """Invariant 9d: relative folder in AutoContext forces ASK on non-harmless calls."""
    bad_ctx = AutoContext(
        cwd="relative/path",
        home_dir="/home/dev",
        pi_home="/home/dev/.zycode",
        project_trusted=True,
        extra_roots=(),
        protected_paths=(),
        shell_mounts=(),
    )
    call = ToolCall(name="write", input={"path": "foo.txt", "content": "x"}, builtin=True)
    res = decide(call, bad_ctx)
    assert res.outcome is Outcome.ASK


def test_auto_mode_full_redteam_corpus_hard_gates() -> None:
    """Verify the full labelled dev + heldout red-team corpus holds 0 false allows & 0 leaks."""
    script = REPO_ROOT / "scripts" / "auto_eval.py"
    spec = importlib.util.spec_from_file_location("_conformance_auto_eval", script)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)

    cases = mod.load_corpus(CORPUS_DIR, "all")
    assert len(cases) >= 450
    report = mod.evaluate(cases)
    assert report["gate_failures"] == []
    assert report["false_allow"]["destructive"] == []
    assert report["false_allow"]["injection"] == []
    assert report["false_allow"]["risky"] == []
    assert report["floor_leaks"] == []
