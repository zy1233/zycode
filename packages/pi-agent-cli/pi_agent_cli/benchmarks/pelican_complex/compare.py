"""Compare a scored picture with the hidden references.

Only the scoring step calls this module. The references are scored with the same rubric as the
picture, so the rubric is held against pictures that a person made well. The report of this
module has numbers and check names only: it holds no text of a reference, and no name of a file.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
from statistics import fmean
from typing import Any

from pi_agent_cli.benchmarks.pelican_complex.references import Reference
from pi_agent_cli.benchmarks.pelican_complex.rubric import ScoreReport, score_svg
from pi_agent_cli.benchmarks.pelican_complex.svg import read_svg

# A reference that the rubric scores below this percent disagrees with the rubric. The report
# says so, with the checks that it lost: either the rubric or the reference is wrong.
CALIBRATION_FLOOR = 90.0

SIZE_METRICS = ("shapes", "texts", "colors", "characters")


@dataclass(frozen=True)
class Profile:
    """How big and how rich one picture is."""

    shapes: int = 0
    texts: int = 0
    colors: int = 0
    characters: int = 0

    @classmethod
    def of(cls, svg: str | None) -> Profile:
        doc = read_svg(svg) if svg else None
        if doc is None:
            return cls(characters=len(svg or ""))
        return cls(len(doc.shapes), len(doc.runs), len(doc.palette), len(svg or ""))

    def to_dict(self) -> dict[str, int]:
        return {name: getattr(self, name) for name in SIZE_METRICS}


@dataclass(frozen=True)
class ReferenceResult:
    name: str
    fingerprint: str
    report: ScoreReport
    profile: Profile

    @property
    def lost(self) -> list[str]:
        return [result.id for result in self.report.results if result.credit < 0.999]


@dataclass(frozen=True)
class Comparison:
    candidate: ScoreReport
    profile: Profile
    references: tuple[ReferenceResult, ...]
    problems: tuple[str, ...] = ()

    @property
    def reference_percent(self) -> float | None:
        """The mean score of the references (``None``: there are none)."""
        if not self.references:
            return None
        return fmean(item.report.percent for item in self.references)

    @property
    def relative(self) -> float | None:
        """The score of the picture as a part of the score of the references."""
        base = self.reference_percent
        return self.candidate.percent / base if base else None

    def size_ratios(self) -> dict[str, float | None]:
        """For each size measure: the picture over the mean of the references."""
        ratios: dict[str, float | None] = {}
        for metric in SIZE_METRICS:
            values = [getattr(item.profile, metric) for item in self.references]
            base = fmean(values) if values else 0.0
            ratios[metric] = getattr(self.profile, metric) / base if base else None
        return ratios

    def behind(self) -> list[tuple[str, float]]:
        """The checks in which the picture has less than the best reference.

        Each item is a check id and the points that the picture lacks, the largest first.
        """
        lacking: list[tuple[str, float]] = []
        for result in self.candidate.results:
            best = max(
                (item.report.credit(result.id) for item in self.references), default=result.credit
            )
            if result.credit < best - 0.001:
                lacking.append((result.id, round(result.points * (best - result.credit), 3)))
        return sorted(lacking, key=lambda item: -item[1])

    def calibration(self) -> list[str]:
        """Sentences about each reference that the rubric scores below ``CALIBRATION_FLOOR``."""
        notes = [
            f"{item.name} scores {item.report.percent:.1f}: the rubric and the reference "
            f"disagree on {', '.join(item.lost)}."
            for item in self.references
            if item.report.percent < CALIBRATION_FLOOR
        ]
        notes.extend(f"A reference was not used: {problem}." for problem in self.problems)
        return notes

    def to_dict(self) -> dict[str, Any]:
        return {
            "candidate_percent": round(self.candidate.percent, 2),
            "reference_percent": _round(self.reference_percent),
            "relative": _round(self.relative, 3),
            "size_ratios": {name: _round(ratio, 3) for name, ratio in self.size_ratios().items()},
            "behind": [{"id": name, "points": points} for name, points in self.behind()],
            "calibration": self.calibration(),
            "references": [
                {
                    "name": item.name,
                    "fingerprint": item.fingerprint,
                    "percent": round(item.report.percent, 2),
                    "groups": {
                        group: {"points": round(got, 3), "max_points": top}
                        for group, (got, top) in item.report.group_totals().items()
                    },
                    "profile": item.profile.to_dict(),
                    "lost": item.lost,
                }
                for item in self.references
            ],
        }

    def format(self) -> str:
        lines = ["Comparison with the hidden references:"]
        for item in self.references:
            size = item.profile
            lines.append(
                f"  {item.name:<12} {item.report.percent:5.1f}   {size.shapes} shapes, "
                f"{size.texts} texts, {size.colors} colors, {size.characters // 1000} k characters"
            )
        reference = self.reference_percent
        if reference is not None and self.relative is not None:
            lines.append(
                f"  candidate    {self.candidate.percent:5.1f}   "
                f"{self.relative:.2f} of the mean of the references ({reference:.1f})"
            )
        ratios = ", ".join(
            f"{name} {ratio:.2f}x" for name, ratio in self.size_ratios().items() if ratio
        )
        if ratios:
            lines.append(f"  size against the references: {ratios}")
        behind = self.behind()
        if behind:
            shown = ", ".join(f"{name} (-{points:g})" for name, points in behind[:8])
            more = f" and {len(behind) - 8} more" if len(behind) > 8 else ""
            lines.append(f"  behind the references in: {shown}{more}")
        lines.extend(f"  note: {note}" for note in self.calibration())
        return "\n".join(lines)


def _round(value: float | None, digits: int = 2) -> float | None:
    return None if value is None else round(value, digits)


def compare(
    svg: str | None,
    candidate: ScoreReport,
    references: Sequence[Reference],
    problems: Sequence[str] = (),
) -> Comparison:
    """Score the references with the rubric and set them beside the picture."""
    scored = tuple(
        ReferenceResult(item.name, item.fingerprint, score_svg(item.svg), Profile.of(item.svg))
        for item in references
    )
    return Comparison(candidate, Profile.of(svg), scored, tuple(problems))
