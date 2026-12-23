"""Stdlib-only CLI helpers for managing the persistent ``zycode-daemon`` service.

Subcommands:
  zycode daemon status [--home PATH] [--json]
  zycode daemon stop [--home PATH] [--force]
  zycode daemon install-service [--home PATH] [--daemon-bin PATH] [--dry-run]
  zycode daemon uninstall-service [--home PATH] [--dry-run]
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
from pathlib import Path
from typing import Any
from xml.sax.saxutils import escape as xml_escape

DEFAULT_PROTOCOL_VERSION = "0.2.0"
CLIENT_VERSION = "1.10.0"
SYSTEMD_UNIT_NAME = "zycode-daemon.service"
LAUNCHD_LABEL = "dev.zycode.daemon"
WINDOWS_TASK_NAME = "ZycodeDaemon"


def resolve_daemon_home(explicit: Path | str | None = None) -> Path:
    """Resolve ZYCODE_HOME > PI_HOME > ~/.zycode (with ~/.pi-python legacy fallback)."""
    if explicit is not None:
        raw = str(explicit).strip()
        if raw:
            return Path(raw).expanduser()
    for env_key in ("ZYCODE_HOME", "PI_HOME"):
        val = os.environ.get(env_key, "").strip()
        if val:
            return Path(val).expanduser()
    primary = Path.home() / ".zycode"
    legacy = Path.home() / ".pi-python"
    if not primary.exists() and legacy.exists():
        return legacy
    return primary


def read_discovery(home: Path) -> tuple[dict[str, Any], str] | None:
    """Read `<home>/daemon/daemon.json` and `<home>/daemon/daemon.token` when present."""
    disc_path = home / "daemon" / "daemon.json"
    tok_path = home / "daemon" / "daemon.token"
    try:
        discovery = json.loads(disc_path.read_text(encoding="utf-8"))
        token = tok_path.read_text(encoding="utf-8").strip()
    except OSError:
        return None
    except json.JSONDecodeError:
        return None
    if not isinstance(discovery, dict) or not token:
        return None
    return discovery, token


def locate_daemon_binary(explicit: Path | str | None = None) -> str:
    """Resolve `zycode-daemon` executable path or fall back to executable name."""
    if explicit is not None:
        raw = str(explicit).strip()
        if raw:
            return str(Path(raw).expanduser())
    env_bin = os.environ.get("ZYCODE_DAEMON_BIN", "").strip()
    if env_bin:
        return env_bin
    on_path = shutil.which("zycode-daemon")
    if on_path:
        return on_path
    if os.name == "nt":
        win_on_path = shutil.which("zycode-daemon.exe")
        if win_on_path:
            return win_on_path
    return "zycode-daemon.exe" if os.name == "nt" else "zycode-daemon"


def _detect_platform(requested: str) -> str:
    if requested != "auto":
        return requested
    if sys.platform == "darwin":
        return "macos"
    if os.name == "nt" or sys.platform.startswith("win"):
        return "windows"
    return "linux"


def service_target_path(platform: str, home: Path) -> Path:
    """Return the user service definition path for `linux`, `macos`, or `windows`."""
    if platform == "linux":
        xdg = os.environ.get("XDG_CONFIG_HOME", "").strip()
        base = Path(xdg).expanduser() if xdg else (Path.home() / ".config")
        return base / "systemd" / "user" / SYSTEMD_UNIT_NAME
    if platform == "macos":
        return Path.home() / "Library" / "LaunchAgents" / f"{LAUNCHD_LABEL}.plist"
    return home / "daemon" / "zycode-daemon-task.xml"


def render_systemd_unit(daemon_bin: str, home: Path, *, ahp: bool = False) -> str:
    """Render systemd `--user` unit passing `--idle-timeout-secs 0` for always-on daemon."""
    exec_parts = [daemon_bin, "--home", str(home), "--idle-timeout-secs", "0"]
    if ahp:
        exec_parts.append("--ahp")
    quoted = " ".join(_systemd_quote(part) for part in exec_parts)
    return (
        "[Unit]\n"
        "Description=zycode Background Agent Daemon\n"
        "After=default.target\n"
        "\n"
        "[Service]\n"
        "Type=simple\n"
        f"ExecStart={quoted}\n"
        "Restart=on-failure\n"
        "RestartSec=3\n"
        "\n"
        "[Install]\n"
        "WantedBy=default.target\n"
    )


def _systemd_quote(value: str) -> str:
    if any(ch.isspace() or ch in "\"'\\$" for ch in value):
        escaped = value.replace("\\", "\\\\").replace('"', '\\"').replace("$", "$$")
        return f'"{escaped}"'
    return value


def render_launchd_plist(daemon_bin: str, home: Path, *, ahp: bool = False) -> str:
    """Render macOS launchd user agent plist passing `--idle-timeout-secs 0`."""
    args = [daemon_bin, "--home", str(home), "--idle-timeout-secs", "0"]
    if ahp:
        args.append("--ahp")
    args_xml = "\n".join(f"      <string>{xml_escape(item)}</string>" for item in args)
    log_dir = home / "daemon"
    stdout_log = xml_escape(str(log_dir / "daemon.stdout.log"))
    stderr_log = xml_escape(str(log_dir / "daemon.stderr.log"))
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" '
        '"http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
        '<plist version="1.0">\n'
        "<dict>\n"
        "  <key>Label</key>\n"
        f"  <string>{LAUNCHD_LABEL}</string>\n"
        "  <key>ProgramArguments</key>\n"
        "  <array>\n"
        f"{args_xml}\n"
        "  </array>\n"
        "  <key>RunAtLoad</key>\n"
        "  <true/>\n"
        "  <key>KeepAlive</key>\n"
        "  <true/>\n"
        "  <key>StandardOutPath</key>\n"
        f"  <string>{stdout_log}</string>\n"
        "  <key>StandardErrorPath</key>\n"
        f"  <string>{stderr_log}</string>\n"
        "</dict>\n"
        "</plist>\n"
    )


def render_windows_task_xml(daemon_bin: str, home: Path, *, ahp: bool = False) -> str:
    """Render Windows Task Scheduler XML (UTF-16/UTF-8 compatible) with `--idle-timeout-secs 0`."""
    args = [f'--home "{home}"', "--idle-timeout-secs 0"]
    if ahp:
        args.append("--ahp")
    arg_str = " ".join(args)
    return (
        '<?xml version="1.0" encoding="UTF-16"?>\n'
        '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">\n'
        "  <RegistrationInfo>\n"
        "    <Description>zycode Background Agent Daemon</Description>\n"
        "  </RegistrationInfo>\n"
        "  <Triggers>\n"
        "    <LogonTrigger>\n"
        "      <Enabled>true</Enabled>\n"
        "    </LogonTrigger>\n"
        "  </Triggers>\n"
        "  <Settings>\n"
        "    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n"
        "    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n"
        "    <AllowStartOnDemand>true</AllowStartOnDemand>\n"
        "    <Enabled>true</Enabled>\n"
        "  </Settings>\n"
        '  <Actions Context="Author">\n'
        "    <Exec>\n"
        f"      <Command>{xml_escape(daemon_bin)}</Command>\n"
        f"      <Arguments>{xml_escape(arg_str)}</Arguments>\n"
        "    </Exec>\n"
        "  </Actions>\n"
        "</Task>\n"
    )


def render_service_definition(
    platform: str, daemon_bin: str, home: Path, *, ahp: bool = False
) -> str:
    if platform == "linux":
        return render_systemd_unit(daemon_bin, home, ahp=ahp)
    if platform == "macos":
        return render_launchd_plist(daemon_bin, home, ahp=ahp)
    return render_windows_task_xml(daemon_bin, home, ahp=ahp)


def _ipc_rpc_sequence(
    endpoint: str, token: str, calls: list[tuple[str, dict[str, Any]]]
) -> list[dict[str, Any]]:
    handshake = (
        "zycode/daemon/handshake",
        {
            "token": token,
            "client_name": "zycode-daemon-cli",
            "client_version": CLIENT_VERSION,
            "protocol_version": DEFAULT_PROTOCOL_VERSION,
        },
    )
    sequence = [handshake, *calls]
    if os.name == "nt" or endpoint.startswith("\\\\.\\pipe\\"):
        return _pipe_rpc_sequence(endpoint, sequence)
    return _unix_rpc_sequence(endpoint, sequence)


def _unix_rpc_sequence(
    endpoint: str, sequence: list[tuple[str, dict[str, Any]]]
) -> list[dict[str, Any]]:
    responses: list[dict[str, Any]] = []
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(5.0)
        sock.connect(endpoint)
        reader = sock.makefile("r", encoding="utf-8", errors="replace")
        for idx, (method, params) in enumerate(sequence, start=1):
            payload = (
                json.dumps({"jsonrpc": "2.0", "id": idx, "method": method, "params": params}) + "\n"
            )
            sock.sendall(payload.encode("utf-8"))
            resp = _read_response_for_id(reader, idx)
            responses.append(resp)
    return responses


def _pipe_rpc_sequence(
    endpoint: str, sequence: list[tuple[str, dict[str, Any]]]
) -> list[dict[str, Any]]:
    responses: list[dict[str, Any]] = []
    with open(endpoint, "r+b", buffering=0) as pipe:
        for idx, (method, params) in enumerate(sequence, start=1):
            payload = (
                json.dumps({"jsonrpc": "2.0", "id": idx, "method": method, "params": params}) + "\n"
            )
            pipe.write(payload.encode("utf-8"))
            while True:
                raw = _read_line_from_raw(pipe)
                if not raw:
                    raise RuntimeError("daemon pipe closed before RPC response")
                msg = json.loads(raw)
                if msg.get("id") == idx:
                    responses.append(msg)
                    break
    return responses


def _read_line_from_raw(stream: Any) -> str:
    buf = bytearray()
    while True:
        chunk = stream.read(1)
        if not chunk:
            break
        if chunk == b"\n":
            break
        buf.extend(chunk)
    return buf.decode("utf-8", errors="replace").strip()


def _read_response_for_id(reader: Any, expected_id: int) -> dict[str, Any]:
    while True:
        line = reader.readline()
        if not line:
            raise RuntimeError("daemon socket closed before RPC response")
        stripped = line.strip()
        if not stripped:
            continue
        frame = json.loads(stripped)
        if frame.get("id") == expected_id:
            return frame


def _cmd_status(args: argparse.Namespace) -> int:
    home = resolve_daemon_home(args.home)
    found = read_discovery(home)
    if found is None:
        if args.json:
            print(json.dumps({"running": False, "home": str(home)}))
        else:
            print(f"zycode-daemon: stopped (no active discovery under {home})")
        return 1
    discovery, token = found
    endpoint = str(discovery.get("ipc_endpoint") or "")
    try:
        responses = _ipc_rpc_sequence(endpoint, token, [("zycode/daemon/status", {})])
    except OSError as exc:
        if args.json:
            print(
                json.dumps(
                    {
                        "running": False,
                        "stale": True,
                        "home": str(home),
                        "error": str(exc),
                        "discovery": discovery,
                    }
                )
            )
        else:
            print(f"zycode-daemon: stale/unreachable ({exc}) under {home}")
        return 1

    hs_resp, status_resp = responses[0], responses[1]
    if "error" in status_resp:
        err = status_resp["error"]
        print(f"error querying daemon status: {err}", file=sys.stderr)
        return 1
    status = status_resp.get("result") or {}
    if args.json:
        print(
            json.dumps(
                {
                    "running": True,
                    "home": str(home),
                    "discovery": discovery,
                    "handshake": hs_resp.get("result"),
                    "status": status,
                },
                indent=2,
            )
        )
        return 0
    print(f"zycode-daemon: running (pid={status.get('pid', discovery.get('pid'))})")
    print(f"  home: {home}")
    print(f"  epoch: {status.get('daemon_epoch', discovery.get('daemon_epoch'))}")
    print(f"  protocol: {discovery.get('protocol_version')}")
    print(f"  endpoint: {endpoint}")
    if discovery.get("ahp_port"):
        print(f"  ahp: port {discovery['ahp_port']} ({discovery.get('ahp_path', '/ahp')})")
    print(
        f"  sessions={status.get('session_count', 0)} "
        f"clients={status.get('attached_clients', 0)} "
        f"active_turns={status.get('active_turns', 0)} "
        f"pending_approvals={status.get('pending_approvals', 0)}"
    )
    return 0


def _cmd_stop(args: argparse.Namespace) -> int:
    home = resolve_daemon_home(args.home)
    found = read_discovery(home)
    if found is None:
        print(f"zycode-daemon: not running under {home}")
        return 0
    discovery, token = found
    endpoint = str(discovery.get("ipc_endpoint") or "")
    try:
        responses = _ipc_rpc_sequence(
            endpoint,
            token,
            [("zycode/daemon/drain_and_restart", {"force": bool(args.force)})],
        )
    except OSError as exc:
        print(f"zycode-daemon: already stopped or unreachable ({exc})")
        return 0

    drain_resp = responses[1]
    if "error" in drain_resp:
        print(f"error stopping daemon: {drain_resp['error']}", file=sys.stderr)
        return 1
    result = drain_resp.get("result") or {}
    if result.get("drained"):
        print(f"zycode-daemon: drained and stopping (epoch={result.get('daemon_epoch')})")
        return 0
    print(
        "zycode-daemon: busy "
        f"(active_turns={result.get('active_turns', 0)}, "
        f"pending_approvals={result.get('pending_approvals', 0)}); pass --force to stop anyway",
        file=sys.stderr,
    )
    return 1


def _cmd_install_service(args: argparse.Namespace) -> int:
    home = resolve_daemon_home(args.home)
    platform = _detect_platform(args.platform)
    daemon_bin = locate_daemon_binary(args.daemon_bin)
    target = service_target_path(platform, home)
    content = render_service_definition(platform, daemon_bin, home, ahp=bool(args.ahp))
    if args.dry_run:
        print(f"# Target: {target}")
        print(content, end="" if content.endswith("\n") else "\n")
        return 0

    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(content, encoding="utf-8")
    print(f"Wrote service file: {target}")

    if platform == "linux" and shutil.which("systemctl"):
        _run_best_effort(["systemctl", "--user", "daemon-reload"])
        _run_best_effort(["systemctl", "--user", "enable", "--now", SYSTEMD_UNIT_NAME])
    elif platform == "macos" and shutil.which("launchctl"):
        uid = os.getuid() if hasattr(os, "getuid") else 0
        _run_best_effort(["launchctl", "bootout", f"gui/{uid}", str(target)], quiet_error=True)
        _run_best_effort(["launchctl", "bootstrap", f"gui/{uid}", str(target)])
    elif platform == "windows" and shutil.which("schtasks"):
        _run_best_effort(
            [
                "schtasks",
                "/Create",
                "/F",
                "/TN",
                WINDOWS_TASK_NAME,
                "/XML",
                str(target),
            ]
        )
    return 0


def _cmd_uninstall_service(args: argparse.Namespace) -> int:
    home = resolve_daemon_home(args.home)
    platform = _detect_platform(args.platform)
    target = service_target_path(platform, home)
    if args.dry_run:
        print(f"Would disable and remove {target}")
        return 0

    if platform == "linux" and shutil.which("systemctl"):
        _run_best_effort(["systemctl", "--user", "disable", "--now", SYSTEMD_UNIT_NAME])
    elif platform == "macos" and shutil.which("launchctl"):
        uid = os.getuid() if hasattr(os, "getuid") else 0
        _run_best_effort(["launchctl", "bootout", f"gui/{uid}", str(target)], quiet_error=True)
    elif platform == "windows" and shutil.which("schtasks"):
        _run_best_effort(
            ["schtasks", "/Delete", "/F", "/TN", WINDOWS_TASK_NAME],
            quiet_error=True,
        )

    if target.exists():
        target.unlink()
        print(f"Removed service file: {target}")
    else:
        print(f"Service file not present: {target}")
    if platform == "linux" and shutil.which("systemctl"):
        _run_best_effort(["systemctl", "--user", "daemon-reload"])
    return 0


def _run_best_effort(cmd: list[str], *, quiet_error: bool = False) -> None:
    try:
        proc = subprocess.run(cmd, check=False, capture_output=True, text=True)
    except OSError as exc:
        if not quiet_error:
            print(f"note: failed to run {' '.join(cmd)}: {exc}", file=sys.stderr)
        return
    if proc.returncode != 0 and not quiet_error:
        detail = (proc.stderr or proc.stdout).strip()
        if detail:
            print(f"note: {' '.join(cmd)}: {detail}", file=sys.stderr)


def build_daemon_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="zycode daemon",
        description="Manage the persistent zycode-daemon background service.",
    )
    sub = parser.add_subparsers(dest="subcommand", required=True)

    p_status = sub.add_parser("status", help="Show running status of zycode-daemon.")
    p_status.add_argument("--home", type=Path, default=None, help="Override ZYCODE_HOME directory.")
    p_status.add_argument("--json", action="store_true", help="Emit machine-readable JSON.")

    p_stop = sub.add_parser("stop", help="Gracefully drain and stop zycode-daemon.")
    p_stop.add_argument("--home", type=Path, default=None, help="Override ZYCODE_HOME directory.")
    p_stop.add_argument(
        "--force", action="store_true", help="Stop even with active turns or approvals."
    )

    p_install = sub.add_parser(
        "install-service",
        help="Install an always-on user service (--idle-timeout-secs 0).",
    )
    p_install.add_argument(
        "--home", type=Path, default=None, help="Override ZYCODE_HOME directory."
    )
    p_install.add_argument(
        "--daemon-bin",
        type=Path,
        default=None,
        help="Explicit path to zycode-daemon binary.",
    )
    p_install.add_argument(
        "--ahp",
        action="store_true",
        help="Also enable the AHP WebSocket server (--ahp) in the service.",
    )
    p_install.add_argument(
        "--platform",
        choices=("auto", "linux", "macos", "windows"),
        default="auto",
        help="Target service manager (default: current OS).",
    )
    p_install.add_argument(
        "--dry-run",
        action="store_true",
        help="Print generated service definition without writing or activating.",
    )

    p_uninstall = sub.add_parser(
        "uninstall-service",
        help="Disable and remove the installed zycode-daemon user service.",
    )
    p_uninstall.add_argument(
        "--home", type=Path, default=None, help="Override ZYCODE_HOME directory."
    )
    p_uninstall.add_argument(
        "--platform",
        choices=("auto", "linux", "macos", "windows"),
        default="auto",
        help="Target service manager (default: current OS).",
    )
    p_uninstall.add_argument(
        "--dry-run",
        action="store_true",
        help="Show target path without modifying files or services.",
    )
    return parser


def run_daemon_cli(argv: list[str]) -> int:
    parser = build_daemon_parser()
    args = parser.parse_args(argv)
    if args.subcommand == "status":
        return _cmd_status(args)
    if args.subcommand == "stop":
        return _cmd_stop(args)
    if args.subcommand == "install-service":
        return _cmd_install_service(args)
    if args.subcommand == "uninstall-service":
        return _cmd_uninstall_service(args)
    parser.error(f"unknown daemon subcommand: {args.subcommand}")
    return 2
