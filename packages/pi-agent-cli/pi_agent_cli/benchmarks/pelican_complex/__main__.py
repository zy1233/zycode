"""Command line of the complex Pelican benchmark.

    python -m pi_agent_cli.benchmarks.pelican_complex               # run the configured model
    python -m pi_agent_cli.benchmarks.pelican_complex --score FILE  # score a saved answer

Exit status: 0 the run passed, 1 it did not pass (no SVG, the run failed, the score is below
``--min-score``), 2 the settings or the setup are wrong (or the report cannot be written, and the
run passed), 3 the run is void (it met a reference).
"""

from __future__ import annotations

import argparse
import asyncio
import sys
from collections.abc import Sequence
from contextlib import suppress
from dataclasses import replace
from pathlib import Path

from pi_agent_cli.benchmarks.pelican_complex.references import REFERENCES_ENV
from pi_agent_cli.benchmarks.pelican_complex.run import (
    SetupError,
    default_out_dir,
    run_benchmark,
    score_text,
)
from pi_agent_cli.benchmarks.pelican_complex.settings import (
    DEFAULT_TIMEOUT,
    ENV_HOME,
    ENV_MAX_TOKENS,
    ENV_MIN_SCORE,
    ENV_MODE,
    ENV_MODEL,
    ENV_OUT,
    ENV_THINKING,
    ENV_TIMEOUT,
    MODES,
    THINKING_LEVELS,
    Settings,
    SettingsError,
)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="python -m pi_agent_cli.benchmarks.pelican_complex",
        description=(
            "Send the complex Pelican prompt to a model, and score the SVG that comes back. "
            "Each option has a variable of the environment; an option wins over its variable."
        ),
    )
    parser.add_argument(
        "--mode", choices=MODES, help=f"model: no tools; agent: with tools ({ENV_MODE})"
    )
    parser.add_argument("--model", metavar="ID", help=f"id of a model of agent.toml ({ENV_MODEL})")
    parser.add_argument(
        "--thinking", choices=THINKING_LEVELS, help=f"thinking level ({ENV_THINKING})"
    )
    parser.add_argument(
        "--timeout",
        type=float,
        metavar="SECONDS",
        help=f"limit for the whole run, default {DEFAULT_TIMEOUT:g} ({ENV_TIMEOUT})",
    )
    parser.add_argument(
        "--max-tokens", type=int, metavar="N", help=f"limit for each answer ({ENV_MAX_TOKENS})"
    )
    parser.add_argument(
        "--refs",
        metavar="PATHS",
        help=f"hidden reference SVG files or folders, read at scoring only ({REFERENCES_ENV})",
    )
    parser.add_argument(
        "--out", type=Path, metavar="DIR", help=f"folder for the report ({ENV_OUT})"
    )
    parser.add_argument(
        "--min-score",
        type=float,
        metavar="PERCENT",
        help=f"the run fails below it ({ENV_MIN_SCORE})",
    )
    parser.add_argument(
        "--home",
        type=Path,
        metavar="DIR",
        help=f"the pi home with agent.toml (default: the usual one) ({ENV_HOME})",
    )
    parser.add_argument(
        "--score",
        type=Path,
        metavar="FILE",
        help="score a saved answer (a reply or an SVG file) and call no model",
    )
    return parser


def _settings(args: argparse.Namespace) -> Settings:
    base = Settings.from_environ()
    updates = {
        "mode": args.mode,
        "model": args.model,
        "thinking": args.thinking,
        "timeout": args.timeout,
        "max_tokens": args.max_tokens,
        "references": args.refs,
        "out_dir": args.out,
        "min_score": args.min_score,
        "home": args.home,
    }
    return replace(base, **{name: value for name, value in updates.items() if value is not None})


def _safe_streams() -> None:
    """Let the report print on any code page.

    The report quotes text from the answer of the model, and a console or a pipe can have a code
    page that cannot show it. A character that cannot be shown is replaced, and the run goes on.
    """
    for stream in (sys.stdout, sys.stderr):
        reconfigure = getattr(stream, "reconfigure", None)
        if callable(reconfigure):
            with suppress(Exception):
                reconfigure(errors="replace")


def main(argv: Sequence[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    _safe_streams()
    try:
        settings = _settings(args)
    except SettingsError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2

    if args.score is not None:
        try:
            text = args.score.read_text(encoding="utf-8", errors="replace")
        except OSError as error:
            print(f"error: cannot read the file: {error.strerror or error}", file=sys.stderr)
            return 2
        report = score_text(settings, text)
    else:

        def progress(line: str) -> None:
            print(f"  ... {line}", file=sys.stderr, flush=True)

        try:
            report = asyncio.run(run_benchmark(settings, progress=progress))
        except SetupError as error:
            print(f"error: {error}", file=sys.stderr)
            return 2

    print(report.format())  # first: a folder that cannot be written must not hide the score
    out = settings.out_dir or default_out_dir(settings)
    try:
        report.write(out)
    except OSError as error:
        print(
            f"error: the report was not written to {out}: {error.strerror or error}",
            file=sys.stderr,
        )
        return report.exit_code or 2
    print(f"Report written to {out}")
    return report.exit_code


if __name__ == "__main__":
    raise SystemExit(main())
