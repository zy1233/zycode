"""A terminal driver for zypi that runs on Linux, macOS and Windows (Phase 3, W4).

``pty_term.Term`` drives a POSIX pseudo-terminal and finds processes through ``/proc``, so it runs
on Linux only. This module gives the smoke test of ``portable_smoke.py`` the same few operations
on every platform:

- POSIX (Linux, macOS): ``pty_term.Term`` itself. Its PTY code is plain POSIX; only its process
  helpers read ``/proc``, and this module does not use them.
- Windows: a ConPTY through ``pywinpty`` (``winpty.PtyProcess``). A reader thread moves what the
  program writes into a queue, and ``pump`` feeds it to the same ``pyte`` screen.

Processes are found with ``psutil``, which reads no ``/proc`` on macOS and Windows. ``pyte`` and
``psutil`` are needed on every platform, ``pywinpty`` on Windows.
"""

from __future__ import annotations

import contextlib
import queue
import re
import signal
import sys
import threading
import time

import psutil
import pyte

WINDOWS = sys.platform == "win32"

# What a terminal answers when the program asks (cursor position, device attributes, colours).
# The same list as ``pty_term.QUERIES``, kept here so that this module loads on Windows, where
# ``pty_term`` (``fcntl``, ``termios``) does not.
QUERIES: list[tuple[bytes, object]] = [
    (b"\x1b[6n", lambda t: f"\x1b[{t.screen.cursor.y + 1};{t.screen.cursor.x + 1}R"),
    (b"\x1b[c", lambda t: "\x1b[?62;c"),
    (b"\x1b[0c", lambda t: "\x1b[?62;c"),
    (b"\x1b[>c", lambda t: "\x1b[>1;10;0c"),
    (b"\x1b]11;?\x07", lambda t: "\x1b]11;rgb:0000/0000/0000\x1b\\"),
    (b"\x1b]11;?\x1b\\", lambda t: "\x1b]11;rgb:0000/0000/0000\x1b\\"),
    (b"\x1b]10;?\x07", lambda t: "\x1b]10;rgb:ffff/ffff/ffff\x1b\\"),
    (b"\x1b]10;?\x1b\\", lambda t: "\x1b]10;rgb:ffff/ffff/ffff\x1b\\"),
]


class AnyTerm:
    """One program under a terminal: send keys, read the screen, see how it ended."""

    def __init__(
        self,
        argv: list[str],
        env: dict[str, str],
        *,
        cwd: str | None = None,
        rows: int = 40,
        cols: int = 120,
    ) -> None:
        self.rows, self.cols = rows, cols
        if WINDOWS:
            self._win = _WinTerm(argv, env, cwd, rows, cols)
            self._posix = None
            self.screen = self._win.screen
            self.pid = self._win.proc.pid
        else:
            import pty_term  # POSIX only: fcntl, termios, pty

            self._win = None
            self._posix = pty_term.Term(argv, env, cwd=cwd, rows=rows, cols=cols)
            self.screen = self._posix.screen
            self.pid = self._posix.proc.pid

    # ---- output -------------------------------------------------------------------------
    def pump(self, seconds: float = 0.2) -> None:
        (self._win or self._posix).pump(seconds)

    def text(self) -> str:
        return "\n".join(line.rstrip() for line in self.screen.display).rstrip()

    def wait_for(self, pattern: str, timeout: float = 15.0) -> bool:
        regex = re.compile(pattern)
        end = time.monotonic() + timeout
        while True:
            self.pump(0.1)
            if regex.search(self.text()):
                return True
            if time.monotonic() >= end or self.exit_code() is not None:
                return bool(regex.search(self.text()))

    def wait_for_output(self, text: str, timeout: float = 15.0) -> bool:
        """Wait until the program wrote ``text``, also when it is not on the screen any more.

        ``wait_for`` looks at the screen each 0.1 seconds. It misses a line that the program prints
        some milliseconds before it opens its full-screen view."""
        end = time.monotonic() + timeout
        while True:
            self.pump(0.1)
            if text.encode() in (self._win or self._posix).raw:
                return True
            if time.monotonic() >= end or self.exit_code() is not None:
                return text.encode() in (self._win or self._posix).raw

    # ---- input --------------------------------------------------------------------------
    def send(self, data: str) -> None:
        (self._win or self._posix).send(data)

    def type(self, text: str, delay: float = 0.02) -> None:
        for ch in text:
            self.send(ch)
            self.pump(delay)

    # ---- the process --------------------------------------------------------------------
    def exit_code(self) -> int | None:
        """The exit status, or None while the program runs."""
        if self._win:
            return self._win.exit_code()
        return self._posix.proc.poll()

    def wait_exit(self, timeout: float) -> int | None:
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self.pump(0.05)
            code = self.exit_code()
            if code is not None:
                return code
        return self.exit_code()

    def descendants(self) -> list[psutil.Process]:
        """Every process below the program (not the program itself)."""
        return descendants(self.pid)

    def terminate(self) -> None:
        """What a window manager or ``kill`` does: SIGTERM on POSIX, TerminateProcess on Windows."""
        with contextlib.suppress(psutil.Error):
            if WINDOWS:
                psutil.Process(self.pid).terminate()
            else:
                psutil.Process(self.pid).send_signal(signal.SIGTERM)

    def hard_kill(self) -> None:
        """The program alone dies at once: SIGKILL on POSIX, TerminateProcess on Windows."""
        proc = _process(self.pid)
        if proc is not None:
            with contextlib.suppress(psutil.Error):
                proc.kill()

    def kill(self) -> None:
        """End the program and everything below it, at the end of a check."""
        for proc in [*self.descendants(), _process(self.pid)]:
            if proc is not None:
                with contextlib.suppress(psutil.Error):
                    proc.kill()
        if self._win:
            self._win.close()
        else:
            self._posix.kill_group()


def _process(pid: int) -> psutil.Process | None:
    try:
        return psutil.Process(pid)
    except psutil.Error:
        return None


def descendants(pid: int) -> list[psutil.Process]:
    proc = _process(pid)
    if proc is None:
        return []
    try:
        return proc.children(recursive=True)
    except psutil.Error:
        return []


def kill_all(procs: list[psutil.Process]) -> None:
    for proc in procs:
        with contextlib.suppress(psutil.Error):
            proc.kill()


def gone(procs: list[psutil.Process], timeout: float) -> list[psutil.Process]:
    """Wait up to ``timeout`` for ``procs`` to end; give back those still running."""
    _, alive = psutil.wait_procs(procs, timeout=timeout)
    return [p for p in alive if p.is_running() and p.status() != psutil.STATUS_ZOMBIE]


class _WinTerm:
    """A ConPTY through pywinpty, with a thread that reads what the program writes."""

    def __init__(
        self, argv: list[str], env: dict[str, str], cwd: str | None, rows: int, cols: int
    ) -> None:
        from winpty import PtyProcess  # Windows only

        self.screen = pyte.Screen(cols, rows)
        self.stream = pyte.Stream(self.screen)
        self.raw = b""
        self._tail = ""
        self._chunks: queue.Queue[str | None] = queue.Queue()
        self.proc = PtyProcess.spawn(argv, cwd=cwd, env=env, dimensions=(rows, cols))
        self._reader = threading.Thread(target=self._read, daemon=True)
        self._reader.start()

    def _read(self) -> None:
        while True:
            try:
                data = self.proc.read(65536)
            except EOFError:
                break
            except OSError:
                break
            if data:
                self._chunks.put(data)
            elif not self.proc.isalive():
                break
        self._chunks.put(None)

    def pump(self, seconds: float) -> None:
        end = time.monotonic() + seconds
        while True:
            left = end - time.monotonic()
            if left <= 0:
                break
            try:
                data = self._chunks.get(timeout=min(left, 0.05))
            except queue.Empty:
                continue
            if data is None:
                break
            self.raw += data.encode()
            window = self._tail + data
            for query, answer in QUERIES:
                if query.decode() in window:
                    self.send(answer(self))
            self._tail = window[-16:]
            self.stream.feed(data)

    def send(self, data: str) -> None:
        with contextlib.suppress(EOFError, OSError):
            self.proc.write(data)

    def exit_code(self) -> int | None:
        if self.proc.isalive():
            return None
        return self.proc.exitstatus

    def close(self) -> None:
        with contextlib.suppress(Exception):
            self.proc.terminate(force=True)
