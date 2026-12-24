"""``zypi attach`` with a real ``zycode-daemon`` and a real agent (Phase 4, step A4).

    attach_probe.py --zypi PATH --daemon PATH --pi-rust PATH [--python PATH]
                    [--engine rust|python] [--show]

The unit tests of ``backend/daemon.rs`` use the mock engine of the daemon in one process. Here
each part is a real program: two ``zypi attach`` under terminals, the daemon that the first one
starts, and the agent that the daemon starts, ``pi-rust`` or the Python agent (both with the mock
model). For each engine, in a throw-away home:

- a new session starts, and the daemon runs the agent;
- a ``bash`` call asks. Ctrl-Q twice ends zypi while the question is open, and that is no answer:
  ``zypi attach <id>`` asks it again;
- ``zypi attach <id>`` in a second terminal asks it too, and there the user answers. The call runs,
  and the question of the first one closes while it runs (the end of the turn closes each question);
- ``/exit`` ends both with status 0, and the daemon and the session go on;
- ``zypi attach <id>`` shows the whole conversation again.

It uses ``any_term.py``, as ``portable_smoke.py`` does. Needs ``pyte`` and ``psutil``, and
``pywinpty`` on Windows. The exit status is the number of failed checks (0: all passed).
"""

from __future__ import annotations

import argparse
import json
import shlex
import time
from collections.abc import Callable
from pathlib import Path

import portable_smoke as smoke
import psutil
import zypi_env as env
from any_term import AnyTerm

ENGINES = ("rust", "python")
# It writes a file, so the script sees that the call runs, and then takes some time.
COMMAND = "echo probe > probe.txt; sleep 8"


def agent_program(root: Path, python: str) -> Path:
    """One program that starts the test agent: ``ZYCODE_AGENT_BIN`` takes no arguments."""
    script = env.AGENT_TESTS / "_tool_agent.py"
    if Path(python).exists():
        # The agent starts in another folder. (Not `resolve`: that leaves a virtual environment.)
        python = str(Path(python).absolute())
    if smoke.WINDOWS:
        program = root / "agent.cmd"
        program.write_text(f'@"{python}" "{script}" %*\r\n', encoding="utf-8")
    else:
        program = root / "agent"
        line = f"exec {shlex.quote(python)} {shlex.quote(str(script))} "
        program.write_text(f'#!/bin/sh\n{line}"$@"\n', encoding="utf-8")
        program.chmod(0o755)
    return program


def daemon_process(root: Path) -> psutil.Process | None:
    """The daemon of the home, from the file that it writes for its clients."""
    try:
        info = json.loads((root / "home" / "daemon" / "daemon.json").read_text(encoding="utf-8"))
        process = psutil.Process(info["pid"])
        return process if process.is_running() else None
    except (OSError, ValueError, KeyError, psutil.Error):
        return None


def session_id(root: Path) -> str | None:
    """The id of the one session in the home (its file comes with the first message)."""
    for path in sorted((root / "home").rglob("*.jsonl")):
        with path.open(encoding="utf-8") as lines:
            try:
                header = json.loads(lines.readline())
            except ValueError:
                continue
        if header.get("type") == "session":
            return header["id"]
    return None


def until(condition: Callable[[], bool], terms: list[AnyTerm], timeout: float = 20) -> bool:
    """Wait for *condition*, and read what the terminals write meanwhile."""
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if condition():
            return True
        for term in terms:
            term.pump(0.1)
    return condition()


def leave(term: AnyTerm) -> int | None:
    term.type("/exit")
    term.pump(0.5)
    term.send("\r")
    return term.wait_exit(20)


def probe(engine: str, args: argparse.Namespace) -> smoke.Result:
    result = smoke.Result(f"attach, {engine} engine")
    root = env.scratch("pi-attach-")
    target = root / "work" / "probe.txt"
    values = smoke.run_env(
        root,
        "in-process",
        args.python,
        PI_TEST_TOOL_CALL=smoke.tool_call("bash", command=COMMAND),
        PI_TEST_PERMISSION="ask",
        ZYCODE_DAEMON_BIN=str(Path(args.daemon).resolve()),
        ZYCODE_RUST_AGENT_BIN=str(Path(args.pi_rust).resolve()),
        ZYCODE_AGENT_BIN=str(agent_program(root, args.python)),
    )
    values["ZYCODE_ENGINE"] = engine
    terms: list[AnyTerm] = []

    def attach(*flags: str) -> AnyTerm:
        term = AnyTerm([args.zypi, "attach", *flags], values, cwd=str(root / "work"))
        terms.append(term)
        return term

    def asks(term: AnyTerm) -> bool:
        return smoke.QUESTION in term.text()

    try:
        first = attach()
        if not result.check("a new session starts", first.wait_for(smoke.WELCOME, 60)):
            return result
        first.type("go\r")
        result.check("the bash call asks", first.wait_for(smoke.QUESTION, 40))
        daemon = daemon_process(root)
        agents = daemon.children(recursive=True) if daemon else []
        result.check("the daemon runs the agent", bool(agents), smoke.names(agents))
        found = session_id(root)
        if not result.check("the session has a file", found is not None):
            return result

        first.send(smoke.CTRL_Q)
        first.pump(0.5)
        first.send(smoke.CTRL_Q)
        code = first.wait_exit(20)
        result.check("Ctrl-Q twice ends zypi with status 0", code == 0, f"status={code}")
        first = attach(found)
        asked = first.wait_for(smoke.QUESTION, 30)
        if not result.check("the question is still open after the quit", asked):
            return result

        second = attach(found)
        result.check("a second zypi gets the same question", second.wait_for(smoke.QUESTION, 60))
        result.check("the call does not run before the answer", not target.exists())
        second.send("\r")  # the default option: Allow once
        result.check("the answer of the second zypi runs it", until(target.exists, terms))
        closed = until(lambda: not asks(first), terms, 5)
        running = smoke.REPLY not in first.text()
        result.check("the question of the first zypi closes at once", closed and running)
        for name, term in (("first", first), ("second", second)):
            result.check(f"the {name} zypi shows the reply", term.wait_for(smoke.REPLY, 30))

        for name, term in (("first", first), ("second", second)):
            code = leave(term)
            result.check(f"/exit ends the {name} zypi with status 0", code == 0, f"status={code}")
        daemon = daemon_process(root)
        result.check("the daemon goes on", daemon is not None)
        third = attach(found)
        shown = third.wait_for(smoke.REPLY, 60)
        result.check("a later attach shows the conversation", shown)
        code = leave(third)
        result.check("/exit ends it with status 0", code == 0, f"status={code}")
        return result
    finally:
        if args.show or not result.ok:
            for number, term in enumerate(terms, 1):
                print(f"----- zypi {number}\n{term.text()}\n-----")
        for term in terms:
            term.kill()
        daemon = daemon_process(root)
        if daemon is not None:
            left = [daemon, *daemon.children(recursive=True)]
            for process in left:
                process.kill()
            psutil.wait_procs(left, timeout=10)
        env.remove(root)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--zypi")
    parser.add_argument("--daemon", required=True, help="the zycode-daemon program")
    parser.add_argument("--pi-rust", required=True, help="the pi-rust program")
    parser.add_argument("--python", help="a Python with pi_agent_cli (default: $PI_PYTHON)")
    parser.add_argument("--engine", choices=ENGINES, help="only this engine")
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
