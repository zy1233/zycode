"""Opt-in live integration checks against an installed ``cua-driver`` binary.

Left out of plain pytest runs by ``addopts`` in ``pyproject.toml``. Run explicitly with::

    .venv/bin/python -m pytest -m real_cua packages/pi-computer-use/tests/test_real_cua.py -v
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

from pi_computer_use.connection import CuaDriverConnection
from pi_computer_use.settings import (
    ComputerUseSettings,
    resolve_driver_binary,
    validate_launch_policy,
)

pytestmark = [pytest.mark.real_cua]


def _require_real_driver() -> str:
    binary, _source = resolve_driver_binary(ComputerUseSettings())
    if not binary:
        pytest.skip("cua-driver binary not installed on this machine")
    return binary


@pytest.mark.asyncio
async def test_real_cua_connects_and_lists_apps(tmp_path: Path) -> None:
    binary = _require_real_driver()
    home = tmp_path / "home"
    home.mkdir()

    conn = CuaDriverConnection(
        binary=binary,
        settings=ComputerUseSettings(enabled=True, text_only=True),
        cwd=str(tmp_path),
        home=home,
        on_ready=lambda _c, _tools: None,
        on_event=lambda _c, _kind, _text: None,
    )
    conn.start()
    await conn.wait_started()
    try:
        assert conn.state == "ready", f"driver failed to start: {conn.error}"
        assert "list_apps" in conn._tools
        res = await conn.call("list_apps", {})
        assert res.content
    finally:
        await conn.close()


@pytest.mark.asyncio
async def test_real_cua_bounded_enforced_when_mcp_owns_runtime(tmp_path: Path) -> None:
    binary = _require_real_driver()
    home = tmp_path / "home"
    home.mkdir()
    manifest = tmp_path / "manifest.yaml"
    manifest.write_text(
        "version: 3\nexpires_after: 1h\nidle_timeout: 10m\nallow:\n  tools: [list_apps]\n",
        encoding="utf-8",
    )

    if sys.platform == "darwin":
        # H1: default proxy mode on macOS must be refused before spawning cua-driver.
        proxy_err = validate_launch_policy(
            ComputerUseSettings(
                enabled=True,
                direct=False,
                permission_mode="bounded",
                capability_manifest=str(manifest),
                approve_capability_manifest=True,
            )
        )
        assert proxy_err is not None and "direct = true on macOS" in proxy_err

    settings = ComputerUseSettings(
        enabled=True,
        direct=(sys.platform == "darwin"),
        permission_mode="bounded",
        capability_manifest=str(manifest),
        approve_capability_manifest=True,
        text_only=True,
    )
    assert validate_launch_policy(settings) is None

    conn = CuaDriverConnection(
        binary=binary,
        settings=settings,
        cwd=str(tmp_path),
        home=home,
        on_ready=lambda _c, _tools: None,
        on_event=lambda _c, _kind, _text: None,
    )
    conn.start()
    await conn.wait_started()
    try:
        assert conn.state == "ready", f"bounded driver failed to start: {conn.error}"
        if "launch_app" in conn._tools:
            with pytest.raises(RuntimeError, match=r"Permission denied|outside|manifest"):
                await conn.call("launch_app", {"app": "Calculator"})
    finally:
        await conn.close()
