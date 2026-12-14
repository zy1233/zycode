"""Find a successful CI run that tested the same files as the commit of a release.

The Release workflow runs for a tag. The pull request of the release and the push of its merge to
``main`` ran the tests on the same files already: a squash merge of a branch that is up to date
with ``main`` makes a commit with the same git tree as the head of the branch. So the Release
workflow looks for a successful run of a workflow (``ci.yml``, ``desktop-app.yml``) whose commit
has the git tree of the tag, and skips the tests that this run did.

A run counts when it is a ``push`` or a ``pull_request`` run that succeeded. The tree is the whole
content of the repository, the workflow files included, so a run on the same tree ran the same
tests on the same code.

Usage (in a job with ``actions: read`` and ``contents: read``)::

    python3 scripts/release_tested_tree.py --tree "$(git rev-parse 'HEAD^{tree}')" \\
        --workflow ci.yml --workflow desktop-app.yml

It writes one line per workflow, ``<output name>=true|false``, to ``$GITHUB_OUTPUT`` (or to
stdout without it). The output name is the file name without ``.yml``, with ``-`` as ``_``.
An error of the API gives ``false``: then the Release workflow runs the tests itself.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.request
from collections.abc import Callable, Iterable
from typing import Any

API = "https://api.github.com"
COUNTED_EVENTS = frozenset({"push", "pull_request"})
# The newest successful runs of each workflow that are read. The release pull request and its
# merge are among the newest runs when the tag is pushed.
RUNS_TO_READ = 40

Fetch = Callable[[str], Any]


def output_name(workflow: str) -> str:
    stem = workflow.removesuffix(".yml").removesuffix(".yaml")
    return stem.replace("-", "_")


def tested_run(fetch: Fetch, repo: str, workflow: str, tree: str) -> dict[str, Any] | None:
    """The newest successful push or pull request run of ``workflow`` on the git tree ``tree``."""
    data = fetch(
        f"/repos/{repo}/actions/workflows/{workflow}/runs?status=success&per_page={RUNS_TO_READ}"
    )
    trees: dict[str, str] = {}
    for run in data.get("workflow_runs", []):
        if run.get("event") not in COUNTED_EVENTS or run.get("conclusion") != "success":
            continue
        sha = run.get("head_sha", "")
        if not sha:
            continue
        if sha not in trees:
            trees[sha] = fetch(f"/repos/{repo}/git/commits/{sha}")["tree"]["sha"]
        if trees[sha] == tree:
            return dict(run)
    return None


def find(fetch: Fetch, repo: str, workflows: Iterable[str], tree: str) -> dict[str, bool]:
    found: dict[str, bool] = {}
    for workflow in workflows:
        try:
            run = tested_run(fetch, repo, workflow, tree)
        except (OSError, KeyError, ValueError) as error:
            print(f"::warning::{workflow}: could not read the runs ({error}); the tests run.")
            run = None
        if run:
            print(f"{workflow}: run {run.get('html_url')} ({run.get('event')}) tested this tree.")
        else:
            print(f"{workflow}: no successful run on this tree; the tests run.")
        found[output_name(workflow)] = run is not None
    return found


def github_fetch(token: str) -> Fetch:
    def fetch(path: str) -> Any:
        request = urllib.request.Request(
            API + path,
            headers={
                "Accept": "application/vnd.github+json",
                "Authorization": f"Bearer {token}",
                "User-Agent": "zycode-release",
                "X-GitHub-Api-Version": "2022-11-28",
            },
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response)

    return fetch


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--tree", required=True, help="git tree of the release commit")
    parser.add_argument("--workflow", action="append", required=True, help="workflow file name")
    parser.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    args = parser.parse_args(argv)
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN", "")
    if not args.repo or not token:
        print("::warning::no repository or token; the tests run.")
        found = {output_name(w): False for w in args.workflow}
    else:
        found = find(github_fetch(token), args.repo, args.workflow, args.tree)
    lines = "".join(f"{name}={'true' if ok else 'false'}\n" for name, ok in found.items())
    out = os.environ.get("GITHUB_OUTPUT")
    if out:
        with open(out, "a", encoding="utf-8") as handle:
            handle.write(lines)
    else:
        sys.stdout.write(lines)
    return 0


if __name__ == "__main__":
    sys.exit(main())
