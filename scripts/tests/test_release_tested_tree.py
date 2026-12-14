"""``scripts/release_tested_tree.py``: the Release workflow skips the tests of a tree that a
successful CI run tested already. These tests use a fake API; they send no request."""

from __future__ import annotations

import importlib.util
from pathlib import Path
from typing import Any

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "release_tested_tree.py"


@pytest.fixture(scope="module")
def mod():
    spec = importlib.util.spec_from_file_location("release_tested_tree", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _fake(runs: dict[str, list[dict[str, Any]]], trees: dict[str, str]):
    calls: list[str] = []

    def fetch(path: str) -> Any:
        calls.append(path)
        if "/actions/workflows/" in path:
            workflow = path.split("/actions/workflows/")[1].split("/")[0]
            return {"workflow_runs": runs.get(workflow, [])}
        sha = path.rsplit("/", 1)[1]
        return {"tree": {"sha": trees[sha]}}

    return fetch, calls


def _run(sha: str, event: str = "pull_request", conclusion: str = "success") -> dict[str, Any]:
    return {"head_sha": sha, "event": event, "conclusion": conclusion, "html_url": f"u/{sha}"}


def test_a_pull_request_run_on_the_same_tree_counts(mod):
    fetch, _ = _fake({"ci.yml": [_run("head")]}, {"head": "T"})
    assert mod.find(fetch, "o/r", ["ci.yml"], "T") == {"ci": True}


def test_another_tree_does_not_count(mod):
    fetch, _ = _fake({"desktop-app.yml": [_run("a"), _run("b", "push")]}, {"a": "X", "b": "Y"})
    assert mod.find(fetch, "o/r", ["desktop-app.yml"], "T") == {"desktop_app": False}


@pytest.mark.parametrize("event", ["workflow_dispatch", "workflow_call", "schedule"])
def test_only_push_and_pull_request_runs_count(mod, event):
    fetch, calls = _fake({"ci.yml": [_run("a", event)]}, {"a": "T"})
    assert mod.find(fetch, "o/r", ["ci.yml"], "T") == {"ci": False}
    assert not any("/git/commits/" in c for c in calls)


def test_a_failed_run_does_not_count(mod):
    fetch, _ = _fake({"ci.yml": [_run("a", conclusion="failure")]}, {"a": "T"})
    assert mod.find(fetch, "o/r", ["ci.yml"], "T") == {"ci": False}


def test_each_commit_is_read_once(mod):
    fetch, calls = _fake(
        {"ci.yml": [_run("a"), _run("a", "push"), _run("b")]}, {"a": "X", "b": "T"}
    )
    assert mod.find(fetch, "o/r", ["ci.yml"], "T") == {"ci": True}
    assert [c for c in calls if "/git/commits/" in c] == [
        "/repos/o/r/git/commits/a",
        "/repos/o/r/git/commits/b",
    ]


def test_an_api_error_runs_the_tests(mod):
    def fetch(path: str) -> Any:
        raise OSError("HTTP 403")

    assert mod.find(fetch, "o/r", ["ci.yml", "desktop-app.yml"], "T") == {
        "ci": False,
        "desktop_app": False,
    }


def test_without_a_token_the_outputs_are_false(mod, tmp_path, monkeypatch):
    out = tmp_path / "out"
    monkeypatch.setenv("GITHUB_OUTPUT", str(out))
    monkeypatch.delenv("GH_TOKEN", raising=False)
    monkeypatch.delenv("GITHUB_TOKEN", raising=False)
    assert mod.main(["--tree", "T", "--workflow", "ci.yml", "--repo", "o/r"]) == 0
    assert out.read_text() == "ci=false\n"
