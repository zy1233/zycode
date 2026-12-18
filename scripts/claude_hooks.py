"""Claude Code hooks of this repository (``.claude/settings.json``). Standard library only.

An agent stops when its code looks right. These hooks give it a check before it stops, and
they keep it from making a contract test agree with its code:

``guard-contracts`` (``PreToolUse`` on the editing tools)
    An edit of a contract test asks the user first. A contract test says what the code must
    do for every port (the conformance suite, the Auto mode corpus, the repository rules), so
    an agent that changes one to get a green run hides the bug instead of fixing it.
    AGENTS.md: "Change a contract only on purpose, with its test, and say why."

``stop-check`` (``Stop``)
    Before the agent ends its turn: Ruff on the Python files that the working tree changes,
    then pytest on the changed test files. On a failure the agent continues with the output.
    It runs once per stop: when the agent continues because of this hook and stops again, the
    hook lets it stop (Claude Code sets ``stop_hook_active``), so a failure that the agent
    cannot fix ends with a report and not with a loop. The full suite runs in CI.

Limits: the guard sees only the editing tools of Claude Code. A shell command (``sed -i``,
``git checkout``) goes past it, so CI and review still decide. ``stop-check`` does nothing
without the ``.venv`` of AGENTS.md, and it does not run the tests of a changed source file.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path, PurePosixPath

REPO = Path(__file__).resolve().parents[1]

# Paths relative to the repository, in POSIX form. A path that ends in "/" is a folder.
CONTRACT_PATHS = (
    "tests/conformance/",
    "packages/pi-agent-cli/tests/data/auto_corpus/",
    "scripts/tests/test_repo_policy.py",
)

EDIT_TOOLS = ("Edit", "Write", "MultiEdit", "NotebookEdit")

# The tail of a failure that goes back to the agent: enough for the assertion and its values.
MAX_REPORT_LINES = 80
TEST_TIMEOUT_SECONDS = 240


def _relative(path_text: str, root: Path) -> str | None:
    """*path_text* relative to *root* in POSIX form, or None when it is outside."""
    path = Path(path_text)
    if not path.is_absolute():
        path = root / path
    try:
        return PurePosixPath(path.resolve().relative_to(root.resolve())).as_posix()
    except ValueError:
        return None


def contract_reason(rel_path: str) -> str | None:
    """Why an edit of *rel_path* needs the user, or None when it does not."""
    for contract in CONTRACT_PATHS:
        if rel_path == contract or (contract.endswith("/") and rel_path.startswith(contract)):
            return (
                f"{rel_path} is a contract test ({contract}). Change it only on purpose, with "
                "the user's agreement, and say why. If a contract test fails, first find out "
                "whether the code or the test is wrong; do not change the test to get a pass."
            )
    return None


def guard_contracts(event: dict, root: Path) -> dict | None:
    """The ``PreToolUse`` answer for *event*: ask about a contract test, else no decision."""
    if event.get("tool_name") not in EDIT_TOOLS:
        return None
    tool_input = event.get("tool_input") or {}
    path_text = tool_input.get("file_path") or tool_input.get("notebook_path")
    if not isinstance(path_text, str):
        return None
    rel_path = _relative(path_text, root)
    reason = contract_reason(rel_path) if rel_path else None
    if reason is None:
        return None
    return {
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "ask",
            "permissionDecisionReason": reason,
        }
    }


def _venv_python(root: Path) -> Path | None:
    for candidate in (root / ".venv" / "bin" / "python", root / ".venv" / "Scripts" / "python.exe"):
        if candidate.is_file():
            return candidate
    return None


def changed_python_files(root: Path) -> list[str]:
    """The Python files that the working tree adds or changes (tracked or new), not deleted."""
    listed = subprocess.run(
        ["git", "status", "--porcelain", "-z", "--untracked-files=all"],
        cwd=root,
        capture_output=True,
        check=True,
    ).stdout.decode("utf-8")
    files: list[str] = []
    entries = iter(listed.split("\0"))
    for entry in entries:
        if not entry:
            continue
        status, name = entry[:2], entry[3:]
        if "R" in status or "C" in status:
            next(entries, None)  # the old name of a rename or copy
        if name.endswith(".py") and (root / name).is_file():
            files.append(name)
    return sorted(files)


def is_test_file(rel_path: str) -> bool:
    name = PurePosixPath(rel_path).name
    return name.startswith("test_") and "/tests/" in f"/{rel_path}"


def _tail(text: str) -> str:
    lines = text.strip().splitlines()
    if len(lines) > MAX_REPORT_LINES:
        lines = [f"... ({len(lines) - MAX_REPORT_LINES} lines above)", *lines[-MAX_REPORT_LINES:]]
    return "\n".join(lines)


def stop_check(event: dict, root: Path) -> dict | None:
    """The ``Stop`` answer: block with the failure output, else no decision."""
    if event.get("stop_hook_active"):
        return None
    python = _venv_python(root)
    if python is None:
        return None
    try:
        files = changed_python_files(root)
    except (OSError, subprocess.CalledProcessError):
        return None
    if not files:
        return None

    steps: list[tuple[str, list[str], int | None]] = [
        ("ruff check", [str(python), "-m", "ruff", "check", "--quiet", *files], None),
        ("ruff format --check", [str(python), "-m", "ruff", "format", "--check", *files], None),
    ]
    tests = [f for f in files if is_test_file(f)]
    if tests:
        pytest_command = [str(python), "-m", "pytest", "-q", "-x", "-p", "no:cacheprovider"]
        steps.append(("pytest", [*pytest_command, *tests], TEST_TIMEOUT_SECONDS))

    for label, command, timeout in steps:
        try:
            done = subprocess.run(
                command, cwd=root, capture_output=True, text=True, timeout=timeout, check=False
            )
        except subprocess.TimeoutExpired:
            return {
                "decision": "block",
                "reason": f"`{label}` on the changed files took more than {timeout} s. "
                "Find the slow or hanging test before you end the turn.",
            }
        except OSError:
            return None
        if done.returncode != 0:
            shown = "python " + " ".join(command[1:])
            return {
                "decision": "block",
                "reason": (
                    f"The check `{label}` failed on the files that this turn changed "
                    f"(command: {shown}). Fix the cause, or say in your answer why it fails. "
                    "Do not weaken a test to make it pass.\n\n" + _tail(done.stdout + done.stderr)
                ),
            }
    return None


HOOKS = {"guard-contracts": guard_contracts, "stop-check": stop_check}


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] not in HOOKS:
        print(f"usage: {argv[0]} {{{','.join(HOOKS)}}}", file=sys.stderr)
        return 2
    try:
        event = json.load(sys.stdin)
    except ValueError:
        return 0  # no decision: the normal permission flow goes on
    root = Path(os.environ.get("CLAUDE_PROJECT_DIR") or event.get("cwd") or REPO).resolve()
    answer = HOOKS[argv[1]](event, root)
    if answer is not None:
        print(json.dumps(answer))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
