"""The command line of the complex Pelican benchmark (no model, no network)."""

from __future__ import annotations

import io
import json
import os
import subprocess
import sys
from dataclasses import replace
from pathlib import Path
from typing import Any

import pytest
from _pelican_complex_fakes import REFERENCE_NAMES, answer, make_home, make_references
from _pelican_complex_golden import golden_svg

from pi_agent_cli.benchmarks.pelican_complex import __main__ as cli
from pi_agent_cli.benchmarks.pelican_complex.references import REFERENCES_ENV
from pi_agent_cli.benchmarks.pelican_complex.report import RunReport
from pi_agent_cli.benchmarks.pelican_complex.run import SetupError, score_text
from pi_agent_cli.benchmarks.pelican_complex.settings import (
    ENV_HOME,
    ENV_MAX_TOKENS,
    ENV_MIN_SCORE,
    ENV_MODE,
    ENV_MODEL,
    ENV_OUT,
    ENV_THINKING,
    ENV_TIMEOUT,
    Settings,
)


def saved_file(folder: Path, text: str, name: str = "answer.txt") -> Path:
    path = folder / name
    path.write_text(text, encoding="utf-8")
    return path


@pytest.fixture
def good(tmp_path: Path) -> Path:
    return saved_file(tmp_path, answer(golden_svg()))


@pytest.fixture
def weak(tmp_path: Path) -> Path:
    svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"/>'
    return saved_file(tmp_path, answer(svg), "weak.txt")


# --- the options ---------------------------------------------------------------------------


def test_each_option_names_its_variable() -> None:
    text = " ".join(cli.build_parser().format_help().split())
    for name in (
        ENV_MODE,
        ENV_MODEL,
        ENV_THINKING,
        ENV_TIMEOUT,
        ENV_MAX_TOKENS,
        REFERENCES_ENV,
        ENV_OUT,
        ENV_MIN_SCORE,
        ENV_HOME,
    ):
        assert name in text, name


def test_the_options_set_the_fields(tmp_path: Path) -> None:
    args = cli.build_parser().parse_args(
        [
            "--mode",
            "agent",
            "--model",
            "some-model",
            "--thinking",
            "low",
            "--timeout",
            "5",
            "--max-tokens",
            "10",
            "--refs",
            "x.svg",
            "--out",
            str(tmp_path / "out"),
            "--min-score",
            "1.5",
            "--home",
            str(tmp_path / "home"),
        ]
    )
    assert cli._settings(args) == Settings(
        mode="agent",
        model="some-model",
        thinking="low",
        timeout=5.0,
        max_tokens=10,
        references="x.svg",
        out_dir=tmp_path / "out",
        min_score=1.5,
        home=tmp_path / "home",
    )


def test_an_option_wins_over_its_variable_and_zero_is_a_value(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv(ENV_MODE, "agent")
    monkeypatch.setenv(ENV_MIN_SCORE, "99")
    monkeypatch.setenv(ENV_MODEL, "from-the-environment")
    args = cli.build_parser().parse_args(["--mode", "model", "--min-score", "0"])
    settings = cli._settings(args)
    assert settings.mode == "model"
    assert settings.min_score == 0.0
    assert settings.model == "from-the-environment"  # no option: the variable counts


@pytest.mark.parametrize(
    "argv",
    [["--mode", "chat"], ["--thinking", "extreme"], ["--timeout", "soon"], ["--bogus"]],
)
def test_a_bad_option_is_a_usage_error(argv: list[str], capsys: pytest.CaptureFixture[str]) -> None:
    with pytest.raises(SystemExit) as stopped:
        cli.main(argv)
    assert stopped.value.code == 2
    assert "usage:" in capsys.readouterr().err


# --- a saved answer ------------------------------------------------------------------------


def test_a_good_saved_answer(
    good: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    out = tmp_path / "out"
    code = cli.main(["--score", str(good), "--out", str(out)])
    shown = capsys.readouterr()
    assert code == 0
    assert "Pelican complex benchmark, saved answer" in shown.out
    assert "Score: 100.0 / 100" in shown.out
    assert shown.out.rstrip().endswith(f"Report written to {out}")
    assert shown.err == ""
    assert json.loads((out / "report.json").read_text(encoding="utf-8"))["score"]["percent"] == 100


def test_the_references_come_from_the_option_or_the_variable(
    good: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    refs = make_references(tmp_path / "private pictures")
    assert cli.main(["--score", str(good), "--refs", str(refs), "--out", str(tmp_path / "a")]) == 0
    assert "Comparison with the hidden references" in capsys.readouterr().out
    monkeypatch.setenv(REFERENCES_ENV, str(refs))
    assert cli.main(["--score", str(good), "--out", str(tmp_path / "b")]) == 0
    assert "Comparison with the hidden references" in capsys.readouterr().out


def test_a_saved_answer_that_copies_a_reference_is_void(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    refs = make_references(tmp_path / "private pictures")
    copy = saved_file(tmp_path, (refs / REFERENCE_NAMES[0]).read_text(encoding="utf-8"), "c.txt")
    code = cli.main(["--score", str(copy), "--refs", str(refs), "--out", str(tmp_path / "out")])
    assert code == 3
    assert "Score: void" in capsys.readouterr().out


def test_an_answer_with_no_picture_is_exit_code_one(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    nothing = saved_file(tmp_path, "I cannot draw.")
    assert cli.main(["--score", str(nothing), "--out", str(tmp_path / "out")]) == 1
    assert "Problem: The answer has no SVG document." in capsys.readouterr().out


def test_the_lowest_score_is_checked(
    weak: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    assert cli.main(["--score", str(weak), "--out", str(tmp_path / "a")]) == 0
    assert cli.main(["--score", str(weak), "--min-score", "50", "--out", str(tmp_path / "b")]) == 1
    assert "is below the lowest score 50" in capsys.readouterr().out


def test_the_lowest_score_of_the_option_wins_over_the_variable(
    weak: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv(ENV_MIN_SCORE, "99")
    assert cli.main(["--score", str(weak), "--out", str(tmp_path / "a")]) == 1
    assert cli.main(["--score", str(weak), "--min-score", "0", "--out", str(tmp_path / "b")]) == 0


def test_a_file_that_cannot_be_read_is_a_setup_error(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    assert cli.main(["--score", str(tmp_path / "missing.txt")]) == 2
    assert "error: cannot read the file" in capsys.readouterr().err
    assert cli.main(["--score", str(tmp_path)]) == 2  # a folder
    assert "error: cannot read the file" in capsys.readouterr().err


def test_a_bad_variable_is_a_setup_error(
    good: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setenv(ENV_TIMEOUT, "soon")
    assert cli.main(["--score", str(good)]) == 2
    assert f"error: {ENV_TIMEOUT} is not a number" in capsys.readouterr().err


def test_a_bad_value_of_an_option_is_a_setup_error(
    good: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    assert cli.main(["--score", str(good), "--min-score", "250"]) == 2
    assert "error: The lowest score must be between 0 and 100." in capsys.readouterr().err


def test_the_report_goes_to_the_home_when_there_is_no_folder_set(
    good: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    home = make_home(tmp_path / "home")
    assert cli.main(["--score", str(good), "--home", str(home)]) == 0
    [folder] = (home / "benchmarks" / "pelican-complex").iterdir()
    assert folder.name.endswith("-model")
    assert (folder / "REPORT.md").is_file()
    assert f"Report written to {folder}" in capsys.readouterr().out


def test_a_folder_that_cannot_be_written_does_not_hide_the_score(
    good: Path, weak: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    blocked = saved_file(tmp_path, "this is a file, and not a folder", "blocked")
    assert cli.main(["--score", str(good), "--out", str(blocked)]) == 2
    shown = capsys.readouterr()
    assert "Score: 100.0 / 100" in shown.out  # printed before the report is written
    assert "error: the report was not written to" in shown.err
    assert "Report written" not in shown.out
    # A run that failed keeps its own code.
    assert cli.main(["--score", str(weak), "--min-score", "90", "--out", str(blocked)]) == 1


def test_text_that_the_console_cannot_show_does_not_stop_the_run(
    good: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A pipe with a code page that has no such character must not make the report fail."""
    report = score_text(Settings(), answer(golden_svg()))
    noted = replace(report, notes=("the picture says caf\u00e9 \u9e48\u9e55 \u00d7",))
    monkeypatch.setattr(cli, "score_text", lambda settings, text: noted)
    raw = io.BytesIO()
    console = io.TextIOWrapper(raw, encoding="ascii", errors="strict")
    monkeypatch.setattr(sys, "stdout", console)
    assert cli.main(["--score", str(good), "--out", str(tmp_path / "out")]) == 0
    console.flush()
    text = raw.getvalue().decode("ascii")
    assert "Note: the picture says caf" in text
    assert "?" in text
    # The files are UTF-8 and keep the text.
    saved = json.loads((tmp_path / "out" / "report.json").read_text(encoding="utf-8"))
    assert saved["notes"] == ["the picture says caf\u00e9 \u9e48\u9e55 \u00d7"]


# --- a live run ----------------------------------------------------------------------------


def fake_run(
    report: RunReport | None, *, lines: tuple[str, ...] = (), error: Exception | None = None
):
    async def run(settings: Settings, *, stream_fn: Any = None, progress: Any = None) -> RunReport:
        for line in lines:
            progress(line)
        if error is not None:
            raise error
        assert report is not None
        return replace(report, settings=settings)

    return run


def test_a_live_run_prints_its_progress_on_the_error_stream(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    report = replace(score_text(Settings(), answer(golden_svg())), model="openai:test-model")
    monkeypatch.setattr(cli, "run_benchmark", fake_run(report, lines=("15 s, 100 characters",)))
    code = cli.main(["--mode", "agent", "--out", str(tmp_path / "out")])
    shown = capsys.readouterr()
    assert code == 0
    assert shown.err == "  ... 15 s, 100 characters\n"
    assert "Pelican complex benchmark, mode agent" in shown.out
    assert "Model: openai:test-model" in shown.out
    assert (tmp_path / "out" / "report.json").is_file()


def test_a_setup_error_is_exit_code_two_and_writes_nothing(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setattr(cli, "run_benchmark", fake_run(None, error=SetupError("No model is set.")))
    code = cli.main(["--out", str(tmp_path / "out")])
    shown = capsys.readouterr()
    assert code == 2
    assert shown.err == "error: No model is set.\n"
    assert shown.out == ""
    assert not (tmp_path / "out").exists()


def test_a_void_live_run_is_exit_code_three(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    report = score_text(Settings(), answer(golden_svg()))
    void = replace(report, model="openai:test-model", copied=True)
    monkeypatch.setattr(cli, "run_benchmark", fake_run(void))
    assert cli.main(["--out", str(tmp_path / "out")]) == 3
    assert "Score: void" in capsys.readouterr().out


# --- the module ----------------------------------------------------------------------------


def test_the_module_runs_from_the_command_line(good: Path, tmp_path: Path) -> None:
    """``python -m`` finds the module and ends with the exit code of the run."""
    command = [sys.executable, "-m", "pi_agent_cli.benchmarks.pelican_complex"]
    help_run = subprocess.run(
        [*command, "--help"], capture_output=True, text=True, encoding="utf-8", timeout=180
    )
    assert help_run.returncode == 0
    assert "usage:" in help_run.stdout
    run = subprocess.run(
        [*command, "--score", str(good), "--out", str(tmp_path / "out")],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=180,
        env={**os.environ, "PYTHONIOENCODING": "ascii"},
    )
    assert run.returncode == 0, run.stderr
    assert "Score: 100.0 / 100" in run.stdout
