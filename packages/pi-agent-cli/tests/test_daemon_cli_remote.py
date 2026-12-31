"""``zycode daemon pair``, ``devices`` and ``revoke``: what the user reads and the exit code.

The daemon is a fake here. ``crates/zycode-daemon/tests/remote_device.rs`` runs the same commands
with a real daemon and a real device.
"""

from __future__ import annotations

import json
import re
import sys
import time
from pathlib import Path
from typing import Any

import pytest

from pi_agent_cli import daemon_cli

LINK = "zycode://pair?v=1&k=K&s=S&d=100.64.0.10%3A47800&n=desk"
#: Not a real QR code. An odd number of rows, as each real one has.
QR = ["110", "010", "101"]


def _device(id_: str, name: str, created: int = 1_000, **more: Any) -> dict[str, Any]:
    return {"id": id_, "name": name, "created_at_ms": created, "connected": False, **more}


class FakeDaemon:
    """Answers the calls of the command line. ``errors`` gives a method an error."""

    def __init__(self) -> None:
        self.devices: list[dict[str, Any]] = []
        self.shown: dict[str, Any] = {"listen": "100.64.0.10:47800"}
        self.errors: dict[str, dict[str, Any]] = {}
        self.valid_ms = 600_000
        self.made: dict[str, Any] = {"link": LINK, "qr": QR}
        self.revoked: list[str] = []
        #: Runs before each list of devices after the first one.
        self.on_poll = lambda: None
        self._lists = 0

    def __call__(
        self, endpoint: str, token: str, calls: list[tuple[str, dict[str, Any]]]
    ) -> list[dict[str, Any]]:
        assert (endpoint, token) == ("/run/zd.sock", "tok")
        return [{"result": {}}, *(self._answer(*call) for call in calls)]

    def _answer(self, method: str, params: dict[str, Any]) -> dict[str, Any]:
        if method in self.errors:
            return {"error": self.errors[method]}
        if method == "zycode/remote/devices":
            self._lists += 1
            assert self._lists < 10, "`pair` asks again and again, and does not see the device"
            if self._lists > 1:
                self.on_poll()
            return {"result": {"devices": list(self.devices), **self.shown}}
        if method == "zycode/remote/pair_start":
            return {"result": {**self.made, "expires_at_ms": time.time() * 1000 + self.valid_ms}}
        assert method == "zycode/remote/revoke", method
        self.revoked.append(params["id"])
        return {"result": {"revoked": True}}


@pytest.fixture
def daemon(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> FakeDaemon:
    folder = tmp_path / "daemon"
    folder.mkdir()
    discovery = {"ipc_endpoint": "/run/zd.sock", "daemon_version": "1.9.0"}
    (folder / "daemon.json").write_text(json.dumps(discovery), encoding="utf-8")
    (folder / "daemon.token").write_text("tok\n", encoding="utf-8")
    fake = FakeDaemon()
    monkeypatch.setattr(daemon_cli, "_ipc_rpc_sequence", fake)
    monkeypatch.setattr(daemon_cli, "PAIR_POLL_SECONDS", 0)
    return fake


@pytest.fixture
def run(tmp_path: Path, capsys: pytest.CaptureFixture[str]):
    def _run(*argv: str) -> tuple[int, str, str]:
        code = daemon_cli.run_daemon_cli([*argv, "--home", str(tmp_path)])
        said = capsys.readouterr()
        return code, said.out, said.err

    return _run


@pytest.mark.parametrize("argv", [("pair",), ("devices",), ("revoke", "x")])
def test_without_a_daemon_the_user_learns_how_to_start_one(run, argv):
    code, out, err = run(*argv)
    assert (code, out) == (1, "")
    assert "is not running" in err and "install-service" in err


def test_an_older_daemon_is_named_as_the_reason(run, daemon: FakeDaemon):
    daemon.errors["zycode/remote/devices"] = {"code": -32601, "message": "method not found: x"}
    code, _, err = run("devices")
    assert code == 1
    assert "1.9.0" in err and "too old" in err and "zycode daemon stop" in err


def test_pair_passes_on_why_the_daemon_makes_no_link(run, daemon: FakeDaemon):
    why = "remote access is off. To turn it on, write the section [daemon.remote]"
    daemon.errors["zycode/remote/pair_start"] = {"code": -32600, "message": why}
    code, out, err = run("pair")
    assert (code, out) == (1, "")
    assert why in err


def test_pair_ends_when_the_new_device_is_in_the_list(run, daemon: FakeDaemon):
    daemon.devices = [_device("a", "old tablet")]
    daemon.on_poll = lambda: daemon.devices.append(_device("b", "My Pixel", 2_000))
    code, out, _ = run("pair")
    assert code == 0
    assert out.splitlines()[0] == LINK, "a script reads the link from the first line"
    assert "for 10 minutes" in out
    assert out.splitlines()[-1] == "Paired: My Pixel"


def _terminal(monkeypatch: pytest.MonkeyPatch, columns: int, encoding: str = "utf-8") -> None:
    monkeypatch.setattr(sys.stdout, "isatty", lambda: True)
    monkeypatch.setattr(type(sys.stdout), "encoding", encoding)
    monkeypatch.setattr(daemon_cli, "_console_reads_colors", lambda: True)
    # Not a patch of `shutil`: pytest itself asks it for the width before the patch goes away.
    monkeypatch.setenv("COLUMNS", str(columns))
    monkeypatch.setenv("LINES", "24")


def _squares(out: str) -> list[str]:
    """What a camera sees: each colored line has two rows of squares."""
    halves = {" ": "00", "▄": "01", "▀": "10", "█": "11"}
    # Black on white, whatever the theme of the terminal is.
    lines = re.findall(r"^\x1b\[38;5;16;48;5;231m([ ▄▀█]+)\x1b\[0m$", out, re.MULTILINE)
    return ["".join(halves[c][half] for c in line) for line in lines for half in (0, 1)]


def test_pair_shows_the_qr_code_in_a_terminal(run, daemon: FakeDaemon, monkeypatch):
    """A phone scans it. The standard wants a light border of 4 squares on each side."""
    _terminal(monkeypatch, columns=11)
    code, out, _ = run("pair", "--no-wait")
    assert code == 0
    assert out.splitlines()[0] == LINK
    empty = "0" * 11
    border = [empty] * 4
    # The last row fills the line of the row before it.
    assert _squares(out) == [*border, *(f"0000{row}0000" for row in QR), *border, empty]


def test_pair_shows_no_qr_code_where_a_camera_cannot_read_it(run, daemon, monkeypatch):
    _, out, _ = run("pair", "--no-wait")
    assert "\x1b" not in out, "a file or a pipe gets no colors"

    _terminal(monkeypatch, columns=10)
    _, out, _ = run("pair", "--no-wait")
    assert "\x1b" not in out, "the lines would wrap"
    assert "11 columns" in out

    _terminal(monkeypatch, columns=80, encoding="cp1252")
    _, out, _ = run("pair", "--no-wait")
    assert "\x1b" not in out, "this terminal has no block characters"


def test_pair_works_with_a_daemon_that_makes_no_qr_code(run, daemon: FakeDaemon, monkeypatch):
    del daemon.made["qr"]
    _terminal(monkeypatch, columns=80)
    code, out, _ = run("pair", "--no-wait")
    assert (code, out.splitlines()[0]) == (0, LINK)
    assert "\x1b" not in out


def test_pair_sees_a_device_that_pairs_again(run, daemon: FakeDaemon):
    """The daemon keeps its id, so only the time tells."""
    daemon.devices = [_device("a", "phone", 1_000)]
    daemon.on_poll = lambda: daemon.devices.__setitem__(0, _device("a", "new name", 2_000))
    code, out, _ = run("pair")
    assert code == 0
    assert out.splitlines()[-1] == "Paired: new name"


def test_pair_says_when_the_link_expired(run, daemon: FakeDaemon):
    daemon.devices = [_device("a", "old tablet")]
    daemon.valid_ms = 0
    code, out, err = run("pair")
    assert code == 1
    assert "Paired" not in out
    assert "expired" in err


def test_pair_no_wait_prints_the_link_only_once_and_ends(run, daemon: FakeDaemon):
    def fail() -> None:
        raise AssertionError("it asks for the devices again")

    daemon.on_poll = fail
    code, out, _ = run("pair", "--no-wait")
    assert code == 0
    assert out.count(LINK) == 1
    assert "Waiting" not in out


@pytest.mark.parametrize(
    ("shown", "states"),
    [
        ({"listen": "100.64.0.10:47800"}, ["on, 100.64.0.10:47800"]),
        ({"problem": "cannot listen"}, ["not available: cannot listen"]),
        ({"relay": "wss://relay.example.com"}, ["on, through the relay wss://relay.example.com"]),
        (
            {"listen": "100.64.0.10:47800", "relay_problem": "the room R is not allowed"},
            [
                "on, 100.64.0.10:47800",
                "not available through the relay: the room R is not allowed",
            ],
        ),
        ({}, ["off"]),
    ],
)
def test_devices_shows_each_way_to_the_daemon(run, daemon: FakeDaemon, shown, states):
    daemon.shown = shown
    code, out, _ = run("devices")
    assert code == 0
    lines = [f"Remote access: {state}" for state in states]
    assert out.splitlines() == [*lines, "  no paired devices"]


def test_devices_shows_each_device(run, daemon: FakeDaemon):
    daemon.devices = [
        _device("a", "phone", connected=True, last_seen_at_ms=5),
        _device("b", "tablet"),
    ]
    code, out, _ = run("devices")
    assert code == 0
    _, first, second = out.splitlines()
    assert first.startswith("  a  phone  (paired ") and first.endswith(", connected)")
    assert second.startswith("  b  tablet  (paired ") and second.endswith(", last seen never)")
    code, out, _ = run("devices", "--json")
    assert (code, json.loads(out)) == (0, {"devices": daemon.devices, **daemon.shown})


def test_revoke_takes_an_id_before_a_name(run, daemon: FakeDaemon):
    """A device chooses its name. One that calls itself like the id of another device must not
    be the one that goes, or that stays, by mistake."""
    daemon.devices = [_device("b", "a"), _device("a", "phone"), _device("c", "tablet")]
    assert run("revoke", "a")[0] == 0
    code, out, _ = run("revoke", "tablet")
    assert code == 0
    assert daemon.revoked == ["a", "c"]
    assert "Revoked: tablet" in out
    assert "A turn that it started goes on" in out


@pytest.mark.parametrize(("name", "why"), [("twin", "several devices"), ("gone", "no paired")])
def test_revoke_guesses_nothing(run, daemon: FakeDaemon, name, why):
    daemon.devices = [_device("a", "twin"), _device("b", "twin")]
    code, out, err = run("revoke", name)
    assert (code, out, daemon.revoked) == (1, "", [])
    assert why in err and "zycode daemon devices" in err
