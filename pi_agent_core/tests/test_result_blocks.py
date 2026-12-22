"""The result-block helpers (X15): the same values as `crates/zycode-tools/src/blocks.rs`."""

from __future__ import annotations

from pi_agent_core.coding_tools.blocks import (
    FileEntry,
    block_cell,
    block_path,
    counted,
    files_block,
    site_of,
)


def test_cells_paths_and_sites() -> None:
    assert block_cell("a  b\nc") == "a b c"
    assert block_cell("x" * 81) == "x" * 77 + "..."
    long = "d" * 80 + "/name.rs"
    assert len(block_path(long)) == 80
    assert block_path(long).startswith("...") and block_path(long).endswith("/name.rs")
    assert site_of("https://example.com/a?b") == "example.com"
    assert site_of("http://h:8080#x") == "h:8080"
    assert site_of("7") == "7"
    assert counted(1, "match", "matches") == "1 match"
    assert counted(3, "file", "files") == "3 files"


def test_a_files_block_keeps_fifty_paths() -> None:
    block = files_block("52 paths", [FileEntry(path=f"f{i}", line=1) for i in range(52)])
    assert len(block["items"]) == 50
    assert block["items"][0] == {"path": "f0", "line": 1}
    assert block["more"] == 2
