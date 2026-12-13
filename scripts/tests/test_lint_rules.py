"""The Ruff rules that keep known traps out of the code (``[tool.ruff.lint]``).

Each case is a small piece of code that the rules must refuse at a given path, or let through.
When a case fails, the rule in ``pyproject.toml`` has changed: change the case only if the
rule changed on purpose.
"""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]

pytestmark = pytest.mark.skipif(
    not (REPO / ".github" / "workflows" / "ci.yml").is_file(),
    reason="needs the monorepo checkout",
)


def _codes(path: str, source: str) -> set[str]:
    """The codes that ``ruff check`` of this repository gives ``source`` as the file ``path``."""
    ruff = pytest.importorskip("ruff.__main__", reason="install the [dev] extra").find_ruff_bin()
    result = subprocess.run(
        [ruff, "check", "--output-format", "concise", "--stdin-filename", path, "-"],
        cwd=REPO,
        input=source,
        capture_output=True,
        text=True,
        check=False,
    )
    codes = set()
    for line in result.stdout.splitlines():
        if line.startswith(path + ":"):
            codes.add(line.split(": ", 1)[1].split(" ", 1)[0].removeprefix("[*]").strip())
    return codes


LIBRARY = "pi_agent_core/lint_case.py"


@pytest.mark.parametrize(
    ("source", "code"),
    [
        ('import os\n\nos.system("ls")\n', "TID251"),
        ('import os\n\nos.popen("ls")\n', "TID251"),
        ('import subprocess\n\nsubprocess.getoutput("ls")\n', "TID251"),
        ('import subprocess\n\nsubprocess.getstatusoutput("ls")\n', "TID251"),
        ("from datetime import datetime\n\ndatetime.utcnow()\n", "TID251"),
        ("from datetime import datetime\n\ndatetime.now()\n", "DTZ005"),
        ('print("hello")\n', "T201"),
        ("x = 1  # noqa\n", "PGH004"),
        ("x: int = 1  # type: ignore\n", "PGH003"),
    ],
)
def test_the_rules_refuse_the_trap_in_library_code(source, code):
    assert code in _codes(LIBRARY, source), f"ruff no longer gives {code} for {source!r}"


@pytest.mark.parametrize(
    "path",
    [
        "scripts/lint_case.py",
        "examples/lint_case.py",
        "pi_agent_core/tests/test_lint_case.py",
        "packages/pi-agent-cli/pi_agent_cli/__main__.py",
    ],
)
def test_programs_for_a_terminal_may_print(path):
    assert "T201" not in _codes(path, 'print("hello")\n')


def test_the_rules_let_good_code_through():
    source = (
        "import subprocess\n"
        "from datetime import UTC, datetime\n\n"
        'subprocess.run(["ls"], check=True)\n'
        "datetime.now(UTC)\n"
        "x = 1  # noqa: F841\n"
    )
    assert _codes(LIBRARY, source) <= {"RUF100"}
