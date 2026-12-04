"""Cross-language RM-7 home-directory conformance tests (Python runner).

Reads ``tests/conformance/home-dir-vectors.json`` — the same vector table executed by
Rust (``pi-home``) and TypeScript (``vscode``) — and asserts that ``pi_agent_core.home``
matches every vector on real temporary directories.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from pi_agent_core.home import (
    HOME_ENV,
    ZYCODE_HOME_ENV,
    dual_home_notice_text,
    pi_home,
    resolve_home,
)

VECTORS_PATH = Path(__file__).resolve().with_name("home-dir-vectors.json")


def _load_vectors() -> list[dict[str, Any]]:
    data = json.loads(VECTORS_PATH.read_text(encoding="utf-8"))
    assert data["version"] == 1
    return list(data["vectors"])


def _substitute(value: str | None, abs_root: Path) -> str | None:
    if value is None:
        return None
    if value.startswith("$ABS/"):
        return str(abs_root / value[len("$ABS/") :])
    if value == "$ABS":
        return str(abs_root)
    return value


def _expected_path(spec: str, user_home: Path, abs_root: Path) -> Path:
    if spec.startswith("$ABS/"):
        return abs_root / spec[len("$ABS/") :]
    if spec == "$ABS":
        return abs_root
    if spec == "":
        return user_home
    return user_home / spec


@pytest.mark.parametrize("vector", _load_vectors(), ids=lambda v: v["id"])
def test_home_dir_conformance_vector(
    vector: dict[str, Any],
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    user_home = tmp_path / "user"
    abs_root = tmp_path / "abs"
    user_home.mkdir()
    abs_root.mkdir()

    for rel_dir in vector["existing_dirs"]:
        (user_home / rel_dir).mkdir(parents=True, exist_ok=True)
    for rel_file in vector["existing_files"]:
        path = user_home / rel_file
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("marker\n", encoding="utf-8")

    env: dict[str, str] = {}
    for key, raw_val in vector["env"].items():
        val = _substitute(raw_val, abs_root)
        if val is not None:
            env[key] = val

    override = _substitute(vector["override"], abs_root)
    expected_read = _expected_path(vector["expected_read"], user_home, abs_root)
    expected_write = _expected_path(vector["expected_write"], user_home, abs_root)
    assert expected_read == expected_write

    # 1. Pure explicit-env + explicit-user_home call
    resolution = resolve_home(override, env=env, user_home=user_home)
    assert resolution.read_path == expected_read
    assert resolution.write_path == expected_write
    assert resolution.source == vector["expected_source"]
    assert resolution.dual_home_notice is vector["expected_dual_home_notice"]
    if vector["expected_dual_home_notice"]:
        notice = dual_home_notice_text(resolution)
        assert notice is not None
        assert "migrate-home" in notice
    else:
        assert dual_home_notice_text(resolution) is None

    # 2. Sticky-fallback invariant: resolving never silently creates ~/.zycode
    if ".zycode" not in vector["existing_dirs"]:
        assert not (user_home / ".zycode").exists()

    # 3. Process-environment path via pi_home()
    for name in (ZYCODE_HOME_ENV, HOME_ENV, "GROK_HOME"):
        monkeypatch.delenv(name, raising=False)
    for name, val in env.items():
        monkeypatch.setenv(name, val)
    monkeypatch.setattr(Path, "home", classmethod(lambda cls: user_home))
    assert pi_home(override) == expected_read
