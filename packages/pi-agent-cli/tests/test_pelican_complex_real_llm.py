"""Real-LLM run of the complex Pelican benchmark. It is skipped unless ``-m real_llm`` is given.

One long prompt (an airliner, a candy puzzle and thirty small puzzles), one answer, one score.
The model is the one in ``agent.toml``. The hidden references are read only after the answer is
written. See ``docs/benchmarks/PELICAN-COMPLEX.md``.

The test runs only when ``PELICAN_COMPLEX_REFS`` names the hidden pictures: a run takes minutes
and spends the tokens of a real model, so it must be a choice. For a run with no pictures to
compare with, use the command line (``python -m pi_agent_cli.benchmarks.pelican_complex``).

Run (PowerShell)::

    $env:PELICAN_COMPLEX_REFS = 'C:\\path\\to\\the\\hidden\\pictures'
    $env:PELICAN_COMPLEX_HOME = "$HOME\\.zycode"   # the pytest run takes ZYCODE_HOME out
    .venv\\Scripts\\python.exe -m pytest -m real_llm -s `
        packages/pi-agent-cli/tests/test_pelican_complex_real_llm.py

All the settings are variables of the environment (see ``settings.py``). The test skips when no
model is set, and it fails when the run is void (it met a reference).
"""

from __future__ import annotations

import os
import sys
from pathlib import Path

import pytest

from pi_agent_cli.benchmarks.pelican_complex.references import REFERENCES_ENV
from pi_agent_cli.benchmarks.pelican_complex.run import ModelSetupError, run_benchmark
from pi_agent_cli.benchmarks.pelican_complex.settings import Settings

pytestmark = [
    pytest.mark.real_llm,
    pytest.mark.skipif(
        not os.environ.get(REFERENCES_ENV),
        reason=f"{REFERENCES_ENV} is not set: the run would spend tokens with nothing to compare",
    ),
]


def _progress(line: str) -> None:
    print(f"  ... {line}", file=sys.stderr, flush=True)


async def test_pelican_complex_with_the_configured_model(tmp_path: Path) -> None:
    settings = Settings.from_environ()
    try:
        report = await run_benchmark(settings, progress=_progress)
    except ModelSetupError as error:
        pytest.skip(str(error))  # no model, or no key: nothing to measure
    # Any other SetupError (a reference file that is not there) is a failure of the test.

    folder = report.write(settings.out_dir or tmp_path / "report")
    print(report.format())
    print(f"Report written to {folder}")

    assert report.valid, "The run met a hidden item, so its score does not count.\n" + "\n".join(
        report.problems
    )
    assert report.ok, report.format()
