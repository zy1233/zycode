"""Configuration, binary discovery, child environment, and launch policy for ``pi-computer-use``."""

from __future__ import annotations

import math
import os
import shutil
import sys
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Literal

PermissionProfile = Literal["standard", "bounded"]
ExposureMode = Literal["curated", "deferred", "all"]

_VALID_PERMISSION_PROFILES: frozenset[str] = frozenset({"standard", "bounded"})
_VALID_EXPOSURE_MODES: frozenset[str] = frozenset({"curated", "deferred", "all"})

DEFAULT_STARTUP_TIMEOUT = 30.0
MIN_STARTUP_TIMEOUT = 1.0
MAX_STARTUP_TIMEOUT = 300.0

DEFAULT_CALL_TIMEOUT = 60.0
MIN_CALL_TIMEOUT = 1.0
MAX_CALL_TIMEOUT = 600.0

DEFAULT_MAX_SCREENSHOTS_IN_CONTEXT = 4
MIN_MAX_SCREENSHOTS_IN_CONTEXT = 0
MAX_MAX_SCREENSHOTS_IN_CONTEXT = 50

MAX_RESULT_BYTES = 64 * 1024
MAX_LOG_BYTES = 2 * 1024 * 1024
MAX_SAVED_SCREENSHOTS = 20

BARRIER_WAIT = 5.0
CLOSE_GRACE = 5.0
PING_TIMEOUT = 3.0
MAX_AUTO_RECONNECTS = 2
REASON_LIMIT = 300

_POSIX_ENV_ALLOWLIST: tuple[str, ...] = (
    "HOME",
    "PATH",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "TZ",
    "DISPLAY",
    "XAUTHORITY",
    "WAYLAND_DISPLAY",
    "XDG_SESSION_TYPE",
    "XDG_RUNTIME_DIR",
    "XDG_CURRENT_DESKTOP",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "DBUS_SESSION_BUS_ADDRESS",
    "AT_SPI_BUS_ADDRESS",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "NIRI_SOCKET",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
)

_WINDOWS_ENV_ALLOWLIST: tuple[str, ...] = (
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "PATH",
    "LOCALAPPDATA",
    "APPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "TEMP",
    "TMP",
    "SESSIONNAME",
    "USERNAME",
    "USERDOMAIN",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
)


def _as_bool(raw: Any, default: bool) -> bool:
    return raw if isinstance(raw, bool) else default


def _as_optional_bool(raw: Any) -> bool | None:
    return raw if isinstance(raw, bool) else None


def _as_str(raw: Any, default: str = "") -> str:
    return raw.strip() if isinstance(raw, str) else default


def _clamp_float(raw: Any, default: float, low: float, high: float) -> float:
    if isinstance(raw, (int, float)) and not isinstance(raw, bool):
        value = float(raw)
        if math.isfinite(value):
            return max(low, min(high, value))
    return default


def _clamp_int(raw: Any, default: int, low: int, high: int) -> int:
    if isinstance(raw, int) and not isinstance(raw, bool):
        return max(low, min(high, raw))
    return default


@dataclass(frozen=True)
class ComputerUseSettings:
    """Resolved runtime settings for ``pi-computer-use``."""

    enabled: bool = False
    command: str = ""
    socket: str = ""
    direct: bool = False
    permission_mode: PermissionProfile = "standard"
    capability_manifest: str = ""
    approve_capability_manifest: bool = False
    text_only: bool | None = None
    overlay: bool | None = None
    native_wayland: bool = False
    telemetry: bool = False
    exposure: ExposureMode = "curated"
    startup_timeout_seconds: float = DEFAULT_STARTUP_TIMEOUT
    call_timeout_seconds: float = DEFAULT_CALL_TIMEOUT
    max_screenshots_in_context: int = DEFAULT_MAX_SCREENSHOTS_IN_CONTEXT
    save_screenshots: bool = False
    model_supports_images: bool = True

    @classmethod
    def from_mapping(cls, raw: Mapping[str, Any] | None) -> ComputerUseSettings:
        """Build settings from a mapping (e.g. ``pi.get_settings()``), safely clamping values."""
        if not isinstance(raw, Mapping):
            return cls()

        perm_raw = _as_str(raw.get("permission_mode"), "standard").lower()
        permission_mode: PermissionProfile = (
            perm_raw  # type: ignore[assignment]
            if perm_raw in _VALID_PERMISSION_PROFILES
            else "standard"
        )

        exp_raw = _as_str(raw.get("exposure"), "curated").lower()
        exposure: ExposureMode = (
            exp_raw  # type: ignore[assignment]
            if exp_raw in _VALID_EXPOSURE_MODES
            else "curated"
        )

        return cls(
            enabled=_as_bool(raw.get("enabled"), False),
            command=_as_str(raw.get("command"), ""),
            socket=_as_str(raw.get("socket"), ""),
            direct=_as_bool(raw.get("direct"), False),
            permission_mode=permission_mode,
            capability_manifest=_as_str(raw.get("capability_manifest"), ""),
            approve_capability_manifest=_as_bool(raw.get("approve_capability_manifest"), False),
            text_only=_as_optional_bool(raw.get("text_only")),
            overlay=_as_optional_bool(raw.get("overlay")),
            native_wayland=_as_bool(raw.get("native_wayland"), False),
            telemetry=_as_bool(raw.get("telemetry"), False),
            exposure=exposure,
            startup_timeout_seconds=_clamp_float(
                raw.get("startup_timeout_seconds"),
                DEFAULT_STARTUP_TIMEOUT,
                MIN_STARTUP_TIMEOUT,
                MAX_STARTUP_TIMEOUT,
            ),
            call_timeout_seconds=_clamp_float(
                raw.get("call_timeout_seconds"),
                DEFAULT_CALL_TIMEOUT,
                MIN_CALL_TIMEOUT,
                MAX_CALL_TIMEOUT,
            ),
            max_screenshots_in_context=_clamp_int(
                raw.get("max_screenshots_in_context"),
                DEFAULT_MAX_SCREENSHOTS_IN_CONTEXT,
                MIN_MAX_SCREENSHOTS_IN_CONTEXT,
                MAX_MAX_SCREENSHOTS_IN_CONTEXT,
            ),
            save_screenshots=_as_bool(raw.get("save_screenshots"), False),
            model_supports_images=_as_bool(raw.get("model_supports_images"), True),
        )


def resolve_driver_binary(
    settings: ComputerUseSettings,
    environ: Mapping[str, str] | None = None,
) -> tuple[str | None, str]:
    """Locate the ``cua-driver`` executable and explain which source supplied it.

    Precedence:
      1. ``settings.command``
      2. ``PI_CUA_DRIVER_CMD``
      3. ``CUA_DRIVER_BIN``
      4. ``shutil.which("cua-driver")``
      5. Optional ``cua_driver.get_binary_path()`` (``cua-driver`` Python wheel)
    """
    env = os.environ if environ is None else environ

    if settings.command:
        return os.path.expanduser(settings.command), "config"

    pi_override = env.get("PI_CUA_DRIVER_CMD", "").strip()
    if pi_override:
        return os.path.expanduser(pi_override), "env:PI_CUA_DRIVER_CMD"

    cua_override = env.get("CUA_DRIVER_BIN", "").strip()
    if cua_override:
        return os.path.expanduser(cua_override), "env:CUA_DRIVER_BIN"

    on_path = shutil.which("cua-driver", path=env.get("PATH"))
    if on_path:
        return on_path, "PATH"

    try:
        from cua_driver import get_binary_path  # type: ignore[import-not-found]

        bundled = get_binary_path()
        if bundled and Path(bundled).exists():
            return str(bundled), "python:cua-driver"
    except Exception:
        pass

    return None, "missing"


def effective_no_overlay(
    settings: ComputerUseSettings,
    *,
    platform_name: str | None = None,
    environ: Mapping[str, str] | None = None,
) -> bool:
    """Whether ``--no-overlay`` should be passed to ``cua-driver mcp``.

    When ``settings.overlay`` is unset (``None``), disables the overlay where it is a known
    failure mode (macOS direct runtime without AppKit host, headless Linux, and Linux X11),
    while keeping it enabled on Wayland, Windows, and macOS daemon mode.
    """
    if settings.overlay is True:
        return False
    if settings.overlay is False:
        return True

    plat = (sys.platform if platform_name is None else platform_name).lower()
    env = os.environ if environ is None else environ

    if plat == "darwin":
        return bool(settings.direct)

    if plat.startswith("linux"):
        has_display = bool(env.get("DISPLAY", "").strip())
        has_wayland = bool(env.get("WAYLAND_DISPLAY", "").strip())
        session_type = env.get("XDG_SESSION_TYPE", "").strip().lower()
        if not has_display and not has_wayland:
            return True
        return session_type == "x11" or (has_display and not has_wayland)

    return False


def effective_text_only(settings: ComputerUseSettings) -> bool:
    """Whether ``--text-only`` should be passed to ``cua-driver mcp``."""
    if isinstance(settings.text_only, bool):
        return settings.text_only
    return not settings.model_supports_images


def validate_launch_policy(
    settings: ComputerUseSettings,
    *,
    platform_name: str | None = None,
) -> str | None:
    """Fail-closed validation of launch-time computer-use policy settings.

    Returns a descriptive error string when invalid, or ``None`` when valid.
    """
    plat = (sys.platform if platform_name is None else platform_name).lower()

    if settings.socket and settings.direct:
        return (
            "computer_use: socket and direct cannot both be set "
            "(--socket and --direct are mutually exclusive)."
        )

    manifest = settings.capability_manifest.strip()
    if manifest:
        expanded = Path(os.path.expanduser(manifest))
        if not expanded.is_absolute():
            return (
                "computer_use: capability_manifest must be an absolute (or ~) path, "
                "never project-relative."
            )
        if not expanded.is_file():
            return f"computer_use: capability_manifest file does not exist: {expanded}"

    if settings.permission_mode == "bounded":
        if settings.socket:
            return (
                'computer_use: permission_mode = "bounded" cannot be enforced with socket '
                "(--socket connects to an external cua-driver daemon that ignores child "
                "CUA_DRIVER_PERMISSION_MODE and capability manifest env vars). Launch the "
                "external daemon in bounded mode itself, or clear socket so cua-driver mcp "
                "owns its runtime."
            )
        if plat == "darwin" and not settings.direct:
            return (
                'computer_use: permission_mode = "bounded" requires direct = true on macOS. '
                "In default macOS mode, cua-driver mcp proxies to the running CuaDriver.app "
                "daemon, which ignores child CUA_DRIVER_PERMISSION_MODE and capability manifest "
                "env vars. Set direct = true (requires macOS Accessibility and Screen Recording "
                "permissions on the host process running zycode), or use "
                'permission_mode = "standard".'
            )
        if not manifest:
            return 'computer_use: permission_mode = "bounded" requires capability_manifest.'
        if not settings.approve_capability_manifest:
            return (
                'computer_use: permission_mode = "bounded" requires '
                "approve_capability_manifest = true."
            )

    return None


def build_mcp_args(
    settings: ComputerUseSettings,
    *,
    platform_name: str | None = None,
    environ: Mapping[str, str] | None = None,
) -> list[str]:
    """Construct CLI arguments for ``cua-driver``."""
    args = ["mcp"]
    if settings.socket:
        args.extend(["--socket", os.path.expanduser(settings.socket)])
    elif settings.direct:
        args.append("--direct")
    if effective_text_only(settings):
        args.append("--text-only")
    if effective_no_overlay(settings, platform_name=platform_name, environ=environ):
        args.append("--no-overlay")
    return args


def build_child_env(
    settings: ComputerUseSettings,
    *,
    platform_name: str | None = None,
    environ: Mapping[str, str] | None = None,
) -> dict[str, str]:
    """Construct a minimal allowlisted environment for ``cua-driver`` child processes.

    LLM provider credentials (``OPENAI_API_KEY``, ``ANTHROPIC_API_KEY``, ``DEEPSEEK_API_KEY``,
    ``REAL_LLM_API_KEY``, etc.) are never forwarded to the desktop driver.
    """
    plat = (sys.platform if platform_name is None else platform_name).lower()
    source = os.environ if environ is None else environ
    is_windows = plat.startswith("win")
    allowlist = _WINDOWS_ENV_ALLOWLIST if is_windows else _POSIX_ENV_ALLOWLIST

    env: dict[str, str] = {}
    if is_windows:
        by_upper = {k.upper(): v for k, v in source.items()}
        for name in allowlist:
            value = by_upper.get(name.upper())
            if value is not None:
                env[name] = value
    else:
        for name in allowlist:
            value = source.get(name)
            if value is not None:
                env[name] = value

    env["CUA_DRIVER_RS_TELEMETRY_ENABLED"] = "1" if settings.telemetry else "0"

    if (
        settings.native_wayland
        and plat.startswith("linux")
        and source.get("WAYLAND_DISPLAY", "").strip()
    ):
        env["CUA_DRIVER_RS_ENABLE_WAYLAND"] = "1"

    if not settings.socket:
        env["CUA_DRIVER_PERMISSION_MODE"] = settings.permission_mode
        if settings.capability_manifest:
            resolved_manifest = str(
                Path(os.path.expanduser(settings.capability_manifest)).resolve()
            )
            env["CUA_DRIVER_CAPABILITY_MANIFEST_FILE"] = resolved_manifest
        if settings.approve_capability_manifest:
            env["CUA_DRIVER_CAPABILITY_MANIFEST_APPROVED"] = "1"

    return env
