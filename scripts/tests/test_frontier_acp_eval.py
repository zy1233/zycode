"""``scripts/frontier_acp_eval.py``: the multi-agent modes of ``pi-python`` and the tokens of
sub-agents (``docs/specs/2026-12-21-swarm-v1-design.md`` section 6)."""

from __future__ import annotations

import importlib.util
import json
import tomllib
from pathlib import Path
from typing import Any

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "frontier_acp_eval.py"


@pytest.fixture(scope="module")
def mod():
    spec = importlib.util.spec_from_file_location("frontier_acp_eval", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _session(home: Path, entries: list[dict[str, Any]]) -> None:
    folder = home / "sessions" / "x"
    folder.mkdir(parents=True)
    lines = [json.dumps({"type": "message", "message": m}) for m in entries]
    (folder / "s.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")


def _assistant(tool: str | None, total: int, cost: float) -> dict[str, Any]:
    content = [{"type": "toolCall", "id": "c", "name": tool, "arguments": {}}] if tool else []
    return {
        "role": "assistant",
        "content": content,
        "usage": {"input": total - 10, "output": 10, "totalTokens": total, "cost": {"total": cost}},
    }


def test_sub_agent_usage_is_counted_apart_and_in_the_total(mod, tmp_path: Path) -> None:
    swarm_details = {
        "usage": {"input": 900, "output": 100, "totalTokens": 1000, "costTotal": 0.5},
        "tasks": [{"id": "t1"}, {"id": "t2"}],
        "workers": 2,
        "verdicts": [{"verdict": "FAIL"}, {"verdict": "PASS"}],
        "durationMs": 1234,
    }
    _session(
        tmp_path,
        [
            _assistant("swarm", 100, 0.01),
            {"role": "toolResult", "toolName": "swarm", "details": swarm_details},
            _assistant("task", 50, 0.01),
            {
                "role": "toolResult",
                "toolName": "task",
                "details": {"usage": {"totalTokens": 30, "input": 20, "output": 10}},
            },
            # Not a sub-agent tool: its details are not usage of other model calls.
            {"role": "toolResult", "toolName": "bash", "details": {"usage": {"totalTokens": 7}}},
            _assistant(None, 20, 0.0),
        ],
    )
    stats, _ = mod.session_stats(tmp_path)

    assert stats["total_tokens"] == 170
    assert stats["subagent_total_tokens"] == 1030
    assert stats["all_total_tokens"] == 1200
    assert stats["all_cost_usd"] == pytest.approx(0.52)
    assert stats["tool_calls"] == {"swarm": 1, "task": 1}
    assert stats["no_action_turns"] == 1  # the last turn only: task and swarm act
    assert stats["swarm"] == [
        {
            "tasks": 2,
            "workers": 2,
            "verdicts": ["FAIL", "PASS"],
            "cancelled": False,
            "duration_ms": 1234,
        }
    ]


def test_each_mode_adds_valid_toml_and_only_its_lines(mod) -> None:
    base = '[model]\nprovider = "deepseek"\nid = "deepseek-chat"\n'
    tables = {mode: tomllib.loads(f"{base}\n{lines}") for mode, lines in mod.MODES.items()}
    assert tables["single"]["task"] == {"enabled": False}
    assert "task" not in tables["task"] and "swarm" not in tables["task"]
    assert tables["swarm"]["task"] == {"enabled": False}
    assert tables["swarm"]["swarm"] == {"enabled": True}
    assert tables["swarm-forced"]["task"] == {"enabled": False}
    assert "swarm" not in tables["swarm-forced"]
    assert all(table["model"] == tables["task"]["model"] for table in tables.values())


def test_the_forced_mode_sends_the_task_with_slash_swarm(mod) -> None:
    # Pilots of 2026-12-21: two models did not call `swarm` on a hard task by themselves. The
    # forced mode asks for a swarm as the user does, with `/swarm <job>`.
    assert set(mod.MODE_COMMAND) == {"swarm-forced"}
    text = "Fix the bug in parser.py.\n\n<environment_info>\npython 3.12\n</environment_info>"
    for agent in ("pi-python:swarm-forced", "pi-rust:swarm-forced"):
        assert mod.with_mode_command(agent, text) == f"/swarm {text}", agent
    for agent in ("pi-python", "pi-python:single", "pi-python:task", "pi-python:swarm", "pi-rust"):
        assert mod.with_mode_command(agent, text) == text, (
            f"{agent}: only the forced mode may change the task text, or the modes differ in "
            "more than the tools"
        )


def test_the_recorded_sentence_is_the_one_of_the_engines(mod) -> None:
    from pi_dynamic_workflows.swarm import COMMAND_INSTRUCTION

    assert mod.SWARM_COMMAND_SENTENCE == COMMAND_INSTRUCTION


def test_the_forced_mode_is_an_agent_of_each_engine(mod) -> None:
    assert "pi-python:swarm-forced" in mod.AGENTS and "pi-rust:swarm-forced" in mod.AGENTS
    assert mod.agent_dir("pi-python:swarm-forced") == "pi-python-swarm-forced"


def test_mode_names_make_folders_and_container_names_without_a_colon(mod) -> None:
    assert mod.agent_dir("pi-python:swarm") == "pi-python-swarm"
    assert mod.agent_dir("pi-rust") == "pi-rust"
    assert "pi-rust:swarm" in mod.AGENTS and "pi-python:single" in mod.AGENTS


def test_summary_pairs_the_three_modes(mod, tmp_path: Path) -> None:
    agents = ["pi-python:single", "pi-python:task", "pi-python:swarm"]
    records = []
    for task_id, passes in (("a", (True, True, False)), ("b", (False, True, True))):
        for agent, passed in zip(agents, passes, strict=True):
            records.append(
                {
                    "id": task_id,
                    "run": 1,
                    "agent": agent,
                    "suite": "terminal-bench",
                    "status": "success" if passed else "failure",
                    "success": passed,
                    "turns": 3,
                    "total_tokens": 100,
                    "subagent_total_tokens": 400 if agent.endswith("swarm") else 0,
                    "all_total_tokens": 500 if agent.endswith("swarm") else 100,
                    "all_cost_usd": 0.1,
                    "tool_calls": {"swarm": 1} if agent.endswith("swarm") else {},
                    "swarm": [{"verdicts": ["PASS"]}] if agent.endswith("swarm") else [],
                }
            )
    summary = mod.summarize(records, agents, 2)

    swarm = summary["agents"]["pi-python:swarm"]
    assert (swarm["passed"], swarm["valid"]) == (1, 2)
    assert swarm["mean_all_tokens"] == 500.0
    assert swarm["trials_calling_swarm"] == 2 and swarm["swarm_pass_verdicts"] == 2
    assert summary["agents"]["pi-python:task"]["passed"] == 2
    text = mod.render(summary)
    assert "mean tokens (all)" in text and "pi-python:swarm" in text
