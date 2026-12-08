"""The complex Pelican benchmark.

One long prompt asks a model for a very detailed SVG picture that also holds about 35 small
puzzles. The picture is scored from its source, with a rubric and an answer key. Two reference
pictures that the user keeps outside the repository calibrate the score and give a comparison.
They are read at scoring only, never before. See ``docs/benchmarks/PELICAN-COMPLEX.md``.

Run it::

    python -m pi_agent_cli.benchmarks.pelican_complex --help
"""

from pi_agent_cli.benchmarks.pelican_complex.prompt import (
    PELICAN_COMPLEX_PROMPT,
    prompt_sha256,
)
from pi_agent_cli.benchmarks.pelican_complex.rubric import ScoreReport, score_reply, score_svg
from pi_agent_cli.benchmarks.pelican_complex.settings import Settings, SettingsError

__all__ = [
    "PELICAN_COMPLEX_PROMPT",
    "ScoreReport",
    "Settings",
    "SettingsError",
    "prompt_sha256",
    "score_reply",
    "score_svg",
]
