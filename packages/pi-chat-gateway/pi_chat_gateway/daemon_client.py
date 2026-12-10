"""The gateway's connection to the local ``zycode-daemon`` (design §13.3): discovery, start,
the handshake as a remote client, and JSON-RPC over the daemon's local IPC endpoint.

Only the standard library: a Unix domain socket on POSIX, a named pipe on Windows, one JSON-RPC
frame per line. The discovery files are ``<home>/daemon/daemon.json`` and ``daemon.token``
(roadmap §3.2.2). The handshake says ``client_scope: "remote"``, so the daemon keeps the rules
of a remote client on this connection (design §13.6); the gateway has no way to say otherwise.
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import logging
import os
import shutil
import subprocess
import sys
from collections.abc import Callable, Mapping, Sequence
from pathlib import Path
from typing import Any

from . import __version__

logger = logging.getLogger(__name__)

PROTOCOL_VERSION = "0.2.0"
CLIENT_SCOPE = "remote"
REQUEST_TIMEOUT = 120.0
START_TIMEOUT = 15.0
LINE_LIMIT = 32 * 1024 * 1024  # the daemon sends frames up to 16 MiB after the handshake
EVENT_METHOD = "zycode/daemon/event"
REMOTE_CLIENT_FORBIDDEN = -32060


class DaemonError(RuntimeError):
    """The daemon could not be reached or started, or it does not fit."""


class ConnectionLost(DaemonError):
    """The connection closed before the answer came."""


class RpcFailure(DaemonError):
    """The daemon answered with a JSON-RPC error."""

    def __init__(self, method: str, error: Mapping[str, Any]) -> None:
        self.method = method
        self.code = error.get("code")
        self.data = error.get("data") if isinstance(error.get("data"), dict) else {}
        self.reason = self.data.get("reason") if isinstance(self.data, dict) else None
        super().__init__(str(error.get("message") or f"{method} failed ({self.code})"))


def read_discovery(home: Path) -> tuple[dict[str, Any], str] | None:
    """``daemon.json`` and ``daemon.token`` of *home*, or None when either is missing or bad."""
    folder = home / "daemon"
    try:
        discovery = json.loads((folder / "daemon.json").read_text(encoding="utf-8"))
        token = (folder / "daemon.token").read_text(encoding="utf-8").strip()
    except (OSError, ValueError):
        return None
    if not isinstance(discovery, dict) or not isinstance(discovery.get("ipc_endpoint"), str):
        return None
    return (discovery, token) if token else None


def resolve_daemon_command(configured: Sequence[str] = ()) -> tuple[str, ...]:
    """``daemon_command``; else ``ZYCODE_DAEMON_BIN``; else ``zycode-daemon`` next to this
    program, then on ``PATH``. Never the current folder (a project may be the current folder)."""
    if configured:
        return tuple(configured)
    from_env = os.environ.get("ZYCODE_DAEMON_BIN", "").strip()
    if from_env:
        return (from_env,)
    names = ("zycode-daemon",)
    if sys.platform == "win32":
        names = ("zycode-daemon.exe", "zycode-daemon")
    for folder in (Path(sys.argv[0]).resolve().parent, Path(sys.executable).parent):
        for name in names:
            candidate = folder / name
            if candidate.is_file() and os.access(candidate, os.X_OK):
                return (str(candidate),)
    found = shutil.which("zycode-daemon")
    if found:
        return (found,)
    raise DaemonError("no zycode-daemon found: install it, or set daemon_command in chat.toml")


def spawn_daemon(
    command: Sequence[str], home: Path, env: Mapping[str, str]
) -> subprocess.Popen[bytes]:
    """Start the daemon in its own process group, so that it outlives the gateway (roadmap
    §3.2.2). *env* is the agent's environment: the gateway's credentials are not in it, and the
    daemon's agents inherit it (design §13.2)."""
    log_dir = home / "chat" / "logs"
    log_dir.mkdir(parents=True, exist_ok=True)
    log_fd = os.open(log_dir / "daemon.log", os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    kwargs: dict[str, Any] = {}
    if sys.platform == "win32":
        # CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS
        kwargs["creationflags"] = 0x00000200 | 0x00000008
    else:
        kwargs["start_new_session"] = True
    try:
        return subprocess.Popen(
            [*command, "--home", str(home)],
            stdin=subprocess.DEVNULL,
            stdout=log_fd,
            stderr=log_fd,
            env=dict(env),
            cwd=str(home),
            **kwargs,
        )
    finally:
        os.close(log_fd)


async def _open_stream(endpoint: str) -> tuple[asyncio.StreamReader, asyncio.StreamWriter]:
    if sys.platform == "win32" or endpoint.startswith("\\\\.\\pipe\\"):
        loop = asyncio.get_running_loop()
        reader = asyncio.StreamReader(limit=LINE_LIMIT)
        protocol = asyncio.StreamReaderProtocol(reader)
        create = getattr(loop, "create_pipe_connection", None)
        if create is None:
            raise DaemonError("this event loop cannot open a named pipe")
        transport, _ = await create(lambda: protocol, endpoint)
        writer = asyncio.StreamWriter(transport, protocol, reader, loop)
        return reader, writer
    return await asyncio.open_unix_connection(endpoint, limit=LINE_LIMIT)


class DaemonConnection:
    """One authenticated connection. Events go to *on_event*; *on_closed* is called once."""

    def __init__(
        self,
        reader: asyncio.StreamReader,
        writer: asyncio.StreamWriter,
        *,
        on_event: Callable[[dict[str, Any]], None],
        on_closed: Callable[[DaemonConnection], None],
    ) -> None:
        self._reader = reader
        self._writer = writer
        self._on_event = on_event
        self._on_closed = on_closed
        self._next = 0
        self._pending: dict[int, asyncio.Future[Any]] = {}
        self._closed = False
        self._write_lock = asyncio.Lock()
        self.handshake: dict[str, Any] = {}
        self._task = asyncio.get_running_loop().create_task(self._read())

    @property
    def closed(self) -> bool:
        return self._closed

    @classmethod
    async def open(
        cls,
        endpoint: str,
        token: str,
        *,
        on_event: Callable[[dict[str, Any]], None],
        on_closed: Callable[[DaemonConnection], None],
    ) -> DaemonConnection:
        reader, writer = await _open_stream(endpoint)
        conn = cls(reader, writer, on_event=on_event, on_closed=on_closed)
        try:
            conn.handshake = await conn.call(
                "zycode/daemon/handshake",
                {
                    "token": token,
                    "client_name": "zycode-chat",
                    "client_version": __version__,
                    "protocol_version": PROTOCOL_VERSION,
                    "client_scope": CLIENT_SCOPE,
                },
                timeout=10.0,
            )
            if conn.handshake.get("compatible") is not True:
                raise DaemonError(
                    "the daemon speaks protocol "
                    f"{conn.handshake.get('protocol_version')!r}, the gateway {PROTOCOL_VERSION!r}"
                )
            if conn.handshake.get("client_scope") != CLIENT_SCOPE:
                # A daemon that does not know the scope would give this connection every right.
                raise DaemonError(
                    "the daemon does not keep the rules of a remote client: update zycode-daemon"
                )
        except BaseException:
            await conn.close()
            raise
        return conn

    async def call(
        self, method: str, params: Mapping[str, Any], *, timeout: float | None = REQUEST_TIMEOUT
    ) -> Any:
        if self._closed:
            raise ConnectionLost("the connection to zycode-daemon is closed")
        self._next += 1
        request_id = self._next
        future: asyncio.Future[Any] = asyncio.get_running_loop().create_future()
        self._pending[request_id] = future
        frame = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": dict(params)}
        try:
            async with self._write_lock:
                self._writer.write((json.dumps(frame) + "\n").encode("utf-8"))
                await self._writer.drain()
        except (OSError, RuntimeError) as exc:
            self._pending.pop(request_id, None)
            raise ConnectionLost(str(exc)) from exc
        try:
            if timeout is None:
                message = await future
            else:
                message = await asyncio.wait_for(future, timeout)
        finally:
            self._pending.pop(request_id, None)
        if "error" in message and message["error"] is not None:
            raise RpcFailure(method, message["error"])
        return message.get("result")

    async def _read(self) -> None:
        try:
            while True:
                line = await self._reader.readline()
                if not line:
                    break
                try:
                    message = json.loads(line)
                except ValueError:
                    logger.warning("the daemon sent a line that is not JSON")
                    continue
                if not isinstance(message, dict):
                    continue
                if "id" in message and message.get("method") is None:
                    future = self._pending.get(message["id"])
                    if future is not None and not future.done():
                        future.set_result(message)
                elif message.get("method") == EVENT_METHOD and isinstance(
                    message.get("params"), dict
                ):
                    try:
                        self._on_event(message["params"])
                    except Exception:
                        logger.warning("handling a daemon event failed", exc_info=True)
        except (OSError, ValueError, asyncio.IncompleteReadError):
            logger.info("the connection to zycode-daemon broke", exc_info=True)
        except asyncio.CancelledError:
            pass
        finally:
            self._finish()

    def _finish(self) -> None:
        if self._closed:
            return
        self._closed = True
        for future in self._pending.values():
            if not future.done():
                future.set_exception(ConnectionLost("the connection to zycode-daemon closed"))
        self._pending.clear()
        with contextlib.suppress(Exception):
            self._writer.close()
        try:
            self._on_closed(self)
        except Exception:
            logger.warning("handling the end of the daemon connection failed", exc_info=True)

    async def close(self) -> None:
        if not self._task.done():
            self._task.cancel()
            with contextlib.suppress(BaseException):
                await self._task
        self._finish()


async def connect(
    home: Path,
    *,
    on_event: Callable[[dict[str, Any]], None],
    on_closed: Callable[[DaemonConnection], None],
    start: Callable[[], subprocess.Popen[bytes]] | None = None,
    timeout: float = START_TIMEOUT,
) -> DaemonConnection:
    """Connect to the daemon of *home*. When none answers and *start* is given, start one and
    wait for it (another client that starts one at the same time is fine: the lock lets one
    stay, and both connect to it)."""

    async def attempt() -> DaemonConnection | None:
        found = read_discovery(home)
        if found is None:
            return None
        discovery, token = found
        try:
            return await DaemonConnection.open(
                discovery["ipc_endpoint"], token, on_event=on_event, on_closed=on_closed
            )
        except (TimeoutError, OSError, ConnectionLost):
            return None  # a file of a daemon that is gone

    conn = await attempt()
    if conn is not None:
        return conn
    if start is None:
        raise DaemonError(f"no zycode-daemon runs for {home}")
    process = start()
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    while loop.time() < deadline:
        await asyncio.sleep(0.1)
        conn = await attempt()
        if conn is not None:
            return conn
        code = process.poll()
        if code not in (None, 0):
            log = home / "chat" / "logs" / "daemon.log"
            raise DaemonError(f"zycode-daemon exited with code {code}; see {log}")
    raise DaemonError(f"zycode-daemon did not start in {timeout:.0f} s")
