"""``scripts/prompt_variant.py``: the program with another text of one prompt rule."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import prompt_variant as variant


def test_only_the_rule_changes() -> None:
    program = b"\x00before" + variant.OLD.encode() + b"after\xff"
    changed = variant.replaced(program)
    assert changed == b"\x00before" + variant.NEW.encode() + b"after\xff"
    assert len(changed) == len(program)


@pytest.mark.parametrize("times", [0, 2])
def test_a_program_without_exactly_one_rule_is_refused(times: int) -> None:
    with pytest.raises(ValueError, match="times in the program"):
        variant.replaced(variant.OLD.encode() * times)
