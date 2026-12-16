"""A smoke test of zypi on Linux, macOS and Windows, with pi-rust inside zypi (Phase 3, W4).

    portable_smoke.py [--zypi PATH] [--agent in-process|python] [--python PATH] [--print]
                      [--only TEXT] [--show]

The scripts next to this one go deep, but only on Linux (a POSIX pty and ``/proc``). This one runs
the few checks that the Phase 3 exit gate asks of every platform (roadmap section 5.2) through
``any_term.py``: a POSIX pty on Linux and macOS, a ConPTY (``pywinpty``) on Windows, and
``psutil`` for the processes, so no ``/proc``. Each check starts a fresh zypi in a throw-away home
with the mock model (``PI_USE_MOCK=1``; with ``PI_TEST_TOOL_CALL`` the mock calls one tool):

- ``start``: the welcome page shows, and zypi starts no agent process (pi-rust is inside it);
- ``turn``: a message gets the mock's reply, and the status bar names the model (``mock``);
- ``exit``: ``/exit`` ends zypi with status 0, and nothing is left running;
- ``resume``: a second start with ``--continue`` in the same home shows the first conversation;
- ``unknown-session``: ``--resume`` with an id that does not exist ends with status 1;
- ``permission``: the ``write`` call asks; Enter (Allow once) answers it, and the file is written;
- ``cancel``: Ctrl-C during a running ``bash`` call ends the call and the turn, and zypi runs on;
- ``ctrl-q``: Ctrl-Q twice ends zypi with status 0 while a ``bash`` call runs, and the call ends;
- ``terminate``: SIGTERM (Windows: TerminateProcess) while a ``bash`` call runs: zypi ends, and
  so does the call;
- ``hard-kill``: SIGKILL (Windows: TerminateProcess) of zypi while a ``bash`` call runs. On Windows
  the call's Job Object ends with zypi's handles, so the call must end. On Linux and macOS nothing
  is left to end it: the result is printed as ``GAP`` and does not fail the run (Phase 3 spec,
  section 6.3.4);
- ``print`` (with ``--print`` only): ``zypi -p`` answers on stdout with status 0. ``-p`` always
  uses the Python agent, so this needs ``--python`` (or ``$PI_PYTHON``) with ``pi_agent_cli``.

``--agent python`` runs the same checks with the Python agent as a child over ACP, as a control
(``start`` then expects one child process, not none). Needs ``pyte`` and ``psutil``, and
``pywinpty`` on Windows. The exit status is the number of failed checks (0: all passed).
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path

import zypi_env as env

WINDOWS = sys.platform == "win32"
WELCOME = r"Thanks for trying zypi"
REPLY = r"Hello from mock"
QUESTION = r"Allow once"
CTRL_C, CTRL_Q = "\x03", "\x11"
# A command that runs long enough to be seen and stopped. On Windows the bash tool runs Git Bash
# (``crates/zycode-tools/src/bash.rs``), which has ``sleep`` too.
LONG_COMMAND = "sleep 120"


@dataclass
class Result:
    name: str
    checks: list[tuple[str, bool, str]] = field(default_factory=list)
    gaps: list[tuple[str, bool, str]] = field(default_factory=list)  # known, reported, not failed

    def check(self, what: str, ok: bool, detail: str = "") -> bool:
        self.checks.append((what, bool(ok), detail))
        return bool(ok)

    def gap(self, what: str, ok: bool, detail: str = "") -> None:
        self.gaps.append((what, bool(ok), detail))

    @property
    def ok(self) -> bool:
        return all(ok for _, ok, _ in self.checks)


def find_zypi(explicit: str | None) -> str:
    """``--zypi``, ``$ZYPI``, then ``tui/target/{debug,release}/zypi[.exe]``."""
    if WINDOWS:
        names = [explicit, os.environ.get("ZYPI")]
        for profile in ("debug", "release"):
            names.append(str(env.REPO / "tui" / "target" / profile / "zypi.exe"))
        for name in names:
            if name and Path(name).is_file():
                return str(Path(name).resolve())
        raise SystemExit("zypi.exe not found: pass --zypi PATH or set ZYPI")
    return env.find_zypi(explicit)


def run_env(root: Path, agent: str, python: str, **extra: str) -> dict[str, str]:
    """``zypi_env.base_env`` plus what Windows needs to start a program at all."""
    values = env.base_env(root, PI_USE_MOCK="1", **env.agent_env(agent, python), **extra)
    if agent == "python" and "PI_TEST_TOOL_CALL" in extra:
        # The Python agent's mock makes no tool call; the test agent of its tests does.
        values["PI_AGENT_COMMAND"] = f"{python} {env.AGENT_TESTS / '_tool_agent.py'}"
    if WINDOWS:
        # Without these, a Windows program finds no system folder, no temp folder and no user
        # profile; HOME alone means nothing there.
        for name in ("SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "PROGRAMFILES"):
            if os.environ.get(name):
                values[name] = os.environ[name]
        values["USERPROFILE"] = str(root / "user")
        # The per-user folders a Windows program writes to: inside the throw-away home too.
        for name, sub in (("APPDATA", "Roaming"), ("LOCALAPPDATA", "Local")):
            folder = root / "user" / "AppData" / sub
            folder.mkdir(parents=True, exist_ok=True)
            values[name] = str(folder)
        values.pop("LANG", None)
    return values


def tool_call(name: str, **arguments: str) -> str:
    return json.dumps({"name": name, "arguments": arguments})


class Run:
    """One zypi under a terminal in a fresh (or given) home; ends it and removes it on exit."""

    count = 0

    def __init__(self, ctx: Context, *flags: str, root: Path | None = None, **extra: str):
        from any_term import AnyTerm

        self.ctx = ctx
        self.root = root or env.scratch("pi-portable-")
        self.keep = root is not None
        # zypi's debug log, one file a run: shown when /exit does not end zypi.
        Run.count += 1
        self.log = self.root / f"zypi-debug-{Run.count}.log"
        self.term = AnyTerm(
            [ctx.zypi, *flags],
            run_env(self.root, ctx.agent, ctx.python, GROK_DEBUG_LOG=str(self.log), **extra),
            cwd=str(self.root / "work"),
        )

    def __enter__(self) -> Run:
        return self

    def __exit__(self, *exc: object) -> None:
        if self.ctx.show:
            print(f"----- screen\n{self.term.text()}\n-----")
        self.term.kill()
        if not self.keep:
            env.remove(self.root)

    def ready(self, result: Result) -> bool:
        return result.check("the welcome page shows", self.term.wait_for(WELCOME, 60))

    def exit_by_command(self, result: Result) -> None:
        self.term.type("/exit")
        self.term.pump(0.5)
        self.term.send("\r")
        start = time.monotonic()
        code = self.term.wait_exit(20)
        took = time.monotonic() - start
        detail = f"status={code}"
        if code != 0:
            detail += self.diagnose(code)
        result.check("/exit ends zypi with status 0", code == 0, detail)
        if code == 0:
            # An exit takes well under a second. On Windows one used to wait for the 20 s exit
            # timeout (the input drain at teardown); the log shows the step that waits.
            slow = took > 5
            result.check(
                "/exit ends zypi within 5 s",
                not slow,
                f"{took:.1f}s" + (self.diagnose(code) if slow else ""),
            )

    def diagnose(self, code: int | None) -> str:
        """The screen, when zypi ended (if it does within 40 s more) and its debug log's end."""
        pad = "\n         "
        lines = [line.rstrip() for line in self.term.text().splitlines() if line.strip()]
        out = pad + "screen: " + (pad + "screen: ").join(lines[-8:])
        if code is None:
            start = time.monotonic()
            later = self.term.wait_exit(40)
            out += pad + f"after 40 s more: status={later} at +{time.monotonic() - start:.1f}s"
        try:
            log = self.log.read_text(encoding="utf-8", errors="replace").splitlines()
        except OSError as e:
            log = [f"(no debug log: {e})"]
        out += "".join(pad + "log: " + line[:220] for line in log[-30:])
        return out


@dataclass
class Context:
    zypi: str
    agent: str
    python: str
    show: bool


def status_label(screen: str) -> str:
    """The text in the frame of the prompt box's bottom border (the model and the mode)."""
    for line in reversed(screen.splitlines()):
        text = line.strip()
        if text.startswith("╰") and text.endswith("╯"):
            return text.strip("╰╯─ ")
    return ""


def names(procs) -> str:
    out = []
    for proc in procs:
        try:
            out.append(f"{proc.pid}:{proc.name()}")
        except Exception:
            out.append(f"{proc.pid}:?")
    return ", ".join(out) or "none"


# ---- the checks --------------------------------------------------------------------------


def check_start(ctx: Context) -> Result:
    result = Result("start")
    with Run(ctx) as run:
        if not run.ready(result):
            return result
        run.term.pump(1.0)
        children = run.term.descendants()
        if ctx.agent == "in-process":
            result.check("zypi starts no agent process", not children, names(children))
        else:
            result.check("zypi starts one agent process", len(children) >= 1, names(children))
    return result


def check_turn(ctx: Context) -> Result:
    result = Result("turn")
    with Run(ctx) as run:
        if not run.ready(result):
            return result
        run.term.type("hello\r")
        result.check("the message gets the mock's reply", run.term.wait_for(REPLY, 30))
        run.term.pump(1.0)
        label = status_label(run.term.text())
        result.check("the status bar names the model", "mock" in label, f"label={label!r}")
    return result


def check_exit(ctx: Context) -> Result:
    result = Result("exit")
    with Run(ctx) as run:
        if not run.ready(result):
            return result
        run.term.type("hello\r")
        run.term.wait_for(REPLY, 30)
        before = run.term.descendants()
        run.exit_by_command(result)
        from any_term import gone

        left = gone(before, 10)
        result.check("nothing is left running", not left, names(left))
    return result


def check_resume(ctx: Context) -> Result:
    result = Result("resume")
    root = env.scratch("pi-portable-resume-")
    try:
        with Run(ctx, root=root) as run:
            if not run.ready(result):
                return result
            run.term.type("remember this\r")
            result.check("the first run is answered", run.term.wait_for(REPLY, 30))
            run.term.pump(1.0)
            run.exit_by_command(result)
        with Run(ctx, "--continue", root=root) as run:
            shown = run.term.wait_for(r"remember this", 60) and run.term.wait_for(REPLY, 10)
            result.check("--continue shows the first conversation", shown)
            run.term.type("again\r")
            # The reply of the new turn: the mock's text below the new message.
            answered = run.term.wait_for(r"again[\s\S]*Hello from mock", 30)
            result.check("a turn after --continue is answered", answered)
            # Let the turn end before /exit, as in the first run: a message typed while a
            # turn runs waits in the queue.
            run.term.pump(1.0)
            run.exit_by_command(result)
    finally:
        env.remove(root)
    return result


def check_unknown_session(ctx: Context) -> Result:
    result = Result("unknown-session")
    missing = "00000000-0000-4000-8000-000000000000"
    with Run(ctx, "--resume", missing) as run:
        code = run.term.wait_exit(60)
        result.check("--resume with an unknown id ends with status 1", code == 1, f"status={code}")
    return result


def check_permission(ctx: Context) -> Result:
    result = Result("permission")
    root = env.scratch("pi-portable-perm-")
    target = root / "work" / "probe.txt"
    call = tool_call("write", path=str(target), content="probe")
    try:
        with Run(ctx, root=root, PI_TEST_TOOL_CALL=call, PI_TEST_PERMISSION="ask") as run:
            if not run.ready(result):
                return result
            run.term.type("go\r")
            asked = run.term.wait_for(QUESTION, 30)
            result.check("the write call asks", asked)
            result.check("nothing is written before the answer", not target.exists())
            if asked:
                run.term.send("\r")  # the default option: Allow once
                end = time.monotonic() + 15
                while time.monotonic() < end and not target.exists():
                    run.term.pump(0.2)
                result.check("Allow once writes the file", target.exists())
            run.exit_by_command(result)
    finally:
        env.remove(root)
    return result


def start_long_call(ctx: Context, result: Result) -> tuple[Run, list]:
    """A zypi whose turn runs ``LONG_COMMAND`` (asked nothing: --always-approve).

    Gives back the processes the turn started (the call's shell and ``sleep``, and whatever the
    pager starts for a turn), not those that were there before it (the agent of ``--agent
    python``): Ctrl-C must end the first and keep the second.
    """
    run = Run(ctx, "--always-approve", PI_TEST_TOOL_CALL=tool_call("bash", command=LONG_COMMAND))
    if not run.ready(result):
        return run, []
    run.term.pump(1.0)
    before = {p.pid for p in run.term.descendants()}
    run.term.type("go\r")
    end = time.monotonic() + 30
    started: list = []
    while time.monotonic() < end:
        run.term.pump(0.3)
        started = [p for p in run.term.descendants() if p.pid not in before]
        if any(_is_sleep(p) for p in started):
            break
    running = any(_is_sleep(p) for p in started)
    result.check("the bash call is running", running, names(run.term.descendants()))
    return run, started if running else []


def _is_sleep(proc) -> bool:
    try:
        return proc.name().lower().startswith("sleep")
    except Exception:
        return False


def check_cancel(ctx: Context) -> Result:
    from any_term import gone

    result = Result("cancel")
    run, tools = start_long_call(ctx, result)
    with run:
        if not tools:
            return result
        run.term.send(CTRL_C)
        left = gone(tools, 15)
        result.check("Ctrl-C ends the bash call", not left, names(left))
        run.term.pump(1.0)
        result.check("zypi runs on", run.term.exit_code() is None, f"status={run.term.exit_code()}")
        run.exit_by_command(result)
    return result


def check_ctrl_q(ctx: Context) -> Result:
    from any_term import gone

    result = Result("ctrl-q")
    run, tools = start_long_call(ctx, result)
    with run:
        if not tools:
            return result
        everything = run.term.descendants()
        run.term.send(CTRL_Q)
        run.term.pump(0.3)
        run.term.send(CTRL_Q)
        code = run.term.wait_exit(20)
        result.check("Ctrl-Q twice ends zypi with status 0", code == 0, f"status={code}")
        left = gone(everything, 15)
        result.check("the bash call ends with zypi", not left, names(left))
    return result


def check_terminate(ctx: Context) -> Result:
    from any_term import gone

    result = Result("terminate")
    run, tools = start_long_call(ctx, result)
    with run:
        if not tools:
            return result
        everything = run.term.descendants()
        run.term.terminate()
        code = run.term.wait_exit(20)
        result.check("zypi ends", code is not None, f"status={code}")
        left = gone(everything, 15)
        result.check("the bash call ends with zypi", not left, names(left))
    return result


def check_hard_kill(ctx: Context) -> Result:
    from any_term import gone

    result = Result("hard-kill")
    run, tools = start_long_call(ctx, result)
    with run:
        if not tools:
            return result
        everything = run.term.descendants()
        run.term.hard_kill()
        code = run.term.wait_exit(20)
        result.check("zypi ends", code is not None, f"status={code}")
        left = gone(everything, 15)
        what = "the bash call ends with zypi"
        if WINDOWS or ctx.agent == "python":
            # Windows: the Job Object. Python agent: the agent child sees its stdin close.
            result.check(what, not left, names(left))
        else:
            result.gap(what, not left, names(left))
            from any_term import kill_all

            kill_all(left)
    return result


def check_print(ctx: Context) -> Result:
    result = Result("print")
    root = env.scratch("pi-portable-print-")
    try:
        values = run_env(root, "python", ctx.python)
        proc = subprocess.run(
            [ctx.zypi, "-p", "hello"],
            env=values,
            cwd=str(root / "work"),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=120,
        )
        result.check(
            "zypi -p ends with status 0", proc.returncode == 0, f"status={proc.returncode}"
        )
        result.check("the reply is on stdout", "Hello from mock" in proc.stdout, proc.stdout[-200:])
    except subprocess.TimeoutExpired:
        result.check("zypi -p ends within 120 s", False)
    finally:
        env.remove(root)
    return result


CHECKS = {
    "start": check_start,
    "turn": check_turn,
    "exit": check_exit,
    "resume": check_resume,
    "unknown-session": check_unknown_session,
    "permission": check_permission,
    "cancel": check_cancel,
    "ctrl-q": check_ctrl_q,
    "terminate": check_terminate,
    "hard-kill": check_hard_kill,
}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--zypi", help="the zypi binary (default: $ZYPI, then tui/target/*/zypi)")
    ap.add_argument("--python", help="interpreter with pi_agent_cli (default: $PI_PYTHON)")
    ap.add_argument(
        "--agent",
        choices=env.AGENTS,
        default="in-process",
        help="in-process: pi-rust inside zypi (default); python: the Python agent over ACP",
    )
    ap.add_argument("--print", action="store_true", help="also check zypi -p (Python agent)")
    ap.add_argument("--only", help="run only the checks whose name contains this text")
    ap.add_argument("--show", action="store_true", help="print the screen at the end of a run")
    args = ap.parse_args()
    ctx = Context(find_zypi(args.zypi), args.agent, env.agent_python(args.python), args.show)
    chosen = dict(CHECKS)
    if args.print:
        chosen["print"] = check_print
    if args.only:
        chosen = {name: fn for name, fn in chosen.items() if args.only in name}
    print(f"platform={sys.platform} agent={args.agent} zypi={ctx.zypi}")
    failed = 0
    for name, fn in chosen.items():
        t0 = time.monotonic()
        try:
            result = fn(ctx)
        except Exception as error:
            result = Result(name)
            result.check("the check ran", False, f"{type(error).__name__}: {error}")
        for what, ok, detail in result.checks:
            more = f"  -- {detail}" if detail else ""
            print(f"[{'PASS' if ok else 'FAIL'}] {name}: {what}{more}")
        for what, ok, detail in result.gaps:
            more = f"  -- {detail}" if detail else ""
            print(f"[{'PASS' if ok else 'GAP '}] {name}: {what} (known gap){more}")
        print(f"       ({time.monotonic() - t0:.1f}s)")
        failed += sum(not ok for _, ok, _ in result.checks)
    total = sum(1 for _ in chosen)
    print(f"\n{failed} failed check(s) in {total} run(s)")
    return min(failed, 100)


if __name__ == "__main__":
    sys.exit(main())
