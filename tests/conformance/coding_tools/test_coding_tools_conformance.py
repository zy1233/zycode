"""7 built-in coding tools & Invariant 8 annotations conformance tests (Phase 0)."""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path
from typing import Any

import pytest

from pi_agent_core.coding_tools import ALL_TOOL_NAMES, create_all_tools
from pi_agent_core.coding_tools.bash import BashLimits, create_bash_tool, get_shell_config
from pi_agent_core.validation import validate_tool_arguments

DIR = Path(__file__).resolve().parent
VECTORS = json.loads((DIR / "vectors.json").read_text(encoding="utf-8"))


def _text(result: object) -> str:
    blocks = getattr(result, "content", None) or []
    return "".join(
        str(b.get("text", "") if isinstance(b, dict) else getattr(b, "text", "")) for b in blocks
    )


async def _call(tool: Any, call_id: str, raw_args: dict[str, Any]) -> Any:
    validated = validate_tool_arguments(
        tool, {"type": "toolCall", "id": call_id, "name": tool.name, "arguments": raw_args}
    )
    return await tool.execute(call_id, validated)


def test_invariant8_tool_annotations_matrix(tmp_path: Path) -> None:
    tools = create_all_tools(str(tmp_path))
    assert set(tools) == set(ALL_TOOL_NAMES) == set(VECTORS["annotations_matrix"])
    for name, expected in VECTORS["annotations_matrix"].items():
        ann = tools[name].annotations
        if expected["declared"]:
            assert ann is not None, f"{name} must declare ToolAnnotations"
            assert ann.get("readOnlyHint") is expected["readOnlyHint"]
        else:
            assert ann is None, f"{name} must leave annotations unset (Invariant 8)"


@pytest.mark.asyncio
async def test_write_read_edit_boundaries(tmp_path: Path) -> None:
    tools = create_all_tools(str(tmp_path))

    # write creates nested parent directories with UTF-8 content
    await _call(
        tools["write"],
        "c1",
        {
            "path": "nested/hello.txt",
            "content": "\n".join(VECTORS["scenarios"]["read_offset_limit"]["lines"]) + "\n",
        },
    )
    assert (tmp_path / "nested" / "hello.txt").is_file()

    # read with offset & limit
    cfg = VECTORS["scenarios"]["read_offset_limit"]
    read_res = await _call(
        tools["read"],
        "c2",
        {"path": "nested/hello.txt", "offset": cfg["offset"], "limit": cfg["limit"]},
    )
    read_txt = _text(read_res)
    for needle in cfg["must_contain"]:
        assert needle in read_txt
    for needle in cfg["must_not_contain"]:
        assert needle not in read_txt

    # read missing file raises
    with pytest.raises((FileNotFoundError, OSError, RuntimeError, ValueError)):
        await _call(tools["read"], "c3", {"path": "does-not-exist.txt"})

    # edit preserves CRLF line endings
    crlf = VECTORS["scenarios"]["edit_crlf_preserved"]
    crlf_file = tmp_path / "crlf.txt"
    crlf_file.write_bytes(crlf["initial"].encode("utf-8"))
    await _call(
        tools["edit"],
        "c4",
        {"path": "crlf.txt", "edits": [{"oldText": crlf["oldText"], "newText": crlf["newText"]}]},
    )
    assert crlf_file.read_bytes() == crlf["expected"].encode("utf-8")

    # edit rejects ambiguous match
    amb = VECTORS["scenarios"]["edit_ambiguous_rejected"]
    (tmp_path / "amb.txt").write_text(amb["initial"], encoding="utf-8")
    with pytest.raises((RuntimeError, ValueError)):
        await _call(
            tools["edit"],
            "c5",
            {"path": "amb.txt", "edits": [{"oldText": amb["oldText"], "newText": amb["newText"]}]},
        )


@pytest.mark.asyncio
async def test_grep_find_ls_and_ignore_boundaries(tmp_path: Path) -> None:
    (tmp_path / ".git").mkdir()
    (tmp_path / ".gitignore").write_text("ignored_dir/\nnode_modules/\n", encoding="utf-8")
    (tmp_path / "src").mkdir()
    (tmp_path / "src" / "main.py").write_text("needle_token = 42\n", encoding="utf-8")
    (tmp_path / "ignored_dir").mkdir()
    (tmp_path / "ignored_dir" / "secret.py").write_text("needle_token = 99\n", encoding="utf-8")
    (tmp_path / "node_modules").mkdir()
    (tmp_path / "node_modules" / "vendor.py").write_text("needle_token = 77\n", encoding="utf-8")

    tools = create_all_tools(str(tmp_path))

    # grep prunes node_modules (both paths); .gitignore requires rg (grep.py §4.5)
    grep_txt = _text(await _call(tools["grep"], "g1", {"pattern": "needle_token"}))
    assert "main.py" in grep_txt
    assert "vendor.py" not in grep_txt
    if shutil.which("rg"):
        assert "secret.py" not in grep_txt

    # find prunes DEFAULT_IGNORE_DIRS (node_modules, .git, __pycache__, ...)
    find_txt = _text(await _call(tools["find"], "f1", {"pattern": "*.py"}))
    assert "main.py" in find_txt
    assert "vendor.py" not in find_txt

    ls_txt = _text(await _call(tools["ls"], "l1", {"path": "."}))
    assert "src/" in ls_txt


@pytest.mark.asyncio
async def test_bash_exit_code_and_timeout_reaping(tmp_path: Path) -> None:
    tools = create_all_tools(str(tmp_path))

    ok = await _call(tools["bash"], "b1", {"command": "echo conformance_ok"})
    assert "conformance_ok" in _text(ok)

    with pytest.raises((RuntimeError, ValueError), match="7"):
        await _call(
            tools["bash"],
            "b2",
            {"command": f'"{sys.executable}" -c "import sys; sys.exit(7)"'},
        )

    with pytest.raises((RuntimeError, TimeoutError)):
        await _call(
            tools["bash"],
            "b3",
            {
                "command": f'"{sys.executable}" -c "import time; time.sleep(30)"',
                "timeout": 1,
            },
        )


def _bash_with(cwd: Path, case: dict[str, Any]) -> Any:
    """The ``bash`` tool with the limits of one case of ``bash_time_limit``."""
    permission = case.get("permission")
    limits = None if permission is None else BashLimits(timeout_seconds=permission)
    return create_bash_tool(
        str(cwd), limits_for_call=lambda _id: limits, default_timeout_seconds=case["default"]
    )


def _timeout_text(tool: Any) -> str:
    return tool.parameters.model_json_schema()["properties"]["timeout"]["description"]


def test_the_model_reads_the_default_time_limit(tmp_path: Path) -> None:
    expected = VECTORS["scenarios"]["bash_time_limit"]
    assert _timeout_text(create_all_tools(str(tmp_path))["bash"]) == expected["timeout_parameter"]
    no_default = _bash_with(tmp_path, {"default": None})
    assert _timeout_text(no_default) == expected["timeout_parameter_no_default"]


def _bash_args(command: str, case: dict[str, Any]) -> dict[str, Any]:
    timeout = {} if case["model"] is None else {"timeout": case["model"]}
    return {"command": command, **timeout}


def _case_id(case: dict[str, Any]) -> str:
    return "-".join(f"{name}={case[name]}" for name in ("model", "permission", "default"))


needs_bash = pytest.mark.skipif(get_shell_config().shell == "cmd", reason="no bash")


@needs_bash
@pytest.mark.asyncio
@pytest.mark.parametrize(
    "case",
    VECTORS["scenarios"]["bash_time_limit"]["stopped_by"],
    ids=_case_id,
)
async def test_which_time_limit_stops_a_command(tmp_path: Path, case: dict[str, Any]) -> None:
    tool = _bash_with(tmp_path, case)
    with pytest.raises(RuntimeError) as stopped:
        await _call(tool, "b1", _bash_args("sleep 30", case))
    assert str(stopped.value) == case["error"]


@needs_bash
@pytest.mark.asyncio
@pytest.mark.parametrize(
    "case",
    VECTORS["scenarios"]["bash_time_limit"]["not_stopped"],
    ids=_case_id,
)
async def test_a_longer_time_limit_wins_over_the_default(
    tmp_path: Path, case: dict[str, Any]
) -> None:
    tool = _bash_with(tmp_path, case)
    ended = await _call(tool, "b2", _bash_args("sleep 0.6; echo done", case))
    assert _text(ended) == "done\n"
