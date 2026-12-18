"""``scripts/claude_hooks.py``: the Claude Code hooks in ``.claude/settings.json``."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "claude_hooks.py"


@pytest.fixture(scope="module")
def hooks():
    spec = importlib.util.spec_from_file_location("claude_hooks", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _edit(path: str, tool: str = "Edit") -> dict:
    return {"tool_name": tool, "tool_input": {"file_path": path}}


# --- guard-contracts ---


@pytest.mark.parametrize(
    "path",
    [
        "tests/conformance/acp/wire_contract.json",
        "tests/conformance/home-dir-vectors.json",
        "packages/pi-agent-cli/tests/data/auto_corpus/x.json",
        "scripts/tests/test_repo_policy.py",
    ],
)
@pytest.mark.parametrize("tool", ["Edit", "Write", "MultiEdit"])
def test_an_edit_of_a_contract_test_asks_the_user(hooks, path, tool):
    for given in (path, str(REPO / path)):
        answer = hooks.guard_contracts(_edit(given, tool), REPO)
        assert answer is not None, given
        output = answer["hookSpecificOutput"]
        assert output["permissionDecision"] == "ask"
        assert path in output["permissionDecisionReason"]


@pytest.mark.parametrize(
    "path",
    [
        "pi_agent_core/tests/test_transform.py",  # an ordinary test: agents add and change these
        "pi_agent_core/transform.py",
        "tests/conformance_notes.md",  # only the folder itself is a contract
        "/elsewhere/tests/conformance/x.json",  # outside the repository
    ],
)
def test_other_edits_get_no_decision(hooks, path):
    assert hooks.guard_contracts(_edit(path), REPO) is None


def test_a_notebook_edit_is_checked_and_other_tools_are_not(hooks):
    path = str(REPO / "tests/conformance/x.ipynb")
    notebook = {"tool_name": "NotebookEdit", "tool_input": {"notebook_path": path}}
    assert hooks.guard_contracts(notebook, REPO) is not None
    assert hooks.guard_contracts(_edit(path, tool="Read"), REPO) is None


def test_every_contract_path_exists(hooks):
    # A renamed folder would leave the guard with nothing to guard, and no test would say so.
    for contract in hooks.CONTRACT_PATHS:
        target = REPO / contract.rstrip("/")
        assert target.is_dir() if contract.endswith("/") else target.is_file(), contract


def test_the_hook_command_answers_with_json_on_stdout():
    # As Claude Code runs it: the event on stdin, the decision on stdout, exit code 0.
    event = _edit(str(REPO / "tests/conformance/acp/wire_contract.json"))
    done = subprocess.run(
        [sys.executable, str(SCRIPT), "guard-contracts"],
        input=json.dumps(event),
        capture_output=True,
        text=True,
        check=False,
        env={"CLAUDE_PROJECT_DIR": str(REPO), "PATH": ""},
    )
    assert done.returncode == 0, done.stderr
    assert json.loads(done.stdout)["hookSpecificOutput"]["permissionDecision"] == "ask"


def test_settings_run_each_hook_of_the_script(hooks):
    settings = json.loads((REPO / ".claude" / "settings.json").read_text(encoding="utf-8"))
    commands = {
        hook["command"]
        for groups in settings["hooks"].values()
        for group in groups
        for hook in group["hooks"]
    }
    for name in hooks.HOOKS:
        assert any(c.endswith(f'/scripts/claude_hooks.py" {name}') for c in commands), name
    matcher = settings["hooks"]["PreToolUse"][0]["matcher"]
    assert set(matcher.split("|")) == set(hooks.EDIT_TOOLS)


# --- stop-check ---


@pytest.fixture
def work_tree(tmp_path, hooks, monkeypatch):
    """A git work tree with one committed file; the hook uses the Python of this test run."""
    subprocess.run(["git", "init", "-q"], cwd=tmp_path, check=True)
    (tmp_path / "ok.py").write_text("X = 1\n", encoding="utf-8")
    subprocess.run(["git", "add", "ok.py"], cwd=tmp_path, check=True)
    subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"],
        cwd=tmp_path,
        check=True,
    )
    monkeypatch.setattr(hooks, "_venv_python", lambda root: Path(sys.executable))
    return tmp_path


def test_a_clean_work_tree_lets_the_agent_stop(hooks, work_tree):
    assert hooks.stop_check({}, work_tree) is None


def test_a_lint_error_in_a_changed_file_keeps_the_agent_working(hooks, work_tree):
    (work_tree / "ok.py").write_text("import os\nX = 1\n", encoding="utf-8")  # F401

    answer = hooks.stop_check({}, work_tree)

    assert answer is not None and answer["decision"] == "block"
    assert "ruff check" in answer["reason"]
    assert "F401" in answer["reason"]


def test_a_failing_new_test_keeps_the_agent_working_with_the_assertion(hooks, work_tree):
    tests = work_tree / "pkg" / "tests"
    tests.mkdir(parents=True)
    (tests / "test_new.py").write_text(
        "def test_total():\n    total = 45\n    assert total == 40\n", encoding="utf-8"
    )

    answer = hooks.stop_check({}, work_tree)

    assert answer is not None and answer["decision"] == "block"
    assert "pytest" in answer["reason"]
    assert "assert 45 == 40" in answer["reason"]


def test_the_second_stop_is_let_through_so_the_hook_cannot_loop(hooks, work_tree):
    (work_tree / "ok.py").write_text("import os\nX = 1\n", encoding="utf-8")

    assert hooks.stop_check({"stop_hook_active": True}, work_tree) is None


def test_without_the_venv_the_hook_does_nothing(hooks, tmp_path):
    assert hooks._venv_python(tmp_path) is None
    assert hooks.stop_check({}, tmp_path) is None
