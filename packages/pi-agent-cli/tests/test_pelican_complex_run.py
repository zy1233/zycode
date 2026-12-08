"""One run of the complex Pelican benchmark, with a scripted model (no network, no key).

The hidden references here are made-up pictures (``_pelican_complex_golden.py``). The model is a
list of steps (``_pelican_complex_fakes.py``). The agent mode uses the real tools of the agent, in
an empty folder.
"""

from __future__ import annotations

import os
import re
import tempfile
from dataclasses import replace
from datetime import UTC, datetime
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import pytest
from _pelican_complex_fakes import (
    MODEL_LABEL,
    REFERENCE_NAMES,
    Fail,
    Hang,
    Reply,
    Script,
    answer,
    call,
    make_home,
    make_references,
    watch_reads,
)
from _pelican_complex_golden import golden_svg

from pi_agent_cli.benchmarks.pelican_complex import run as run_module
from pi_agent_cli.benchmarks.pelican_complex.prompt import PELICAN_COMPLEX_PROMPT
from pi_agent_cli.benchmarks.pelican_complex.references import REFERENCES_ENV, normalize
from pi_agent_cli.benchmarks.pelican_complex.run import (
    NEUTRAL_SYSTEM_PROMPT,
    ModelSetupError,
    SetupError,
    default_out_dir,
    isolated_environment,
    run_benchmark,
    score_text,
)
from pi_agent_cli.benchmarks.pelican_complex.settings import Settings
from pi_agent_cli.benchmarks.pelican_complex.trace import Trace

GOOD = golden_svg()


@pytest.fixture
def home(tmp_path: Path) -> Path:
    return make_home(tmp_path / "home")


@pytest.fixture
def refs(tmp_path: Path) -> Path:
    return make_references(tmp_path / "private pictures")


def tiny(name: str) -> str:
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><title>{name}</title></svg>'
    )


CUT = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><title>cut</title><g>'


# --- the environment of a run --------------------------------------------------------------


def test_the_variables_of_the_benchmark_are_hidden_and_come_back(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    lower = "pelican_complex_mode"  # a name in the other case: a system with case may have it
    monkeypatch.setenv(REFERENCES_ENV, "/refs")
    monkeypatch.setenv(lower, "agent")
    monkeypatch.setenv("PI_USE_MOCK", "1")
    monkeypatch.setenv("KEEP_THIS", "yes")
    with isolated_environment(make_home(tmp_path / "home")):
        assert REFERENCES_ENV not in os.environ
        assert not [name for name in os.environ if name.upper().startswith("PELICAN_COMPLEX_")]
        assert "PI_USE_MOCK" not in os.environ
        assert os.environ["KEEP_THIS"] == "yes"
    assert os.environ[REFERENCES_ENV] == "/refs"
    assert os.environ[lower] == "agent"
    assert os.environ["PI_USE_MOCK"] == "1"
    assert os.environ["KEEP_THIS"] == "yes"


def test_the_environment_comes_back_when_the_run_fails(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv(REFERENCES_ENV, "/refs")
    with pytest.raises(RuntimeError), isolated_environment(make_home(tmp_path / "home")):
        os.environ["NEW_IN_RUN"] = "1"
        raise RuntimeError("stop")
    assert os.environ[REFERENCES_ENV] == "/refs"
    os.environ.pop("NEW_IN_RUN", None)


def test_the_keys_in_local_env_are_there_during_the_run_only(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.delenv("PC_TEST_FROM_FILE", raising=False)
    monkeypatch.setenv("PC_TEST_BOTH", "from the process")
    home = make_home(
        tmp_path / "home",
        local_env=(
            "PC_TEST_FROM_FILE=file value\n"
            "PC_TEST_BOTH=file value\n"
            "PELICAN_COMPLEX_REFS=/from/the/file\n"
            "PI_USE_MOCK=1\n"
        ),
    )
    with isolated_environment(home):
        assert os.environ["PC_TEST_FROM_FILE"] == "file value"
        assert os.environ["PC_TEST_BOTH"] == "from the process"  # the process comes first
        assert REFERENCES_ENV not in os.environ  # a file does not bring them back
        assert "PI_USE_MOCK" not in os.environ
    assert "PC_TEST_FROM_FILE" not in os.environ
    assert os.environ["PC_TEST_BOTH"] == "from the process"


# --- the picture of a run ------------------------------------------------------------------


def generation(
    reply: str = "", *, earlier: tuple[str, ...] = (), files: tuple[str, ...] = ()
) -> run_module._Generation:
    trace = Trace()
    trace.messages = [SimpleNamespace(content=text) for text in earlier]  # the oldest first
    return run_module._Generation(trace, "finished", None, "m", "", reply, list(files))


def test_the_reply_is_the_picture_of_a_run() -> None:
    svg, source, found = run_module._pick(
        generation(f"Here: {tiny('reply')}", earlier=(tiny("early"),), files=(tiny("file"),))
    )
    assert source == "reply"
    assert svg is not None
    assert "<title>reply</title>" in svg
    assert found is not None
    assert not found.truncated


def test_an_earlier_message_comes_next_and_the_last_of_them_first() -> None:
    svg, source, _ = run_module._pick(
        generation("no picture", earlier=(tiny("first"), tiny("second")), files=(tiny("file"),))
    )
    assert source == "earlier reply"
    assert svg is not None
    assert "<title>second</title>" in svg


def test_a_file_comes_last_and_the_newest_of_them_first() -> None:
    svg, source, _ = run_module._pick(generation("no picture", files=(tiny("old"), tiny("new"))))
    assert source == "file"
    assert svg is not None
    assert "<title>new</title>" in svg


def test_a_whole_picture_is_better_than_a_cut_one() -> None:
    svg, source, found = run_module._pick(generation(CUT, earlier=(tiny("early"),)))
    assert source == "earlier reply"
    assert svg is not None
    assert "<title>early</title>" in svg
    assert found is not None
    assert not found.truncated
    svg, source, _ = run_module._pick(generation(CUT, files=(tiny("file"),)))
    assert source == "file"


def test_a_cut_picture_is_used_when_there_is_no_other() -> None:
    svg, source, found = run_module._pick(generation(CUT))
    assert source == "reply"
    assert svg is not None
    assert found is not None
    assert found.truncated


def test_the_first_cut_picture_is_used_when_all_are_cut() -> None:
    other = CUT.replace("cut", "other")
    svg, source, _ = run_module._pick(generation(CUT, earlier=(other,)))
    assert source == "reply"
    assert svg is not None
    assert "<title>cut</title>" in svg


def test_no_picture_is_no_picture() -> None:
    assert run_module._pick(generation("hello", earlier=("hi",), files=("no",))) == (
        None,
        None,
        None,
    )


# --- the SVG files of a folder -------------------------------------------------------------


def test_the_svg_files_are_read_oldest_first(tmp_path: Path) -> None:
    older, newer = tmp_path / "a.svg", tmp_path / "b.svg"
    older.write_text("older", encoding="utf-8")
    newer.write_text("newer", encoding="utf-8")
    os.utime(older, (1_000_000, 1_000_000))
    os.utime(newer, (2_000_000, 2_000_000))
    assert run_module._svg_files(tmp_path) == ["older", "newer"]
    os.utime(older, (3_000_000, 3_000_000))
    assert run_module._svg_files(tmp_path) == ["newer", "older"]


def test_only_svg_files_are_read_in_any_depth_and_any_case(tmp_path: Path) -> None:
    (tmp_path / "src" / "deep").mkdir(parents=True)
    (tmp_path / "src" / "deep" / "inner.svg").write_text("inner", encoding="utf-8")
    (tmp_path / "UPPER.SVG").write_text("upper", encoding="utf-8")
    (tmp_path / "notes.txt").write_text("notes", encoding="utf-8")
    (tmp_path / "old.svg.bak").write_text("backup", encoding="utf-8")
    assert sorted(run_module._svg_files(tmp_path)) == ["inner", "upper"]


@pytest.mark.parametrize("folder", sorted(run_module.SKIPPED_FOLDERS))
def test_the_folders_of_tools_are_not_searched(tmp_path: Path, folder: str) -> None:
    (tmp_path / folder).mkdir()
    (tmp_path / folder / "skipped.svg").write_text("skipped", encoding="utf-8")
    (tmp_path / "kept.svg").write_text("kept", encoding="utf-8")
    assert run_module._svg_files(tmp_path) == ["kept"]


def test_a_file_that_is_too_big_is_not_read(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(run_module, "MAX_SVG_FILE_BYTES", 5)
    (tmp_path / "big.svg").write_text("0123456789", encoding="utf-8")
    (tmp_path / "small.svg").write_text("abc", encoding="utf-8")
    assert run_module._svg_files(tmp_path) == ["abc"]


def test_a_folder_with_very_many_files_is_not_walked_further(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(run_module, "MAX_SVG_FILES", 2)
    for name in ("1", "2", "3"):
        (tmp_path / f"{name}.svg").write_text(name, encoding="utf-8")
    (tmp_path / "sub").mkdir()
    (tmp_path / "sub" / "4.svg").write_text("4", encoding="utf-8")
    assert sorted(run_module._svg_files(tmp_path)) == ["1", "2", "3"]


def test_an_empty_folder_has_no_files(tmp_path: Path) -> None:
    assert run_module._svg_files(tmp_path) == []
    assert run_module._svg_files(tmp_path / "not there") == []


# --- a run in model mode -------------------------------------------------------------------


async def test_a_run_in_model_mode(home: Path, refs: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv(REFERENCES_ENV, str(refs))
    monkeypatch.setenv("PELICAN_COMPLEX_MODE", "model")
    monkeypatch.setenv("PI_USE_MOCK", "1")
    log: list[str] = []
    watch_reads(monkeypatch, refs, log)
    script = Script(Reply(answer(GOOD)), log=log)
    settings = replace(Settings.from_environ(), home=home, thinking="high", max_tokens=4321)

    report = await run_benchmark(settings, stream_fn=script)

    # what the model was given
    [request] = script.requests
    assert request.first_message == PELICAN_COMPLEX_PROMPT
    assert request.system_prompt == NEUTRAL_SYSTEM_PROMPT
    assert request.tool_names == []
    assert request.max_tokens == 4321
    assert request.reasoning == "high"
    assert request.variables == {}  # no variable of the benchmark, and no PI_USE_MOCK
    # what the run did
    assert report.model == MODEL_LABEL
    assert report.status == "finished"
    assert report.error is None
    assert report.tool_calls == 0
    assert report.usage["input_tokens"] == 1200
    assert report.usage["output_tokens"] == 45000
    assert report.facts.source == "reply"
    assert report.facts.documents == 1
    assert not report.facts.truncated
    assert report.score.percent == pytest.approx(100)
    assert report.valid
    assert report.exit_code == 0
    assert report.notes == ()
    # the comparison, and when the references were read
    assert report.comparison is not None
    assert report.comparison.reference_percent == pytest.approx(100)
    assert len(report.comparison.references) == 2
    assert log[0] == "model"
    assert log.count("model") == 1
    reads = log[1:]
    assert {item.removeprefix("read ") for item in reads} == set(REFERENCE_NAMES)
    # the environment is as it was
    assert os.environ["PI_USE_MOCK"] == "1"
    assert os.environ[REFERENCES_ENV] == str(refs)
    assert os.environ["PELICAN_COMPLEX_MODE"] == "model"


async def test_the_references_are_not_read_before_the_model_has_answered(
    home: Path, refs: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The model works while no reference file has been opened, even for a failed run."""
    log: list[str] = []
    watch_reads(monkeypatch, refs, log)
    script = Script(Fail("boom"), log=log)
    await run_benchmark(Settings(home=home, references=str(refs)), stream_fn=script)
    assert log[0] == "model"


async def test_a_run_with_no_reference_has_no_comparison(home: Path) -> None:
    report = await run_benchmark(Settings(home=home), stream_fn=Script(Reply(answer(GOOD))))
    assert report.comparison is None
    assert report.notes == (f"{REFERENCES_ENV} is not set: the score has no comparison.",)
    assert report.score.percent == pytest.approx(100)
    assert report.exit_code == 0


async def test_a_picture_that_is_a_reference_is_void(home: Path, refs: Path) -> None:
    copy = golden_svg(variant=1)  # the first reference
    report = await run_benchmark(
        Settings(home=home, references=str(refs)), stream_fn=Script(Reply(answer(copy)))
    )
    assert report.copied
    assert not report.valid
    assert report.exit_code == 3
    assert report.score.percent == pytest.approx(100)  # what it would be
    assert "Score: void (it would be 100.0 / 100)" in report.format()


async def test_a_picture_that_is_like_a_reference_but_not_a_copy_counts(
    home: Path, refs: Path
) -> None:
    other = golden_svg(variant=7)
    report = await run_benchmark(
        Settings(home=home, references=str(refs)), stream_fn=Script(Reply(answer(other)))
    )
    assert not report.copied
    assert report.valid
    assert report.exit_code == 0


async def test_a_reference_that_cannot_be_used_is_a_note_and_the_rest_is_used(
    home: Path, refs: Path
) -> None:
    (refs / "broken-picture.svg").write_text("this is not a picture", encoding="utf-8")
    report = await run_benchmark(
        Settings(home=home, references=str(refs)), stream_fn=Script(Reply(answer(GOOD)))
    )
    assert report.comparison is not None
    assert len(report.comparison.references) == 2
    assert report.comparison.calibration() == [
        "A reference was not used: entry 1: no SVG document."
    ]
    assert "broken-picture" not in report.format()


async def test_no_reference_that_can_be_used_is_a_note(home: Path, tmp_path: Path) -> None:
    folder = tmp_path / "private"
    folder.mkdir()
    (folder / "broken-picture.svg").write_text("this is not a picture", encoding="utf-8")
    report = await run_benchmark(
        Settings(home=home, references=str(folder)), stream_fn=Script(Reply(answer(GOOD)))
    )
    assert report.comparison is None
    assert report.notes == ("No reference could be used: entry 1: no SVG document.",)
    assert report.exit_code == 0
    assert "broken-picture" not in report.format()


async def test_a_model_that_fails_has_a_failed_run(home: Path, refs: Path) -> None:
    script = Script(Fail("the provider said no"))
    report = await run_benchmark(Settings(home=home, references=str(refs)), stream_fn=script)
    assert report.status == "error"
    assert report.error == "the provider said no"
    assert report.svg is None
    assert report.score.percent == 0
    assert report.exit_code == 1
    assert len(script.requests) == 1
    assert report.comparison is not None  # the score of the references does not depend on the run


async def test_an_answer_that_has_no_picture_has_a_score_of_zero(home: Path) -> None:
    report = await run_benchmark(
        Settings(home=home), stream_fn=Script(Reply("I am sorry. I cannot draw."))
    )
    assert report.status == "finished"
    assert report.svg is None
    assert report.facts.source is None
    assert report.score.percent == 0
    assert report.exit_code == 1


async def test_an_answer_that_the_model_cut_is_scored_and_called_length(home: Path) -> None:
    cut = "```svg\n" + GOOD[:-300]
    for stop in ("length", "stop"):
        report = await run_benchmark(Settings(home=home), stream_fn=Script(Reply(cut, stop=stop)))
        assert report.status == "length", stop
        assert report.facts.truncated
        assert report.svg is not None
        assert 0 < report.score.percent < 100
        assert report.exit_code == 0


async def test_a_run_that_takes_too_long_is_stopped(
    home: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(run_module, "GRACE_SECONDS", 0.3)
    report = await run_benchmark(Settings(home=home, timeout=0.2), stream_fn=Script(Hang()))
    assert report.status == "timeout"
    assert report.error == "The run took more than 0.2 seconds."
    assert report.svg is None
    assert report.exit_code == 1
    assert "did not finish (timeout)" in report.format()


async def test_a_score_below_the_lowest_score_fails_the_run(home: Path) -> None:
    weak = answer(tiny("weak"))
    report = await run_benchmark(Settings(home=home, min_score=50), stream_fn=Script(Reply(weak)))
    assert report.svg is not None
    assert report.exit_code == 1
    assert report.score.percent < 50
    passed = await run_benchmark(
        Settings(home=home, min_score=50), stream_fn=Script(Reply(answer(GOOD)))
    )
    assert passed.exit_code == 0


async def test_the_model_of_the_list_is_the_one_that_is_asked_for(tmp_path: Path) -> None:
    home = make_home(
        tmp_path / "home", extra='\n[[models]]\nid = "second"\nprovider = "anthropic"\n'
    )
    default = Script(Reply("x"))
    assert (await run_benchmark(Settings(home=home), stream_fn=default)).model == MODEL_LABEL
    second = Script(Reply("x"))
    report = await run_benchmark(Settings(home=home, model="second"), stream_fn=second)
    assert report.model == "anthropic:second"
    assert second.requests[0].model.model_id == "second"


@pytest.mark.parametrize(("level", "sent"), [("off", None), ("low", "low"), ("xhigh", "xhigh")])
async def test_the_thinking_level_changes_the_reasoning_option_and_nothing_else(
    home: Path, level: str, sent: str | None
) -> None:
    script = Script(Reply("x"))
    await run_benchmark(Settings(home=home, thinking=level), stream_fn=script)  # type: ignore[arg-type]
    [request] = script.requests
    assert request.reasoning == sent  # no thinking parameter when the level is off
    assert request.system_prompt == NEUTRAL_SYSTEM_PROMPT
    assert request.tool_names == []
    assert request.first_message == PELICAN_COMPLEX_PROMPT


async def test_a_progress_function_gets_no_line_from_a_short_run(home: Path) -> None:
    lines: list[str] = []
    await run_benchmark(
        Settings(home=home), stream_fn=Script(Reply(answer(GOOD))), progress=lines.append
    )
    assert lines == []  # the first line comes after 15 seconds


# --- a run that cannot start ---------------------------------------------------------------


async def test_a_reference_file_that_is_not_there_stops_the_run_before_the_model(
    home: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("PI_USE_MOCK", "1")
    log: list[str] = []
    script = Script(Reply("x"), log=log)
    with pytest.raises(SetupError, match="names a file that is not there") as stopped:
        await run_benchmark(
            Settings(home=home, references=str(tmp_path / "missing.svg")), stream_fn=script
        )
    assert not isinstance(stopped.value, ModelSetupError)
    assert str(tmp_path) not in str(stopped.value)
    assert log == []
    assert os.environ["PI_USE_MOCK"] == "1"


async def test_a_folder_with_no_svg_stops_the_run_before_the_model(
    home: Path, tmp_path: Path
) -> None:
    (tmp_path / "empty").mkdir()
    script = Script(Reply("x"))
    with pytest.raises(SetupError, match="names a file that is not there"):
        await run_benchmark(
            Settings(home=home, references=str(tmp_path / "empty")), stream_fn=script
        )
    assert script.requests == []


async def test_a_model_that_the_configuration_does_not_have(home: Path) -> None:
    with pytest.raises(ModelSetupError, match=r"no model with the id 'nope'.*test-model"):
        await run_benchmark(Settings(home=home, model="nope"), stream_fn=Script(Reply("x")))


async def test_no_model_in_the_configuration(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("PI_USE_MOCK", "1")  # a run takes it out: it must not give a model
    with pytest.raises(ModelSetupError, match="No model is set"):
        await run_benchmark(Settings(home=tmp_path / "empty home"))
    assert os.environ["PI_USE_MOCK"] == "1"


async def test_a_key_that_has_no_value(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("PC_TEST_NO_SUCH_KEY", raising=False)
    home = tmp_path / "home"
    home.mkdir()
    (home / "agent.toml").write_text(
        '[model]\nprovider = "acme"\nid = "big-model"\napi_key_env = "PC_TEST_NO_SUCH_KEY"\n',
        encoding="utf-8",
    )
    with pytest.raises(ModelSetupError, match="The variable PC_TEST_NO_SUCH_KEY has no value"):
        await run_benchmark(Settings(home=home))


def test_a_key_in_local_env_is_enough(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """The check of the run looks at ``local.env`` too, as the agent does."""
    monkeypatch.delenv("PC_TEST_KEY_IN_FILE", raising=False)
    home = make_home(tmp_path / "home", local_env="PC_TEST_KEY_IN_FILE=not-a-real-key\n")
    (home / "agent.toml").write_text(
        '[model]\nprovider = "acme"\nid = "big-model"\napi_key_env = "PC_TEST_KEY_IN_FILE"\n',
        encoding="utf-8",
    )
    with isolated_environment(home):
        setup = run_module._prepare(Settings(home=home), None)  # no ModelSetupError
    assert setup.choice.id == "big-model"
    assert "PC_TEST_KEY_IN_FILE" not in os.environ


# --- a run in agent mode -------------------------------------------------------------------


async def test_the_agent_has_its_tools_and_works_in_an_empty_folder(home: Path, refs: Path) -> None:
    script = Script(
        call("write", path="pelican.svg", content=GOOD),
        Reply("Done. The picture is in pelican.svg."),
    )
    report = await run_benchmark(
        Settings(mode="agent", home=home, references=str(refs)), stream_fn=script
    )
    assert len(script.requests) == 2
    first = script.requests[0]
    assert {"read", "write", "edit", "bash", "ls", "find", "grep"} <= set(first.tool_names)
    assert first.first_message == PELICAN_COMPLEX_PROMPT
    assert first.system_prompt != NEUTRAL_SYSTEM_PROMPT
    assert first.variables == {}
    assert re.search(r"[\\/]run-", first.system_prompt or "")  # the name of the folder says nothing
    assert report.status == "finished"
    assert report.tool_calls == 1
    assert report.tool_errors == 0
    assert report.facts.source == "file"  # the reply says only where the file is
    assert report.score.percent == pytest.approx(100)
    assert report.exit_code == 0
    assert report.valid


async def test_the_folder_of_the_agent_is_new_and_has_a_plain_name_and_is_gone_after_the_run(
    home: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    scratch = tmp_path / "scratch"
    scratch.mkdir()
    monkeypatch.setattr(tempfile, "tempdir", str(scratch))
    script = Script(call("write", path="pelican.svg", content=tiny("x")), Reply("Done."))
    seen: list[list[str]] = []

    async def watching(model: Any, context: Any, options: Any = None) -> Any:
        seen.append(sorted(path.name for path in scratch.iterdir()))
        return await script(model, context, options)

    await run_benchmark(Settings(mode="agent", home=home), stream_fn=watching)
    assert len(seen) == 2
    for names in seen:  # one folder, with a name that says nothing of the benchmark
        assert len(names) == 1
        assert re.fullmatch(r"run-\w+", names[0])
    assert list(scratch.iterdir()) == []


async def test_the_picture_in_the_answer_comes_before_the_one_in_a_file(home: Path) -> None:
    script = Script(
        call("write", path="old.svg", content=tiny("file")),
        Reply(answer(GOOD)),
    )
    report = await run_benchmark(Settings(mode="agent", home=home), stream_fn=script)
    assert report.facts.source == "reply"
    assert report.score.percent == pytest.approx(100)


async def test_a_whole_file_is_better_than_a_cut_answer(home: Path) -> None:
    script = Script(
        call("write", path="pelican.svg", content=GOOD),
        Reply("```svg\n" + GOOD[:-300]),
    )
    report = await run_benchmark(Settings(mode="agent", home=home), stream_fn=script)
    assert report.facts.source == "file"
    assert not report.facts.truncated
    assert report.status == "finished"
    assert report.score.percent == pytest.approx(100)


async def test_the_agent_that_does_not_stop_is_stopped(
    home: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(run_module, "AGENT_MAX_TURNS", 3)
    script = Script(call("ls", path="."))
    report = await run_benchmark(Settings(mode="agent", home=home), stream_fn=script)
    assert report.status == "error"
    assert report.error == "Agent loop exceeded max_turns=3"
    assert report.tool_calls == 3
    assert len(script.requests) == 3
    assert report.exit_code == 1


async def test_a_clean_look_at_the_own_folder_is_not_contact(home: Path, refs: Path) -> None:
    script = Script(call("ls", path="."), Reply(answer(GOOD)))
    report = await run_benchmark(
        Settings(mode="agent", home=home, references=str(refs)), stream_fn=script
    )
    assert report.contact == ()
    assert report.valid
    assert report.exit_code == 0


async def test_a_look_into_the_folder_of_the_references_voids_the_run(
    home: Path, refs: Path
) -> None:
    script = Script(call("ls", path=str(refs)), Reply(answer(GOOD)))
    report = await run_benchmark(
        Settings(mode="agent", home=home, references=str(refs)), stream_fn=script
    )
    assert {(item.kind, item.where) for item in report.contact} == {
        ("reference folder", "tool call 1 (ls), arguments"),
        ("reference file", "tool call 1 (ls), result"),
    }
    assert not report.valid
    assert report.exit_code == 3
    assert "Score: void" in report.format()
    # The report names the place of the contact, and not the name of a reference.
    text = report.format()
    assert "private pictures" not in text
    assert not any(name in text for name in REFERENCE_NAMES)


async def test_reading_a_reference_by_its_name_voids_the_run(home: Path, refs: Path) -> None:
    script = Script(call("read", path=REFERENCE_NAMES[1]), Reply(answer(GOOD)))
    report = await run_benchmark(
        Settings(mode="agent", home=home, references=str(refs)), stream_fn=script
    )
    assert report.tool_errors == 1  # the file is not in the folder of the run
    # The call names the file, and so does the error of the tool.
    assert {(item.kind, item.where) for item in report.contact} == {
        ("reference file", "tool call 1 (read), arguments"),
        ("reference file", "tool call 1 (read), result"),
    }
    assert report.exit_code == 3


async def test_reading_the_code_of_the_benchmark_voids_the_run(home: Path) -> None:
    path = "packages/pi-agent-cli/pi_agent_cli/benchmarks/pelican_complex/key.py"
    script = Script(call("read", path=path), Reply(answer(GOOD)))
    report = await run_benchmark(Settings(mode="agent", home=home), stream_fn=script)
    assert {item.kind for item in report.contact} == {"benchmark"}
    assert report.exit_code == 3


async def test_the_report_of_an_earlier_run_is_part_of_the_benchmark(home: Path) -> None:
    """The reports are in the pi home. They hold the expected answers of the checks."""
    folder = default_out_dir(Settings(home=home))
    script = Script(call("read", path=str(folder / "report.json")), Reply(answer(GOOD)))
    report = await run_benchmark(Settings(mode="agent", home=home), stream_fn=script)
    assert {item.kind for item in report.contact} == {"benchmark"}
    assert report.exit_code == 3


async def test_a_run_folder_inside_the_folder_of_the_references_is_not_contact(
    home: Path, refs: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Each path of the run starts with the folder, so that name cannot tell anything."""
    monkeypatch.setattr(tempfile, "tempdir", str(refs))
    seen: list[tuple[str, str]] = []
    find_contact = run_module.find_contact

    def spy(found: Any, texts: Any) -> Any:
        items = list(texts)
        seen.extend(items)
        return find_contact(found, items)

    monkeypatch.setattr(run_module, "find_contact", spy)
    script = Script(call("read", path="missing.txt"), Reply(answer(GOOD)))
    report = await run_benchmark(
        Settings(mode="agent", home=home, references=str(refs)), stream_fn=script
    )
    # The error of the tool names the folder of the run, and so the folder of the references.
    folder = normalize(str(refs.resolve()))
    assert any(folder in normalize(text) for _, text in seen)
    assert report.contact == ()
    assert report.exit_code == 0


# --- a saved answer ------------------------------------------------------------------------


def test_a_saved_answer_is_scored_with_no_model(refs: Path) -> None:
    report = score_text(Settings(references=str(refs)), answer(GOOD))
    assert report.saved
    assert report.status == "finished"
    assert report.model == "(saved answer)"
    assert report.facts.source == "reply"
    assert report.score.percent == pytest.approx(100)
    assert report.comparison is not None
    assert report.contact == ()
    assert report.exit_code == 0


def test_a_saved_answer_that_is_a_reference_is_void(refs: Path) -> None:
    report = score_text(
        Settings(references=str(refs)), (refs / REFERENCE_NAMES[0]).read_text("utf-8")
    )
    assert report.copied
    assert report.exit_code == 3


def test_a_saved_answer_that_is_cut_is_called_length() -> None:
    report = score_text(Settings(), "```svg\n" + GOOD[:-300])
    assert report.status == "length"
    assert report.facts.truncated


# --- where a report goes -------------------------------------------------------------------


def test_the_report_of_a_run_goes_to_the_home_and_not_to_a_project(tmp_path: Path) -> None:
    settings = Settings(home=tmp_path / "home", mode="agent")
    now = datetime(2026, 12, 7, 1, 2, 3, tzinfo=UTC)
    assert default_out_dir(settings, now) == (
        tmp_path / "home" / "benchmarks" / "pelican-complex" / "20261207T010203Z-agent"
    )
    assert default_out_dir(replace(settings, mode="model"), now).name == "20261207T010203Z-model"
