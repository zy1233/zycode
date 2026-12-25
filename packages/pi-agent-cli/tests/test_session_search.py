"""``search_sessions`` and ``read_session`` (design
``docs/specs/2026-12-25-memory-and-session-search.md``)."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli import session_search
from pi_agent_cli.session_search import SessionSearch, create_session_search_tools, fold

REPO = Path(__file__).resolve().parents[3]
VECTORS = json.loads(
    (REPO / "tests" / "conformance" / "memory" / "search.json").read_text(encoding="utf-8")
)


def _write(directory: Path, name: str, lines: list[Any], root: Path) -> None:
    out = []
    for line in lines:
        if isinstance(line, dict) and "cwd" in line:
            line = {**line, "cwd": line["cwd"].replace("{root}", str(root))}
        out.append(line if isinstance(line, str) else json.dumps(line, ensure_ascii=False))
    directory.mkdir(parents=True, exist_ok=True)
    (directory / name).write_text("\n".join(out) + "\n", encoding="utf-8")


@pytest.fixture
def world(tmp_path: Path) -> SessionSearch:
    (tmp_path / "p" / ".git").mkdir(parents=True)
    (tmp_path / "p" / "sub").mkdir()
    (tmp_path / "q").mkdir()
    (tmp_path / "q" / ".git").write_text("gitdir: ../p/.git/worktrees/q\n")
    for name, lines in VECTORS["files"].items():
        _write(tmp_path / "sessions", name, lines, tmp_path)
    return SessionSearch(directory=tmp_path / "sessions", cwd=tmp_path / "p", session_id="now")


@pytest.mark.parametrize("case", VECTORS["search"], ids=lambda c: c["name"])
def test_search(world: SessionSearch, case: dict[str, Any]) -> None:
    if "error" in case:
        with pytest.raises(ValueError) as error:
            world.search(case["query"], case.get("since", ""))
        assert str(error.value) == case["error"]
    else:
        assert world.search(case["query"], case.get("since", "")) == case["expect"]


@pytest.mark.parametrize("case", VECTORS["read"], ids=lambda c: c["name"])
def test_read(world: SessionSearch, case: dict[str, Any]) -> None:
    if "error" in case:
        with pytest.raises(ValueError) as error:
            world.read(case["session_id"], case["message_id"])
        assert str(error.value) == case["error"]
    else:
        assert world.read(case["session_id"], case["message_id"]) == case["expect"]


def _session(directory: Path, day: int, texts: list[str], cwd: Path) -> None:
    stamp = f"2026-11-{day:02}T00:00:00.000Z"
    header = {"type": "session", "version": 3, "id": f"s{day}", "timestamp": stamp}
    lines: list[Any] = [{**header, "cwd": str(cwd)}]
    for i, text in enumerate(texts):
        message = {"role": "user", "content": [{"type": "text", "text": text}]}
        lines.append({"type": "message", "id": f"m{i}", "timestamp": stamp, "message": message})
    _write(directory, f"202611{day:02}T000000000Z-s{day}.jsonl", lines, cwd)


def test_ten_messages_are_the_most(tmp_path: Path) -> None:
    for day in range(1, 13):
        _session(tmp_path / "sessions", day, ["needle"], tmp_path)
    text = SessionSearch(directory=tmp_path / "sessions", cwd=tmp_path, session_id="x").search(
        "needle"
    )
    assert text.count("message_id:") == 10
    assert "\n1. 2026-11-12" in text and "2026-11-02" not in text
    assert text.endswith(
        "Searched 10 sessions of this project, back to 2026-11-03 00:00 UTC. "
        "It stopped at 10 messages. For others, add a word."
    )


def test_the_time_limit_says_how_far_it_came(tmp_path: Path) -> None:
    for day in range(1, 6):
        _session(tmp_path / "sessions", day, ["needle"], tmp_path)
    now = iter([0.0, 1.0, 1.5, 2.0, 5.5])  # the start, then before and after each file
    search = SessionSearch(
        directory=tmp_path / "sessions", cwd=tmp_path, session_id="x", clock=lambda: next(now)
    )
    text = search.search("needle")
    assert text.count("message_id:") == 2
    assert text.endswith(
        "Searched 2 sessions of this project, back to 2026-11-04 00:00 UTC. "
        "The time limit of 5 seconds ended it: older ones are left."
    )


def test_a_result_of_read_session_stays_small(tmp_path: Path) -> None:
    _session(tmp_path / "sessions", 1, ["字" * 20_000] * 9, tmp_path)
    text = SessionSearch(directory=tmp_path / "sessions", cwd=tmp_path, session_id="x").read(
        "s1", "m4"
    )
    assert len(text.encode("utf-8")) < 8_800
    assert text.count("… (cut)") == 7


def test_no_sessions_folder(tmp_path: Path) -> None:
    search = SessionSearch(directory=tmp_path / "none", cwd=tmp_path, session_id="x")
    assert search.search("a") == (
        "No message has all of: a.\n\nSearched 0 sessions of this project."
    )


def test_fold_keeps_the_places() -> None:
    # The last sigma of a word and the Turkish capital I are the special cases of ``lower``.
    text = "\u0130stanbul \u03a3A\u03a3 É"
    assert len(fold(text)) == len(text)
    assert fold(text) == "\u0130stanbul \u03c3a\u03c3 é"


async def test_both_tools_only_read(world: SessionSearch) -> None:
    tools = create_session_search_tools(world)
    assert [t.name for t in tools] == ["search_sessions", "read_session"]
    assert all(t.annotations == {"readOnlyHint": True} for t in tools)
    result = await tools[0].execute("c1", session_search.SearchParams(query="队列"))
    assert "message_id: a1" in str(result.content[0])


def test_the_pi_rust_port_has_the_same_texts() -> None:
    source = REPO / "crates" / "zycode-acp" / "src" / "session_search.rs"
    if not source.is_file():
        pytest.skip("no crates folder next to this package")
    rust = source.read_text(encoding="utf-8")
    names = (
        "SEARCH_SNIPPET SEARCH_DESCRIPTION SEARCH_GUIDELINE QUERY_TEXT SINCE_TEXT READ_SNIPPET "
        "READ_DESCRIPTION SESSION_ID_TEXT MESSAGE_ID_TEXT OLD_CONTENT NO_WORDS BAD_SINCE "
        "NO_SESSION NO_MESSAGE"
    )
    for name in names.split():
        assert getattr(session_search, name) in rust, name
