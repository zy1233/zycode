"""The report of one run: its status, its exit code and its files (no model, no network)."""

from __future__ import annotations

import json
from dataclasses import replace
from pathlib import Path

import pytest
from _pelican_complex_fakes import answer, make_references
from _pelican_complex_golden import golden_svg

from pi_agent_cli.benchmarks.pelican_complex.prompt import PELICAN_COMPLEX_PROMPT, prompt_sha256
from pi_agent_cli.benchmarks.pelican_complex.references import Contact
from pi_agent_cli.benchmarks.pelican_complex.report import (
    FAILED_STATUSES,
    SAVED_ANSWER,
    STATUS_ERROR,
    STATUS_FINISHED,
    STATUS_LENGTH,
    STATUS_TIMEOUT,
    RunReport,
)
from pi_agent_cli.benchmarks.pelican_complex.run import score_text
from pi_agent_cli.benchmarks.pelican_complex.settings import Settings

GOOD = answer(golden_svg())
CONTACT = (Contact("reference file", "tool call 1 (read), arguments"),)


def saved(text: str = GOOD, **settings: object) -> RunReport:
    return score_text(Settings(**settings), text)  # type: ignore[arg-type]


def live(**fields: object) -> RunReport:
    """The report of a run that had a model (the fields of a saved answer, with a model)."""
    base = saved(**{name: fields.pop(name) for name in ("min_score", "thinking") if name in fields})
    return replace(
        base,
        model="openai:test-model",
        seconds=125.4,
        first_token_seconds=31.2,
        usage={
            "requests": 1,
            "input_tokens": 1200,
            "output_tokens": 45000,
            "cache_read_tokens": 0,
            "reasoning_tokens": 0,
            "cost": 0.0,
        },
        **fields,  # type: ignore[arg-type]
    )


# --- the exit code -------------------------------------------------------------------------


def test_a_good_answer_passes() -> None:
    report = saved()
    assert report.valid
    assert report.problems == []
    assert report.ok
    assert report.exit_code == 0


def test_no_picture_is_exit_code_one() -> None:
    report = saved("I cannot draw.")
    assert report.svg is None
    assert report.problems == ["The answer has no SVG document."]
    assert report.exit_code == 1


@pytest.mark.parametrize("status", FAILED_STATUSES)
def test_a_run_that_did_not_finish_is_exit_code_one(status: str) -> None:
    report = replace(live(), status=status, error="the reason")
    assert report.problems == [f"The run did not finish ({status}): the reason."]
    assert report.exit_code == 1


def test_a_failed_run_with_no_reason_says_so() -> None:
    report = replace(live(), status=STATUS_ERROR, error=None)
    assert report.problems == ["The run did not finish (error): no reason."]


@pytest.mark.parametrize("status", [STATUS_FINISHED, STATUS_LENGTH])
def test_a_cut_answer_is_scored_and_it_is_not_a_failure(status: str) -> None:
    assert replace(live(), status=status).exit_code == 0


def test_a_score_below_the_lowest_score_is_exit_code_one() -> None:
    weak = saved(
        answer("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'/>"), min_score=60
    )
    assert weak.svg is not None
    [problem] = weak.problems
    assert problem.startswith("The score ")
    assert "is below the lowest score 60" in problem
    assert weak.exit_code == 1
    assert saved(GOOD, min_score=100).exit_code == 0


def test_contact_voids_the_run() -> None:
    report = replace(live(), contact=CONTACT)
    assert not report.valid
    assert not report.ok
    assert report.exit_code == 3
    assert report.problems == ["The run named a hidden item (reference file). The run is void."]


def test_a_copy_voids_the_run() -> None:
    report = replace(live(), copied=True)
    assert not report.valid
    assert report.exit_code == 3
    assert report.problems == ["The picture holds long pieces of a reference. The run is void."]


def test_void_is_stronger_than_failure() -> None:
    report = replace(saved("nothing"), contact=CONTACT, status=STATUS_TIMEOUT, error="slow")
    assert report.exit_code == 3
    assert len(report.problems) == 3


def test_the_kinds_of_contact_are_named_once_and_in_order() -> None:
    contact = (
        Contact("reference folder", "a"),
        Contact("benchmark", "b"),
        Contact("reference folder", "c"),
    )
    report = replace(live(), contact=contact)
    assert report.problems == [
        "The run named a hidden item (benchmark, reference folder). The run is void."
    ]


# --- the text ------------------------------------------------------------------------------


def test_the_text_of_a_saved_answer() -> None:
    text = saved().format()
    lines = text.splitlines()
    assert lines[0] == "Pelican complex benchmark, saved answer"
    assert not any(line.startswith(("Model:", "Status:")) for line in lines)
    assert lines[1].startswith("SVG: ")
    assert "characters from the reply" in lines[1]
    assert lines[2].startswith("Score: 100.0 / 100")
    assert "puzzles" in text
    assert "Note: PELICAN_COMPLEX_REFS is not set: the score has no comparison." in lines


def test_the_text_of_a_run() -> None:
    text = live(thinking="high").format()
    lines = text.splitlines()
    assert lines[0] == "Pelican complex benchmark, mode model"
    assert lines[1] == "Model: openai:test-model, thinking high"
    assert lines[2] == (
        "Status: finished after 125 s (first token after 31 s); tokens in 1,200, out 45,000"
    )


def test_the_text_counts_the_tool_calls() -> None:
    text = replace(live(), tool_calls=7).format()
    assert "out 45,000; 7 tool calls" in text


NO_TOKENS = {
    "requests": 1,
    "input_tokens": 0,
    "output_tokens": 0,
    "cache_read_tokens": 0,
    "reasoning_tokens": 0,
    "cost": 0.0,
}


def test_the_text_does_not_show_zero_tokens_when_no_count_came_back() -> None:
    """A stream that the provider ended early has no token count, and a live run had this."""
    text = replace(live(), usage=NO_TOKENS, tool_calls=2).format()
    assert "tokens not reported; 2 tool calls" in text
    assert "tokens in 0" not in text


def test_the_text_shows_the_tokens_when_only_one_count_came_back() -> None:
    usage = {**NO_TOKENS, "output_tokens": 800}
    assert "tokens in 0, out 800" in replace(live(), usage=usage).format()


def test_the_text_of_a_run_that_has_no_token_yet() -> None:
    text = replace(live(), first_token_seconds=None).format()
    assert "first token" not in text


def test_the_text_says_when_there_is_no_svg_and_when_it_is_cut_off() -> None:
    assert "SVG: none" in saved("no picture").format()
    cut = golden_svg()[:-200]
    report = saved("```svg\n" + cut)
    assert report.facts.truncated
    assert ", cut off" in report.format()


def stalled(tmp_path: Path) -> RunReport:
    """A live run that ended with an error before any text: no SVG, with hidden pictures."""
    base = score_text(Settings(references=str(make_references(tmp_path / "refs"))), "")
    return replace(
        base,
        model="openai:test-model",
        seconds=309.0,
        first_token_seconds=62.0,
        status=STATUS_ERROR,
        error="the stream stopped",
        usage=NO_TOKENS,
    )


def test_the_text_of_a_run_without_an_svg_is_short(tmp_path: Path) -> None:
    """A live run that gave no text had 120 lines of "no SVG document" above its one problem."""
    report = stalled(tmp_path)
    assert report.svg is None
    assert report.comparison is not None  # the data stays in report.json
    assert report.to_dict()["comparison"] is not None
    lines = report.format().splitlines()
    assert lines[2] == ("Status: error after 309 s (first token after 62 s); tokens not reported")
    assert "SVG: none" in lines
    assert "Score: 0.0 / 100 (no SVG, so no check ran)" in lines
    assert "Problem: The run did not finish (error): the stream stopped." in lines
    assert "Problem: The answer has no SVG document." in lines
    assert len(lines) <= 8
    text = "\n".join(lines)
    assert "Checks without full credit" not in text
    assert "expected:" not in text
    assert "Comparison with the hidden references" not in text


def test_the_markdown_of_a_run_without_an_svg_has_no_table_of_checks(tmp_path: Path) -> None:
    text = stalled(tmp_path).markdown()
    assert "There is no SVG, so no check ran." in text
    assert "Checks without full credit" not in text
    assert "Comparison with the hidden references" not in text
    assert "the stream stopped" in text  # the reason stays in the notes


def test_a_void_run_without_an_svg_says_void() -> None:
    report = replace(saved("nothing"), contact=CONTACT)
    lines = report.format().splitlines()
    assert "Score: void (it would be 0.0 / 100)" in lines
    assert not any("no check ran" in line for line in lines)


def test_the_text_of_a_void_run_does_not_show_a_score_as_a_result() -> None:
    text = replace(live(), contact=CONTACT).format()
    assert "Score: void (it would be 100.0 / 100)" in text
    assert "Score: 100.0" not in text
    assert "Problem: The run named a hidden item" in text


def test_the_text_has_each_note_and_each_problem() -> None:
    report = replace(saved("nothing"), notes=("first note", "second note"))
    lines = report.format().splitlines()
    assert "Note: first note" in lines
    assert "Note: second note" in lines
    assert "Problem: The answer has no SVG document." in lines


def test_the_text_has_the_comparison_when_there_are_references(tmp_path: Path) -> None:
    report = score_text(Settings(references=str(make_references(tmp_path / "refs"))), GOOD)
    assert report.comparison is not None
    text = report.format()
    assert "Comparison with the hidden references" in text
    assert "is not set" not in text


# --- the data ------------------------------------------------------------------------------


def test_the_data_of_a_run_is_json() -> None:
    report = live(thinking="low")
    data = report.to_dict()
    assert json.loads(json.dumps(data, ensure_ascii=False)) == data
    assert data["benchmark"] == "pelican-complex"
    assert data["prompt_sha256"] == prompt_sha256(PELICAN_COMPLEX_PROMPT)
    assert data["mode"] == "model"
    assert data["model"] == "openai:test-model"
    assert data["thinking"] == "low"
    assert data["status"] == "finished"
    assert data["valid"] is True
    assert data["ok"] is True
    assert data["problems"] == []
    assert data["seconds"] == 125.4
    assert data["first_token_seconds"] == 31.2
    assert data["usage"]["output_tokens"] == 45000
    assert data["svg"]["source"] == "reply"
    assert data["svg"]["documents"] == 1
    assert data["svg"]["truncated"] is False
    assert data["score"]["percent"] == 100.0
    assert data["comparison"] is None
    assert data["contact"] == []
    assert data["copied_reference"] is False
    assert data["notes"] == ["PELICAN_COMPLEX_REFS is not set: the score has no comparison."]


def test_the_data_of_a_void_run_names_the_place_and_not_the_name() -> None:
    data = replace(live(), contact=CONTACT, copied=True).to_dict()
    assert data["valid"] is False
    assert data["ok"] is False
    assert data["contact"] == [{"kind": "reference file", "where": "tool call 1 (read), arguments"}]
    assert data["copied_reference"] is True


def test_the_data_has_no_time_before_the_first_text_when_there_was_none() -> None:
    assert replace(live(), first_token_seconds=None).to_dict()["first_token_seconds"] is None


def test_the_prompt_hash_is_the_hash_of_the_prompt() -> None:
    assert saved().prompt_sha256 == prompt_sha256(PELICAN_COMPLEX_PROMPT)
    assert len(saved().prompt_sha256) == 64


def test_a_saved_answer_is_known_by_its_model_name() -> None:
    assert saved().model == SAVED_ANSWER
    assert saved().saved
    assert not live().saved


# --- the markdown --------------------------------------------------------------------------


def test_the_markdown_of_a_run() -> None:
    text = live(thinking="high").markdown()
    assert text.startswith("# Pelican complex benchmark\n")
    assert "- Mode: `model`" in text
    assert "- Model: `openai:test-model`, thinking `high`" in text
    assert "- Status: `finished`, 125 s" in text
    assert "- Tokens: 1,200 in, 45,000 out" in text
    assert "- Prompt SHA-256: `" in text
    assert "## Score: 100.0 / 100\n" in text
    assert "| Group | Points | Possible |" in text
    assert "| validity | 14.0 | 14 |" in text
    assert "Checks without full credit" not in text
    assert text.endswith("\n")


def test_the_markdown_does_not_show_zero_tokens_when_no_count_came_back() -> None:
    text = replace(live(), usage=NO_TOKENS).markdown()
    assert "- Tokens: not reported by the provider" in text
    assert "0 in, 0 out" not in text


def test_the_markdown_of_a_saved_answer() -> None:
    text = saved().markdown()
    assert "- Source: a saved answer" in text
    assert "- Mode:" not in text


def test_the_markdown_of_a_weak_answer_lists_the_checks_that_lost_points() -> None:
    text = saved(
        "```svg\n<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'/>\n```"
    ).markdown()
    assert "### Checks without full credit" in text
    assert "| Check | Points | What was found |" in text
    assert "| `puzzle.cards` | 0.0 / 3 |" in text


def test_the_markdown_marks_a_void_score() -> None:
    text = replace(live(), contact=CONTACT).markdown()
    assert "## Score: 100.0 / 100 (void)" in text
    assert "## Notes" in text
    assert "- The run named a hidden item (reference file). The run is void." in text


def test_the_markdown_has_the_comparison_in_a_text_block(tmp_path: Path) -> None:
    report = score_text(Settings(references=str(make_references(tmp_path / "refs"))), GOOD)
    text = report.markdown()
    assert "## Comparison with the hidden references\n\n```text\nComparison with the hidden" in text
    assert text.count("```") == 2


def test_a_bar_in_the_evidence_does_not_break_the_table() -> None:
    report = saved("```svg\n<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'/>\n```")
    lost = report.score.results[0]
    marked = replace(lost, credit=0.0, evidence="one | two")
    report = replace(
        report, score=replace(report.score, results=(marked, *report.score.results[1:]))
    )
    assert f"| `{lost.id}` | 0.0 / {lost.points:g} | one \\| two |" in report.markdown()


# --- the files -----------------------------------------------------------------------------


def test_the_files_of_a_report(tmp_path: Path) -> None:
    report = live()
    folder = report.write(tmp_path / "deep" / "out")
    assert folder == tmp_path / "deep" / "out"
    assert sorted(path.name for path in folder.iterdir()) == [
        "REPORT.md",
        "candidate.svg",
        "reply.txt",
        "report.json",
    ]
    assert json.loads((folder / "report.json").read_text(encoding="utf-8")) == report.to_dict()
    assert (folder / "candidate.svg").read_text(encoding="utf-8") == report.svg
    assert (folder / "reply.txt").read_text(encoding="utf-8") == report.reply
    assert (folder / "REPORT.md").read_text(encoding="utf-8") == report.markdown()


def test_the_files_have_lf_line_ends_on_every_system(tmp_path: Path) -> None:
    folder = saved(GOOD + "\r\nlast line\r\n").write(tmp_path)
    for path in folder.iterdir():
        data = path.read_bytes()
        if path.name in ("REPORT.md", "report.json"):
            assert b"\r" not in data, path.name
    assert not (folder / "REPORT.md").read_bytes().startswith(b"\xef\xbb\xbf")


def test_no_picture_no_svg_file(tmp_path: Path) -> None:
    folder = saved("nothing to see").write(tmp_path / "out")
    assert not (folder / "candidate.svg").exists()
    assert (folder / "reply.txt").read_text(encoding="utf-8") == "nothing to see"


def test_a_folder_that_is_there_is_used(tmp_path: Path) -> None:
    (tmp_path / "out").mkdir()
    (tmp_path / "out" / "old.txt").write_text("keep", encoding="utf-8")
    saved().write(tmp_path / "out")
    assert (tmp_path / "out" / "old.txt").read_text(encoding="utf-8") == "keep"


def test_the_words_of_a_report_have_no_trace_of_a_reference(tmp_path: Path) -> None:
    folder = make_references(tmp_path / "private pictures")
    report = score_text(Settings(references=str(folder)), GOOD)
    out = report.write(tmp_path / "out")
    for path in out.iterdir():
        text = path.read_text(encoding="utf-8")
        assert "private pictures" not in text, path.name
        for name in folder.iterdir():
            assert name.name not in text, path.name
            assert name.stem not in text, path.name
