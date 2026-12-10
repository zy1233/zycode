"""The arguments of a tool call as pi-python checks them, against the shared vectors.

The agent loop gives the hooks and the tool ``validate_tool_arguments(tool, call)``: the tool's
pydantic model in lax mode. A call that does not pass gets ``str(ValidationError)``. Each case
goes through the tools as pi-python builds them (the built-in tools and those of ``pi-goal-x``
and ``pi-web-access``), so a change of a model shows here.

``scripts/gen_tool_argument_vectors.py`` writes the file; the Rust consumer is
``crates/zycode-acp/tests/tool_arguments_conformance.rs`` (plan
``docs/specs/2026-12-03-pi-rust-v1-plan.md`` section 6 item 1).
"""

from __future__ import annotations

import json
import re
from pathlib import Path
from typing import Any

import pytest
from pi_goal_x.goal_state import GoalState
from pi_goal_x.goal_tool import create_goal_complete_tool, create_goal_update_tool
from pi_web_access.fetch_url import create_fetch_url_tool
from pi_web_access.web_search import create_web_search_tool
from pydantic import ValidationError

from pi_agent_core.coding_tools import create_all_tools
from pi_agent_core.types import AgentTool
from pi_agent_core.validation import validate_tool_arguments

REPO = Path(__file__).resolve().parents[3]
VECTORS = json.loads((Path(__file__).parent / "vectors.json").read_text(encoding="utf-8"))
# The links of the error text name the pydantic that runs; the vectors name the pinned one.
LINK = re.compile(r"https://errors\.pydantic\.dev/[0-9.]+/v/")


def _tools(cwd: Path) -> dict[str, AgentTool]:
    tools: dict[str, AgentTool] = dict(create_all_tools(str(cwd)))
    goal = GoalState()
    for tool in (
        create_goal_update_tool(goal),
        create_goal_complete_tool(goal),
        create_web_search_tool(),
        create_fetch_url_tool(),
    ):
        tools[tool.name] = tool
    return tools


@pytest.fixture(scope="module")
def tools(tmp_path_factory: pytest.TempPathFactory) -> dict[str, AgentTool]:
    return _tools(tmp_path_factory.mktemp("tools"))


def _check(tool: AgentTool, arguments: Any) -> tuple[str, Any]:
    call = {"type": "toolCall", "id": "call-1", "name": tool.name, "arguments": arguments}
    try:
        validated = validate_tool_arguments(tool, call)
    except ValidationError as error:
        return "error", LINK.sub("<link>/", str(error))
    return "result", validated.model_dump()


def test_the_vectors_have_no_part_without_a_consumer() -> None:
    assert set(VECTORS) == {
        *("version", "description", "pydantic", "docs_version", "tools", "cases"),
        "not_representable",
    }


def test_the_vectors_are_of_the_pinned_pydantic() -> None:
    constraints = (REPO / "packaging" / "agent" / "constraints.txt").read_text(encoding="utf-8")
    pinned = re.search(r"^pydantic==(\S+)$", constraints, re.MULTILINE)
    assert pinned is not None
    assert VECTORS["pydantic"] == pinned.group(1)
    assert VECTORS["docs_version"] == ".".join(pinned.group(1).split(".")[:2])


def test_every_tool_with_a_model_has_vectors(tools: dict[str, AgentTool]) -> None:
    assert VECTORS["tools"] == {name: tool.parameters.__name__ for name, tool in tools.items()}


@pytest.mark.parametrize(
    "case",
    VECTORS["cases"],
    ids=[f"{n}-{case['tool']}" for n, case in enumerate(VECTORS["cases"])],
)
def test_pydantic_gives_what_the_vectors_say(
    tools: dict[str, AgentTool], case: dict[str, Any]
) -> None:
    kind, got = _check(tools[case["tool"]], case["arguments"])
    if "result" in case:
        assert (kind, got) == ("result", case["result"])
    else:
        assert (kind, got) == ("error", LINK.sub("<link>/", case["error"]))


@pytest.mark.parametrize("case", VECTORS["not_representable"])
def test_what_json_cannot_hold_passes_in_python(
    tools: dict[str, AgentTool], case: dict[str, Any]
) -> None:
    # pi-python takes these; pi-rust answers with ``rust_error`` (a JSON value cannot hold
    # the number). The vectors say which they are, so that the list stays true.
    kind, got = _check(tools[case["tool"]], case["arguments"])
    assert kind == "result"
    field = next(key for key in case["arguments"] if key not in ("command", "path"))
    assert repr(got[field]) == case["python"]
