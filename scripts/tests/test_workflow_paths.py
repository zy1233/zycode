"""A workflow with a path filter runs when a shared test file changes that its tests read.

The files of ``tests/conformance/`` are read by the tests of more than one language. A pull request
that changes only such a file must run the tests of each reader: if the filter of the workflow does
not have the file, that engine can break and the pull request stays green.
"""

from __future__ import annotations

import re
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
WORKFLOWS = REPO / ".github" / "workflows"
CONFORMANCE = REPO / "tests" / "conformance"

pytestmark = pytest.mark.skipif(
    not (WORKFLOWS / "ci.yml").is_file(), reason="the repository files are not here"
)

# The workflow, and the sources whose tests it runs.
READERS = {
    "crates-ci.yml": ("crates", ("*/src/**/*.rs", "*/tests/**/*.rs")),
    "vscode-extension.yml": ("vscode", ("test/**/*.ts",)),
}


def _shared_files(folder: str, patterns: tuple[str, ...]) -> set[str]:
    """What the code (not a comment) names below ``tests/conformance/``: ``name/`` or a file."""
    found = set()
    for pattern in patterns:
        for source in (REPO / folder).glob(pattern):
            for line in source.read_text(encoding="utf-8").splitlines():
                if line.lstrip().startswith("//"):
                    continue
                # "../../tests/conformance/x/y.json", and path.join("tests", "conformance", "x")
                text = re.sub(r"""["'],\s*["']""", "/", line)
                found.update(re.findall(r"tests/conformance/([\w.-]+)", text))
    return found


def _path_filters(workflow: str) -> list[list[str]]:
    """The ``paths:`` list of each trigger."""
    text = (WORKFLOWS / workflow).read_text(encoding="utf-8")
    lists = re.findall(r"^ +paths:\n((?: +(?:- |#).*\n)+)", text, re.M)
    return [re.findall(r'^ +- "([^"]+)"', entries, re.M) for entries in lists]


@pytest.mark.parametrize("workflow", READERS)
def test_a_shared_test_file_runs_each_workflow_that_reads_it(workflow):
    names = _shared_files(*READERS[workflow])
    assert names, f"{workflow}: no reader of tests/conformance/ was found; correct this test"
    filters = _path_filters(workflow)
    assert filters, f"{workflow}: no path filter was found; correct this test"
    wanted = {
        f"tests/conformance/{name}/**"
        if (CONFORMANCE / name).is_dir()
        else f"tests/conformance/{name}"
        for name in names
    }
    for paths in filters:
        missing = sorted(wanted - set(paths))
        assert not missing, (
            f"Add {missing} to each `paths:` of .github/workflows/{workflow}: its tests read these "
            "files, and a change of them alone must run the workflow."
        )
