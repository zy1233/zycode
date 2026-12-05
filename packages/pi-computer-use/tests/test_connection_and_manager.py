"""End-to-end stdio MCP connection and manager tests against ``fake_cua_driver.py``."""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

import pytest
from fake_cua_driver import TINY_PNG_B64, make_fake_driver_wrapper

from pi_computer_use.connection import ConnectionUnavailable, CuaDriverConnection
from pi_computer_use.manager import STATE_ENTRY_TYPE, ComputerUseManager
from pi_computer_use.settings import MAX_SAVED_SCREENSHOTS, ComputerUseSettings


def _read_records(record_file: Path) -> list[dict[str, Any]]:
    return json.loads(record_file.read_text(encoding="utf-8"))


class _StubPi:
    """Minimal ``ExtensionAPI`` test double for driving ``ComputerUseManager`` directly."""

    def __init__(self, *, home: Path, cwd: Path, discovery_active: bool = True) -> None:
        self.home = home
        self.cwd = str(cwd)
        self.session_id = "sess-test-1"
        self._discovery_active = discovery_active
        self.tools: dict[str, Any] = {}
        self.active: set[str] = {"codemode", "tool_search"} if discovery_active else set()
        self.deferred: set[str] = set()
        self.entries: list[tuple[str, Any]] = []
        self.notices: list[str] = []

    def register_tool(self, definition: Any) -> None:
        self.tools[definition.name] = definition
        if definition.deferred:
            self.deferred.add(definition.name)
        else:
            self.active.add(definition.name)

    def get_active_tools(self) -> list[str]:
        return sorted(self.active)

    def activate_tools(self, names: Any, *, undefer: bool = False) -> list[str]:
        added = []
        for name in names:
            if undefer:
                self.deferred.discard(name)
            if name not in self.active:
                self.active.add(name)
                added.append(name)
        return added

    def deactivate_tools(self, names: Any, *, defer: bool = False) -> list[str]:
        removed = []
        for name in names:
            if defer:
                self.deferred.add(name)
            if name in self.active:
                self.active.remove(name)
                removed.append(name)
        return removed

    def notify(self, text: str) -> None:
        self.notices.append(text)

    def append_entry(self, custom_type: str, data: Any = None) -> None:
        self.entries.append((custom_type, data))

    def get_custom_entries(self, custom_type: str) -> list[Any]:
        return [
            type("Entry", (), {"data": data})()
            for etype, data in self.entries
            if etype == custom_type
        ]


@pytest.mark.asyncio
async def test_connection_tools_images_structured_truncation_errors_and_secrets(
    monkeypatch, tmp_path: Path
):
    home = tmp_path / "home"
    home.mkdir()
    record_file = tmp_path / "invocations.json"
    driver = make_fake_driver_wrapper(tmp_path, record_file=record_file)

    monkeypatch.setenv("OPENAI_API_KEY", "sk-openai-secret")
    monkeypatch.setenv("DEEPSEEK_API_KEY", "sk-deepseek-secret")
    monkeypatch.setenv("REAL_LLM_API_KEY", "sk-real-secret")

    ready_tools: dict[str, Any] = {}
    events: list[tuple[str, str]] = []
    shot_dir = home / "cache" / "computer-use" / "s1"

    conn = CuaDriverConnection(
        binary=str(driver),
        settings=ComputerUseSettings(enabled=True, save_screenshots=True),
        cwd=str(tmp_path),
        home=home,
        on_ready=lambda _c, tools: ready_tools.update(tools),
        on_event=lambda _c, kind, text: events.append((kind, text)),
        screenshot_dir=shot_dir,
    )
    conn.start()
    await conn.wait_started()
    try:
        assert conn.state == "ready"
        assert "get_window_state" in ready_tools
        assert conn.log_path is not None and conn.log_path.is_file()
        if sys.platform != "win32":
            assert (conn.log_path.stat().st_mode & 0o777) == 0o600

        # Verify child env filtered out LLM keys and disabled telemetry
        records = _read_records(record_file)
        assert len(records) == 1
        child_env = records[0]["env"]
        assert child_env["CUA_DRIVER_RS_TELEMETRY_ENABLED"] == "0"
        assert "OPENAI_API_KEY" not in child_env
        assert "DEEPSEEK_API_KEY" not in child_env
        assert "REAL_LLM_API_KEY" not in child_env

        # 1. Text + PNG ImageContent + saved screenshot with 0600 permissions
        ws = await conn.call("get_window_state", {"pid": 10, "window_id": 20})
        images = [b for b in ws.content if b.get("type") == "image"]
        assert len(images) == 1
        assert images[0]["data"] == TINY_PNG_B64
        assert images[0]["mimeType"] == "image/png"
        saved_files = sorted(shot_dir.glob("shot-*.png"))
        assert len(saved_files) == 1
        if sys.platform != "win32":
            assert (saved_files[0].stat().st_mode & 0o777) == 0o600

        # 2. JPEG mimeType preservation
        ds = await conn.call("get_desktop_state", {})
        ds_imgs = [b for b in ds.content if b.get("type") == "image"]
        assert ds_imgs[0]["mimeType"] == "image/jpeg"

        # 3. structuredContent fallback when content is empty
        vs = await conn.call("verify_state", {"pid": 10, "window_id": 20})
        assert len(vs.content) == 1
        assert json.loads(vs.content[0]["text"]) == {"status": "satisfied", "checks": 1}

        # 4. Long text is truncated while image block stays intact
        long_res = await conn.call("run_steps", {"long_text": True})
        text_blocks = [b["text"] for b in long_res.content if b.get("type") == "text"]
        img_blocks = [b for b in long_res.content if b.get("type") == "image"]
        assert any("Output cut:" in t for t in text_blocks)
        assert len(img_blocks) == 1 and img_blocks[0]["data"] == TINY_PNG_B64

        # 5. isError=True raises RuntimeError and keeps connection ready
        with pytest.raises(RuntimeError, match="stale_element_token"):
            await conn.call("click", {"fail_error": True})
        assert conn.state == "ready"

        # 6. Ring buffer caps saved screenshots at MAX_SAVED_SCREENSHOTS
        for idx in range(MAX_SAVED_SCREENSHOTS + 3):
            await conn.call("get_window_state", {"pid": 10, "window_id": idx})
        all_shots = [p for p in shot_dir.iterdir() if p.is_file() and p.name.startswith("shot-")]
        assert len(all_shots) == MAX_SAVED_SCREENSHOTS
    finally:
        await conn.close()
    assert conn.state == "closed"
    with pytest.raises(ConnectionUnavailable, match="closed"):
        await conn.reconnect()


@pytest.mark.asyncio
async def test_connection_crash_never_replays_mid_flight_and_auto_reconnects_next_call(
    tmp_path: Path,
):
    home = tmp_path / "home"
    home.mkdir()
    record_file = tmp_path / "invocations.json"
    driver = make_fake_driver_wrapper(tmp_path, record_file=record_file)

    conn = CuaDriverConnection(
        binary=str(driver),
        settings=ComputerUseSettings(enabled=True),
        cwd=str(tmp_path),
        home=home,
        on_ready=lambda _c, _tools: None,
        on_event=lambda _c, _kind, _text: None,
    )
    conn.start()
    await conn.wait_started()
    try:
        assert conn.state == "ready"
        with pytest.raises(RuntimeError, match="Re-observe desktop state before retrying"):
            await conn.call("click", {"crash_now": True})
        assert conn.state == "dead"

        # Next call triggers auto-reconnect seamlessly
        res = await conn.call("list_apps", {})
        assert conn.state == "ready"
        assert "list_apps" in res.content[0]["text"]
        assert len(_read_records(record_file)) == 2
    finally:
        await conn.close()


@pytest.mark.asyncio
async def test_connection_text_only_mode_passes_flag_and_omits_images(tmp_path: Path):
    home = tmp_path / "home"
    home.mkdir()
    record_file = tmp_path / "invocations.json"
    driver = make_fake_driver_wrapper(tmp_path, record_file=record_file)

    conn = CuaDriverConnection(
        binary=str(driver),
        settings=ComputerUseSettings(enabled=True, model_supports_images=False),
        cwd=str(tmp_path),
        home=home,
        on_ready=lambda _c, _tools: None,
        on_event=lambda _c, _kind, _text: None,
    )
    conn.start()
    await conn.wait_started()
    try:
        records = _read_records(record_file)
        assert "--text-only" in records[0]["argv"]
        res = await conn.call("get_window_state", {"pid": 1, "window_id": 2})
        assert all(b.get("type") != "image" for b in res.content)
        assert any("--text-only" in b.get("text", "") for b in res.content)
    finally:
        await conn.close()


@pytest.mark.asyncio
async def test_manager_commands_exposure_doctor_and_persisted_state(tmp_path: Path):
    home = tmp_path / "home"
    home.mkdir()
    record_file = tmp_path / "invocations.json"
    driver = make_fake_driver_wrapper(tmp_path, record_file=record_file)

    settings = ComputerUseSettings(enabled=False, command=str(driver), exposure="curated")
    pi = _StubPi(home=home, cwd=tmp_path, discovery_active=True)
    manager = ComputerUseManager(pi, settings=settings)  # type: ignore[arg-type]
    manager.on_session_start()

    try:
        assert manager.enabled is False
        assert not manager.registered_tool_names

        # Turn on live
        out_on = await manager.command("on")
        assert "Computer use: enabled" in out_on
        assert "Connection: ready" in out_on
        assert "0.73.0-fake" in out_on
        assert manager.enabled is True
        assert "cua_get_window_state" in pi.active
        assert "cua_zoom" in pi.deferred
        assert "cua_zoom" not in pi.active

        # Doctor uses MCP health_report when connected
        doc = await manager.command("doctor")
        assert "binary_version=0.73.0-fake" in doc

        # Exposure switch to all -> activates deferred tools; to deferred -> defers all
        out_all = await manager.command("exposure all")
        assert "exposure set to `all`" in out_all
        assert "cua_zoom" in pi.active
        assert not (pi.deferred & set(manager.registered_tool_names))

        out_def = await manager.command("exposure deferred")
        assert "exposure set to `deferred`" in out_def
        assert "cua_get_window_state" not in pi.active
        assert "cua_get_window_state" in pi.deferred

        # Turn off -> clears both active and deferred cua_* tools and stops driver
        out_off = await manager.command("off")
        assert "disabled" in out_off
        assert not (pi.active & set(manager.registered_tool_names))
        assert not (pi.deferred & set(manager.registered_tool_names))
        assert manager._connection is not None
        assert manager._connection.state == "stopped"

        # Persisted state in a reloaded manager restores enabled=False & exposure="deferred"
        pi2 = _StubPi(home=home, cwd=tmp_path, discovery_active=True)
        pi2.entries = list(pi.entries)
        manager2 = ComputerUseManager(
            pi2,  # type: ignore[arg-type]
            settings=ComputerUseSettings(enabled=True, command=str(driver), exposure="curated"),
        )
        manager2.on_session_start()
        assert manager2.enabled is False
        assert manager2.exposure == "deferred"
        assert pi.entries[-1][0] == STATE_ENTRY_TYPE

        # Doctor when stopped falls back to CLI `cua-driver doctor`
        doc_cli = await manager.command("doctor")
        assert "cua-driver doctor: ok (fake)" in doc_cli

        # Reconnect while disabled reports clear guidance
        rec_off = await manager.command("reconnect")
        assert "/computer-use on" in rec_off

        # Re-enable and reconnect
        await manager.command("on")
        rec_on = await manager.command("reconnect")
        assert "Connection: ready" in rec_on
    finally:
        await manager.close()


@pytest.mark.asyncio
async def test_manager_refuses_bounded_without_direct_on_macos_and_marks_status_inactive(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    home = tmp_path / "home"
    home.mkdir()
    driver = make_fake_driver_wrapper(tmp_path)
    manifest = tmp_path / "manifest.yaml"
    manifest.write_text(
        "version: 3\nexpires_after: 1h\nidle_timeout: 10m\nallow:\n  tools: [list_apps]\n",
        encoding="utf-8",
    )

    monkeypatch.setattr("pi_computer_use.settings.sys.platform", "darwin")
    settings = ComputerUseSettings(
        enabled=True,
        command=str(driver),
        direct=False,
        permission_mode="bounded",
        capability_manifest=str(manifest),
        approve_capability_manifest=True,
    )
    pi = _StubPi(home=home, cwd=tmp_path, discovery_active=True)
    manager = ComputerUseManager(pi, settings=settings)  # type: ignore[arg-type]
    manager.on_session_start()

    try:
        assert manager._connection is None
        assert any("requires direct = true on macOS" in msg for msg in pi.notices)

        status_text = await manager.status()
        assert "Permission profile: bounded (inactive: blocked by policy error)" in status_text
        assert "Connection: stopped" in status_text
        assert "Policy error:" in status_text

        on_text = await manager.command("on")
        assert "Cannot enable computer use:" in on_text
        assert "direct = true on macOS" in on_text
    finally:
        await manager.close()
