"""``scripts/rerun_unacquired_jobs.py``: run a job again only when no runner took it.

These tests use a fake API; they send no request."""

from __future__ import annotations

import importlib.util
import re
import sys
from pathlib import Path
from typing import Any

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "rerun_unacquired_jobs.py"
WORKFLOW = REPO / ".github" / "workflows" / "rerun-unacquired.yml"
NOT_ACQUIRED = "The job was not acquired by Runner of type hosted even after multiple attempts"
CAPACITY = (
    "Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer "
    "queue times."
)


@pytest.fixture(scope="module")
def mod():
    spec = importlib.util.spec_from_file_location("rerun_unacquired_jobs", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module  # dataclasses read the module of the class
    spec.loader.exec_module(module)
    return module


def _run(conclusion: str = "cancelled", attempt: int = 1, run_id: int = 10) -> dict[str, Any]:
    return {
        "id": run_id,
        "conclusion": conclusion,
        "run_attempt": attempt,
        "workflow_id": 7,
        "head_branch": "claude/x",
        "event": "pull_request",
    }


def _job(job_id: int, conclusion: str, name: str = "") -> dict[str, Any]:
    return {"id": job_id, "conclusion": conclusion, "name": name or f"job-{job_id}"}


def _api(run: dict[str, Any], jobs: list[dict[str, Any]], notes: dict[int, list[str]], newest: int):
    posts: list[str] = []

    def fetch(path: str) -> Any:
        if "/check-runs/" in path:
            job_id = int(path.split("/check-runs/")[1].split("/")[0])
            return [{"message": m} for m in notes.get(job_id, [])]
        if "/jobs?" in path:
            return {"jobs": jobs}
        if "/workflows/" in path:
            return {"workflow_runs": [{"id": newest}]}
        return run

    return fetch, posts.append, posts


def test_one_job_no_runner_took_runs_again_alone(mod) -> None:
    jobs = [_job(1, "success"), _job(2, "cancelled", "macos-latest"), _job(3, "success")]
    fetch, post, posts = _api(_run(), jobs, {2: [NOT_ACQUIRED, CAPACITY]}, newest=10)
    plan = mod.run_again(fetch, post, "o/r", 10)
    assert plan.kind == "job"
    assert posts == ["/repos/o/r/actions/jobs/2/rerun"]


def test_other_jobs_ended_bad_run_all_failed_jobs_again(mod) -> None:
    """With fail-fast, the other jobs of the matrix were cancelled: they must run again too."""
    jobs = [_job(1, "cancelled"), _job(2, "cancelled", "macos-15")]
    fetch, post, posts = _api(_run(), jobs, {2: [NOT_ACQUIRED]}, newest=10)
    plan = mod.run_again(fetch, post, "o/r", 10)
    assert plan.kind == "failed-jobs"
    assert posts == ["/repos/o/r/actions/runs/10/rerun-failed-jobs"]


@pytest.mark.parametrize(
    ("run", "jobs", "notes", "newest"),
    [
        # A test failed: the code is wrong, not the runner.
        (_run("failure"), [_job(1, "failure")], {1: ["Process completed with exit code 1."]}, 10),
        # Cancelled by a newer push (concurrency): no annotation of a runner.
        (_run(), [_job(1, "cancelled")], {}, 10),
        # A newer run of the branch is there: a run again would cancel it.
        (_run(), [_job(1, "cancelled")], {1: [NOT_ACQUIRED]}, 11),
        # The attempt limit.
        (_run(attempt=3), [_job(1, "cancelled")], {1: [NOT_ACQUIRED]}, 10),
        # The run succeeded.
        (_run("success"), [_job(1, "success")], {}, 10),
    ],
)
def test_nothing_runs_again(mod, run, jobs, notes, newest) -> None:
    fetch, post, posts = _api(run, jobs, notes, newest)
    assert mod.run_again(fetch, post, "o/r", run["id"]).kind == "none"
    assert posts == []


def test_annotations_only_of_jobs_that_ended_bad(mod) -> None:
    jobs = [_job(1, "success"), _job(2, "skipped"), _job(3, "failure")]
    read: list[str] = []

    def fetch(path: str) -> Any:
        read.append(path)
        return []

    assert mod.read_annotations(fetch, "o/r", jobs) == {3: []}
    assert read == ["/repos/o/r/check-runs/3/annotations?per_page=100"]


def test_newest_run_query_names_branch_and_event(mod) -> None:
    read: list[str] = []

    def fetch(path: str) -> Any:
        read.append(path)
        return {"workflow_runs": []}

    run = _run() | {"head_branch": "feat/a b"}
    assert mod.newest_run_id(fetch, "o/r", run) is None
    assert read == [
        "/repos/o/r/actions/workflows/7/runs?branch=feat%2Fa+b&event=pull_request&per_page=1"
    ]


def test_workflow_attempt_limit_is_the_script_limit(mod) -> None:
    """The workflow skips the job at the same attempt as the script: one number, two places."""
    text = WORKFLOW.read_text(encoding="utf-8")
    limit = re.search(r"run_attempt < (\d+)", text)
    assert limit, "rerun-unacquired.yml: expected 'run_attempt < N' in the job condition"
    assert int(limit.group(1)) == mod.MAX_ATTEMPT


def test_workflow_watches_existing_workflows_but_not_release() -> None:
    text = WORKFLOW.read_text(encoding="utf-8")
    block = text.split("workflows:", 1)[1].split("types:", 1)[0]
    watched = re.findall(r'-\s+"([^"]+)"', block)
    assert watched, "rerun-unacquired.yml: no watched workflow"
    names = set()
    for path in (REPO / ".github" / "workflows").glob("*.yml"):
        found = re.search(r"^name:\s*(.+)$", path.read_text(encoding="utf-8"), re.MULTILINE)
        if found:
            names.add(found.group(1).strip().strip('"'))
    missing = [name for name in watched if name not in names]
    assert not missing, f"rerun-unacquired.yml watches workflows that do not exist: {missing}"
    assert "Release" not in watched, "A person decides when a release runs again."
