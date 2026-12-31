"""Stdlib-only CLI helpers for managing the persistent ``zycode-daemon`` service.

Subcommands:
  zycode daemon status [--home PATH] [--json]
  zycode daemon stop [--home PATH] [--force]
  zycode daemon install-service [--home PATH] [--daemon-bin PATH] [--dry-run]
  zycode daemon uninstall-service [--home PATH] [--dry-run]
  zycode daemon pair [--home PATH] [--no-wait]
  zycode daemon devices [--home PATH] [--json]
  zycode daemon revoke [--home PATH] DEVICE
"""

from __future__ import annotations

import argparse
import getpass
import json
import os
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path
from typing import Any
from xml.sax.saxutils import escape as xml_escape

DEFAULT_PROTOCOL_VERSION = "0.2.0"
CLIENT_VERSION = "1.12.0"
SYSTEMD_UNIT_NAME = "zycode-daemon.service"
LAUNCHD_LABEL = "dev.zycode.daemon"
WINDOWS_TASK_NAME = "ZycodeDaemon"
METHOD_NOT_FOUND = -32601
PAIR_POLL_SECONDS = 1.0
RPC_TIMEOUT_SECONDS = 5.0
#: How a call of the daemon fails: no connection or a timeout, the daemon closed the connection, or
#: its answer is not JSON.
CALL_ERRORS = (OSError, RuntimeError, ValueError)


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


def locate_daemon_binary(explicit: Path | str | None = None) -> str | None:
    """The path of ``zycode-daemon``: *explicit* > ``ZYCODE_DAEMON_BIN`` > next to this program (as
    in the bundle) > ``PATH``. None: it is not there. A service manager does not look in the
    ``PATH`` of the user, so the path is always absolute."""
    named = str(explicit or "").strip() or os.environ.get("ZYCODE_DAEMON_BIN", "").strip()
    if named:
        return str(Path(named).expanduser().absolute())
    name = "zycode-daemon.exe" if os.name == "nt" else "zycode-daemon"
    program = Path(sys.executable)
    for folder in (program.parent, program.resolve().parent):
        if (folder / name).is_file():
            return str((folder / name).absolute())
    on_path = shutil.which(name)
    return str(Path(on_path).absolute()) if on_path else None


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
    # systemd reads `%h` and the like as specifiers, also in quotes.
    value = value.replace("%", "%%")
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


def _windows_user() -> str:
    """The user as Windows names them: `DOMAIN\\user`, where the domain can be the computer."""
    user = os.environ.get("USERNAME") or getpass.getuser()
    domain = os.environ.get("USERDOMAIN")
    return f"{domain}\\{user}" if domain else user


def render_windows_task_xml(daemon_bin: str, home: Path, *, ahp: bool = False) -> str:
    """Render Windows Task Scheduler XML (to be written as UTF-16) with `--idle-timeout-secs 0`.

    The task belongs to the user who installs it: Windows takes a logon trigger for all users only
    from an administrator. Without the two battery settings, it does not start on battery."""
    user = xml_escape(_windows_user())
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
        f"      <UserId>{user}</UserId>\n"
        "    </LogonTrigger>\n"
        "  </Triggers>\n"
        "  <Principals>\n"
        '    <Principal id="Author">\n'
        f"      <UserId>{user}</UserId>\n"
        "      <LogonType>InteractiveToken</LogonType>\n"
        "      <RunLevel>LeastPrivilege</RunLevel>\n"
        "    </Principal>\n"
        "  </Principals>\n"
        "  <Settings>\n"
        "    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n"
        "    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n"
        "    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n"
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
        sock.settimeout(RPC_TIMEOUT_SECONDS)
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
    except CALL_ERRORS as exc:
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
    except (FileNotFoundError, ConnectionRefusedError) as exc:
        # Nobody listens: the daemon did not remove its files when it ended.
        print(f"zycode-daemon: already stopped ({exc})")
        return 0
    except CALL_ERRORS as exc:
        print(
            f"zycode-daemon did not answer, so it can still run ({exc}). "
            "Look with `zycode daemon status`.",
            file=sys.stderr,
        )
        return 1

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
    # The service starts in another folder.
    home = resolve_daemon_home(args.home).absolute()
    platform = _detect_platform(args.platform)
    daemon_bin = locate_daemon_binary(args.daemon_bin)
    if daemon_bin is None:
        print(
            "zycode daemon install-service: found no zycode-daemon next to this program or on "
            "PATH. Give its path with --daemon-bin.",
            file=sys.stderr,
        )
        return 1
    target = service_target_path(platform, home)
    content = render_service_definition(platform, daemon_bin, home, ahp=bool(args.ahp))
    if args.dry_run:
        print(f"# Target: {target}")
        print(content, end="" if content.endswith("\n") else "\n")
        return 0

    target.parent.mkdir(parents=True, exist_ok=True)
    # The task file of Windows says that it is UTF-16.
    target.write_text(content, encoding="utf-16" if platform == "windows" else "utf-8")
    print(f"Wrote service file: {target}")

    if platform == "linux" and shutil.which("systemctl"):
        _run_best_effort(["systemctl", "--user", "daemon-reload"])
        if not _run_best_effort(["systemctl", "--user", "enable", "--now", SYSTEMD_UNIT_NAME]):
            return _service_not_started()
    elif platform == "macos" and shutil.which("launchctl"):
        uid = os.getuid() if hasattr(os, "getuid") else 0
        _run_best_effort(["launchctl", "bootout", f"gui/{uid}", str(target)], quiet_error=True)
        if not _run_best_effort(["launchctl", "bootstrap", f"gui/{uid}", str(target)]):
            return _service_not_started()
    elif platform == "windows" and shutil.which("schtasks"):
        create = ["schtasks", "/Create", "/F", "/TN", WINDOWS_TASK_NAME, "/XML", str(target)]
        if not _run_best_effort(create):
            print("zycode daemon install-service: the service is not installed.", file=sys.stderr)
            return 1
        # The task waits for the next login. The services of the other systems start now.
        _run_best_effort(["schtasks", "/Run", "/TN", WINDOWS_TASK_NAME])
    return 0


def _service_not_started() -> int:
    print("zycode daemon install-service: the service did not start.", file=sys.stderr)
    return 1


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


class _RemoteError(Exception):
    """What went wrong, for the user."""


def _call_running(home: Path, calls: list[tuple[str, dict[str, Any]]]) -> list[dict[str, Any]]:
    """The results of ``calls`` from the daemon that runs in ``home``."""
    found = read_discovery(home)
    not_running = (
        f"zycode-daemon is not running under {home}. The desktop app and `zypi attach` start it; "
        "`zycode daemon install-service` keeps it running."
    )
    if found is None:
        raise _RemoteError(not_running)
    discovery, token = found
    try:
        endpoint = str(discovery.get("ipc_endpoint") or "")
        responses = _ipc_rpc_sequence(endpoint, token, calls)
    except CALL_ERRORS as exc:
        raise _RemoteError(f"{not_running} ({exc})") from exc
    results = []
    for response in responses[1:]:
        error = response.get("error")
        if error is not None:
            if error.get("code") == METHOD_NOT_FOUND:
                version = discovery.get("daemon_version")
                raise _RemoteError(
                    f"the running zycode-daemon ({version}) is too old for paired devices. "
                    "Stop it with `zycode daemon stop` and start the new one."
                )
            raise _RemoteError(str(error.get("message") or error))
        results.append(response.get("result") or {})
    return results


def _remote_devices(home: Path) -> dict[str, Any]:
    return _call_running(home, [("zycode/remote/devices", {})])[0]


def _qr_lines(rows: list[str]) -> list[str]:
    """The QR code for a terminal: two rows of squares in each line, black on white whatever the
    theme is, with the light border of 4 squares that the standard asks for."""
    empty = "0" * (len(rows[0]) + 8)
    squares = [empty] * 4 + [f"0000{row}0000" for row in rows] + [empty] * 5
    glyphs = {("0", "0"): " ", ("0", "1"): "▄", ("1", "0"): "▀", ("1", "1"): "█"}
    pairs = zip(squares[::2], squares[1::2], strict=False)
    lines = ("".join(glyphs[both] for both in zip(*pair, strict=True)) for pair in pairs)
    return [f"\x1b[38;5;16;48;5;231m{line}\x1b[0m" for line in lines]


def _console_reads_colors() -> bool:
    """An older Windows console shows the codes of the colors as text until a program asks it to
    read them."""
    if sys.platform != "win32":
        return True
    import ctypes

    kernel32 = ctypes.WinDLL("kernel32")
    kernel32.GetStdHandle.restype = ctypes.c_void_p
    console = ctypes.c_void_p(kernel32.GetStdHandle(-11))  # STD_OUTPUT_HANDLE
    mode = ctypes.c_uint32()
    if not kernel32.GetConsoleMode(console, ctypes.byref(mode)):
        return False
    # ENABLE_VIRTUAL_TERMINAL_PROCESSING
    return bool(kernel32.SetConsoleMode(console, ctypes.c_uint32(mode.value | 4)))


def _print_qr(rows: list[str]) -> None:
    """Print the QR code where a camera can read it: in a terminal that is wide enough. An older
    daemon makes none."""
    if not rows or not sys.stdout.isatty():
        return
    try:
        "▀▄█".encode(sys.stdout.encoding)
    except UnicodeEncodeError:
        return
    width = len(rows[0]) + 8
    if shutil.get_terminal_size().columns < width:
        print(f"For a QR code, make the terminal {width} columns wide and run the command again.")
    elif _console_reads_colors():
        print("\n".join(_qr_lines(rows)))
    print()


def _cmd_pair(args: argparse.Namespace) -> int:
    home = resolve_daemon_home(args.home)
    before, made = _call_running(
        home, [("zycode/remote/devices", {}), ("zycode/remote/pair_start", {})]
    )
    minutes = round((made["expires_at_ms"] / 1000 - time.time()) / 60)
    print(made["link"])
    print()
    _print_qr(made.get("qr", []))
    print(f"Open this link on the device. It works once, for {minutes} minutes.")
    print("Keep it secret: who uses it first can run commands on this computer.")
    if args.no_wait:
        return 0

    # A device that pairs again keeps its id, and gets a new time.
    known = {(d["id"], d["created_at_ms"]) for d in before["devices"]}
    print("Waiting for the device (Ctrl+C ends the wait; the link stays valid) ...", flush=True)
    try:
        while time.time() * 1000 < made["expires_at_ms"]:
            time.sleep(PAIR_POLL_SECONDS)
            for device in _remote_devices(home)["devices"]:
                if (device["id"], device["created_at_ms"]) not in known:
                    print(f"Paired: {device['name']}")
                    return 0
    except KeyboardInterrupt:
        print()
        return 130
    print("The link expired, and no device used it. Run the command again.", file=sys.stderr)
    return 1


def _cmd_devices(args: argparse.Namespace) -> int:
    shown = _remote_devices(resolve_daemon_home(args.home))
    if args.json:
        print(json.dumps(shown, indent=2, ensure_ascii=False))
        return 0
    # A line for each way that the configuration has: the port, the relay, or both.
    if shown.get("listen"):
        print(f"Remote access: on, {shown['listen']}")
    elif shown.get("problem"):
        print(f"Remote access: not available: {shown['problem']}")
    if shown.get("relay"):
        print(f"Remote access: on, through the relay {shown['relay']}")
    elif shown.get("relay_problem"):
        print(f"Remote access: not available through the relay: {shown['relay_problem']}")
    if not any(shown.get(key) for key in ("listen", "problem", "relay", "relay_problem")):
        print("Remote access: off")
    for device in shown["devices"]:
        seen = device.get("last_seen_at_ms")
        state = "connected" if device["connected"] else f"last seen {_local_time(seen)}"
        paired = _local_time(device["created_at_ms"])
        print(f"  {device['id']}  {device['name']}  (paired {paired}, {state})")
    if not shown["devices"]:
        print("  no paired devices")
    return 0


def _local_time(ms: int | None) -> str:
    return "never" if ms is None else time.strftime("%Y-%m-%d %H:%M", time.localtime(ms / 1000))


def _cmd_revoke(args: argparse.Namespace) -> int:
    home = resolve_daemon_home(args.home)
    devices = _remote_devices(home)["devices"]
    # A device chooses its name, so the id comes first: no name can stand for another device.
    matches = [d for d in devices if d["id"] == args.device]
    matches = matches or [d for d in devices if d["name"] == args.device]
    if len(matches) != 1:
        why = "several devices have the name" if matches else "no paired device has the id or name"
        raise _RemoteError(f"{why} {args.device!r}; see `zycode daemon devices` and give the id")
    device = matches[0]
    if not _call_running(home, [("zycode/remote/revoke", {"id": device["id"]})])[0]["revoked"]:
        raise _RemoteError(f"the device {device['name']!r} is not paired any more")
    print(f"Revoked: {device['name']}. Its connections are closed.")
    print("A turn that it started goes on: look at the running sessions, and stop it if needed.")
    return 0


def _run_best_effort(cmd: list[str], *, quiet_error: bool = False) -> bool:
    """Run *cmd* and say what went wrong. True: it worked."""
    try:
        proc = subprocess.run(cmd, check=False, capture_output=True, text=True)
    except OSError as exc:
        if not quiet_error:
            print(f"note: failed to run {' '.join(cmd)}: {exc}", file=sys.stderr)
        return False
    if proc.returncode != 0 and not quiet_error:
        detail = (proc.stderr or proc.stdout).strip()
        if detail:
            print(f"note: {' '.join(cmd)}: {detail}", file=sys.stderr)
    return proc.returncode == 0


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

    p_pair = sub.add_parser(
        "pair",
        help="Make a link that lets one device (a phone, another computer) use this daemon.",
    )
    p_pair.add_argument(
        "--no-wait", action="store_true", help="Print the link and do not wait for the device."
    )
    p_devices = sub.add_parser("devices", help="List the paired devices.")
    p_devices.add_argument("--json", action="store_true", help="Emit machine-readable JSON.")
    p_revoke = sub.add_parser(
        "revoke", help="Take the access of a paired device away and close its connections."
    )
    p_revoke.add_argument("device", metavar="DEVICE", help="The id or the name of the device.")
    for command in (p_pair, p_devices, p_revoke):
        command.add_argument(
            "--home", type=Path, default=None, help="Override ZYCODE_HOME directory."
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
    remote = {"pair": _cmd_pair, "devices": _cmd_devices, "revoke": _cmd_revoke}
    if args.subcommand in remote:
        try:
            return remote[args.subcommand](args)
        except _RemoteError as exc:
            print(f"zycode daemon {args.subcommand}: {exc}", file=sys.stderr)
            return 1
    parser.error(f"unknown daemon subcommand: {args.subcommand}")
    return 2
