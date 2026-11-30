"""One writer at a time for a session file, across processes.

A process that writes a session file holds an exclusive lock on a lock file of its own
(``<sessions>/.locks/<file name>.lock``): for a whole turn, and around each single write outside a
turn. Before it writes, it takes in what another process appended since it last read the file,
so that its entries continue the newest leaf instead of forking the tree (``Session.writing``).
A second process that wants to write while the first holds the lock waits a moment (a single
write is quick) and is then refused with ``SessionBusyError``. Reading needs no lock.

The lock is the operating system's (``fcntl.flock`` on POSIX, ``msvcrt.locking`` on Windows), so
it goes with its process, also one that is killed: there is no stale lock to clean up. It is
advisory. A process of an older version does not take it and can still fork a session; a process
of this version notices that the file grew under it and does not append to it unread.

The lock file holds who has it (pid, since when, and what the program named with
``set_holder``) as JSON, for the error of a second writer. On Windows the locked byte lies far
past that text, so the text stays readable while the lock is held. A lock that cannot be taken
for another reason than another holder (a file system without locks, no permission to write the
folder) is skipped with one warning: the session is then written as before this module existed.
"""

from __future__ import annotations

import asyncio
import contextlib
import errno
import json
import logging
import os
import sys
import threading
import time
from collections.abc import AsyncIterator
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from ..types import SessionError

logger = logging.getLogger(__name__)

LOCK_DIR = ".locks"
POLL_SECONDS = 0.05
# How long a single write outside a turn waits for another process's write to end. A turn of
# another process takes longer than this: the write is then refused (``SessionBusyError``).
WRITE_WAIT_SECONDS = 2.0
# How long a turn waits to start writing. A single write elsewhere ends within it.
RUN_WAIT_SECONDS = 1.0
# Windows locks a byte range; the locked byte is far past the holder text that others read.
_WINDOWS_LOCK_OFFSET = 1 << 30
_HOLDER_LIMIT = 4096

_holder: dict[str, Any] = {}
_registry: dict[str, _ProcessLock] = {}
_registry_guard = threading.Lock()
_warned: set[str] = set()


class SessionBusyError(SessionError):
    """Another process holds the session file for writing."""

    def __init__(self, path: str, holder: dict[str, Any] | None) -> None:
        who = describe_holder(holder)
        super().__init__(
            "busy_elsewhere",
            f"Session file {path} is being written by another process{who}",
        )
        self.path = path
        self.holder = holder


def lock_path(session_file: str | Path) -> Path:
    """Where the lock of *session_file* lives: ``.locks/`` beside it, so listings skip it."""
    path = Path(os.path.abspath(session_file))  # a relative path names the same lock
    return path.parent / LOCK_DIR / f"{path.name}.lock"


def set_holder(**info: Any) -> None:
    """What a lock file says about this process, besides its pid (``client="..."``, say)."""
    _holder.clear()
    _holder.update({k: v for k, v in info.items() if isinstance(v, str | int) and v != ""})


def read_holder(session_file: str | Path) -> dict[str, Any] | None:
    """Who holds the lock of *session_file*, as its lock file says; ``None`` if it says nothing."""
    try:
        with lock_path(session_file).open("rb") as f:
            data = f.read(_HOLDER_LIMIT)
        holder = json.loads(data.decode("utf-8"))
    except (OSError, ValueError):
        return None
    return holder if isinstance(holder, dict) else None


def describe_holder(holder: dict[str, Any] | None) -> str:
    """`` (zycode-chat, pid 4242, since 2026-11-29T10:31:00Z)``, or ``""``."""
    if not holder:
        return ""
    parts = [str(holder[key]) for key in ("client",) if holder.get(key)]
    if isinstance(holder.get("pid"), int):
        parts.append(f"pid {holder['pid']}")
    if isinstance(holder.get("since"), str):
        parts.append(f"since {holder['since']}")
    return f" ({', '.join(parts)})" if parts else ""


@contextlib.asynccontextmanager
async def hold(session_file: str | Path, *, wait: float) -> AsyncIterator[None]:
    """Hold *session_file* for writing; wait up to *wait* seconds for another process.

    Re-entrant inside one process: a turn holds it, and the writes of that turn hold it again.
    """
    lock = _process_lock(session_file)
    deadline = time.monotonic() + max(0.0, wait)
    while not lock.acquire():
        if time.monotonic() >= deadline:
            raise SessionBusyError(str(session_file), read_holder(session_file))
        await asyncio.sleep(POLL_SECONDS)
    try:
        yield
    finally:
        lock.release()


def discard(session_file: str | Path) -> None:
    """Remove the lock file of a deleted session (best effort; a held one stays)."""
    with contextlib.suppress(OSError):
        lock_path(session_file).unlink()


def _process_lock(session_file: str | Path) -> _ProcessLock:
    key = os.path.normcase(os.path.abspath(session_file))
    with _registry_guard:
        lock = _registry.get(key)
        if lock is None:
            lock = _registry[key] = _ProcessLock(lock_path(session_file))
        return lock


class _ProcessLock:
    """The lock of one session file in this process, with a count of its holders here."""

    def __init__(self, path: Path) -> None:
        self._path = path
        self._fd: int | None = None
        self._count = 0
        self._unlocked = False  # the lock could not be used: holders count, nothing is locked

    def acquire(self) -> bool:
        if self._count:
            self._count += 1
            return True
        try:
            self._path.parent.mkdir(parents=True, exist_ok=True)
            fd = os.open(self._path, os.O_RDWR | os.O_CREAT, 0o600)
        except OSError as exc:
            return self._without_lock(exc)
        try:
            taken = _lock(fd)
        except OSError as exc:
            os.close(fd)
            return self._without_lock(exc)
        if not taken:
            os.close(fd)
            return False
        self._fd, self._count, self._unlocked = fd, 1, False
        _write_holder(fd)
        return True

    def release(self) -> None:
        if not self._count:
            return
        self._count -= 1
        if self._count or self._fd is None:
            return
        fd, self._fd = self._fd, None
        try:
            _unlock(fd)
        except OSError:
            logger.debug("unlocking %s failed; closing it unlocks it", self._path, exc_info=True)
        finally:
            os.close(fd)

    def _without_lock(self, exc: OSError) -> bool:
        key = str(self._path.parent)
        if key not in _warned:
            _warned.add(key)
            logger.warning(
                "Session files in %s are written without a lock (%s): two processes can still "
                "write one session at the same time.",
                self._path.parent.parent,
                exc,
            )
        self._count, self._unlocked = 1, True
        return True


def _write_holder(fd: int) -> None:
    holder = {
        "pid": os.getpid(),
        "since": datetime.now(UTC).replace(microsecond=0).isoformat().replace("+00:00", "Z"),
        **_holder,
    }
    data = json.dumps(holder, ensure_ascii=False).encode("utf-8")[:_HOLDER_LIMIT]
    try:
        os.lseek(fd, 0, os.SEEK_SET)
        os.ftruncate(fd, 0)
        os.write(fd, data)
    except OSError:
        logger.debug("writing the holder of a session lock failed", exc_info=True)


if sys.platform == "win32":
    import msvcrt

    _HELD_ERRNOS = {errno.EACCES, errno.EDEADLK}

    def _lock(fd: int) -> bool:
        os.lseek(fd, _WINDOWS_LOCK_OFFSET, os.SEEK_SET)
        try:
            msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
        except OSError as exc:
            if exc.errno in _HELD_ERRNOS:
                return False
            raise
        return True

    def _unlock(fd: int) -> None:
        os.lseek(fd, _WINDOWS_LOCK_OFFSET, os.SEEK_SET)
        msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)

else:
    import fcntl

    def _lock(fd: int) -> bool:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
        return True

    def _unlock(fd: int) -> None:
        fcntl.flock(fd, fcntl.LOCK_UN)
