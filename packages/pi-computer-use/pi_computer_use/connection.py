"""Managed stdio MCP connection to the ``cua-driver`` binary."""

from __future__ import annotations

import asyncio
import logging
import os
import sys
import time
from collections.abc import Callable, Mapping
from contextlib import asynccontextmanager
from pathlib import Path
from typing import TYPE_CHECKING, Any, Literal, TextIO

from pi_agent_core.types import AgentToolResult
from pi_computer_use.settings import (
    CLOSE_GRACE,
    MAX_AUTO_RECONNECTS,
    MAX_LOG_BYTES,
    MAX_RESULT_BYTES,
    PING_TIMEOUT,
    REASON_LIMIT,
    ComputerUseSettings,
    build_child_env,
    build_mcp_args,
)
from pi_computer_use.tools import normalize_mcp_result

if TYPE_CHECKING:
    import anyio
    from mcp import ClientSession
    from mcp.types import Tool

logger = logging.getLogger(__name__)

State = Literal["stopped", "starting", "ready", "failed", "dead", "closed"]
Lost = Literal["unsent", "lost"]

ReadyCallback = Callable[["CuaDriverConnection", dict[str, "Tool"]], None]
EventCallback = Callable[["CuaDriverConnection", str, str], None]


class StartupTimeout(Exception):
    """``cua-driver`` did not finish initialize + list_tools within startup timeout."""

    def __init__(self, seconds: float) -> None:
        super().__init__(f"it did not answer within {seconds:g} s")
        self.seconds = seconds


class ConnectionUnavailable(RuntimeError):
    """``cua-driver`` cannot accept a tool call right now."""


class CallFailed(RuntimeError):
    """A ``cua-driver`` call was aborted or timed out."""


class ConnectionEnded(Exception):
    """The stdio transport ended while an in-flight call was waiting."""

    def __init__(self, failure: BaseException | None = None) -> None:
        super().__init__("the connection ended")
        self.failure = failure


def leaves(exc: BaseException) -> list[BaseException]:
    if isinstance(exc, BaseExceptionGroup):
        found: list[BaseException] = []
        for inner in exc.exceptions:
            found.extend(leaves(inner))
        return found
    return [exc]


def first_leaf(exc: BaseException) -> BaseException:
    found = leaves(exc)
    for leaf in found:
        if not isinstance(leaf, asyncio.CancelledError):
            return leaf
    return found[0]


def is_command_not_found(exc: BaseException) -> bool:
    return isinstance(first_leaf(exc), FileNotFoundError)


def _message(leaf: BaseException) -> str:
    from mcp.shared.exceptions import McpError

    return leaf.error.message if isinstance(leaf, McpError) else str(leaf)


def _one_line(text: str) -> str:
    return " ".join(text.split())


def describe_error(exc: BaseException, *, limit: int = REASON_LIMIT) -> str:
    leaf = first_leaf(exc)
    text = _one_line(_message(leaf))
    if not text:
        text = type(leaf).__name__
    if len(text) > limit:
        text = text[: limit - 3].rstrip() + "..."
    return text


def error_text_for_model(exc: BaseException) -> str:
    leaf = first_leaf(exc)
    text = _message(leaf).strip() or type(leaf).__name__
    data = text.encode("utf-8")
    if len(data) > MAX_RESULT_BYTES:
        text = data[:MAX_RESULT_BYTES].decode("utf-8", errors="ignore") + "\n[Error text cut.]"
    return text


def connection_lost(exc: BaseException) -> Lost | None:
    import anyio
    from mcp.shared.exceptions import McpError
    from mcp.types import CONNECTION_CLOSED

    for leaf in leaves(exc):
        if isinstance(leaf, anyio.ClosedResourceError | anyio.BrokenResourceError):
            return "unsent"
        if isinstance(leaf, McpError):
            if leaf.error.code == CONNECTION_CLOSED:
                return "lost"
            if "session terminated" in leaf.error.message.lower():
                return "unsent"
        if isinstance(leaf, anyio.EndOfStream | ConnectionError):
            return "lost"
    return None


def open_driver_log(home: Path) -> tuple[TextIO, Path | None]:
    """Open ``<home>/logs/computer-use/cua-driver.log`` for child stderr."""
    path = home / "logs" / "computer-use" / "cua-driver.log"
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        if sys.platform != "win32":
            os.chmod(path.parent, 0o700)
        too_big = path.exists() and path.stat().st_size > MAX_LOG_BYTES
        stream = open(path, "w" if too_big else "a", encoding="utf-8", errors="replace")  # noqa: SIM115
    except OSError:
        return open(os.devnull, "w"), None
    try:
        if sys.platform != "win32":
            os.chmod(path, 0o600)
        stream.write(f"--- {time.strftime('%Y-%m-%d %H:%M:%S')} start ---\n")
        stream.flush()
    except OSError:
        pass
    return stream, path


async def _cancel_when(event: asyncio.Event, scope: anyio.CancelScope) -> None:
    await event.wait()
    scope.cancel()


async def _shielded(future: asyncio.Future[Any]) -> Any:
    return await asyncio.shield(future)


@asynccontextmanager
async def _open_stdio_session(
    binary: str,
    args: list[str],
    env: dict[str, str],
    cwd: str | None,
    errlog: TextIO,
):
    from mcp import ClientSession, StdioServerParameters
    from mcp.client.stdio import stdio_client

    params = StdioServerParameters(command=binary, args=args, env=env, cwd=cwd)
    async with (
        stdio_client(params, errlog=errlog) as (read, write),
        ClientSession(read, write) as session,
    ):
        yield session


async def probe_binary_version(
    binary: str,
    env: Mapping[str, str],
    *,
    timeout: float = 5.0,
) -> str | None:
    """Run ``cua-driver --version`` with stdin closed and return its first line."""
    try:
        proc = await asyncio.create_subprocess_exec(
            binary,
            "--version",
            stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            env=dict(env),
        )
    except OSError:
        return None
    try:
        stdout, stderr = await asyncio.wait_for(proc.communicate(), timeout=timeout)
    except TimeoutError:
        proc.kill()
        await proc.wait()
        return None
    if proc.returncode != 0:
        return None
    text = (stdout or stderr).decode("utf-8", errors="replace").strip()
    if not text:
        return None
    return text.splitlines()[0].strip()


async def run_cli_doctor(
    binary: str,
    env: Mapping[str, str],
    *,
    timeout: float = 15.0,
) -> tuple[int, str]:
    """Run ``cua-driver doctor`` with stdin closed and return ``(exit_code, output)``."""
    try:
        proc = await asyncio.create_subprocess_exec(
            binary,
            "doctor",
            stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            env=dict(env),
        )
    except OSError as exc:
        return 1, f"Could not run `{binary} doctor`: {exc}"
    try:
        stdout, stderr = await asyncio.wait_for(proc.communicate(), timeout=timeout)
    except TimeoutError:
        proc.kill()
        await proc.wait()
        return 1, f"`cua-driver doctor` timed out after {timeout:g} s."
    out_text = stdout.decode("utf-8", errors="replace").strip()
    err_text = stderr.decode("utf-8", errors="replace").strip()
    combined = "\n".join(part for part in (out_text, err_text) if part)
    return (proc.returncode if proc.returncode is not None else 1), combined


class CuaDriverConnection:
    """Owns the ``cua-driver mcp`` child process in one dedicated asyncio task."""

    def __init__(
        self,
        *,
        binary: str,
        settings: ComputerUseSettings,
        cwd: str | None,
        home: Path,
        on_ready: ReadyCallback,
        on_event: EventCallback,
        screenshot_dir: Path | None = None,
    ) -> None:
        self.binary = binary
        self.settings = settings
        self.state: State = "stopped"
        self.error: str | None = None
        self.log_path: Path | None = None
        self.barrier_spent = False
        self._cwd = cwd if cwd and os.path.isdir(cwd) else None
        self._home = home
        self._on_ready = on_ready
        self._on_event = on_event
        self._screenshot_dir = screenshot_dir
        self._screenshot_counter: list[int] = [0]
        self._tools: dict[str, Tool] = {}
        self._task: asyncio.Task[None] | None = None
        self._stop = asyncio.Event()
        self._started = asyncio.Event()
        self._gone: asyncio.Future[BaseException | None] | None = None
        self._session: ClientSession | None = None
        self._lock = asyncio.Lock()
        self._closing = False
        self._stopping = False
        self._auto_reconnects = 0
        self._generation = 0

    @property
    def tool_count(self) -> int:
        return len(self._tools)

    @property
    def is_starting(self) -> bool:
        return self.state == "starting"

    def update_binary(self, binary: str, settings: ComputerUseSettings) -> None:
        """Update binary and settings before a new launch."""
        self.binary = binary
        self.settings = settings

    async def wait_started(self) -> None:
        await self._started.wait()

    def start(self) -> None:
        """Begin connecting in the background (idempotent when starting or ready)."""
        if self._closing or self.state in ("starting", "ready"):
            return
        self._stopping = False
        self._launch()

    def _launch(self) -> None:
        self._generation += 1
        self.state = "starting"
        self.error = None
        self._stop = asyncio.Event()
        self._started = asyncio.Event()
        loop = asyncio.get_running_loop()
        self._gone = loop.create_future()
        self._task = loop.create_task(
            self._run(self._generation, self._stop, self._started, self._gone),
            name="pi-computer-use:cua-driver",
        )

    async def _run(
        self,
        generation: int,
        stop: asyncio.Event,
        started: asyncio.Event,
        gone: asyncio.Future[BaseException | None],
    ) -> None:
        errlog, self.log_path = open_driver_log(self._home)
        failure: BaseException | None = None
        args = build_mcp_args(self.settings)
        env = build_child_env(self.settings)
        try:
            async with _open_stdio_session(self.binary, args, env, self._cwd, errlog) as session:
                tools = await self._start_up(session, stop)
                if tools is not None:
                    self._session = session
                    self._publish(tools)
                    self.state = "ready"
                    started.set()
                    await stop.wait()
        except (asyncio.CancelledError, KeyboardInterrupt, SystemExit):
            raise
        except BaseException as exc:
            failure = exc
        finally:
            errlog.close()
            if generation == self._generation:
                self._session = None
                self._finish(failure)
            started.set()
            if not gone.done():
                gone.set_result(failure)

    async def _start_up(self, session: ClientSession, stop: asyncio.Event) -> list[Tool] | None:
        import anyio

        deadline = anyio.current_time() + self.settings.startup_timeout_seconds
        scope = anyio.CancelScope(deadline=deadline)
        watcher = asyncio.get_running_loop().create_task(_cancel_when(stop, scope))
        tools: list[Tool] = []
        try:
            with scope:
                await session.initialize()
                cursor: str | None = None
                while True:
                    result = await session.list_tools(cursor=cursor)
                    tools.extend(result.tools)
                    cursor = getattr(result, "nextCursor", None)
                    if not cursor:
                        break
        finally:
            watcher.cancel()
        if scope.cancelled_caught:
            if stop.is_set():
                return None
            raise StartupTimeout(self.settings.startup_timeout_seconds)
        return tools

    def _publish(self, mcp_tools: list[Tool]) -> None:
        discovered = {tool.name: tool for tool in mcp_tools}
        self._tools = discovered
        try:
            self._on_ready(self, dict(discovered))
        except Exception:
            logger.warning("cua-driver: registering discovered tools failed", exc_info=True)

    def _finish(self, failure: BaseException | None) -> None:
        if self._closing:
            self.state = "closed"
            return
        if self._stopping:
            self.state = "stopped"
            return
        if failure is not None:
            was_ready = self.state == "ready"
            self.error = self._reason(failure)
            self.state = "dead" if was_ready else "failed"
            if not was_ready:
                try:
                    self._on_event(self, "failed", self._failure_notice())
                except Exception:
                    logger.warning("cua-driver: failure notice could not be sent")
            return
        if self.state in ("starting", "ready"):
            self.state = "dead"
            self.error = "process exited unexpectedly"

    def _reason(self, exc: BaseException) -> str:
        leaf = first_leaf(exc)
        if isinstance(leaf, StartupTimeout):
            return str(leaf)
        if is_command_not_found(exc):
            return f'binary not found: "{self.binary}". Check installation or PATH.'
        return describe_error(exc)

    def _failure_notice(self) -> str:
        text = f"cua-driver did not start: {self.error}"
        if not text.endswith("."):
            text += "."
        text += " Computer-use tools are not available in this session."
        if self.log_path is not None:
            text += f" Log: {self.log_path}"
        return text

    async def _stop_task(self) -> None:
        task = self._task
        if task is None or task.done():
            return
        self._stop.set()
        done, _ = await asyncio.wait({task}, timeout=CLOSE_GRACE)
        if not done:
            task.cancel()
            await asyncio.wait({task}, timeout=CLOSE_GRACE)

    async def stop(self) -> None:
        """Stop the running driver cleanly while keeping this connection reusable."""
        self._stopping = True
        await self._stop_task()
        if not self._closing:
            self.state = "stopped"
        self._started.set()

    async def close(self) -> None:
        """Permanently shut down the driver when the session ends."""
        self._closing = True
        await self._stop_task()
        if self.state != "failed":
            self.state = "closed"
        self._started.set()

    async def reconnect(self) -> None:
        """Restart the driver connection and wait until it is ready or failed."""
        async with self._lock:
            if self._closing:
                raise ConnectionUnavailable("cua-driver connection is closed.")
            self._stopping = False
            await self._restart()
            if self.state == "ready":
                self._auto_reconnects = 0

    async def _restart(self) -> None:
        await self._stop_task()
        if self._closing:
            return
        self._stopping = False
        self._launch()
        await self._started.wait()

    def mark_dead(self, reason: str) -> None:
        if self.state != "ready":
            return
        self.state = "dead"
        self.error = reason
        self._stop.set()

    async def probe(self) -> None:
        """Ping a ready driver to detect an exited child before reporting status."""
        session = self._session
        if self.state != "ready" or session is None:
            return
        import anyio

        try:
            with anyio.fail_after(PING_TIMEOUT):
                await session.send_ping()
        except TimeoutError:
            return
        except Exception as exc:
            if connection_lost(exc) is not None:
                self.mark_dead(describe_error(exc))

    async def ensure_ready(self) -> None:
        if self.state == "starting":
            await self._started.wait()
        if self.state == "ready":
            return
        if self.state in ("dead", "stopped", "failed"):
            await self._reconnect_by_call()
            return
        raise ConnectionUnavailable(self._unavailable())

    async def _reconnect_by_call(self) -> None:
        seen = self._generation
        async with self._lock:
            if self._closing:
                raise ConnectionUnavailable("cua-driver connection is closed.")
            if self._generation == seen:
                if self._auto_reconnects >= MAX_AUTO_RECONNECTS:
                    text = (
                        "cua-driver stopped and cannot reconnect automatically. "
                        "Run /computer-use reconnect."
                    )
                    self._on_event(self, "exhausted", text)
                    raise ConnectionUnavailable(text)
                self._auto_reconnects += 1
                await self._restart()
        if self.state == "ready":
            return
        text = f"cua-driver stopped and did not recover: {self.error}. Run /computer-use reconnect."
        self._on_event(self, "not-back", text)
        raise ConnectionUnavailable(text)

    def _unavailable(self) -> str:
        if self.state == "closed":
            return "cua-driver connection is closed."
        return f"cua-driver is not connected ({self.state})."

    async def call(
        self,
        raw_tool: str,
        args: dict[str, Any],
        signal: Any | None = None,
    ) -> AgentToolResult:
        """Invoke *raw_tool* on ``cua-driver`` and shape its result for the agent."""
        retried = False
        while True:
            if getattr(signal, "aborted", False):
                raise CallFailed("Operation aborted")
            await self.ensure_ready()
            session = self._session
            if session is None or raw_tool not in self._tools:
                raise RuntimeError(
                    f'cua-driver does not expose the tool "{raw_tool}" in this session.'
                )
            try:
                mcp_result = await self._invoke(session, raw_tool, args, signal)
            except CallFailed:
                raise
            except Exception as exc:
                ended = isinstance(exc, ConnectionEnded)
                cause = exc.failure if isinstance(exc, ConnectionEnded) and exc.failure else exc
                lost = connection_lost(cause) or ("lost" if ended else None)
                if lost is None:
                    self._auto_reconnects = 0
                    raise RuntimeError(error_text_for_model(exc)) from None
                reason = describe_error(cause)
                self.mark_dead(reason)
                if lost == "unsent" and not retried:
                    retried = True
                    continue
                raise RuntimeError(
                    f'cua-driver stopped while running "{raw_tool}": {reason}. '
                    "Re-observe desktop state before retrying; the next call will reconnect."
                ) from None

            self._auto_reconnects = 0
            shot_dir = self._screenshot_dir if self.settings.save_screenshots else None
            return normalize_mcp_result(
                mcp_result,
                raw_tool=raw_tool,
                screenshot_dir=shot_dir,
                screenshot_counter=self._screenshot_counter,
            )

    async def _invoke(
        self,
        session: ClientSession,
        raw_tool: str,
        args: dict[str, Any],
        signal: Any | None,
    ) -> Any:
        work = asyncio.ensure_future(session.call_tool(raw_tool, args))
        racers: set[asyncio.Future[Any]] = {work}
        ended: asyncio.Future[Any] | None = None
        if self._gone is not None:
            ended = asyncio.ensure_future(_shielded(self._gone))
            racers.add(ended)
        abort: asyncio.Future[Any] | None = None
        wait_aborted = getattr(signal, "wait_aborted", None)
        if callable(wait_aborted):
            abort = asyncio.ensure_future(wait_aborted())
            racers.add(abort)
        try:
            done, _ = await asyncio.wait(
                racers,
                timeout=self.settings.call_timeout_seconds,
                return_when=asyncio.FIRST_COMPLETED,
            )
            if work in done:
                return work.result()
            if abort is not None and abort in done:
                raise CallFailed("Operation aborted")
            if ended is not None and ended in done:
                raise ConnectionEnded(ended.result())
            raise CallFailed(
                f'cua-driver did not answer "{raw_tool}" within '
                f"{self.settings.call_timeout_seconds:g} s. "
                "Re-observe desktop state before retrying."
            )
        finally:
            for racer in racers:
                if not racer.done():
                    racer.cancel()
            await asyncio.gather(*racers, return_exceptions=True)
