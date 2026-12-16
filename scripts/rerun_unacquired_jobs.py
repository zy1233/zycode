"""Run a job again when no GitHub-hosted runner took it.

GitHub has too few macOS arm64 runners. A job that waits too long for one ends after about
15 minutes with no step and this annotation:

    The job was not acquired by Runner of type hosted even after multiple attempts

The code did not fail. The workflow ``rerun-unacquired.yml`` calls this script when a watched
workflow run ends with ``failure`` or ``cancelled``. The script runs the job again only when all
of these are true:

* a failed or cancelled job of the latest attempt has the annotation above;
* the run is the newest run of its workflow for the same branch and event (a run again of an
  older run of a pull request would cancel the newer run in the same concurrency group);
* the run is at attempt ``MAX_ATTEMPT - 1`` or lower, so a runner shortage that lasts does not
  start runs without end.

When that job is the only failed or cancelled job of the attempt:
``POST .../actions/jobs/{job_id}/rerun`` (the job and the jobs that need it). Otherwise
``POST .../actions/runs/{run_id}/rerun-failed-jobs``: with ``fail-fast``, the other jobs of the
matrix were cancelled, and they must run again too.

Usage (in a job with ``actions: write`` and ``checks: read``)::

    python3 scripts/rerun_unacquired_jobs.py --run-id "$RUN_ID"

An error of the API gives a warning and exit code 0: a person can still run the job again.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.parse
import urllib.request
from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass, field
from typing import Any

API = "https://api.github.com"
MARKER = "was not acquired by Runner"
# Attempt 1 is the first run. The script starts attempts 2 and 3, then stops.
MAX_ATTEMPT = 3
ENDED_BAD = frozenset({"failure", "cancelled"})

Fetch = Callable[[str], Any]
Post = Callable[[str], None]


@dataclass
class Plan:
    """What to do with a run. ``kind``: ``none``, ``job`` or ``failed-jobs``."""

    kind: str
    reason: str
    job_ids: list[int] = field(default_factory=list)


def unacquired_jobs(
    jobs: Iterable[Mapping[str, Any]], annotations: Mapping[int, Iterable[str]]
) -> list[Mapping[str, Any]]:
    """The failed or cancelled jobs with the annotation of a job that no runner took."""
    found = []
    for job in jobs:
        if job.get("conclusion") not in ENDED_BAD:
            continue
        if any(MARKER in message for message in annotations.get(int(job["id"]), ())):
            found.append(job)
    return found


def decide(
    run: Mapping[str, Any],
    jobs: Iterable[Mapping[str, Any]],
    annotations: Mapping[int, Iterable[str]],
    newest_run_id: int | None,
) -> Plan:
    if run.get("conclusion") not in ENDED_BAD:
        return Plan("none", f"the run ended with {run.get('conclusion')!r}")
    attempt = int(run.get("run_attempt") or 1)
    if attempt >= MAX_ATTEMPT:
        return Plan("none", f"the run is at attempt {attempt} (the limit is {MAX_ATTEMPT})")
    if newest_run_id is not None and newest_run_id != int(run["id"]):
        return Plan("none", f"run {newest_run_id} is newer on the same branch")
    jobs = list(jobs)
    found = unacquired_jobs(jobs, annotations)
    if not found:
        return Plan("none", "no job has the annotation of a job that no runner took")
    names = ", ".join(str(job.get("name")) for job in found)
    ids = [int(job["id"]) for job in found]
    ended_bad = [job for job in jobs if job.get("conclusion") in ENDED_BAD]
    if len(ended_bad) == 1:
        return Plan("job", f"no runner took the job {names}", ids)
    return Plan("failed-jobs", f"no runner took {names}; {len(ended_bad)} jobs ended bad", ids)


def newest_run_id(fetch: Fetch, repo: str, run: Mapping[str, Any]) -> int | None:
    query = urllib.parse.urlencode(
        {"branch": run.get("head_branch") or "", "event": run.get("event") or "", "per_page": 1}
    )
    data = fetch(f"/repos/{repo}/actions/workflows/{run['workflow_id']}/runs?{query}")
    runs = data.get("workflow_runs", [])
    return int(runs[0]["id"]) if runs else None


def read_jobs(fetch: Fetch, repo: str, run_id: int) -> list[dict[str, Any]]:
    data = fetch(f"/repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100")
    return list(data.get("jobs", []))


def read_annotations(
    fetch: Fetch, repo: str, jobs: Iterable[Mapping[str, Any]]
) -> dict[int, list[str]]:
    """The annotation messages of the failed or cancelled jobs (a job is a check run)."""
    found: dict[int, list[str]] = {}
    for job in jobs:
        if job.get("conclusion") not in ENDED_BAD:
            continue
        data = fetch(f"/repos/{repo}/check-runs/{int(job['id'])}/annotations?per_page=100")
        found[int(job["id"])] = [str(item.get("message", "")) for item in data or []]
    return found


def run_again(fetch: Fetch, post: Post, repo: str, run_id: int) -> Plan:
    run = fetch(f"/repos/{repo}/actions/runs/{run_id}")
    jobs = read_jobs(fetch, repo, run_id)
    plan = decide(run, jobs, read_annotations(fetch, repo, jobs), newest_run_id(fetch, repo, run))
    if plan.kind == "job":
        post(f"/repos/{repo}/actions/jobs/{plan.job_ids[0]}/rerun")
    elif plan.kind == "failed-jobs":
        post(f"/repos/{repo}/actions/runs/{run_id}/rerun-failed-jobs")
    return plan


def _request(token: str, path: str, method: str) -> Any:
    request = urllib.request.Request(
        API + path,
        method=method,
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {token}",
            "User-Agent": "zycode-ci",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        body = response.read()
    return json.loads(body) if body else None


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--run-id", type=int, required=True, help="id of the workflow run")
    parser.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    args = parser.parse_args(argv)
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN", "")
    if not args.repo or not token:
        print("::warning::no repository or token; nothing runs again.")
        return 0
    try:
        plan = run_again(
            lambda path: _request(token, path, "GET"),
            lambda path: _request(token, path, "POST"),
            args.repo,
            args.run_id,
        )
    except (OSError, KeyError, ValueError) as error:
        print(f"::warning::run {args.run_id}: the API failed ({error}); nothing runs again.")
        return 0
    if plan.kind == "none":
        print(f"run {args.run_id}: nothing runs again: {plan.reason}.")
    else:
        print(f"::notice::run {args.run_id}: {plan.reason}; it runs again ({plan.kind}).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
