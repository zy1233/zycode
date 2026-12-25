"""Plan mode (``pi_agent_cli.plan_mode``): the rules, the plan and the texts.

The rules run the table ``tests/conformance/plan_mode/rules.json``, which ``pi-rust`` runs too;
the texts are the ones of ``crates/zycode-acp/src/plan.rs``.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path
from typing import Any

import pytest
from pydantic import ValidationError

from pi_agent_cli import plan_mode
from pi_agent_cli.plan_mode import (
    Change,
    PlanCall,
    PlanContext,
    PlanHost,
    PlanState,
    PlanVerdict,
    Submitted,
    approved_text,
    create_plan_tools,
    decide,
    entry_data,
    is_pdd_check,
    open_questions,
    parse_command,
    plan_status,
    question,
    question_options,
    read_submission,
    save_plan,
)

ROOT = Path(__file__).resolve().parents[3]
TABLE = ROOT / "tests" / "conformance" / "plan_mode" / "rules.json"
RUST = ROOT / "crates" / "zycode-acp" / "src" / "plan.rs"
BASES = ("ask", "auto", "always-approve")


@pytest.fixture(scope="module")
def table() -> dict[str, Any]:
    return json.loads(TABLE.read_text(encoding="utf-8"))


@pytest.fixture
def project(tmp_path: Path) -> Path:
    root = (tmp_path / "project").resolve()
    (root / "src").mkdir(parents=True)
    (root / "plans").mkdir()
    (root / "src" / "lib.rs").write_bytes(b"fn a() {}\n")
    return root


def _name(verdict: PlanVerdict) -> str:
    if verdict.kind != "refuse":
        return verdict.kind
    return {
        plan_mode.REFUSED_EDIT: "refuse:edit",
        plan_mode.REFUSED_SUBAGENT_EDIT: "refuse:subagent_edit",
        plan_mode.REFUSED_SWARM: "refuse:swarm",
        plan_mode.REFUSED_REMEMBER: "refuse:remember",
    }[verdict.text]


def test_the_rules_are_those_of_the_shared_table(table: dict[str, Any], project: Path):
    assert len(table["rules"]) > 200
    for row in table["rules"]:
        verdict = decide(
            PlanCall(row["name"], row["args"], row["harmless"], row["subagent"]),
            PlanContext(
                cwd=str(project),
                pdd=row["pdd"],
                base=row["base"],
                allowed=frozenset(str(project / path) for path in row["allowed"]),
            ),
        )
        assert _name(verdict) == row["expect"], row
        if verdict.kind == "ask":
            assert verdict.note == row["note"], row
            expected = str(project / row["file"]) if "file" in row else None
            assert verdict.file == expected, row


def test_pdd_checks_statuses_and_open_questions_are_those_of_the_shared_table(
    table: dict[str, Any],
):
    for command in table["pdd_checks"]["yes"]:
        assert is_pdd_check(command), command
    for command in table["pdd_checks"]["no"]:
        assert not is_pdd_check(command), command
    for text, expected in table["statuses"]:
        assert plan_status(text) == expected, text
    for text, items in table["open_questions"]:
        assert open_questions(text) == items, text


@pytest.mark.skipif(sys.platform == "win32", reason="links need a right on Windows")
def test_a_link_in_plans_does_not_open_the_source_files(project: Path):
    (project / "plans" / "a.md").symlink_to(project / "src" / "lib.rs")
    (project / "plans" / "b.md").symlink_to(project / "src" / "new.rs")
    context = PlanContext(cwd=str(project), pdd=True, base="always-approve")
    for path, target in (("plans/a.md", "src/lib.rs"), ("plans/b.md", "src/new.rs")):
        verdict = decide(PlanCall("write", {"path": path}), context)
        assert verdict == PlanVerdict(
            "ask", note=plan_mode.NOTE_CONTRACT, file=str(project / target)
        )


def test_a_submission_has_one_of_plan_and_path_and_the_file_is_in_plans(project: Path):
    cwd = str(project)
    (project / "plans" / "a.md").write_bytes(b"Status: ready to prove\n\n# A\n")
    (project / "plans" / "none.md").write_bytes(b"# No status\n")
    (project / "plans" / "empty.md").write_bytes(b" \n")
    (project / "notes.md").write_bytes(b"Status: ready to prove\n")
    assert read_submission("", "plans/a.md", cwd, True) == Submitted(
        "Status: ready to prove\n\n# A\n", "plans/a.md", "ready"
    )
    # No status line in a plan file: it is not ready.
    assert read_submission("", "plans/none.md", cwd, True).status == "draft"
    # Text that says it is ready is not: only a file of ``plans/`` can be.
    assert read_submission("Status: ready to prove\n", "", cwd, True).status == "plain"
    for plan, path, pdd in (
        ("", "", True),
        ("  ", "", True),
        ("a", "plans/a.md", True),
        ("", "plans/a.md", False),
        ("", "notes.md", True),
        ("", "plans/../notes.md", True),
        ("", "plans/missing.md", True),
        ("", "plans/empty.md", True),
        ("", "plans", True),
        ("x" * (plan_mode.MAX_PLAN_CHARS + 1), "", False),
    ):
        with pytest.raises(ValueError):
            read_submission(plan, path, cwd, pdd)
    assert read_submission("x" * plan_mode.MAX_PLAN_CHARS, "", cwd, False)


OPEN = "Status: ready to prove\n## Decisions\n- Half up? Assumes yes.\n"


@pytest.mark.parametrize("base", BASES)
@pytest.mark.parametrize(
    ("submitted", "pdd", "label"),
    [
        (Submitted("p", None, "plain"), False, "Start implementing"),
        (Submitted("p", None, "plain"), True, "Implement it, then check it with PDD Kit"),
        (Submitted("p", "plans/a.md", "ready"), True, "Prove this plan"),
        (Submitted(OPEN, "plans/a.md", "ready"), True, "Prove it with these assumptions"),
        (Submitted("p", "plans/a.md", "draft"), True, "Implement it, do not prove it"),
    ],
)
def test_the_buttons_follow_the_state_of_the_plan(submitted, pdd, label, base):
    options = question_options(question(submitted, "p.md", pdd, base))
    assert options[0] == ("approve-plan", label, "allow_once")
    # A client with one Allow button has one choice.
    assert [kind for _, _, kind in options].count("allow_once") == 1
    assert ("approve-plan-auto" in [i for i, _, _ in options]) == (base == "ask")
    assert options[-1][2] == "reject_once"


def test_the_question_shows_the_open_questions_and_the_changed_files():
    shown = question(
        Submitted(OPEN, "plans/a.md", "ready"),
        "plans/a.md",
        True,
        "ask",
        [Change("src/lib.rs", 3, 1)],
    )
    assert "assumes an answer):**\n\n- Half up? Assumes yes." in shown.markdown
    assert shown.markdown.endswith("- `src/lib.rs` +3 -1")
    assert shown.raw_input == {"path": "plans/a.md", "plan": shown.markdown}


def test_only_a_ready_plan_is_a_request_to_prove():
    ready = approved_text(Submitted("p", "plans/a.md", "ready"), "plans/a.md", True)
    assert "asked to prove `plans/a.md`" in ready and "pdd-prove" in ready
    draft = approved_text(Submitted("p", "plans/a.md", "draft"), "plans/a.md", True)
    assert "do not record `approved`" in draft and "pdd-prove" not in draft
    plain = approved_text(Submitted("p", None, "plain"), "/h/plans/s-1.md", False)
    assert "/h/plans/s-1.md" in plain and "PDD" not in plain
    assert "pdd-kit-manual" in approved_text(Submitted("p", None, "plain"), None, True)


def test_the_changes_are_the_files_that_differ_from_before_plan_mode(project: Path):
    plan = PlanState()
    plan.set(True)
    lib, new, same = (project / name for name in ("src/lib.rs", "src/new.rs", "x"))
    for file in (lib, new, same):
        plan.note_change(str(file))
    lib.write_bytes(b"fn a() {}\nfn b() {}\n")
    # The second change does not move the starting point.
    plan.note_change(str(lib))
    lib.write_bytes(b"fn c() {}\nfn b() {}\n")
    new.write_bytes(b"one\ntwo\n")
    assert plan.changes(str(project)) == [Change("src/lib.rs", 2, 1), Change("src/new.rs", 2, 0)]
    plan.allow_file(str(lib))
    plan.set(False)
    plan.set(True)
    assert plan.changes(str(project)) == [] and plan.allowed == frozenset()


def test_the_last_entry_of_the_file_says_if_plan_mode_is_on():
    class _Entry:
        customType = plan_mode.ENTRY_TYPE

        def __init__(self, data: Any) -> None:
            self.data = data

    assert not PlanState.restored([]).on
    on = PlanState.restored([object(), _Entry(entry_data(False)), _Entry(entry_data(True))])
    assert on.on and on.was_restored
    assert not PlanState.restored([_Entry(entry_data(True)), _Entry(entry_data(False))]).on
    assert not PlanState.restored([_Entry({"on": "yes"})]).on


def test_a_saved_plan_never_replaces_another(tmp_path: Path):
    first = save_plan(tmp_path, "s", "one\r\n")
    second = save_plan(tmp_path, "s", "two")
    assert first == tmp_path / "plans" / "s-1.md"
    assert first.read_bytes() == b"one\r\n"
    assert second is not None and second.read_bytes() == b"two"


def test_the_command_takes_a_task_on_and_off():
    assert parse_command("  ") == ("usage", "")
    assert parse_command(" ON ") == ("on", "")
    assert parse_command("off") == ("off", "")
    assert parse_command(" off by one ") == ("task", "off by one")


def test_the_prompt_lines_of_the_tools_follow_the_state():
    async def unused(*args: Any) -> Any:
        raise AssertionError

    state = PlanState()
    enter, submit = create_plan_tools(PlanHost(state, enter=unused, submit=unused))
    assert enter.prompt_guidelines == [plan_mode.ENTER_GUIDELINE]
    assert submit.prompt_guidelines == []
    state.set(True)
    assert submit.prompt_guidelines == [plan_mode.MODE_GUIDELINE]
    state.pdd = True
    assert submit.prompt_guidelines == [plan_mode.MODE_GUIDELINE, plan_mode.MODE_GUIDELINE_PDD]
    state.set(False)
    assert submit.prompt_guidelines == []
    for tool in (enter, submit):
        # Not asked about in any mode, and nothing runs at the same time.
        assert tool.annotations == {"destructiveHint": False, "openWorldHint": False}
        assert tool.execution_mode == "sequential"
    with pytest.raises(ValidationError):
        plan_mode.EnterPlanParams(reason="x" * 201)


def test_the_pi_rust_port_has_the_same_texts():
    if not RUST.is_file():
        pytest.skip("no crates folder next to this package")
    source = RUST.read_text(encoding="utf-8")
    constants = {
        name: value.replace('\\"', '"')
        for name, value in re.findall(r'pub const ([A-Z_]+): &str =\s*"((?:[^"\\]|\\.)*)";', source)
    }
    assert len(constants) >= 35
    for name, value in constants.items():
        assert getattr(plan_mode, name) == value, name
    assert f"MAX_PLAN_CHARS: usize = {plan_mode.MAX_PLAN_CHARS:_};" in source
    # The texts that are not constants: every literal of the module that is a sentence.
    ours = Path(plan_mode.__file__).read_text(encoding="utf-8")
    joined = re.sub(r'"\s*\n\s*f?"', "", ours).replace("{submitted.pdd_path}", "{plan}")
    for text in (
        "Give `plan` or `path`, not both.",
        "`path` must be a `.md` file in the `plans/` folder of the project.",
        "The user asked to prove `{plan}` under its recorded assumptions. Plan mode is off. "
        "Record `approved` for this plan with `pdd-kit tool progress record`, then go on with "
        "the `pdd-prove` skill.",
        "The user approved implementing `{plan}`. This is not a request to prove it: its status "
        "is not `ready to prove`, so do not record `approved` and do not call anything proven. "
        "Plan mode is off. Implement the plan, run the tests and the checks, and say which "
        "guarantees are only tested.",
        "The user approved the plan. Plan mode is off. Implement it now.",
        " After that, check the code with PDD Kit: start with the `pdd-kit-manual` skill, run "
        "its tests and checks, and say what is proven and what is only tested.",
        "Plan this task. Do not implement it before I approve the plan.",
        "Plan (draft: not reviewed or not checked)",
        "**Open questions (the plan assumes an answer):**",
        "**Files changed in Plan mode{since}:**",
    ):
        assert text in source, text
        assert text in joined, text
