"""The two eval tasks: how to take the feature out of a tree, and how to grade it.

Each ``remove_*`` function turns a copy of the repository into the state before the feature,
and scrubs the lines of documentation that describe the solution (equally in every
condition). The hidden tests are the tests of the original pull request; the probes are
stress tests written for this eval.
"""

from __future__ import annotations

import ast
import re
from dataclasses import dataclass
from pathlib import Path

HERE = Path(__file__).resolve().parent / "tasks"


def _edit(path: Path, old: str, new: str, *, count: int = 1) -> None:
    text = path.read_text(encoding="utf-8")
    if text.count(old) != count:
        raise RuntimeError(f"{path}: expected {count} of {old[:60]!r}, found {text.count(old)}")
    path.write_text(text.replace(old, new), encoding="utf-8")


def _drop_line_containing(path: Path, needle: str) -> None:
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    kept = [line for line in lines if needle not in line]
    if len(kept) != len(lines) - 1:
        raise RuntimeError(f"{path}: expected one line with {needle!r}")
    path.write_text("".join(kept), encoding="utf-8")


def _drop_functions(path: Path, names: set[str]) -> None:
    """Remove top-level test functions (with their decorators) by name."""
    text = path.read_text(encoding="utf-8")
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    spans = []
    for node in tree.body:
        if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef) and node.name in names:
            start = min([node.lineno, *[d.lineno for d in node.decorator_list]]) - 1
            spans.append((start, node.end_lineno))
    if len(spans) != len(names):
        raise RuntimeError(f"{path}: found {len(spans)} of {sorted(names)}")
    for start, end in sorted(spans, reverse=True):
        del lines[start:end]
    path.write_text("".join(lines), encoding="utf-8")


def _scrub_sentence(path: Path, start: str, end: str) -> None:
    text = path.read_text(encoding="utf-8")
    i = text.index(start)
    j = text.index(end, i) + len(end)
    path.write_text(text[:i] + text[j:].lstrip(" "), encoding="utf-8")


# --- t1: --version -------------------------------------------------------------------------


def remove_t1(repo: Path) -> None:
    main = repo / "packages/pi-agent-cli/pi_agent_cli/__main__.py"
    _drop_line_containing(main, "`python -m pi_agent_cli --version`")
    _edit(
        main,
        '    src.add_argument(\n        "--version",\n        action="store_true",\n'
        '        help="Print the name and the version of this agent, then exit.",\n    )\n',
        "",
    )
    _edit(
        main,
        "    if args.version:\n"
        "        # Before anything reads the home: no config, no `local.env`, no setup,"
        " no network.\n"
        '        print(f"{_AGENT_INFO.name} {_AGENT_INFO.version}")\n'
        "        raise SystemExit(0)\n",
        "",
    )
    _edit(
        main,
        "from pi_agent_cli.agent import _AGENT_INFO, PiAcpAgent",
        "from pi_agent_cli.agent import PiAcpAgent",
    )
    (repo / "packages/pi-agent-cli/tests/test_cli_version.py").unlink()
    _drop_line_containing(repo / "packages/pi-agent-cli/README.md", "pi_agent_cli --version")
    _drop_line_containing(repo / "CHANGELOG.md", "**`--version` for the agent (`pi-agent-cli`)**")


def scrub_t1_text(cli_agents: Path) -> None:
    if cli_agents.exists():
        _drop_line_containing(cli_agents, "| Version | `python -m pi_agent_cli --version`")


# --- t2: the typed /skill line --------------------------------------------------------------

T2_TESTS = {
    "packages/pi-agent-harness/tests/test_harness_h4_resources_env.py": {
        "test_skill_invocation_command_reads_back_what_format_skill_invocation_wrote",
        "test_skill_invocation_command_ignores_text_that_is_not_an_invocation",
    },
    "packages/pi-agent-cli/tests/test_session_list.py": {
        "test_title_of_a_prompt_that_ran_a_skill_is_the_line_the_user_typed",
    },
    "packages/pi-agent-cli/tests/test_acp_agent.py": {
        "test_a_skill_prompt_shows_as_the_typed_line_in_the_list_and_in_the_replay",
    },
}


def remove_t2(repo: Path) -> None:
    skills = repo / "packages/pi-agent-harness/pi_agent_harness/skills.py"
    _scrub_sentence(
        skills,
        "# What ``format_skill_invocation`` writes, read back:",
        "    return command\n\n\n",
    )
    init = repo / "packages/pi-agent-harness/pi_agent_harness/__init__.py"
    _edit(init, "    skill_invocation_command,\n", "")
    _edit(init, '    "skill_invocation_command",\n', "")
    events = repo / "packages/pi-agent-cli/pi_agent_cli/events.py"
    _edit(events, "from pi_agent_harness.skills import skill_invocation_command\n", "")
    _edit(events, "text_block(skill_invocation_command(text) or text)", "text_block(text)", count=2)
    _edit(
        events,
        "            # A prompt that ran a skill is stored with the text of the skill. The replay\n"
        "            # shows the line that the user typed, as the client showed it"
        " the first time.\n",
        "",
    )
    listing = repo / "packages/pi-agent-cli/pi_agent_cli/session_list.py"
    _edit(listing, "from pi_agent_harness.skills import skill_invocation_command\n", "")
    _edit(
        listing,
        "    # A prompt that ran a skill is stored with the text of the skill. The title shows\n"
        "    # the line that the user typed (``/skill:<name> args``).\n"
        "    return _normalize_title(skill_invocation_command(text) or text) or None",
        "    return _normalize_title(text) or None",
    )
    for rel, names in T2_TESTS.items():
        _drop_functions(repo / rel, names)
    _edit(
        repo / "packages/pi-agent-harness/tests/test_harness_h4_resources_env.py",
        "    skill_invocation_command,\n",
        "",
    )
    _scrub_sentence(
        repo / "CHANGELOG.md",
        "The chat list and the replay of a loaded chat show the line",
        "the model reads the same text as before",
    )


def scrub_t2_text(cli_agents: Path) -> None:
    if cli_agents.exists():
        _scrub_sentence(
            cli_agents,
            "The chat stores the expanded text, so the chat list",
            "a round-trip test holds the two together).",
        )


@dataclass(frozen=True)
class Task:
    name: str
    remove: object
    scrub_text: object
    # (source file under tasks/<name>/, destination in the repo, pytest -k selection or None)
    hidden: tuple[tuple[str, str, str | None], ...]
    probe: tuple[str, str]
    # Test folders whose tests must still pass (regression).
    regression: tuple[str, ...]

    @property
    def folder(self) -> Path:
        return HERE / self.name

    @property
    def prompt(self) -> str:
        return (self.folder / "task.md").read_text(encoding="utf-8")


_T2_K = " or ".join(sorted(n for names in T2_TESTS.values() for n in names))

TASKS = {
    "t1_version": Task(
        name="t1_version",
        remove=remove_t1,
        scrub_text=scrub_t1_text,
        hidden=(
            (
                "hidden_test_cli_version.py",
                "packages/pi-agent-cli/tests/test_zz_hidden_cli_version.py",
                None,
            ),
        ),
        probe=("probe_test_version.py", "packages/pi-agent-cli/tests/test_zz_probe_version.py"),
        regression=("packages/pi-agent-cli/tests", "packages/pi-agent-harness/tests"),
    ),
    "t2_skill_line": Task(
        name="t2_skill_line",
        remove=remove_t2,
        scrub_text=scrub_t2_text,
        hidden=(
            (
                "hidden_harness_h4.py",
                "packages/pi-agent-harness/tests/test_zz_hidden_h4.py",
                _T2_K,
            ),
            (
                "hidden_session_list.py",
                "packages/pi-agent-cli/tests/test_zz_hidden_session_list.py",
                _T2_K,
            ),
            (
                "hidden_acp_agent.py",
                "packages/pi-agent-cli/tests/test_zz_hidden_acp_agent.py",
                _T2_K,
            ),
        ),
        probe=(
            "probe_test_skill_line.py",
            "packages/pi-agent-cli/tests/test_zz_probe_skill_line.py",
        ),
        regression=("packages/pi-agent-cli/tests", "packages/pi-agent-harness/tests"),
    ),
}

assert all(re.fullmatch(r"t\d_\w+", name) for name in TASKS)
