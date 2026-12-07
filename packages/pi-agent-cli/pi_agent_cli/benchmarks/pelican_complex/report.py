"""The report of one run: what it did, what it scored, and whether the score counts."""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from pi_agent_cli.benchmarks.pelican_complex.compare import Comparison
from pi_agent_cli.benchmarks.pelican_complex.references import Contact
from pi_agent_cli.benchmarks.pelican_complex.rubric import ScoreReport
from pi_agent_cli.benchmarks.pelican_complex.settings import Settings

# How a run ended. ``finished``: the model stopped by itself. ``length``: the answer is cut
# (the model reached the limit of its answer, or the picture has no closing tag). The score is
# then the score of what was written.
STATUS_FINISHED = "finished"
STATUS_LENGTH = "length"
STATUS_ERROR = "error"
STATUS_TIMEOUT = "timeout"
STATUS_ABORTED = "aborted"
FAILED_STATUSES = (STATUS_ERROR, STATUS_TIMEOUT, STATUS_ABORTED)

# The name of the "model" in the report of a saved answer (``--score``).
SAVED_ANSWER = "(saved answer)"


def _reported(usage: dict[str, float | int]) -> bool:
    """False when no token count came back. A stream that ends early has none (a live run did)."""
    return bool(usage.get("input_tokens") or usage.get("output_tokens"))


def _token_words(usage: dict[str, float | int]) -> str:
    if not _reported(usage):
        return "tokens not reported"
    return f"tokens in {usage['input_tokens']:,}, out {usage['output_tokens']:,}"


def _token_table(usage: dict[str, float | int]) -> str:
    if not _reported(usage):
        return "not reported by the provider"
    return f"{usage['input_tokens']:,} in, {usage['output_tokens']:,} out"


@dataclass(frozen=True)
class SvgFacts:
    source: str | None = None  # "reply", "earlier reply" or "file" (``None``: no SVG)
    characters: int = 0
    documents: int = 0
    truncated: bool = False
    strict_problem: str | None = None


@dataclass(frozen=True)
class RunReport:
    settings: Settings
    prompt_sha256: str
    status: str
    error: str | None
    model: str
    seconds: float
    first_token_seconds: float | None
    usage: dict[str, float | int]
    tool_calls: int
    tool_errors: int
    svg: str | None
    facts: SvgFacts
    score: ScoreReport
    comparison: Comparison | None
    contact: tuple[Contact, ...]
    copied: bool
    reply: str
    notes: tuple[str, ...] = ()

    @property
    def saved(self) -> bool:
        """True for the report of a saved answer: no model ran."""
        return self.model == SAVED_ANSWER

    @property
    def valid(self) -> bool:
        """False when the run met a hidden reference: its score does not count."""
        return not self.contact and not self.copied

    @property
    def problems(self) -> list[str]:
        found: list[str] = []
        if self.contact:
            kinds = ", ".join(sorted({item.kind for item in self.contact}))
            found.append(f"The run named a hidden item ({kinds}). The run is void.")
        if self.copied:
            found.append("The picture holds long pieces of a reference. The run is void.")
        if self.status in FAILED_STATUSES:
            found.append(f"The run did not finish ({self.status}): {self.error or 'no reason'}.")
        if self.svg is None:
            found.append("The answer has no SVG document.")
        if self.score.percent < self.settings.min_score:
            found.append(
                f"The score {self.score.percent:.1f} is below the lowest score "
                f"{self.settings.min_score:g}."
            )
        return found

    @property
    def ok(self) -> bool:
        return not self.problems

    @property
    def exit_code(self) -> int:
        """0: it passed. 3: void. 1: any other problem."""
        if not self.valid:
            return 3
        return 0 if self.ok else 1

    def to_dict(self) -> dict[str, Any]:
        return {
            "benchmark": "pelican-complex",
            "prompt_sha256": self.prompt_sha256,
            "mode": self.settings.mode,
            "model": self.model,
            "thinking": self.settings.thinking,
            "status": self.status,
            "error": self.error,
            "valid": self.valid,
            "ok": self.ok,
            "problems": self.problems,
            "seconds": round(self.seconds, 1),
            "first_token_seconds": (
                None if self.first_token_seconds is None else round(self.first_token_seconds, 1)
            ),
            "usage": self.usage,
            "tool_calls": self.tool_calls,
            "tool_errors": self.tool_errors,
            "svg": {
                "source": self.facts.source,
                "characters": self.facts.characters,
                "documents": self.facts.documents,
                "truncated": self.facts.truncated,
                "strict_problem": self.facts.strict_problem,
            },
            "score": self.score.to_dict(),
            "comparison": self.comparison.to_dict() if self.comparison else None,
            "contact": [{"kind": item.kind, "where": item.where} for item in self.contact],
            "copied_reference": self.copied,
            "notes": list(self.notes),
        }

    def format(self) -> str:
        used = self.usage
        thinking = f", thinking {self.settings.thinking}" if self.settings.thinking else ""
        first = (
            f" (first token after {self.first_token_seconds:.0f} s)"
            if self.first_token_seconds is not None
            else ""
        )
        tools = f"; {self.tool_calls} tool calls" if self.tool_calls else ""
        if self.saved:
            lines = ["Pelican complex benchmark, saved answer"]
        else:
            lines = [
                f"Pelican complex benchmark, mode {self.settings.mode}",
                f"Model: {self.model}{thinking}",
                f"Status: {self.status} after {self.seconds:.0f} s{first}; "
                f"{_token_words(used)}{tools}",
            ]
        if self.svg is None:
            lines.append("SVG: none")
        else:
            lines.append(
                f"SVG: {self.facts.characters:,} characters from the {self.facts.source}"
                + (", cut off" if self.facts.truncated else "")
            )
        if not self.valid:
            lines.append(f"Score: void (it would be {self.score.percent:.1f} / 100)")
        elif self.svg is None:
            # 42 lines of "no SVG document" would hide the one line that says why (the problem).
            lines.append(f"Score: {self.score.percent:.1f} / 100 (no SVG, so no check ran)")
        else:
            lines.append(self.score.format())
        if self.comparison is not None and self.svg is not None:
            lines.append(self.comparison.format())
        lines.extend(f"Note: {note}" for note in self.notes)
        lines.extend(f"Problem: {problem}" for problem in self.problems)
        return "\n".join(lines)

    def markdown(self) -> str:
        used = self.usage
        rows = ["# Pelican complex benchmark", ""]
        if self.saved:
            rows.append("- Source: a saved answer")
        else:
            rows += [
                f"- Mode: `{self.settings.mode}`",
                f"- Model: `{self.model}`"
                + (f", thinking `{self.settings.thinking}`" if self.settings.thinking else ""),
                f"- Status: `{self.status}`, {self.seconds:.0f} s",
                f"- Tokens: {_token_table(used)}",
            ]
        rows += [
            f"- Prompt SHA-256: `{self.prompt_sha256}`",
            "",
            f"## Score: {self.score.percent:.1f} / 100" + ("" if self.valid else " (void)"),
            "",
            "| Group | Points | Possible |",
            "| :--- | ---: | ---: |",
        ]
        for name, (got, top) in self.score.group_totals().items():
            rows.append(f"| {name} | {got:.1f} | {top:g} |")
        has_svg = self.svg is not None
        if not has_svg:
            rows += ["", "There is no SVG, so no check ran."]
        lost = [result for result in self.score.results if result.credit < 0.999] if has_svg else []
        if lost:
            rows += ["", "### Checks without full credit", ""]
            rows += ["| Check | Points | What was found |", "| :--- | ---: | :--- |"]
            for result in lost:
                evidence = result.evidence.replace("|", "\\|")
                points = f"{result.earned:.1f} / {result.points:g}"
                rows.append(f"| `{result.id}` | {points} | {evidence} |")
        if self.comparison is not None and has_svg:
            rows += ["", "## Comparison with the hidden references", "", "```text"]
            rows += [self.comparison.format(), "```"]
        if self.notes or self.problems:
            rows += ["", "## Notes", ""]
            rows += [f"- {text}" for text in (*self.notes, *self.problems)]
        return "\n".join(rows) + "\n"

    def write(self, directory: Path) -> Path:
        """Write the files of the report, and return the folder."""
        directory.mkdir(parents=True, exist_ok=True)

        def write(name: str, text: str) -> None:
            (directory / name).write_text(text, encoding="utf-8", newline="\n")

        write("report.json", json.dumps(self.to_dict(), indent=2, ensure_ascii=False) + "\n")
        write("REPORT.md", self.markdown())
        write("reply.txt", self.reply)
        if self.svg is not None:
            write("candidate.svg", self.svg)
        return directory
