"""``DaemonBackend``: the sessions of the local ``zycode-daemon`` behind the gateway (design §13).

It offers what ``AgentPool`` and ``AgentProcess`` offer to ``SessionRunner`` (``get``,
``new_session``, ``resume_session``, ``prompt``, ...), so the runner works the same with both.
The gateway is a remote client of the daemon: the daemon keeps the rules of design §13.6.

The daemon sends ``zycode/daemon/event`` envelopes for each attached session. They become the
ACP updates that the runner knows (``agent_message_chunk``, ``tool_call``, ...), in the order of
their ``seq``. A turn that another client started, an approval that another client answered, and
the project-trust question (which the gateway does not answer in this backend: the user,
2026-12-10) reach the runner through a few more methods (``start_external_turn``,
``approval_resolved_elsewhere``, ``trust_waiting`` ...).

When the connection breaks, the turns go on in the daemon. The backend connects again (it starts
the daemon when none runs), attaches each session with its last ``(epoch, seq)``, and takes the
missed events, or a snapshot when the daemon has dropped them (``gap: true``). A session that the
daemon no longer has (it restarted) ends what the chat shows of it, as an agent that exited.
"""

from __future__ import annotations

import asyncio
import contextlib
import logging
import time
from collections.abc import Callable, Mapping
from datetime import UTC, datetime
from types import SimpleNamespace
from typing import Any

from acp.schema import (
    AgentMessageChunk,
    AgentThoughtChunk,
    AllowedOutcome,
    AvailableCommand,
    AvailableCommandsUpdate,
    ConfigOptionUpdate,
    CurrentModeUpdate,
    FileEditToolCallContent,
    PermissionOption,
    SessionConfigOptionSelect,
    SessionConfigSelectOption,
    TextContentBlock,
    ToolCallProgress,
    ToolCallStart,
    ToolCallUpdate,
    UsageUpdate,
    UserMessageChunk,
)

from . import daemon_client
from .acp_client import SessionRouter
from .backend import AgentError, AgentInfo, SessionStart
from .config import GatewayConfig, ProjectConfig

logger = logging.getLogger(__name__)

# The key of the daemon's request id on the tool call that the runner gets. It stays in this
# process (it is not sent on any ACP wire), so it is not an ACP extension.
REQUEST_ID_KEY = "zycode/requestId"
RECONNECT_FIRST = 0.5
RECONNECT_MAX = 30.0
HISTORY_LIMIT = 50
TURN_END_GRACE = 5.0  # how long a prompt's answer waits for the turn's ``turn_finished``
_SETTING_KEYS = ("model", "models", "thinking_level", "thinking_levels")
_TOOL_STATUSES = ("completed", "failed", "in_progress", "pending")

_TOOL_KINDS = {
    "bash": "execute",
    "read": "read",
    "edit": "edit",
    "write": "edit",
    "grep": "search",
    "find": "search",
    "ls": "search",
}


def tool_kind(tool_name: str | None) -> str:
    return _TOOL_KINDS.get(tool_name or "", "other")


def config_options(meta: Mapping[str, Any]) -> list[Any]:
    """The ACP config options of a session, from the daemon's ``SessionMeta``: the model and
    the thinking level (the runner's ``/model`` and ``/thinking``)."""
    options: list[Any] = []
    models = [m for m in meta.get("models") or [] if isinstance(m, dict) and m.get("id")]
    if models:
        options.append(
            SessionConfigOptionSelect(
                id="model",
                name="Model",
                category="model",
                type="select",
                current_value=str(meta.get("model") or models[0]["id"]),
                options=[
                    SessionConfigSelectOption(value=m["id"], name=m.get("name") or m["id"])
                    for m in models
                ],
            )
        )
    levels = [str(v) for v in meta.get("thinking_levels") or [] if v]
    if levels:
        options.append(
            SessionConfigOptionSelect(
                id="thought_level",
                name="Thinking",
                category="thought_level",
                type="select",
                current_value=str(meta.get("thinking_level") or levels[0]),
                options=[SessionConfigSelectOption(value=v, name=v) for v in levels],
            )
        )
    return options


def permission_options(approval: Mapping[str, Any]) -> list[PermissionOption]:
    """The options of a pending approval: its own, else the forwarded ACP ``options``."""
    out: list[PermissionOption] = []
    for item in approval.get("options") or []:
        if isinstance(item, dict) and item.get("option_id"):
            out.append(
                PermissionOption(
                    option_id=item["option_id"],
                    name=item.get("name") or item["option_id"],
                    kind=item.get("kind") or "reject_once",
                )
            )
    if out:
        return out
    payload = approval.get("payload") if isinstance(approval.get("payload"), dict) else {}
    for item in payload.get("options") or []:
        if isinstance(item, dict) and item.get("optionId"):
            with contextlib.suppress(Exception):
                out.append(PermissionOption.model_validate(item))
    return out


def approval_tool_call(approval: Mapping[str, Any]) -> ToolCallUpdate:
    """The ACP tool call of a pending approval (``payload.toolCall``, as the agent sent it)."""
    payload = approval.get("payload") if isinstance(approval.get("payload"), dict) else {}
    raw = payload.get("toolCall") if isinstance(payload.get("toolCall"), dict) else {}
    request_id = str(approval.get("request_id") or "")
    try:
        call = ToolCallUpdate.model_validate(raw) if raw else None
    except Exception:
        call = None
    if call is None:
        call = ToolCallUpdate(
            tool_call_id=f"daemon-{request_id}",
            title=str(approval.get("tool_name") or "tool"),
            raw_input={"summary": approval.get("summary")},
        )
    meta = dict(call.field_meta or {})
    meta[REQUEST_ID_KEY] = request_id
    call.field_meta = meta
    if not call.title:
        call.title = str(approval.get("tool_name") or "tool")
    return call


def _prompt_parts(blocks: list[Any]) -> tuple[str, list[dict[str, Any]]]:
    """ACP content blocks as the daemon's ``text`` and ``attachments``."""
    texts: list[str] = []
    attachments: list[dict[str, Any]] = []
    for block in blocks:
        item = block if isinstance(block, dict) else vars(block)
        kind = item.get("type")
        if kind == "text":
            texts.append(item.get("text") or "")
        elif kind == "image" and item.get("data"):
            mime = item.get("mime_type") or item.get("mimeType")
            attachments.append({"kind": "image", "mime_type": mime, "data": item["data"]})
    return "\n".join(t for t in texts if t), attachments


def _iso(ms: Any) -> str:
    if not isinstance(ms, int | float) or ms <= 0:
        return ""
    return datetime.fromtimestamp(ms / 1000, tz=UTC).isoformat()


class _Link:
    """One attached session: its place in the event stream, and what the chat shows of it."""

    def __init__(self, session_id: str, project: str) -> None:
        self.session_id = session_id
        self.project = project
        self.epoch = ""
        self.seq = 0
        self.meta: dict[str, Any] = {}
        self.queue: asyncio.Queue[tuple[str, Any]] = asyncio.Queue()
        self.worker: asyncio.Task[None] | None = None
        self.attached = asyncio.Event()
        self.lost = False
        # Turns.
        self.own_turn = False
        self.turn_done: asyncio.Future[str] | None = None
        self.external = False
        # Approvals: daemon request id -> the task that asks the chat; ids being answered by the
        # chat (with the decision it sent); ids closed (by anyone); trust questions open.
        self.approvals: dict[str, asyncio.Task[None]] = {}
        self.sending: dict[str, str] = {}
        self.closed: set[str] = set()
        self.trust: set[str] = set()


class DaemonProject:
    """What ``AgentProcess`` is for ``AgentPool``: the handle of one project."""

    def __init__(self, backend: DaemonBackend, project: ProjectConfig) -> None:
        self._backend = backend
        self.project = project
        self.sessions: set[str] = set()
        self.last_used = time.monotonic()
        self.dropped = False

    @property
    def info(self) -> AgentInfo:
        hs = self._backend.handshake
        return AgentInfo("zycode-daemon", str(hs.get("daemon_version") or ""), True, True)

    @property
    def alive(self) -> bool:
        return not self.dropped and not self._backend.closed

    def touch(self) -> None:
        self.last_used = time.monotonic()

    async def new_session(self, *, always_approve: bool = False) -> SessionStart:
        params: dict[str, Any] = {"cwd": str(self.project.path)}
        if always_approve:
            params["permission_mode"] = "always-approve"
        if self._backend.config.daemon_engine:
            params["engine"] = self._backend.config.daemon_engine
        created = await self._backend.call("zycode/session/create", params)
        return await self._backend.open_link(self, created["session_id"])

    async def resume_session(
        self, session_id: str, *, always_approve: bool = False
    ) -> SessionStart:
        params: dict[str, Any] = {"session_id": session_id, "cwd": str(self.project.path)}
        if always_approve:
            params["permission_mode"] = "always-approve"
        if self._backend.config.daemon_engine:
            params["engine"] = self._backend.config.daemon_engine
        loaded = await self._backend.call("zycode/session/load", params)
        if always_approve and loaded.get("already_open"):
            # Open already (on the desktop, say): the mode of the request was not used.
            await self.set_mode(session_id, "always-approve")
        return await self._backend.open_link(self, session_id)

    async def list_sessions(self) -> list[Any]:
        result = await self._backend.call(
            "zycode/session/history", {"cwd": str(self.project.path), "limit": HISTORY_LIMIT}
        )
        return [
            SimpleNamespace(
                session_id=item.get("session_id", ""),
                title=item.get("title") or "",
                updated_at=_iso(item.get("updated_at_ms")),
                cwd=item.get("cwd", ""),
            )
            for item in (result or {}).get("sessions") or []
            if isinstance(item, dict) and item.get("session_id")
        ]

    async def set_mode(self, session_id: str, mode: str) -> None:
        await self._backend.call(
            "zycode/session/set_permission_mode", {"session_id": session_id, "mode": mode}
        )
        link = self._backend.link(session_id)
        if link is not None:
            link.meta["permission_mode"] = mode

    async def set_config_option(self, session_id: str, config_id: str, value: str) -> list[Any]:
        if config_id == "model":
            await self._backend.call(
                "zycode/session/set_model", {"session_id": session_id, "model": value}
            )
            key = "model"
        elif config_id == "thought_level":
            await self._backend.call(
                "zycode/session/set_thinking_level", {"session_id": session_id, "level": value}
            )
            key = "thinking_level"
        else:
            raise AgentError(f"the daemon has no setting {config_id!r}")
        link = self._backend.link(session_id)
        if link is None:
            return []
        link.meta[key] = value
        return config_options(link.meta)

    async def prompt(self, session_id: str, blocks: list[Any]) -> Any:
        self.touch()
        try:
            return await self._backend.prompt(session_id, blocks)
        finally:
            self.touch()

    async def cancel(self, session_id: str) -> None:
        self.touch()
        await self._backend.call("zycode/session/cancel", {"session_id": session_id})

    async def steer(self, session_id: str, steer_id: str, blocks: list[Any]) -> dict[str, Any]:
        text, attachments = _prompt_parts(blocks)
        params: dict[str, Any] = {"session_id": session_id, "steer_id": steer_id, "text": text}
        if attachments:
            params["attachments"] = attachments
        return await self._backend.call("zycode/session/steer", params)

    async def btw(
        self, session_id: str, btw_id: str, blocks: list[Any], history: list[dict[str, str]]
    ) -> dict[str, Any]:
        text, _ = _prompt_parts(blocks)
        return await self._backend.call(
            "zycode/session/btw",
            {"session_id": session_id, "btw_id": btw_id, "text": text, "history": history},
            timeout=660.0,
        )

    async def btw_cancel(self, session_id: str, btw_id: str) -> None:
        await self._backend.call(
            "zycode/session/btw_cancel", {"session_id": session_id, "btw_id": btw_id}
        )


Connector = Callable[..., Any]


class DaemonBackend:
    """The pool of ``DaemonProject`` handles, over one connection to the daemon."""

    def __init__(
        self,
        config: GatewayConfig,
        *,
        router: SessionRouter,
        env: Mapping[str, str],
        command: tuple[str, ...] | None = None,
        connect: Connector | None = None,
    ) -> None:
        self.config = config
        self._router = router
        self._env = dict(env)
        self._command = command
        self._connect = connect or daemon_client.connect
        self._conn: daemon_client.DaemonConnection | None = None
        self._connect_lock = asyncio.Lock()
        self._projects: dict[str, DaemonProject] = {}
        self._links: dict[str, _Link] = {}
        self._reconnect: asyncio.Task[None] | None = None
        self._tasks: set[asyncio.Task[Any]] = set()
        self.closed = False
        self.handshake: dict[str, Any] = {}

    # -- the pool interface ----------------------------------------------------------------------

    def running(self, project: str) -> DaemonProject | None:
        handle = self._projects.get(project)
        return handle if handle is not None and handle.alive else None

    async def get(self, project: ProjectConfig) -> DaemonProject:
        await self._ensure_connected()
        handle = self._projects.get(project.name)
        if handle is None or not handle.alive:
            handle = DaemonProject(self, project)
            self._projects[project.name] = handle
        return handle

    async def reap_idle(self, busy: Callable[[str], bool]) -> None:
        """Nothing to stop: the daemon runs the agents. The sessions stay attached, so that the
        chat shows what another client does in them (design §13.2)."""
        return None

    async def drop(self, name: str) -> None:
        handle = self._projects.pop(name, None)
        if handle is None:
            return
        handle.dropped = True
        for session_id in list(handle.sessions):
            await self._detach(session_id)

    async def close_all(self) -> None:
        self.closed = True
        if self._reconnect is not None:
            self._reconnect.cancel()
        for link in list(self._links.values()):
            if link.worker is not None:
                link.worker.cancel()
            for task in link.approvals.values():
                task.cancel()
        for task in list(self._tasks):
            task.cancel()
        conn, self._conn = self._conn, None
        if conn is not None:
            await conn.close()

    # -- the connection --------------------------------------------------------------------------

    @property
    def connected(self) -> bool:
        return self._conn is not None and not self._conn.closed

    def _start_daemon(self) -> Any:
        command = self._command or daemon_client.resolve_daemon_command(self.config.daemon_command)
        return daemon_client.spawn_daemon(command, self.config.home, self._env)

    async def _ensure_connected(self) -> daemon_client.DaemonConnection:
        if self.closed:
            raise AgentError("the gateway is closing")
        async with self._connect_lock:
            if self._conn is not None and not self._conn.closed:
                return self._conn
            try:
                conn = await self._connect(
                    self.config.home,
                    on_event=self._on_event,
                    on_closed=self._on_closed,
                    start=self._start_daemon,
                )
            except daemon_client.DaemonError as exc:
                raise AgentError(str(exc)) from exc
            except OSError as exc:
                raise AgentError(f"{type(exc).__name__}: {exc}") from exc
            self._conn = conn
            self.handshake = conn.handshake
            logger.info(
                "connected to zycode-daemon %s (epoch %s)",
                conn.handshake.get("daemon_version"),
                conn.handshake.get("daemon_epoch"),
            )
            for link in self._links.values():
                link.attached.clear()
                link.queue.put_nowait(("attach", None))
            return conn

    def _on_closed(self, conn: daemon_client.DaemonConnection) -> None:
        if conn is not self._conn or self.closed:
            return
        logger.warning("the connection to zycode-daemon closed; connecting again")
        if self._reconnect is None or self._reconnect.done():
            self._reconnect = asyncio.get_running_loop().create_task(self._reconnect_loop())

    async def _reconnect_loop(self) -> None:
        delay = RECONNECT_FIRST
        while not self.closed and not self.connected:
            await asyncio.sleep(delay)
            try:
                await self._ensure_connected()
            except AgentError as exc:
                logger.warning("connecting to zycode-daemon again failed: %s", exc)
                delay = min(delay * 2, RECONNECT_MAX)

    async def call(
        self, method: str, params: Mapping[str, Any], *, timeout: float | None = 120.0
    ) -> Any:
        conn = await self._ensure_connected()
        try:
            return await conn.call(method, params, timeout=timeout)
        except daemon_client.RpcFailure:
            raise
        except daemon_client.ConnectionLost as exc:
            raise AgentError(f"the connection to zycode-daemon closed ({method})") from exc

    # -- sessions --------------------------------------------------------------------------------

    def link(self, session_id: str) -> _Link | None:
        return self._links.get(session_id)

    async def open_link(self, handle: DaemonProject, session_id: str) -> SessionStart:
        """Attach *session_id* (once) and give the runner its mode and settings."""
        link = self._links.get(session_id)
        if link is None or link.lost:
            link = _Link(session_id, handle.project.name)
            self._links[session_id] = link
            link.worker = asyncio.get_running_loop().create_task(self._work(link))
            link.queue.put_nowait(("attach", None))
        handle.sessions.add(session_id)
        try:
            await asyncio.wait_for(link.attached.wait(), daemon_client.REQUEST_TIMEOUT)
        except TimeoutError as exc:
            raise AgentError(f"attaching {session_id} timed out") from exc
        if link.lost:
            handle.sessions.discard(session_id)
            raise AgentError(f"the daemon does not have the session {session_id}")
        return SessionStart(session_id, link.meta.get("permission_mode"), config_options(link.meta))

    async def _detach(self, session_id: str) -> None:
        link = self._links.pop(session_id, None)
        if link is None:
            return
        if link.worker is not None:
            link.worker.cancel()
        for task in link.approvals.values():
            task.cancel()
        if self.connected:
            with contextlib.suppress(Exception):
                await self.call("zycode/daemon/detach", {"session_id": session_id})

    async def prompt(self, session_id: str, blocks: list[Any]) -> Any:
        link = self._links.get(session_id)
        if link is None or link.lost:
            raise AgentError(f"the session {session_id} is not open")
        text, attachments = _prompt_parts(blocks)
        params: dict[str, Any] = {"session_id": session_id, "text": text}
        if attachments:
            params["attachments"] = attachments
        loop = asyncio.get_running_loop()
        link.own_turn = True
        link.turn_done = loop.create_future()
        done = link.turn_done
        call = loop.create_task(self.call("zycode/session/prompt", params, timeout=None))
        try:
            while True:
                finished, _ = await asyncio.wait({call, done}, return_when=asyncio.FIRST_COMPLETED)
                if done in finished:
                    stop_reason = done.result()  # raises when the session was lost
                    break
                try:
                    result = call.result()
                except AgentError:
                    # The connection broke: the turn goes on in the daemon; its end comes as an
                    # event, or in the snapshot, after the backend connects again.
                    if done.done():
                        continue
                    stop_reason = await done
                    break
                # The answer can come before the turn's last events (the daemon sends them from
                # another task): the end of the turn is its ``turn_finished`` event.
                stop_reason = str((result or {}).get("stop_reason") or "end_turn")
                with contextlib.suppress(TimeoutError):
                    stop_reason = await asyncio.wait_for(asyncio.shield(done), TURN_END_GRACE)
                break
        finally:
            if not call.done():
                call.cancel()
            link.own_turn = False
            if link.turn_done is done:
                link.turn_done = None
        return SimpleNamespace(stop_reason=stop_reason)

    # -- events ----------------------------------------------------------------------------------

    def _on_event(self, envelope: dict[str, Any]) -> None:
        link = self._links.get(str(envelope.get("session_id") or ""))
        if link is not None:
            link.queue.put_nowait(("event", envelope))

    def _spawn(self, coroutine: Any) -> asyncio.Task[Any]:
        task = asyncio.get_running_loop().create_task(coroutine)
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)
        return task

    async def _work(self, link: _Link) -> None:
        """Take the items of one session in order: attaches and events."""
        while True:
            kind, item = await link.queue.get()
            try:
                if kind == "attach":
                    await self._attach(link)
                elif kind == "event" and link.attached.is_set() and not link.lost:
                    await self._take(link, item)
            except asyncio.CancelledError:
                raise
            except Exception:
                logger.warning("handling an item of %s failed", link.session_id, exc_info=True)

    async def _attach(self, link: _Link) -> None:
        params: dict[str, Any] = {"session_id": link.session_id}
        if link.epoch:
            params["last_epoch"] = link.epoch
            params["after_seq"] = link.seq
        try:
            response = await self.call("zycode/daemon/attach", params)
        except daemon_client.RpcFailure as exc:
            logger.warning("the daemon does not have %s any more: %s", link.session_id, exc)
            await self._lose(link)
            return
        except AgentError:
            return  # not connected: the next connection attaches again
        link.epoch = str(response.get("current_epoch") or "")
        if response.get("gap"):
            snapshot = response.get("snapshot") or {}
            await self._apply_snapshot(link, snapshot)
            link.seq = int(response.get("snapshot_seq") or snapshot.get("snapshot_seq") or 0)
        else:
            for envelope in response.get("events") or []:
                await self._take(link, envelope)
        link.attached.set()

    async def _lose(self, link: _Link) -> None:
        """The daemon no longer has the session (it restarted): what the chat shows of it ends,
        as when an agent exits; the next message opens it again (``session/load``)."""
        link.lost = True
        link.attached.set()
        self._links.pop(link.session_id, None)
        for handle in self._projects.values():
            handle.sessions.discard(link.session_id)
        if link.turn_done is not None and not link.turn_done.done():
            link.turn_done.set_exception(AgentError("zycode-daemon restarted; the turn was lost"))
        for task in link.approvals.values():
            task.cancel()
        handler = await self._router.handler(link.session_id)
        if handler is None:
            return
        if link.external:
            link.external = False
            await _call(handler, "finish_external_turn", None, lost=True)
        await _call(handler, "agent_exited")
        if link.worker is not None and link.worker is not asyncio.current_task():
            link.worker.cancel()

    async def _apply_snapshot(self, link: _Link, snapshot: Mapping[str, Any]) -> None:
        first = not link.meta
        meta = snapshot.get("session_meta")
        meta = meta if isinstance(meta, dict) else {}
        await self._take_meta(link, meta, announce=not first)
        handler = await self._router.handler(link.session_id) if not first else None
        pending = [p for p in snapshot.get("pending_approvals") or [] if isinstance(p, dict)]
        open_ids = {str(p.get("request_id")) for p in pending}
        for request_id in list(link.approvals) + list(link.trust):
            if request_id not in open_ids and request_id not in link.closed:
                await self._resolved(link, request_id, None)
        busy = meta.get("status") == "busy"
        inflight = snapshot.get("in_flight_assistant")
        text = inflight.get("text") if isinstance(inflight, dict) else None
        text = text if isinstance(text, str) and text else None
        if busy and not link.own_turn and not link.external:
            # A turn that another client started (or one that ran while the chat was away):
            # the runner registers this session after the attach, so this waits for it.
            link.external = True
            self._spawn(self._start_external(link, text))
        elif busy and text and handler is not None:
            # Text deltas were missed: the snapshot has the whole answer so far.
            await _call(handler, "replace_turn_text", text)
        if not busy:
            stop = str(meta.get("last_stop_reason") or "end_turn")
            if link.turn_done is not None and not link.turn_done.done():
                link.turn_done.set_result(stop)
            if link.external:
                await self._finish_external(link, stop)
        for approval in pending:
            request_id = str(approval.get("request_id"))
            if request_id not in link.approvals and request_id not in link.trust:
                self._request(link, approval)

    async def _take_meta(
        self, link: _Link, meta: Mapping[str, Any], *, announce: bool = True
    ) -> None:
        old, link.meta = link.meta, dict(meta)
        if not announce:
            return
        handler = await self._router.handler(link.session_id)
        if handler is None:
            return
        mode = meta.get("permission_mode")
        if mode and mode != old.get("permission_mode"):
            await handler.on_update(
                CurrentModeUpdate(session_update="current_mode_update", current_mode_id=mode)
            )
        if any(meta.get(k) != old.get(k) for k in _SETTING_KEYS):
            await handler.on_update(
                ConfigOptionUpdate(
                    session_update="config_option_update", config_options=config_options(meta)
                )
            )
        if meta.get("commands") != old.get("commands"):
            commands = [
                AvailableCommand(name=c["name"], description=c.get("description") or "")
                for c in meta.get("commands") or []
                if isinstance(c, dict) and c.get("name")
            ]
            await handler.on_update(
                AvailableCommandsUpdate(
                    session_update="available_commands_update", available_commands=commands
                )
            )

    async def _take(self, link: _Link, envelope: Mapping[str, Any]) -> None:
        seq = int(envelope.get("seq") or 0)
        if str(envelope.get("daemon_epoch") or "") != link.epoch or seq <= link.seq:
            return  # of another epoch, or seen already (the attach answer and the live stream)
        if link.seq and seq != link.seq + 1:
            # Events were missed (the daemon's live channel lagged): ask for a snapshot.
            link.epoch, link.seq = "", 0
            link.attached.clear()
            link.queue.put_nowait(("attach", None))
            return
        link.seq = seq
        event = envelope.get("event") if isinstance(envelope.get("event"), dict) else {}
        await self._dispatch(link, event)

    async def _dispatch(self, link: _Link, event: Mapping[str, Any]) -> None:
        kind = event.get("type")
        if kind == "approval_requested":
            approval = event.get("approval")
            if isinstance(approval, dict):
                self._request(link, approval)
            return
        if kind == "approval_resolved":
            await self._resolved(link, str(event.get("request_id")), event.get("decision"))
            return
        if kind == "session_meta_updated":
            await self._take_meta(link, event.get("meta") or {})
            return
        if kind == "session_status_changed":
            link.meta["status"] = event.get("status")
            if event.get("status") == "busy" and not link.own_turn and not link.external:
                link.external = True
                await self._start_external(link)
            return
        if kind == "turn_finished":
            stop = str(event.get("stop_reason") or "end_turn")
            if link.own_turn and link.turn_done is not None and not link.turn_done.done():
                link.turn_done.set_result(stop)
            elif link.external:
                await self._finish_external(link, stop)
            return
        handler = await self._router.handler(link.session_id)
        if handler is None:
            return
        update = _update_of(event)
        if update is not None:
            await handler.on_update(update)
        elif kind == "steer_cleared":
            await handler.on_queue_update(
                {"sessionId": link.session_id, "clearedSteerIds": [event.get("steer_id")]}
            )
        elif kind == "btw_delta":
            await handler.on_btw_update(
                {"btwId": event.get("btw_id"), "kind": "text_delta", "delta": event.get("delta")}
            )
        elif kind == "btw_done":
            error = event.get("error")
            await handler.on_btw_update(
                {"btwId": event.get("btw_id"), "kind": "error" if error else "done", "error": error}
            )

    async def _start_external(self, link: _Link, text: str | None = None) -> None:
        handler = await self._router.handler(link.session_id)
        if handler is not None:
            await _call(handler, "start_external_turn")
            if text:
                await _call(handler, "replace_turn_text", text)

    async def _finish_external(self, link: _Link, stop_reason: str) -> None:
        link.external = False
        handler = await self._router.handler(link.session_id)
        if handler is not None:
            await _call(handler, "finish_external_turn", stop_reason)

    # -- approvals -------------------------------------------------------------------------------

    def _request(self, link: _Link, approval: Mapping[str, Any]) -> None:
        request_id = str(approval.get("request_id") or "")
        if not request_id or request_id in link.closed:
            return
        if approval.get("kind") == "project_trust":
            # The gateway does not answer it, and the daemon refuses it from a remote client:
            # a local client (desktop, zypi) answers (the user, 2026-12-10).
            link.trust.add(request_id)
            self._spawn(self._tell_trust(link, approval, waiting=True))
            return
        link.approvals[request_id] = self._spawn(self._ask(link, request_id, approval))

    async def _tell_trust(self, link: _Link, approval: Mapping[str, Any], *, waiting: bool) -> None:
        handler = await self._router.handler(link.session_id)
        if handler is not None:
            await _call(handler, "trust_waiting", approval, waiting)

    async def _ask(self, link: _Link, request_id: str, approval: Mapping[str, Any]) -> None:
        handler = await self._router.handler(link.session_id)
        if handler is None:
            return
        try:
            response = await handler.on_permission(
                approval_tool_call(approval), permission_options(approval)
            )
        finally:
            link.approvals.pop(request_id, None)
        outcome = getattr(response, "outcome", None)
        if request_id in link.closed or not isinstance(outcome, AllowedOutcome):
            return  # answered elsewhere, or cancelled in the chat: nothing to send
        link.sending[request_id] = outcome.option_id
        try:
            await self.call(
                "zycode/approval/respond",
                {
                    "session_id": link.session_id,
                    "request_id": request_id,
                    "decision": outcome.option_id,
                },
            )
        except Exception:
            logger.warning("answering the approval %s failed", request_id, exc_info=True)
            link.sending.pop(request_id, None)
            await _call(handler, "approval_resolved_elsewhere", request_id, None)
        # ``claimed: false``: another client was first; its ``approval_resolved`` says how.

    async def _resolved(self, link: _Link, request_id: str, decision: Any) -> None:
        link.closed.add(request_id)
        if request_id in link.trust:
            link.trust.discard(request_id)
            await self._tell_trust(link, {"request_id": request_id}, waiting=False)
            return
        sent = link.sending.pop(request_id, None)
        if sent is not None and decision == sent:
            return  # the chat's own answer
        handler = await self._router.handler(link.session_id)
        if handler is not None:
            await _call(
                handler,
                "approval_resolved_elsewhere",
                request_id,
                decision if isinstance(decision, str) else None,
            )


def _update_of(event: Mapping[str, Any]) -> Any | None:
    """The ACP ``session/update`` of a daemon event, or None for events that are not one."""
    kind = event.get("type")
    if kind == "text_delta":
        return AgentMessageChunk(
            session_update="agent_message_chunk",
            content=TextContentBlock(type="text", text=str(event.get("delta") or "")),
        )
    if kind == "thinking_delta":
        return AgentThoughtChunk(
            session_update="agent_thought_chunk",
            content=TextContentBlock(type="text", text=str(event.get("delta") or "")),
        )
    if kind == "tool_start":
        name = event.get("tool_name")
        return ToolCallStart(
            session_update="tool_call",
            tool_call_id=str(event.get("tool_call_id")),
            title=str(event.get("name") or name or "tool"),
            kind=tool_kind(name),
            status="in_progress",
            raw_input=event.get("raw_input"),
            field_meta={"pi/toolName": name} if name else None,
        )
    if kind == "tool_end":
        status = str(event.get("status") or "completed")
        diffs = [
            FileEditToolCallContent(
                type="diff",
                path=str(d.get("path")),
                old_text=d.get("old_text"),
                new_text=str(d.get("new_text") or ""),
            )
            for d in event.get("diffs") or []
            if isinstance(d, dict) and d.get("path")
        ]
        return ToolCallProgress(
            session_update="tool_call_update",
            tool_call_id=str(event.get("tool_call_id")),
            status=status if status in _TOOL_STATUSES else "failed",
            content=diffs or None,
        )
    if kind == "context_usage_updated":
        usage = event.get("usage") if isinstance(event.get("usage"), dict) else {}
        return UsageUpdate(
            session_update="usage_update",
            used=int(usage.get("used") or 0),
            size=int(usage.get("size") or 0),
        )
    if kind == "steer_announced":
        return UserMessageChunk(
            session_update="user_message_chunk",
            content=TextContentBlock(type="text", text=""),
            field_meta={"pi/steered": True, "pi/steerId": event.get("steer_id")},
        )
    return None


async def _call(handler: Any, name: str, *args: Any, **kwargs: Any) -> Any:
    """Call a method of the runner that only this backend uses, if the handler has it."""
    method = getattr(handler, name, None)
    if method is None:
        return None
    result = method(*args, **kwargs)
    if asyncio.iscoroutine(result):
        return await result
    return result
