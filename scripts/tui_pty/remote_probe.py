"""``zypi attach --remote`` with real programs and a network that goes away (Phase 4, step C3).

    remote_probe.py --zypi PATH --daemon PATH --pi-rust PATH [--python PATH]
                    [--engine rust|python] [--relay ws://127.0.0.1:PORT] [--show]

Two throw-away homes on this computer take the part of two computers: the "desk", with a real
``zycode-daemon`` that takes devices and starts a real agent (mock model), and the "laptop", with
``zypi`` under a terminal. For each engine:

- ``zypi attach --pair <link>`` pairs. A folder that the desk does not have is refused;
- ``zypi attach --remote <computer> --cwd <folder>`` starts a session in a folder of the desk. It
  asks: Plan mode is not offered, and always-approve is refused, with a reason;
- one turn with a ``bash`` call that asks. The user answers on the laptop; the call runs on the
  desk;
- ``/context`` and a delete in the list of sessions say why they do not work from there, ``@``
  offers no file of the laptop, and the status bar names the computer;
- ``/exit`` prints the command that attaches again. The laptop has no daemon of its own;
- ``zypi attach --remote <computer> <id>`` shows the conversation;
- a new session goes over a wire that the script can cut. Its call asks, and then nothing arrives
  any more in both directions, as when a laptop leaves its network: no connection is closed. zypi
  says so, the user answers meanwhile, and when the wire is back zypi connects again and the call
  runs one time.

With ``--relay``, the desk opens no port, and both sides connect to that relay (step M4.3): start
one with ``npm run dev`` in ``relay/``. The wire is then the one between the laptop and the relay.

The wire is a small TCP forwarder in this script. It uses ``any_term.py``, as ``attach_probe.py``
does. The exit status is the number of failed checks (0: all passed). What it does not show: two
real computers, and a real network.
"""

from __future__ import annotations

import argparse
import contextlib
import json
import re
import socket
import subprocess
import threading
from pathlib import Path
from urllib.parse import urlsplit

import portable_smoke as smoke
import psutil
import zypi_env as env
from any_term import AnyTerm
from attach_probe import ENGINES, agent_program, leave, session_id, until

# Each run of the call leaves one line, so the script sees where it ran, and how many times.
COMMAND = "echo probe >> probe.txt"
# zypi asks after 15 s without a byte and gives the answer 10 s.
SILENCE = 60


class Wire:
    """A TCP forwarder. While ``up`` is not set, it moves nothing and closes nothing."""

    def __init__(self, target: tuple[str, int]) -> None:
        self.target = target
        self.up = threading.Event()
        self.up.set()
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.address = f"127.0.0.1:{self.listener.getsockname()[1]}"
        threading.Thread(target=self._accept, daemon=True).start()

    def _accept(self) -> None:
        with contextlib.suppress(OSError):
            while True:
                device, _ = self.listener.accept()
                computer = socket.create_connection(self.target)
                for ends in ((device, computer), (computer, device)):
                    threading.Thread(target=self._carry, args=ends, daemon=True).start()

    def _carry(self, source: socket.socket, sink: socket.socket) -> None:
        with contextlib.suppress(OSError):
            while data := source.recv(65536):
                self.up.wait()
                sink.sendall(data)
        for end in (source, sink):
            with contextlib.suppress(OSError):
                end.shutdown(socket.SHUT_RDWR)

    def close(self) -> None:
        self.up.set()
        self.listener.close()


def free_port() -> int:
    with socket.create_server(("127.0.0.1", 0)) as listener:
        return listener.getsockname()[1]


def ask_daemon(home: Path, method: str) -> dict:
    """One request to the daemon of *home* over its local endpoint, as the desktop app sends it."""
    folder = home / "daemon"
    info = json.loads((folder / "daemon.json").read_text(encoding="utf-8"))
    token = (folder / "daemon.token").read_text(encoding="utf-8").strip()
    hello = {
        "token": token,
        "client_name": "remote-probe",
        "client_version": "0",
        "protocol_version": info["protocol_version"],
    }
    if smoke.WINDOWS:
        stream = open(info["ipc_endpoint"], "r+b", buffering=0)  # noqa: SIM115
    else:
        connection = socket.socket(socket.AF_UNIX)
        connection.settimeout(20)
        connection.connect(info["ipc_endpoint"])
        stream = connection.makefile("rwb", buffering=0)
    with stream:
        answer: dict = {}
        for number, (name, params) in enumerate((("zycode/daemon/handshake", hello), (method, {}))):
            frame = {"jsonrpc": "2.0", "id": number, "method": name, "params": params}
            stream.write(json.dumps(frame).encode() + b"\n")
            while answer.get("id") != number:
                answer = json.loads(stream.readline())
            if "error" in answer:
                raise SystemExit(f"{name}: {answer['error']}")
        return answer["result"]


def lines(path: Path) -> int:
    return len(path.read_text(encoding="utf-8").splitlines()) if path.exists() else 0


def command(term: AnyTerm, text: str) -> None:
    term.type(text)
    term.pump(0.5)
    term.send("\r")


def flat(term: AnyTerm) -> str:
    """The screen as one line: a sentence of zypi can be on more than one row."""
    return re.sub(r"[\s│┃▌|]+", " ", term.text())


def says(term: AnyTerm, part: str, timeout: float = 20) -> bool:
    return until(lambda: part in flat(term), [term], timeout)


def probe(engine: str, args: argparse.Namespace) -> smoke.Result:
    through = ", through a relay" if args.relay else ""
    result = smoke.Result(f"attach --remote, {engine} engine{through}")
    desk, laptop = env.scratch("pi-desk-"), env.scratch("pi-laptop-")
    folder = desk / "work"
    target = folder / "probe.txt"
    (laptop / "work" / "only-on-the-laptop.txt").write_text("", encoding="utf-8")
    port = (urlsplit(args.relay).port if args.relay else None) or free_port()
    way = f'relay = "{args.relay}"' if args.relay else f'listen = "127.0.0.1:{port}"'
    (desk / "home" / "agent.toml").write_text(f"[daemon.remote]\n{way}\n", encoding="utf-8")
    values = smoke.run_env(
        desk,
        "in-process",
        args.python,
        PI_TEST_TOOL_CALL=smoke.tool_call("bash", command=COMMAND),
        PI_TEST_PERMISSION="ask",
        ZYCODE_RUST_AGENT_BIN=str(Path(args.pi_rust).resolve()),
        ZYCODE_AGENT_BIN=str(agent_program(desk, args.python)),
    )
    log = (desk / "daemon.log").open("wb")
    daemon = subprocess.Popen(
        [str(Path(args.daemon).resolve()), "--home", str(desk / "home")],
        stdin=subprocess.DEVNULL,
        stdout=log,
        stderr=log,
        env=values,
        cwd=desk,
    )
    wire = Wire(("127.0.0.1", port))
    terms: list[AnyTerm] = []

    def zypi(*flags: str) -> AnyTerm:
        # The laptop has no agent and no daemon that zypi could use by mistake.
        there = smoke.run_env(laptop, "in-process", args.python, ZYCODE_DAEMON_BIN="no-daemon")
        there["ZYCODE_ENGINE"] = engine
        term = AnyTerm([args.zypi, "attach", *flags], there, cwd=str(laptop / "work"))
        terms.append(term)
        return term

    try:
        ready = until(lambda: (desk / "home" / "daemon" / "daemon.json").exists(), [], 20)
        if not result.check("the daemon of the desk starts", ready):
            return result
        if args.relay:

            def at_the_relay() -> bool:
                return "relay" in ask_daemon(desk / "home", "zycode/remote/devices")

            if not result.check("the desk is at the relay", until(at_the_relay, [], 20)):
                return result
        link = ask_daemon(desk / "home", "zycode/remote/pair_start")["link"]
        lost = zypi("--pair", link, "--cwd", str(desk / "missing"))
        # On the screen for some milliseconds only: then zypi opens its full-screen view.
        result.check("the pairing link works", lost.wait_for_output("Paired with ", 20))
        saved = laptop / "home" / "remote" / "computers.json"
        computers = json.loads(saved.read_text(encoding="utf-8"))
        name = computers["computers"][0]["name"]
        result.check("the link is not kept", link not in saved.read_text(encoding="utf-8"))
        why = f"{name} has no folder {desk / 'missing'}"
        lost.wait_for(smoke.WELCOME, 60)
        lost.type("go\r")  # zypi makes the session for the first prompt
        result.check("a folder that the desk does not have: why", says(lost, why))
        leave(lost)

        first = zypi("--remote", name, "--cwd", str(folder))
        if not result.check("a new session starts", first.wait_for(smoke.WELCOME, 60)):
            return result
        first.send("\x1b[Z")  # Shift+Tab. The desk refuses Plan mode, so it is not on the way
        result.check("Shift+Tab goes to Auto", first.wait_for("Switched to mode: Auto", 20))
        first.send("\x1b[Z")
        why = "The other computer does not let a remote connection use always-approve"
        result.check("always-approve says why not", says(first, why))
        result.check("and it is off", first.wait_for("Switched to mode: Normal", 5))
        first.type("go\r")
        result.check("the bash call asks on the laptop", first.wait_for(smoke.QUESTION, 40))
        result.check("the call does not run before the answer", not target.exists())
        first.send("\r")  # the default option: Allow once
        result.check("the reply comes to the laptop", first.wait_for(smoke.REPLY, 40))
        result.check("the call ran one time on the desk", lines(target) == 1)
        place = f"{name}:{folder}"[:40]
        result.check("the status bar names the computer", says(first, place, 5), place)

        first.type("@only")
        first.pump(2)
        offered = "only-on-the-laptop" in first.text()
        result.check("@ offers no file of the laptop", not offered)
        for _ in "@only":
            first.send("\x7f")
        first.pump(0.3)
        command(first, "/context")
        why = f"cannot show the context part by part. Use /context on {name}"
        result.check("/context says why not", says(first, why))
        command(first, "/resume")
        listed = says(first, "delete", 10)  # the key hint of the list
        first.send("d")
        first.pump(0.5)
        first.send("y")
        why = f"Couldn't delete session: only possible on {name} itself"
        refused = listed and says(first, why)
        result.check("a delete in the list of sessions says why not", refused)
        first.send("\x1b")
        first.pump(0.5)
        code = leave(first)
        result.check("/exit ends zypi with status 0", code == 0, f"status={code}")
        found = session_id(desk)
        if not result.check("the session is on the desk", found is not None):
            return result
        again = f"zypi attach --remote {name} --cwd {folder} {found}"
        shown = again.replace(" ", "") in re.sub(r"\s+", "", first.text())
        result.check("/exit prints how to attach again", shown, again)

        back = zypi("--remote", name, str(found))
        result.check("--remote shows the conversation", back.wait_for(smoke.REPLY, 60))
        code = leave(back)
        result.check("/exit ends it with status 0", code == 0, f"status={code}")

        if args.relay:
            result.check(
                "the laptop knows the relay only", not computers["computers"][0]["addresses"]
            )
            computers["computers"][0]["relay"]["url"] = f"ws://{wire.address}"
        else:
            computers["computers"][0]["addresses"] = [wire.address]
        saved.write_text(json.dumps(computers), encoding="utf-8")
        second = zypi("--remote", name, "--cwd", str(folder))
        if not result.check("a second session starts", second.wait_for(smoke.WELCOME, 60)):
            return result
        second.type("go\r")
        result.check("its call asks", second.wait_for(smoke.QUESTION, 40))
        wire.up.clear()
        lost = says(second, f"The connection to {name} is lost", SILENCE)
        result.check("zypi sees that the network is gone", lost)
        second.send("\r")  # Allow once, with no network
        second.pump(1)
        result.check("the answer waits", lines(target) == 1)
        wire.up.set()
        result.check("zypi connects again", says(second, f"Connected to {name} again.", 40))
        ran = until(lambda: lines(target) == 2, [second], 20)
        result.check("the call runs one time", ran, f"{lines(target)} lines")
        result.check("the reply comes", second.wait_for(smoke.REPLY, 20))
        code = leave(second)
        result.check("/exit ends it with status 0", code == 0, f"status={code}")
        result.check("the call did not run again", lines(target) == 2)
        result.check("the daemon of the desk goes on", daemon.poll() is None)
        own = laptop / "home" / "daemon"
        result.check("the laptop has no daemon", not own.exists())
        return result
    finally:
        if args.show or not result.ok:
            for number, term in enumerate(terms, 1):
                print(f"----- zypi {number}\n{term.text()}\n-----")
        for term in terms:
            term.kill()
        wire.close()
        left = psutil.Process(daemon.pid).children(recursive=True) if daemon.poll() is None else []
        for process in [daemon, *left]:
            with contextlib.suppress(psutil.Error):
                process.kill()
        daemon.wait(10)
        psutil.wait_procs(left, timeout=10)
        log.close()
        if not result.ok:
            print((desk / "daemon.log").read_text(encoding="utf-8", errors="replace")[-3000:])
        env.remove(desk)
        env.remove(laptop)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--zypi")
    parser.add_argument("--daemon", required=True, help="the zycode-daemon program")
    parser.add_argument("--pi-rust", required=True, help="the pi-rust program")
    parser.add_argument("--python", help="a Python with pi_agent_cli (default: $PI_PYTHON)")
    parser.add_argument("--engine", choices=ENGINES, help="only this engine")
    parser.add_argument("--relay", help="go through the relay at this address on this computer")
    parser.add_argument("--show", action="store_true", help="print the screens at the end")
    args = parser.parse_args()
    args.zypi = smoke.find_zypi(args.zypi)
    args.python = env.agent_python(args.python)
    failed = 0
    for engine in (args.engine,) if args.engine else ENGINES:
        result = probe(engine, args)
        print(result.name)
        for what, ok, detail in result.checks:
            print(f"  {'ok  ' if ok else 'FAIL'} {what}" + (f" ({detail})" if detail else ""))
            failed += not ok
    print("all passed" if not failed else f"{failed} failed")
    return failed


if __name__ == "__main__":
    raise SystemExit(main())
