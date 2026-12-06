"""Tests for ``pi_computer_use.settings``."""

from __future__ import annotations

from pathlib import Path
from types import SimpleNamespace

from pi_computer_use.settings import (
    ComputerUseSettings,
    build_child_env,
    build_mcp_args,
    effective_no_overlay,
    effective_text_only,
    resolve_driver_binary,
    validate_launch_policy,
)


def test_resolve_driver_binary_precedence(monkeypatch, tmp_path: Path):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    path_bin = bin_dir / "cua-driver"
    path_bin.write_text("#!/bin/sh\n", encoding="utf-8")
    path_bin.chmod(0o755)

    bundled_bin = tmp_path / "wheel-cua-driver"
    bundled_bin.write_text("#!/bin/sh\n", encoding="utf-8")
    monkeypatch.setitem(
        __import__("sys").modules,
        "cua_driver",
        SimpleNamespace(get_binary_path=lambda: str(bundled_bin)),
    )

    # 1. Explicit config command wins over everything.
    s_cfg = ComputerUseSettings(command=str(tmp_path / "cfg-driver"))
    path, src = resolve_driver_binary(
        s_cfg,
        environ={
            "PI_CUA_DRIVER_CMD": "/env/pi",
            "CUA_DRIVER_BIN": "/env/cua",
            "PATH": str(bin_dir),
        },
    )
    assert src == "config"
    assert path == str(tmp_path / "cfg-driver")

    # 2. PI_CUA_DRIVER_CMD wins over CUA_DRIVER_BIN and PATH.
    path, src = resolve_driver_binary(
        ComputerUseSettings(),
        environ={
            "PI_CUA_DRIVER_CMD": "/env/pi",
            "CUA_DRIVER_BIN": "/env/cua",
            "PATH": str(bin_dir),
        },
    )
    assert (path, src) == ("/env/pi", "env:PI_CUA_DRIVER_CMD")

    # 3. CUA_DRIVER_BIN wins over PATH.
    path, src = resolve_driver_binary(
        ComputerUseSettings(),
        environ={"CUA_DRIVER_BIN": "/env/cua", "PATH": str(bin_dir)},
    )
    assert (path, src) == ("/env/cua", "env:CUA_DRIVER_BIN")

    # 4. PATH wins over optional Python wheel.
    path, src = resolve_driver_binary(ComputerUseSettings(), environ={"PATH": str(bin_dir)})
    assert src == "PATH"
    assert Path(path or "").resolve() == path_bin.resolve()

    # 5. Optional Python wheel fallback when absent from PATH.
    path, src = resolve_driver_binary(
        ComputerUseSettings(), environ={"PATH": str(tmp_path / "empty")}
    )
    assert (path, src) == (str(bundled_bin), "python:cua-driver")

    # 6. Missing when nothing is available.
    monkeypatch.setitem(__import__("sys").modules, "cua_driver", SimpleNamespace())
    path, src = resolve_driver_binary(
        ComputerUseSettings(), environ={"PATH": str(tmp_path / "empty")}
    )
    assert (path, src) == (None, "missing")


def test_effective_no_overlay_heuristics():
    auto = ComputerUseSettings()
    assert effective_no_overlay(auto, platform_name="linux", environ={}) is True
    assert effective_no_overlay(auto, platform_name="linux", environ={"DISPLAY": ":0"}) is True
    assert (
        effective_no_overlay(
            auto,
            platform_name="linux",
            environ={"DISPLAY": ":0", "WAYLAND_DISPLAY": "wayland-1", "XDG_SESSION_TYPE": "x11"},
        )
        is True
    )
    assert (
        effective_no_overlay(
            auto,
            platform_name="linux",
            environ={"WAYLAND_DISPLAY": "wayland-1", "XDG_SESSION_TYPE": "wayland"},
        )
        is False
    )
    assert effective_no_overlay(auto, platform_name="darwin", environ={}) is False
    assert (
        effective_no_overlay(ComputerUseSettings(direct=True), platform_name="darwin", environ={})
        is True
    )
    assert effective_no_overlay(auto, platform_name="win32", environ={}) is False

    # Explicit overrides win everywhere.
    assert (
        effective_no_overlay(ComputerUseSettings(overlay=True), platform_name="linux", environ={})
        is False
    )
    assert (
        effective_no_overlay(ComputerUseSettings(overlay=False), platform_name="win32", environ={})
        is True
    )


def test_build_mcp_args_combinations(tmp_path: Path):
    s1 = ComputerUseSettings(socket="/tmp/cua.sock", text_only=True, overlay=False)
    assert build_mcp_args(s1, platform_name="linux", environ={"WAYLAND_DISPLAY": "wayland-0"}) == [
        "mcp",
        "--socket",
        "/tmp/cua.sock",
        "--text-only",
        "--no-overlay",
    ]

    s2 = ComputerUseSettings(direct=True, model_supports_images=False, overlay=True)
    assert effective_text_only(s2) is True
    assert build_mcp_args(s2, platform_name="darwin", environ={}) == [
        "mcp",
        "--direct",
        "--text-only",
    ]


def test_build_child_env_filters_llm_secrets_and_sets_telemetry_and_policy(tmp_path: Path):
    manifest = tmp_path / "manifest.yaml"
    manifest.write_text("version: 3\nallow:\n  tools: [list_apps]\n", encoding="utf-8")

    source_env = {
        "HOME": str(tmp_path),
        "PATH": "/usr/bin",
        "DISPLAY": ":1",
        "WAYLAND_DISPLAY": "wayland-0",
        "OPENAI_API_KEY": "sk-secret-openai",
        "ANTHROPIC_API_KEY": "sk-ant-secret",
        "DEEPSEEK_API_KEY": "sk-deepseek",
        "REAL_LLM_API_KEY": "sk-real-secret",
        "CUSTOM_SECRET_TOKEN": "top-secret",
    }

    settings = ComputerUseSettings(
        permission_mode="bounded",
        capability_manifest=str(manifest),
        approve_capability_manifest=True,
        native_wayland=True,
    )
    child_env = build_child_env(settings, platform_name="linux", environ=source_env)

    assert child_env["HOME"] == str(tmp_path)
    assert child_env["DISPLAY"] == ":1"
    assert child_env["WAYLAND_DISPLAY"] == "wayland-0"
    assert child_env["CUA_DRIVER_RS_TELEMETRY_ENABLED"] == "0"
    assert child_env["CUA_DRIVER_RS_ENABLE_WAYLAND"] == "1"
    assert child_env["CUA_DRIVER_PERMISSION_MODE"] == "bounded"
    assert child_env["CUA_DRIVER_CAPABILITY_MANIFEST_FILE"] == str(manifest.resolve())
    assert child_env["CUA_DRIVER_CAPABILITY_MANIFEST_APPROVED"] == "1"

    for forbidden in (
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "DEEPSEEK_API_KEY",
        "REAL_LLM_API_KEY",
        "CUSTOM_SECRET_TOKEN",
    ):
        assert forbidden not in child_env

    # Telemetry opt-in and external socket behavior
    sock_settings = ComputerUseSettings(socket="/tmp/cua.sock", telemetry=True, native_wayland=True)
    sock_env = build_child_env(
        sock_settings,
        platform_name="linux",
        environ={"PATH": "/usr/bin"},  # no WAYLAND_DISPLAY
    )
    assert sock_env["CUA_DRIVER_RS_TELEMETRY_ENABLED"] == "1"
    assert "CUA_DRIVER_RS_ENABLE_WAYLAND" not in sock_env
    assert "CUA_DRIVER_PERMISSION_MODE" not in sock_env


def test_validate_launch_policy_fail_closed(tmp_path: Path):
    manifest = tmp_path / "manifest.yaml"
    manifest.write_text("version: 3\n", encoding="utf-8")

    assert validate_launch_policy(ComputerUseSettings()) is None
    assert "mutually exclusive" in (
        validate_launch_policy(ComputerUseSettings(socket="/tmp/s.sock", direct=True)) or ""
    )
    assert "absolute" in (
        validate_launch_policy(ComputerUseSettings(capability_manifest="relative/manifest.yaml"))
        or ""
    )
    assert "does not exist" in (
        validate_launch_policy(
            ComputerUseSettings(capability_manifest=str(tmp_path / "missing.yaml"))
        )
        or ""
    )
    assert "requires capability_manifest" in (
        validate_launch_policy(
            ComputerUseSettings(permission_mode="bounded"),
            platform_name="linux",
        )
        or ""
    )
    assert "approve_capability_manifest" in (
        validate_launch_policy(
            ComputerUseSettings(
                permission_mode="bounded",
                capability_manifest=str(manifest),
                approve_capability_manifest=False,
            ),
            platform_name="linux",
        )
        or ""
    )
    # H1: bounded cannot be enforced with --socket on any platform.
    for plat in ("linux", "darwin", "win32"):
        err = validate_launch_policy(
            ComputerUseSettings(
                permission_mode="bounded",
                socket="/tmp/cua-driver.sock",
                capability_manifest=str(manifest),
                approve_capability_manifest=True,
            ),
            platform_name=plat,
        )
        assert err is not None
        assert "cannot be enforced with socket" in err

    # H1: on macOS, bounded requires direct = true (default mode proxies to CuaDriver.app).
    mac_proxy_err = validate_launch_policy(
        ComputerUseSettings(
            permission_mode="bounded",
            direct=False,
            capability_manifest=str(manifest),
            approve_capability_manifest=True,
        ),
        platform_name="darwin",
    )
    assert mac_proxy_err is not None
    assert "requires direct = true on macOS" in mac_proxy_err
    assert "CuaDriver.app" in mac_proxy_err
    assert (
        validate_launch_policy(
            ComputerUseSettings(
                permission_mode="bounded",
                direct=True,
                capability_manifest=str(manifest),
                approve_capability_manifest=True,
            ),
            platform_name="darwin",
        )
        is None
    )

    # On Linux and Windows, non-socket mcp owns its runtime directly.
    for plat in ("linux", "win32"):
        assert (
            validate_launch_policy(
                ComputerUseSettings(
                    permission_mode="bounded",
                    direct=False,
                    capability_manifest=str(manifest),
                    approve_capability_manifest=True,
                ),
                platform_name=plat,
            )
            is None
        )
