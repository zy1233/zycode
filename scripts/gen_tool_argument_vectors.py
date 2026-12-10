"""Write ``tests/conformance/tool_arguments/vectors.json`` from what pydantic does in ``pi-python``.

``pi-python`` checks the arguments of a tool call with the tool's pydantic model
(``pi_agent_core.validation.validate_tool_arguments``: ``Model.model_validate(arguments)``, lax
mode). The tool and the hooks then get the converted values (``"5"`` becomes ``5``), with every
field of the model; a call that does not pass gets ``str(ValidationError)`` as its error result.
``pi-rust`` must do the same (plan ``docs/specs/2026-12-03-pi-rust-v1-plan.md`` section 6 item 1).

Each case is one call: the tool, the arguments, and either the arguments the tool gets
(``model_dump()``) or the text of the error. The inputs try each kind of field of the models
with the values a model sends in the wrong form.

Two kinds of answer cannot be the same in ``pi-rust``, because a JSON value cannot hold them: a
float that pydantic reads as infinite or as not a number, and an integer that does not fit in
64 bits. They are in ``not_representable``, with the error that ``pi-rust`` gives.

Two tests read the file: ``tests/conformance/tool_arguments/test_tool_arguments_conformance.py``
(``pi-python``) and ``crates/zycode-acp/tests/tool_arguments_conformance.rs`` (``pi-rust``).

    .venv/bin/python scripts/gen_tool_argument_vectors.py          # write the file
    .venv/bin/python scripts/gen_tool_argument_vectors.py --check  # exit 1 if it is not current
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path
from typing import Any

import pydantic
from pi_goal_x.goal_tool import GoalCompleteParams, GoalUpdateParams
from pi_web_access.fetch_url import FetchUrlParams
from pi_web_access.web_search import WebSearchParams
from pydantic import BaseModel, ValidationError

from pi_agent_core.coding_tools.bash import BashParams
from pi_agent_core.coding_tools.edit import EditParams
from pi_agent_core.coding_tools.find import FindParams
from pi_agent_core.coding_tools.grep import GrepParams
from pi_agent_core.coding_tools.ls import LsParams
from pi_agent_core.coding_tools.read import ReadParams
from pi_agent_core.coding_tools.write import WriteParams

OUT = (
    Path(__file__).resolve().parent.parent
    / "tests"
    / "conformance"
    / "tool_arguments"
    / "vectors.json"
)

# The tools of pi-rust whose pi-python counterpart has a pydantic model.
TOOLS: dict[str, type[BaseModel]] = {
    "read": ReadParams,
    "bash": BashParams,
    "edit": EditParams,
    "write": WriteParams,
    "grep": GrepParams,
    "find": FindParams,
    "ls": LsParams,
    "goal_update": GoalUpdateParams,
    "goal_complete": GoalCompleteParams,
    "fetch_url": FetchUrlParams,
    "web_search": WebSearchParams,
}

# Values that try a field of each kind. ``None`` and the containers also try what a field
# that is not optional does with them.
COMMON = [None, [], {}, [1, "a"], {"k": [None, True]}]

STRINGS_FOR_NUMBERS = [
    "5",
    " 5",
    "5 ",
    "\t5\n",
    "\u00a05",
    "+5",
    "-5",
    "-0",
    "05",
    "1_000",
    "1__0",
    "_1",
    "1_",
    "5.0",
    "5.00",
    "-5.0",
    "1_0.0",
    "1_0.0_0",
    "5.0_",
    "5.",
    ".0",
    ".5",
    "5.5",
    "1e3",
    "1E3",
    "5e0",
    "0x10",
    "",
    " ",
    "\u0665",
    "1 0",
    "+-1",
    "--1",
    "-_1",
    "1_.5",
    "1._5",
    "1e1_0",
    "9223372036854775807",
    "-9223372036854775808",
    "18446744073709551615",
    "1.5f",
    "abc",
]
NUMBERS = [
    0,
    1,
    2,
    -1,
    5,
    5.0,
    -0.0,
    0.5,
    1.5,
    2.5,
    1e16,
    1.5e-07,
    9.2e18,
    1e19,
    -9.3e18,
    2.0**63,
    -(2.0**63),
    math.nextafter(2.0**63, 0),
    math.nextafter(-(2.0**63), 0),
    9223372036854775807,
    9223372036854775808,
    -9223372036854775808,
    18446744073709551615,
    True,
    False,
]
STRINGS_FOR_BOOLS = [
    "true",
    "True",
    "TRUE",
    "t",
    "yes",
    "Y",
    "on",
    "1",
    "false",
    "f",
    "no",
    "N",
    "off",
    "0",
    " true",
    "true ",
    "",
    "2",
    "tru",
    "1.0",
    "maybe",
]
REPRS = [
    "x" * 48,
    "x" * 49,
    "x" * 60,
    "ab'c",
    'ab"c',
    "a'b\"c",
    "a\\b",
    "é中\U0001f600",
    "\x00\t\n\r\x7f\x85\u200b\u2028\U000e0001",
    "中" * 20,
    "a" + "中" * 20,
    "é" * 25,
    "a" + "é" * 25 + "a",
    "\U0001f600" * 13,
    "a" + "\U0001f600" * 13,
    {"a": "x" * 60},
    {"b": 1, "a": [1.0, None, False, {"c": "d"}]},
    [1e16, 1.5e-07, -0.0, 100.0],
]

# Python reads these strings as floats that JSON cannot hold.
NOT_FINITE = [
    "inf",
    "-inf",
    "+inf",
    "nan",
    "-nan",
    "Infinity",
    "INF",
    "infinity",
    "1e400",
    "-1e400",
    "nan ",
]
TOO_BIG = ["99999999999999999999", "18446744073709551616", "-9223372036854775809"]


def _case(tool: str, arguments: Any) -> dict[str, Any]:
    model = TOOLS[tool]
    try:
        validated = model.model_validate(arguments)
    except ValidationError as exc:
        return {"tool": tool, "arguments": arguments, "error": str(exc)}
    return {"tool": tool, "arguments": arguments, "result": validated.model_dump()}


def _with(tool: str, base: dict[str, Any], field: str, values: list[Any]) -> list[dict]:
    return [_case(tool, {**base, field: value}) for value in values]


def _cases() -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []
    minimal = {
        "read": {"path": "a.txt"},
        "bash": {"command": "ls"},
        "edit": {"path": "a.txt", "edits": [{"oldText": "a", "newText": "b"}]},
        "write": {"path": "a.txt", "content": "x"},
        "grep": {"pattern": "p"},
        "find": {"pattern": "*.py"},
        "ls": {},
        "goal_update": {},
        "goal_complete": {"summary": "s"},
        "fetch_url": {"url": "https://example.com/"},
        "web_search": {"query": "q"},
    }
    # Each tool: what it gets for a minimal call, for no arguments, for arguments that are
    # not an object, and with a key that its model does not have.
    for tool, base in minimal.items():
        cases.append(_case(tool, base))
        cases.append(_case(tool, {}))
        cases.append(_case(tool, {**base, "extra": 1}))
        for value in ["text", 1, [], None, True]:
            cases.append(_case(tool, value))
    # Each field of each tool, with every common value and the wrong kind of value.
    for tool, base in minimal.items():
        for field in TOOLS[tool].model_fields:
            cases.extend(_with(tool, base, field, [*COMMON, "s", 3, 3.5, False]))
    # The conversions, on one field of each kind.
    cases.extend(_with("read", {"path": "a"}, "limit", [*STRINGS_FOR_NUMBERS, *NUMBERS]))
    cases.extend(_with("bash", {"command": "ls"}, "timeout", [*STRINGS_FOR_NUMBERS, *NUMBERS]))
    cases.extend(_with("grep", {"pattern": "p"}, "ignoreCase", [*STRINGS_FOR_BOOLS, *NUMBERS]))
    cases.extend(_with("fetch_url", {"url": "u"}, "extract_text", [*STRINGS_FOR_BOOLS, *NUMBERS]))
    cases.extend(
        _with(
            "web_search",
            {"query": "q"},
            "max_results",
            [0, 1, 20, 21, "0", " 21 ", "7", 5.0, 0.0, True, False, -3, "x"],
        )
    )
    cases.extend(_with("read", {"path": "a"}, "path", ["", "a b", 7, 7.5, True]))
    # The Literal field of goal_update: only the exact strings pass.
    cases.extend(
        _with(
            "goal_update",
            {"step_index": 0},
            "status",
            [
                *("pending", "in_progress", "done", "blocked"),
                *("DONE", "Done", " done", "done ", "finished", "in-progress", ""),
                *(0, 1, True, 1.0, ["done"]),
            ],
        )
    )
    cases.extend(
        _with(
            "goal_update",
            {"description": "d"},
            "step_index",
            ["0", " 2 ", "-1", "1.0", "x", 0, 0.0, 1.5, -1, True],
        )
    )
    # The list of replacements of edit.
    cases.extend(
        _with(
            "edit",
            {"path": "a"},
            "edits",
            [
                [],
                [{}],
                [None],
                [[]],
                ["x"],
                [{"oldText": 1, "newText": "b"}],
                [{"oldText": "a"}, "x", {"newText": "b", "oldText": "a", "more": 1}],
                [{"oldText": "a", "newText": "b"}, {"oldText": "c", "newText": "d"}],
                {"oldText": "a", "newText": "b"},
                "a",
            ],
        )
    )
    # How an input is written in the error text: repr, and the cut of a long one.
    cases.extend(_with("read", {"path": "a"}, "limit", REPRS))
    cases.append(_case("read", {"limit": [1], "offset": "x", "zzz": "中" * 30}))
    return cases


def _rust_error(tool: str, field: str, value: str, kind: str, message: str) -> str:
    """The error that pi-rust gives where pydantic's value has no JSON form."""
    model = TOOLS[tool].__name__
    shown = repr(value)
    return (
        f"1 validation error for {model}\n{field}\n  {message} "
        f"[type={kind}, input_value={shown}, input_type=str]\n"
        f"    For further information visit https://errors.pydantic.dev/{_docs()}/v/{kind}"
    )


def _not_representable() -> list[dict[str, Any]]:
    out = []
    for value in NOT_FINITE:
        got = BashParams.model_validate({"command": "ls", "timeout": value}).timeout
        assert got is not None and not math.isfinite(got), value
        out.append(
            {
                "tool": "bash",
                "arguments": {"command": "ls", "timeout": value},
                "python": repr(got),
                "rust_error": _rust_error(
                    "bash", "timeout", value, "finite_number", "Input should be a finite number"
                ),
            }
        )
    for value in TOO_BIG:
        got = ReadParams.model_validate({"path": "a", "limit": value}).limit
        assert got is not None and not -(2**63) <= got < 2**64, value
        out.append(
            {
                "tool": "read",
                "arguments": {"path": "a", "limit": value},
                "python": repr(got),
                "rust_error": _rust_error(
                    "read",
                    "limit",
                    value,
                    "int_parsing_size",
                    "Unable to parse input string as an integer, exceeded maximum size",
                ),
            }
        )
    return out


def _docs() -> str:
    return ".".join(pydantic.VERSION.split(".")[:2])


def build() -> str:
    """The text of vectors.json."""
    vectors = {
        "version": 1,
        "description": (
            "The arguments of a tool call as pi-python checks them: Model.model_validate "
            "(pydantic, lax mode). result: the arguments the tool and the hooks get "
            "(model_dump(): every field, converted). error: str(ValidationError), the text the "
            "model gets. Made with scripts/gen_tool_argument_vectors.py; consumers: "
            "tests/conformance/tool_arguments/test_tool_arguments_conformance.py and "
            "crates/zycode-acp/tests/tool_arguments_conformance.rs."
        ),
        "pydantic": pydantic.VERSION,
        "docs_version": _docs(),
        "tools": {name: model.__name__ for name, model in TOOLS.items()},
        "cases": _cases(),
        "not_representable": _not_representable(),
    }
    return json.dumps(vectors, ensure_ascii=False, indent=1) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--check", action="store_true", help="do not write; exit 1 if the file is not current"
    )
    args = parser.parse_args()
    text = build()
    if args.check:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != text:
            print(f"{OUT} is not current: run {Path(__file__).name}", file=sys.stderr)
            return 1
        print(f"{OUT.name} is current")
        return 0
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
