"""``zycode daemon status``, ``stop`` and ``install-service`` when something goes wrong: the exit
code and the text must not say that all is well. The daemon is a real Unix socket."""

from __future__ import annotations

import contextlib
import json
import os
import shutil
import socket
import subprocess
import tempfile
import threading
from collections.abc import Callable, Iterator
from pathlib import Path

import pytest

from pi_agent_cli import daemon_cli

pytestmark = pytest.mark.skipif(
    not hasattr(socket, "AF_UNIX") or os.name == "nt", reason="needs a Unix socket"
)

HANDSHAKE = b'{"jsonrpc":"2.0","id":1,"result":{}}\n'


@pytest.fixture
def daemon(tmp_path: Path) -> Iterator[Callable[[Callable[[socket.socket], None]], Path]]:
    """Starts a daemon that treats each connection as the test says, and gives its home."""
    # The path of a socket is short on macOS: not under tmp_path.
    folder = Path(tempfile.mkdtemp(prefix="zcd-"))
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(str(folder / "s"))
    server.listen(4)

    def start(treat: Callable[[socket.socket], None]) -> Path:
        def serve() -> None:
            while True:
                try:
                    connection, _ = server.accept()
                except OSError:
                    return
                with connection:
                    treat(connection)

        threading.Thread(target=serve, daemon=True).start()
        (tmp_path / "daemon").mkdir()
        (tmp_path / "daemon" / "daemon.token").write_text("tok\n", encoding="utf-8")
        discovery = {"pid": 4242, "ipc_endpoint": str(folder / "s")}
        (tmp_path / "daemon" / "daemon.json").write_text(json.dumps(discovery), encoding="utf-8")
        return tmp_path

    yield start
    # `shutdown` wakes `accept` up; `close` alone does not on Linux.
    with contextlib.suppress(OSError):
        server.shutdown(socket.SHUT_RDWR)
    server.close()
    shutil.rmtree(folder)


def _no_answer(connection: socket.socket) -> None:
    connection.recv(4096)
    connection.sendall(HANDSHAKE)
    # Until the command line gives up and closes its end.
    while connection.recv(4096):
        pass


def _hangs_up(connection: socket.socket) -> None:
    connection.recv(4096)
    connection.sendall(HANDSHAKE)
    connection.recv(4096)


def _writes_nonsense(connection: socket.socket) -> None:
    connection.recv(4096)
    connection.sendall(b"not json\n")


@pytest.mark.parametrize("treat", [_no_answer, _hangs_up, _writes_nonsense])
def test_stop_does_not_say_stopped_when_the_daemon_did_not_answer(
    daemon, treat, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
):
    """The daemon took the connection, so it runs. An upgrade script that reads "already stopped"
    and exit code 0 goes on while the old daemon still runs."""
    monkeypatch.setattr(daemon_cli, "RPC_TIMEOUT_SECONDS", 0.2, raising=False)
    home = daemon(treat)

    code = daemon_cli.run_daemon_cli(["stop", "--home", str(home)])

    said = capsys.readouterr()
    assert code == 1, said
    assert "already stopped" not in said.out + said.err
    assert "zycode daemon status" in said.err


def test_stop_of_a_daemon_that_is_gone_is_no_error(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
):
    """A daemon that was killed leaves its discovery file."""
    (tmp_path / "daemon").mkdir()
    (tmp_path / "daemon" / "daemon.token").write_text("tok\n", encoding="utf-8")
    discovery = {"pid": 4242, "ipc_endpoint": str(tmp_path / "gone.sock")}
    (tmp_path / "daemon" / "daemon.json").write_text(json.dumps(discovery), encoding="utf-8")

    assert daemon_cli.run_daemon_cli(["stop", "--home", str(tmp_path)]) == 0
    assert "already stopped" in capsys.readouterr().out


@pytest.mark.parametrize("treat", [_hangs_up, _writes_nonsense])
def test_status_answers_in_json_when_the_daemon_hangs_up(
    daemon, treat, capsys: pytest.CaptureFixture[str]
):
    home = daemon(treat)

    code = daemon_cli.run_daemon_cli(["status", "--home", str(home), "--json"])

    answer = json.loads(capsys.readouterr().out)
    assert code == 1
    assert (answer["running"], answer["stale"]) == (False, True)


def test_a_percent_sign_in_a_path_stays_in_the_systemd_unit():
    """systemd reads `%h` as the home folder of the user (systemd.unit(5), "Specifiers")."""
    unit = daemon_cli.render_systemd_unit("/opt/a%hb/zycode-daemon", Path("/srv/100%home"))

    assert "ExecStart=/opt/a%%hb/zycode-daemon --home /srv/100%%home --idle" in unit


@pytest.mark.skipif(not shutil.which("systemd-analyze"), reason="needs systemd-analyze")
def test_systemd_finds_a_daemon_with_a_percent_sign_in_its_path(tmp_path: Path):
    program = tmp_path / "a%hb" / "zycode-daemon"
    program.parent.mkdir()
    shutil.copy("/bin/true", program)
    unit = tmp_path / "zycode-daemon.service"
    unit.write_text(daemon_cli.render_systemd_unit(str(program), tmp_path / "h"), "utf-8")

    checked = subprocess.run(
        ["systemd-analyze", "verify", "--man=no", str(unit)], capture_output=True, text=True
    )

    assert "is not executable" not in checked.stderr


@pytest.mark.parametrize(
    ("platform", "refused"),
    [("linux", ["systemctl", "--user", "enable"]), ("macos", ["launchctl", "bootstrap"])],
)
def test_a_service_that_does_not_start_is_an_error(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    platform: str,
    refused: list[str],
):
    """As on Windows. On Linux, `systemctl --user` has no bus in a container or after `su`."""
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    monkeypatch.setattr(daemon_cli.Path, "home", lambda: tmp_path)
    monkeypatch.setattr(daemon_cli.shutil, "which", lambda name: name)

    def run(cmd: list[str], **_: object) -> bool:
        return cmd[: len(refused)] != refused

    monkeypatch.setattr(daemon_cli, "_run_best_effort", run)
    argv = ["install-service", "--platform", platform, "--daemon-bin", "/opt/zycode-daemon"]

    code = daemon_cli.run_daemon_cli([*argv, "--home", str(tmp_path / "h")])

    assert code == 1
    assert "did not start" in capsys.readouterr().err
