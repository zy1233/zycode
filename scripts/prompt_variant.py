#!/usr/bin/env python3
"""Make a pi-rust with another text of one prompt rule, for a comparison with ``harness_trial.py``.

    python3 scripts/prompt_variant.py pi-rust-1.11.0 pi-rust-new

The text of the rule is replaced inside the released program. Both texts have the same number of
bytes, so nothing else in the file changes, and both programs start on every system that the
release starts on. This is for a test only: a text that wins goes into the source.
"""

from __future__ import annotations

import sys
from pathlib import Path

# ``PARALLEL_TOOL_CALLS_GUIDELINE`` of crates/zycode-acp/src/system_prompt.rs, as in 1.11.0.
OLD = (
    "You can call more than one tool in a response. When tool calls do not depend on each other "
    "(for example, reading several files, or searches and commands that do not need each other's "
    "results), make all of them in the same response instead of one per turn"
)
NEW = (
    "Do as much as you can in one response. Put commands that need no look between them into one "
    "`bash` call, and print a short title before each output. When tool calls do not depend on "
    "each other (several files or searches), make all of them in one response"
)


def replaced(program: bytes) -> bytes:
    old, new = OLD.encode(), NEW.encode()
    if len(old) != len(new):
        raise ValueError(f"the texts have {len(old)} and {len(new)} bytes")
    if program.count(old) != 1:
        raise ValueError(f"the old text is {program.count(old)} times in the program, not once")
    return program.replace(old, new)


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print(__doc__)
        return 2
    source, target = map(Path, argv)
    try:
        target.write_bytes(replaced(source.read_bytes()))
    except (OSError, ValueError) as error:
        print(f"prompt_variant: {error}", file=sys.stderr)
        return 1
    target.chmod(0o755)
    print(f"{target}: the new text is in place")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
