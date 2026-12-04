"""Fail when a new branch has a name this repository does not use.

CI runs it on the head branch of a pull request: ``python scripts/check_branch_name.py <name>``.
Old ``codex/*`` branches and the names in old records stay as they are; only a new pull request
is checked. Use a prefix that says what the branch does (``feat/``, ``fix/``, ``docs/``,
``test/``, ``ci/``, ``chore/``, ``refactor/``), the same type as the commit message.
"""

from __future__ import annotations

import sys

FORBIDDEN_PREFIXES = ("codex/",)


def problem(name: str) -> str | None:
    """The reason the name is refused, or None when it is fine."""
    lowered = name.lower()
    for prefix in FORBIDDEN_PREFIXES:
        if lowered.startswith(prefix):
            return f"branch {name!r}: do not use the prefix {prefix!r}; use feat/, fix/, docs/, ..."
    return None


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: check_branch_name.py <branch>", file=sys.stderr)
        return 2
    reason = problem(argv[1])
    if reason:
        print(f"error: {reason}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
