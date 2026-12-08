"""The comparison of a picture with the hidden references (no model, no network).

The references are made-up pictures here (``_pelican_complex_golden.py``): the real ones are not
in the repository.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from _pelican_complex_golden import PART_NAMES, golden_svg

from pi_agent_cli.benchmarks.pelican_complex.compare import (
    CALIBRATION_FLOOR,
    SIZE_METRICS,
    Profile,
    compare,
)
from pi_agent_cli.benchmarks.pelican_complex.references import Reference
from pi_agent_cli.benchmarks.pelican_complex.rubric import score_svg


def reference(number: int, variant: int, *, without=()) -> Reference:
    return Reference(
        f"reference-{number}",
        Path(f"C:/private/pics/ref-{number}.svg"),
        golden_svg(without, variant=variant),
    )


def compared(candidate_without=(), references=None, problems=()):
    svg = golden_svg(candidate_without, variant=0)
    refs = references if references is not None else [reference(1, 1), reference(2, 2)]
    return compare(svg, score_svg(svg), refs, problems)


# --- the size of a picture -----------------------------------------------------------------


def test_the_profile_of_a_picture() -> None:
    profile = Profile.of(golden_svg())
    assert profile.shapes >= 500
    assert profile.texts >= 80
    assert profile.colors >= 60
    assert profile.characters == len(golden_svg())
    assert set(profile.to_dict()) == set(SIZE_METRICS)


def test_the_profile_of_no_picture() -> None:
    assert Profile.of(None) == Profile()
    assert Profile.of("not a picture") == Profile(characters=len("not a picture"))


# --- a good picture ------------------------------------------------------------------------


def test_a_picture_as_good_as_its_references() -> None:
    result = compared()
    assert result.reference_percent == pytest.approx(100)
    assert result.relative == pytest.approx(1)
    assert result.behind() == []
    assert result.calibration() == []
    for metric, ratio in result.size_ratios().items():
        assert ratio is not None
        assert ratio == pytest.approx(1, abs=0.05), metric


# --- a weak picture ------------------------------------------------------------------------


def test_a_weak_picture_is_behind_in_the_checks_it_lacks() -> None:
    result = compared(["puzzle.cards", "puzzle.ball", "candy.table"])
    assert result.relative is not None
    assert result.relative < 1
    # Equal points keep the order of the checks (the candy puzzle comes first).
    assert result.behind() == [("candy.table", 3.0), ("puzzle.cards", 3.0), ("puzzle.ball", 2.0)]


def test_the_checks_behind_are_the_largest_first() -> None:
    result = compared(["puzzle.ball", "puzzle.cards"])
    assert [name for name, _ in result.behind()] == ["puzzle.cards", "puzzle.ball"]


def test_behind_is_in_comparison_with_the_best_reference_for_each_check() -> None:
    weak = reference(1, 1, without=["puzzle.cards"])
    strong = reference(2, 2)
    result = compared(["puzzle.cards"], [weak, strong])
    assert result.behind() == [("puzzle.cards", 3.0)]  # the strong reference has it
    result = compared(["puzzle.cards"], [weak])
    assert result.behind() == []  # no reference has it


def test_a_smaller_picture_has_size_ratios_below_one() -> None:
    svg = golden_svg(variant=0, shapes=100)
    result = compare(svg, score_svg(svg), [reference(1, 1)])
    ratios = result.size_ratios()
    assert ratios["shapes"] is not None
    assert 0.15 < ratios["shapes"] < 0.3


# --- the references disagree with the rubric -----------------------------------------------


def test_a_reference_that_scores_low_is_named_in_the_notes() -> None:
    lost = ["puzzle.cards", "puzzle.stamps", "puzzle.stroop", "puzzle.river"]
    weak = reference(1, 1, without=lost)
    result = compared([], [weak, reference(2, 2)])
    [note] = result.calibration()
    assert weak.name in note
    assert f"{score_svg(weak.svg).percent:.1f}" in note
    for check in lost:
        assert check in note
    assert score_svg(weak.svg).percent < CALIBRATION_FLOOR


def test_a_reference_that_was_not_used_is_in_the_notes() -> None:
    result = compared([], [reference(1, 1)], problems=("entry 2: no SVG document",))
    assert result.calibration() == ["A reference was not used: entry 2: no SVG document."]


# --- no reference --------------------------------------------------------------------------


def test_no_reference_means_no_ratio() -> None:
    result = compared([], [])
    assert result.reference_percent is None
    assert result.relative is None
    assert all(ratio is None for ratio in result.size_ratios().values())
    assert result.behind() == []
    assert "Comparison with the hidden references" in result.format()
    assert result.to_dict()["reference_percent"] is None


# --- what the report says ------------------------------------------------------------------


def test_the_report_has_numbers_and_names_of_checks_and_nothing_of_a_reference() -> None:
    refs = [reference(1, 1), reference(2, 2)]
    result = compared(["puzzle.ball"], refs)
    data = result.to_dict()
    text = json.dumps(data, ensure_ascii=False)
    assert json.loads(text) == data
    assert data["candidate_percent"] == round(result.candidate.percent, 2)
    assert data["behind"] == [{"id": "puzzle.ball", "points": 2.0}]
    assert [item["name"] for item in data["references"]] == ["reference-1", "reference-2"]
    for item in data["references"]:
        assert set(item) == {"name", "fingerprint", "percent", "groups", "profile", "lost"}
        assert item["lost"] == []
    # No path, no file name, no part of the SVG of a reference.
    for item in refs:
        assert str(item.path) not in text
        assert item.path.name not in text
        assert item.svg[:200] not in text
        assert item.svg[300:360] not in text
    assert "QIN-29" not in text
    assert "密码" not in text
    shown = result.format()
    assert "ref-1" not in shown
    assert "private" not in shown


def test_the_text_of_the_comparison() -> None:
    result = compared(PART_NAMES[:12])
    text = result.format()
    assert text.startswith("Comparison with the hidden references:")
    assert "reference-1" in text
    assert "reference-2" in text
    assert "candidate" in text
    assert "size against the references:" in text
    assert "behind the references in:" in text
    behind = result.behind()
    assert len(behind) > 8  # the first twelve parts, and the checks that need them
    assert f"and {len(behind) - 8} more" in text  # eight are named


def test_the_text_has_a_note_for_a_reference_that_scores_low() -> None:
    weak = reference(1, 1, without=PART_NAMES[:12])
    result = compared([], [weak])
    assert "note: reference-1 scores" in result.format()


def test_fingerprints_tell_the_files_apart_and_show_nothing() -> None:
    first, second = reference(1, 1), reference(2, 2)
    result = compared([], [first, second])
    prints = [item.fingerprint for item in result.references]
    assert prints == [first.fingerprint, second.fingerprint]
    assert prints[0] != prints[1]
    assert len(prints[0]) == 12
