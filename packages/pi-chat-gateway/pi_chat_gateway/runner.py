"""One chat (or one thread of a group) and its agent session.

A runner sends a message to the agent as a prompt when the session is idle and as a steer
(``pi/session/steer``, X9) while a turn runs; draws the turn as one card that it updates at most
once per interval; turns each permission request into an approval card; answers the project
trust question with no by itself; and runs ``/btw`` (X10) beside the turn.

The session's permission mode is kept to the one the chat wants (``desired_mode``): ``ask``,
``auto`` (``allow_auto``), or ``always-approve`` (``allow_always_approve``). In a group with
other users, the others give the agent tasks too, and the approvals are what stands between them
and the machine: there the owner can turn ``always-approve`` on, but then the chat takes the
owner's messages only (``owner_only``). If the agent reports another mode (``agent.toml`` says
``always-approve``, say), the runner puts the session back before anything runs, and refuses to
use a session it cannot put back.

The agent takes ``always-approve`` only as a flag of the request that opens the session (X7);
``session/set_mode`` takes ``ask`` and ``auto`` only. So the runner opens a session in
``always-approve`` with the flag, and leaves it with ``set_mode``.
"""

from __future__ import annotations

import asyncio
import contextlib
import logging
import time
import uuid
from collections import deque
from collections.abc import Awaitable, Callable, Coroutine, Mapping
from dataclasses import dataclass, field
from datetime import datetime
from typing import Any

from acp.helpers import text_block
from acp.schema import RequestPermissionResponse

from . import trust
from .acp_client import SessionRouter
from .approvals import ApprovalBroker, Pending, Resolution, button_options
from .audit import AuditLog
from .backend import AgentError, AgentPool, AgentProcess, SessionStart
from .config import GatewayConfig, ProjectConfig
from .daemon_backend import REQUEST_ID_KEY, DaemonBackend, DaemonProject
from .identity import Authorizer, Sender
from .platforms.base import Chat, PlatformAdapter
from .render.cards import Button, Card, approval_cards, notice_card, request_text, turn_card
from .render.text import Redactor, preview, sanitize, utf8_len
from .render.throttle import Throttle
from .render.view import TurnView
from .store import Binding, BindingKey, Store
from .texts import Texts

logger = logging.getLogger(__name__)

NOTICE_DELAY = 0.8
ALWAYS_APPROVE = "always-approve"
# What a user may type for it (the names that other clients use).
ALWAYS_APPROVE_NAMES = (ALWAYS_APPROVE, "yolo", "bypasspermissions")
# Plan mode of the agent (``docs/specs/2026-12-23-plan-mode.md``).
PLAN_MODE = "plan"
# The options that a choice of the owner changes in a session (``/model``, ``/thinking``).
CARRIED_OPTIONS = ("model", "thought_level")
BTW_WINDOW_SECONDS = 600.0
BTW_MAX_TURNS = 20
BTW_MAX_BYTES = 32 * 1024
RECENT_SECONDS = 600.0
FINAL_RETRY_DELAY = 1.0


class TurnSlots:
    """How many turns run at once, over all chats (``max_active_turns``)."""

    def __init__(self, limit: int) -> None:
        self.limit = limit
        self.active = 0

    def acquire(self) -> bool:
        if self.active >= self.limit:
            return False
        self.active += 1
        return True

    def release(self) -> None:
        self.active = max(0, self.active - 1)


@dataclass
class Services:
    config: GatewayConfig
    t: Texts
    redact: Redactor
    store: Store
    audit: AuditLog
    auth: Authorizer
    pool: AgentPool | DaemonBackend
    router: SessionRouter
    broker: ApprovalBroker
    adapters: Mapping[str, PlatformAdapter]
    slots: TurnSlots
    clock: Callable[[], float] = time.time
    closing: bool = False  # set when the gateway shuts down: no new agent is started


@dataclass
class _BtwStream:
    btw_id: str
    card_id: str
    parts: list[str] = field(default_factory=list)
    status: str = "running"  # running | done | error
    error: str = ""
    throttle: Throttle | None = None


class SessionRunner:
    def __init__(
        self, services: Services, key: BindingKey, chat: Chat, project: ProjectConfig
    ) -> None:
        self.s = services
        self.t = services.t
        self.key = key
        self.chat = chat
        self.project = project
        self.adapter = services.adapters[key.platform]
        self.session_id = ""
        self.agent: AgentProcess | DaemonProject | None = None
        self.mode: str | None = None
        self.desired_mode = self._start_mode()
        # The session was made by ``session/new`` and nothing has been written to it since: it
        # has no file. The agent takes a request to open such a session again as "open already,
        # nothing to do", and drops the mode flag (``_set_always_approve`` needs to know).
        self._blank = False
        # In a group with other users: the session that this runner opened in ``always-approve``,
        # and that no one but the owner has written in since (the chat took no one else's
        # message while the mode was on, and ``submit`` clears this at the first one after it).
        # It is the one session of such a group that may be opened in the mode again as it is.
        self._clean_session = ""
        self.config_options: list[Any] = []
        self.commands: list[str] = []
        self.anchor = ""  # the latest message of this chat, to reply to in a thread
        self.busy = False
        self.view: TurnView | None = None
        self.card_id = ""
        self.throttle: Throttle | None = None
        self.turn_task: asyncio.Task[None] | None = None
        # The turn on show was started by another client of the daemon (``start_external_turn``):
        # it holds no turn slot, and its end comes from the daemon.
        self.external = False
        self._trust_note_sent: set[str] = set()
        # One move of the turn card at a time (``_move_below``); and whether the platform refused
        # one in this turn, so that only the last update asks again.
        self._move_lock = asyncio.Lock()
        self._move_failed = False
        # ``/stop`` came while the turn was starting (before its prompt went out).
        self.stop_requested = False
        self._tasks: set[asyncio.Task[None]] = set()
        self.queued: deque[tuple[list[Any], str]] = deque()
        self.steers: dict[str, tuple[str, str]] = {}  # steer id -> (message id, preview)
        self._lock = asyncio.Lock()
        self._notes: list[str] = []
        self._notes_task: asyncio.Task[None] | None = None
        self._btw_history: list[dict[str, str]] = []
        self._btw_until = 0.0
        self._btw: dict[str, _BtwStream] = {}
        self._approval_titles: dict[str, str] = {}
        self._synced = 0  # user messages of another process that the agent took in (X11)
        self._synced_task: asyncio.Task[None] | None = None
        # (session id, title) of the list that the last ``/sessions`` showed, so that
        # ``/resume 3`` means the session that was number 3 on that list.
        self.listed: list[tuple[str, str]] = []

    # -- sending -------------------------------------------------------------------------------

    def _reply_to(self) -> str:
        return self.anchor if self.chat.thread_id else ""

    async def send(self, card: Card) -> str:
        return await self.adapter.send_card(self.chat, card, reply_to=self._reply_to())

    async def notify(self, text: str, *, color: str = "grey") -> None:
        """A notice now. The text is sanitized like everything else that is posted."""
        try:
            await self.send(notice_card(self.t, text, redact=self.s.redact, color=color))
        except Exception:
            logger.warning("sending a notice failed", exc_info=True)

    def note_later(self, text: str) -> None:
        """Collect agent messages that come outside a turn, and send them together."""
        self._notes.append(text)
        if self._notes_task is None or self._notes_task.done():
            self._notes_task = asyncio.get_running_loop().create_task(self._send_notes())

    async def _send_notes(self) -> None:
        await asyncio.sleep(NOTICE_DELAY)
        notes, self._notes = self._notes, []
        if notes:
            await self.notify("\n\n".join(notes))

    # -- the session ---------------------------------------------------------------------------

    def _binding(self) -> Binding | None:
        return self.s.store.binding(self.key)

    def _save_binding(self) -> None:
        now = self.s.clock()
        old = self._binding()
        self.s.store.put_binding(
            Binding(
                key=self.key,
                project=self.project.name,
                session_id=self.session_id,
                created_at=old.created_at if old else now,
                updated_at=now,
            )
        )

    @property
    def may_always_approve(self) -> bool:
        """Whether a session of this chat may run in ``always-approve``: the owner allowed it in
        ``chat.toml`` (``allow_always_approve``). Only the owner can switch a chat into it."""
        return self.s.config.allow_always_approve

    @property
    def has_other_users(self) -> bool:
        """Whether people besides the owner may give the agent tasks here: a group whose
        ``users`` list names someone else. In a direct chat only the owner is heard. A group
        that the configuration does not know is taken as one that has them."""
        if self.chat.is_dm:
            return False
        channel = self.s.config.channel(self.key.platform, self.chat.chat_id)
        if channel is None:
            return True
        owner = self.s.auth.owner_id(self.key.platform)
        return any(user != owner for user in channel.users)

    @property
    def owner_only(self) -> bool:
        """Whether this chat takes the owner's messages only, for now: a group with other users,
        while the chat wants ``always-approve`` (``desired_mode``). That is from the moment that
        the owner sends ``/mode always-approve``, also before a session is open. What the others
        wrote would run with no question, so it does not reach the agent. (A session that is in
        the mode while the chat wants another one is put back before it runs: ``_enforce_mode``.)
        """
        return self.has_other_users and self.desired_mode == ALWAYS_APPROVE

    def _may_hold_what_others_wrote(self, session_id: str) -> bool:
        """Whether *session_id* may hold what someone besides the owner wrote. Only a session of a
        group with other users may, and not the one that this runner opened in the mode and that
        only the owner has written in since (``_clean_session``)."""
        return self.has_other_users and not (session_id and session_id == self._clean_session)

    def _start_mode(self) -> str:
        """The mode of a new runner: ``start_mode``. A chat that may not use ``always-approve``
        starts in ``ask`` when ``start_mode`` says it, and so does a group with other users: the
        owner turns the mode on there with ``/mode``, on purpose."""
        mode = self.s.config.start_mode
        if mode == ALWAYS_APPROVE and (not self.may_always_approve or self.has_other_users):
            return "ask"
        return mode

    def _modes_beside_ask(self) -> str:
        """What ``/mode`` offers after ``ask``, for the texts: ``", auto, always-approve"``."""
        modes = ["auto"] if self.s.config.allow_auto else []
        if self.may_always_approve:
            modes.append(ALWAYS_APPROVE)
        return "".join(f", {mode}" for mode in modes)

    async def ensure_session(self, *, fresh: bool = False, announce: bool = True) -> bool:
        """An agent and a session that is safe to prompt. ``False``: the user has been told why.

        ``announce``: a new session in ``always-approve`` says so (the owner may not remember).
        """
        if self.s.closing:
            return False
        try:
            agent = await self.s.pool.get(self.project)
        except AgentError as exc:
            await self.notify(self.t("agent_start_failed", error=str(exc)), color="red")
            return False
        if agent is self.agent and self.session_id in agent.sessions and not fresh:
            # Every turn checks the mode again: a refusal must stick, and the mode can change
            # between turns (``current_mode_update``).
            return await self._enforce_mode()
        self.agent = agent
        start: SessionStart | None = None
        opened_new = False
        # The flag of X7, from the mode that the chat wants: a session of this chat is in
        # ``always-approve`` only if the chat asked for it, and the flag is not sent otherwise.
        always = self.desired_mode == ALWAYS_APPROVE and self.may_always_approve
        binding = self._binding()
        # In a group with other users, a session that runs in ``always-approve`` is a new one: an
        # older session may hold what they wrote, and that would run with no question. (Not the
        # session that this runner opened in the mode: it comes back after the agent stopped.)
        renew = always and self._may_hold_what_others_wrote(binding.session_id if binding else "")
        wanted = "" if fresh or renew else (binding.session_id if binding else "")
        if wanted:
            try:
                start = await agent.resume_session(wanted, always_approve=always)
            except Exception as exc:
                logger.warning("resuming %s failed; starting a new session", wanted, exc_info=True)
                await self.notify(self.t("resume_failed", error=str(exc) or wanted), color="orange")
        if start is None:
            try:
                start = await agent.new_session(always_approve=always)
            except Exception as exc:
                if always and getattr(exc, "reason", None) == "remote_client_forbidden":
                    # The daemon keeps the rule (design §13.6): the chat goes on in ``ask``.
                    self.desired_mode = "ask"
                    await self.notify(self.t("mode_refused_daemon"), color="orange")
                    return False
                await self.notify(self.t("agent_failed", error=str(exc)), color="red")
                return False
            opened_new = True
        if self.session_id and self.session_id != start.session_id:
            self.s.router.forget(self.session_id)
        self.session_id = start.session_id
        self.mode = start.mode
        self._blank = opened_new
        if opened_new and always and self.has_other_users:
            self._clean_session = start.session_id
        self.config_options = start.config_options
        self.s.router.register(self.session_id, self)
        self._save_binding()
        if not await self._enforce_mode():
            return False
        if self.mode == ALWAYS_APPROVE:
            self._audit_always_approve("new" if opened_new else "resumed")
            if opened_new and announce:
                # A new session is the one place where the owner may not remember the mode.
                await self.notify(self.t("mode_always_started"), color="orange")
        return True

    def _audit_always_approve(self, via: str) -> None:
        """A session that runs with no approval is on record: who, where, and how it came."""
        self.s.audit.write(
            "always_approve",
            platform=self.key.platform,
            chat=self.chat.chat_id,
            project=self.project.name,
            session=self.session_id,
            via=via,
            group=not self.chat.is_dm,
            others=self.has_other_users,
        )

    async def _enforce_mode(self) -> bool:
        """Put the session in ``desired_mode``. ``False`` (the user has been told): it is in
        another mode, or in one that is not known, and could not be moved; it is not prompted."""
        if self.desired_mode == ALWAYS_APPROVE and not self.may_always_approve:
            self.desired_mode = "ask"  # not reached while the checks of ``set_mode`` hold
        if self.mode in (self.desired_mode, PLAN_MODE):
            # Plan mode: the owner turned it on in another client of the same session. It is
            # stricter than each mode of a chat, so the chat does not end it. When it ends, the
            # session tells its mode again (``current_mode_update``), and that comes here.
            return True
        assert self.agent is not None
        if self.desired_mode == ALWAYS_APPROVE:
            # ``set_mode`` cannot go there (decision D6 of the agent): the mode comes with the
            # flag that opens the session, and this session has another mode. It is a stricter
            # one in every case but a mode that is not known, so the chat goes on in ``ask``
            # (and the owner is told); the next ``/mode always-approve`` can open it again.
            await self.notify(
                self.t("mode_always_failed", mode=self.mode or self.t("mode_unknown_value")),
                color="orange",
            )
            self.desired_mode = "ask"
            if self.mode == self.desired_mode:
                return True
        try:
            await self.agent.set_mode(self.session_id, self.desired_mode)
        except Exception:
            logger.warning("setting the mode of %s failed", self.session_id, exc_info=True)
            await self.notify(
                self.t(
                    "mode_unsafe",
                    mode=self.mode or self.t("mode_unknown_value"),
                    target=self.desired_mode,
                ),
                color="red",
            )
            return False
        if self.mode == "always-approve":
            await self.notify(
                self.t("mode_forced_back", mode=self.mode, target=self.desired_mode), color="orange"
            )
        self.mode = self.desired_mode
        return True

    # -- turns ---------------------------------------------------------------------------------

    async def turn_away(self, sender: Sender) -> None:
        """Tell a person whom this chat does not hear now (``owner_only``), and put it on record."""
        self.s.audit.write(
            "refused",
            platform=sender.platform,
            user=sender.user_id,
            chat=self.chat.chat_id,
            reason="owner_only",
        )
        await self.notify(self.t("owner_only_now"), color="orange")

    async def submit(
        self, blocks: list[Any], message_id: str, text: str, *, sender: Sender
    ) -> None:
        self.anchor = message_id
        async with self._lock:
            from_owner = self.s.auth.is_owner(sender)
            if self.owner_only and not from_owner:
                # ``Gateway`` looked before it fetched the images of the message. The owner may
                # have set the mode since then, and the mode is set under this lock.
                await self.turn_away(sender)
                return
            if not from_owner:
                self._clean_session = ""  # what this person writes goes into the session
            if self.busy:
                await self._steer(blocks, message_id, text)
                return
            await self._start_turn(blocks, message_id)

    async def _start_turn(self, blocks: list[Any], message_id: str) -> None:
        if not self.s.slots.acquire():
            await self.notify(self.t("too_busy", limit=self.s.slots.limit), color="orange")
            return
        started = False
        try:
            if not await self.ensure_session():
                return
            if self.busy:
                # A turn of another client began meanwhile: this message joins it as a steer.
                self.s.slots.release()
                started = True
                await self._steer(blocks, message_id, preview_text(blocks))
                return
            self._blank = False  # the prompt writes the session
            self.busy = True
            self.stop_requested = False
            self._move_failed = False
            self.view = TurnView()
            card, _ = self._turn_card()
            live = await self.adapter.send_live_card(self.chat, card, reply_to=self._reply_to())
            self.card_id = live.ref
            self.s.store.open_card(self.key.platform, self.card_id, "turn", self.s.clock())
            interval = live.interval or self.s.config.update_interval
            self.throttle = Throttle(interval, self._update_turn_card)
            self.throttle.poke()  # anything that came in while the first card was on its way
            self.turn_task = asyncio.get_running_loop().create_task(self._run_turn(blocks))
            started = True
        except Exception as exc:
            logger.warning("starting a turn failed", exc_info=True)
            await self.notify(self.t("agent_failed", error=str(exc)), color="red")
        finally:
            if not started:
                self.busy = False
                self.s.slots.release()

    def _turn_card(self) -> tuple[Card, list[Card]]:
        assert self.view is not None
        return turn_card(
            self.view,
            self.t,
            redact=self.s.redact,
            show_thinking=self.s.config.show_thinking,
            max_bytes=self.adapter.capabilities.max_card_bytes,
            # A group sees which tools run, not their commands, when its approvals (which show
            # them) go to the owner's direct chat (review of PR 158, item 14).
            tool_names_only=not self.chat.is_dm and self.s.config.approvals_in_dm,
        )

    async def _update_turn_card(self, *, final: bool = False) -> None:
        if self.view is None or not self.card_id:
            return
        card, _ = self._turn_card()
        # ``Throttle.close`` cancels an update that runs when the turn ends. A move must not stop
        # halfway: the new card would stay on the screen, and the next update would move again.
        if self._below_a_message(final=final) and await asyncio.shield(
            self._move_below(card, final=final)
        ):
            return
        await self.adapter.update_card(self.card_id, card, final=final)

    def _below_a_message(self, *, final: bool) -> bool:
        """Whether a message that was posted after the turn card stands below it, and the card is
        to move. After a refusal of the platform only the last update asks again."""
        if self.s.closing or (self._move_failed and not final):
            return False
        try:
            return self.adapter.posted_after(self.card_id)
        except Exception:
            logger.warning("asking where the turn card stands failed", exc_info=True)
            return False

    async def _move_below(self, card: Card, *, final: bool) -> bool:
        """Post the turn card again at the bottom, below the messages that came after it.

        The card changes in place, so an approval, a notice or the answer to a command stands
        below it, and the answer of the turn would be above them: the person scrolls up for it
        (found on WeCom, 2026-12-08; WeCom moves its streams itself, in its adapter). The new
        card has the whole turn, and the old one becomes one line that points down. The last
        update posts a plain card: no stream is left open behind it.

        ``False``: no move, and the caller updates the card where it is. That is the case when
        nothing stands below it any more (a move that ran meanwhile did it), and when the
        platform refuses: the turn then goes on in the old card, as it did before there was a
        move, and the last update asks once more.
        """
        async with self._move_lock:
            if not self._below_a_message(final=final):
                return False
            old = self.card_id
            try:
                if final:
                    new = await self.adapter.send_card(self.chat, card, reply_to=self._reply_to())
                else:
                    live = await self.adapter.send_live_card(
                        self.chat, card, reply_to=self._reply_to()
                    )
                    new = live.ref
            except Exception:
                logger.warning("moving the turn card below the last message failed", exc_info=True)
                self._move_failed = True
                return False
            self.card_id = new
            if not final:
                self.s.store.open_card(self.key.platform, new, "turn", self.s.clock())
            pointer = notice_card(self.t, self.t("stream_moved"))
            # Closed in the store only when it shows the line: a card that still says "running"
            # is marked interrupted by the next start, as a card of a killed gateway is.
            if await self._final_update(
                lambda: self.adapter.update_card(old, pointer, final=True), "the old turn card"
            ):
                self.s.store.close_card(self.key.platform, old)
            return True

    async def _final_update(self, update: Callable[[], Awaitable[None]], what: str) -> bool:
        """The last change of a live card, tried twice: a streamed card that misses it goes on
        showing that it runs (Feishu: until the platform ends the stream, 10 minutes on).
        ``True``: it went through."""
        for attempt in range(2):
            try:
                await update()
                return True
            except Exception:
                logger.warning("the final update of %s failed", what, exc_info=True)
                if attempt or self.s.closing:
                    return False
                await asyncio.sleep(FINAL_RETRY_DELAY)
        return False

    async def _run_turn(self, blocks: list[Any]) -> None:
        view = self.view
        assert view is not None and self.agent is not None
        try:
            if self.stop_requested:
                # ``/stop`` came before the prompt went out: nothing to cancel then, so the
                # prompt is not sent (review of PR 158, finding 10).
                view.finish("cancelled")
                return
            response = await self.agent.prompt(self.session_id, blocks)
            view.finish(getattr(response, "stop_reason", None))
        except asyncio.CancelledError:
            view.fail(self.t("turn_interrupted"))
            raise
        except Exception as exc:
            in_use = self._in_use_text(exc)
            if in_use:
                view.fail(in_use, plain=True)
            else:
                view.fail(str(exc) or type(exc).__name__)
        finally:
            await self._finish_turn()

    def _in_use_text(self, exc: BaseException) -> str:
        """The chat's words for "another process writes this session" (X11), or ``""``."""
        data = getattr(exc, "data", None)
        if not isinstance(data, dict) or data.get("reason") != "session_in_use":
            return ""
        holder = data.get("holder") if isinstance(data.get("holder"), dict) else {}
        parts = [str(holder["client"])] if holder.get("client") else []
        if isinstance(holder.get("pid"), int):
            parts.append(f"pid {holder['pid']}")
        who = f" ({', '.join(parts)})" if parts else ""
        return self.t("session_in_use", who=who)

    def _failure_text(self, exc: BaseException) -> str:
        return self._in_use_text(exc) or self.t("agent_failed", error=str(exc))

    async def _finish_turn(self) -> None:
        view = self.view
        try:
            self.s.broker.cancel_session(self.key)
            if self.throttle is not None:
                await self.throttle.close()
                self.throttle = None  # nothing pokes it any more: the last update follows
            await self._final_update(lambda: self._update_turn_card(final=True), "the turn card")
            if self.card_id and not self.s.closing:
                # The card shows how the turn ended now. On shutdown it stays open, and the next
                # start marks it interrupted (the update may not have reached the platform).
                self.s.store.close_card(self.key.platform, self.card_id)
            if view is not None:
                _, overflow = self._turn_card()
                for card in overflow:
                    with contextlib.suppress(Exception):
                        await self.send(card)
        except Exception:
            logger.warning("finishing the turn failed", exc_info=True)
        finally:
            # Whatever failed above, the runner takes the next message (review of PR 158, 40c).
            self.busy = False
            if self.external:
                self.external = False
            else:
                self.s.slots.release()
        if self.queued and not self.s.closing:
            blocks, message_id = self.queued.popleft()
            self._spawn(self._start_queued(blocks, message_id))

    def _spawn(self, coro: Coroutine[Any, Any, None]) -> None:
        """A task that is kept until it ends: the loop keeps weak references only (40e)."""
        task = asyncio.get_running_loop().create_task(coro)
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)

    async def _start_queued(self, blocks: list[Any], message_id: str) -> None:
        async with self._lock:
            if self.busy:
                self.queued.appendleft((blocks, message_id))
                return
            await self._start_turn(blocks, message_id)

    async def _steer(self, blocks: list[Any], message_id: str, text: str) -> None:
        agent = self.agent
        if agent is None or not agent.info.steer:
            self.queued.append((blocks, message_id))
            await self._react(message_id, "queued")
            return
        steer_id = uuid.uuid4().hex
        try:
            result = await agent.steer(self.session_id, steer_id, blocks)
        except Exception:
            logger.warning("steer failed", exc_info=True)
            await self.notify(self.t("busy_later"), color="orange")
            return
        if result.get("queued") is True:
            self.steers[steer_id] = (message_id, preview(text, 60))
            await self._react(message_id, "queued")
            return
        if result.get("reason") == "idle":
            # The run ended while our prompt call had not returned yet: next in line.
            self.queued.append((blocks, message_id))
            await self._react(message_id, "queued")
            return
        await self.notify(self.t("busy_later"), color="orange")

    async def _react(self, message_id: str, reaction: str) -> None:
        if not message_id:
            return
        try:
            await self.adapter.react(message_id, reaction)
        except Exception:
            logger.info("a reaction failed; sending a line instead", exc_info=True)
            if reaction == "queued":
                await self.notify(self.t("steer_queued"))

    async def stop(self) -> None:
        if not self.busy or self.agent is None:
            await self.notify(self.t("nothing_running"))
            return
        self.stop_requested = True
        try:
            await self.agent.cancel(self.session_id)
        finally:
            # ACP: the client answers every open permission request of the session as cancelled.
            self.s.broker.cancel_session(self.key)
        await self.notify(self.t("stop_sent"))

    # -- what the agent sends ------------------------------------------------------------------

    async def on_update(self, update: Any) -> None:
        kind = getattr(update, "session_update", None)
        replay = getattr(update, "field_meta", None) or {}
        if replay.get("isReplay") is True:
            # History, not this turn. At the start of a turn the agent replays what another
            # process (VS Code, zypi) wrote to the session meanwhile (``pi/synced``, X11); the
            # chat gets one line that says so, not those messages again. One user message is one
            # turn there. The line opens the turn card: a notice of its own would land below the
            # card, which is already posted when the replay comes (live check, 2026-11-29).
            if replay.get("pi/synced") is True and kind == "user_message_chunk":
                if self.busy and self.view is not None:
                    self.view.synced += 1
                    if self.throttle is not None:
                        self.throttle.poke()
                else:
                    self._count_synced()
            return
        if kind == "user_message_chunk":
            meta = getattr(update, "field_meta", None) or {}
            steer_id = meta.get("pi/steerId") if meta.get("pi/steered") is True else None
            if isinstance(steer_id, str) and steer_id in self.steers:
                message_id, _ = self.steers.pop(steer_id)
                await self._react(message_id, "done")
            if self.view is not None:
                self.view.end_part()
            return
        if kind == "current_mode_update":
            self.mode = getattr(update, "current_mode_id", None)
            moved = self.mode == self.desired_mode or await self._enforce_mode()
            if not moved and self.busy and self.agent is not None:
                # Not a mode the chat may run in, and it could not be moved back: the turn
                # stops here (the next message checks the mode again before it runs).
                with contextlib.suppress(Exception):
                    await self.agent.cancel(self.session_id)
                self.s.broker.cancel_session(self.key)
            return
        if kind == "config_option_update":
            self.config_options = list(getattr(update, "config_options", None) or [])
            return
        if kind == "available_commands_update":
            self.commands = [c.name for c in getattr(update, "available_commands", None) or []]
            return
        if self.busy and self.view is not None:
            if self.view.apply(update) and self.throttle is not None:
                self.throttle.poke()
            return
        if kind == "agent_message_chunk":
            content = getattr(update, "content", None)
            text = getattr(content, "text", "") if getattr(content, "type", None) == "text" else ""
            if text.strip():
                self.note_later(text)

    def _count_synced(self) -> None:
        self._synced += 1
        if self._synced_task is None or self._synced_task.done():
            self._synced_task = asyncio.get_running_loop().create_task(self._say_synced())

    async def _say_synced(self) -> None:
        await asyncio.sleep(NOTICE_DELAY)  # the replay comes in one burst: count all of it
        count, self._synced = self._synced, 0
        if count:
            await self.notify(self.t("session_synced", count=count))

    async def on_queue_update(self, params: dict[str, Any]) -> None:
        cleared = params.get("clearedSteerIds")
        if not isinstance(cleared, list):
            return
        for steer_id in cleared:
            entry = self.steers.pop(steer_id, None) if isinstance(steer_id, str) else None
            if entry is None:
                continue
            message_id, text = entry
            await self._react(message_id, "failed")
            await self.notify(self.t("steer_not_delivered", preview=text), color="orange")

    async def on_permission(self, tool_call: Any, options: list[Any]) -> RequestPermissionResponse:
        if trust.is_trust_like(tool_call, options):
            return await self._refuse_trust(tool_call, options)
        buttons_for = button_options(options)
        if not any(o.kind == "allow_once" for o in buttons_for):
            # Nothing the chat may say yes to (an ``allow_always``-only request, say).
            self.s.audit.write("approval_refused", reason="no allow_once", session=self.session_id)
            return trust.refuse(options)
        title = getattr(tool_call, "title", None) or "tool"
        fallback = self.view.raw_input_of(tool_call.tool_call_id) if self.view else None
        detail = request_text(tool_call, fallback)
        meta = getattr(tool_call, "field_meta", None) or {}
        external_id = meta.get(REQUEST_ID_KEY) if isinstance(meta, dict) else None
        pending = self.s.broker.open(
            session_key=self.key,
            chat_id=self.chat.chat_id,
            title=title,
            options=options,
            external_id=external_id if isinstance(external_id, str) else "",
        )
        pending.detail = detail
        try:
            try:
                await self._post_approval(pending)
            except Exception as exc:
                # No card, so nobody can answer: the request is refused (fail closed), and the
                # chat and the audit log say so (review of PR 158, finding 40 (b)).
                logger.warning("posting an approval card failed", exc_info=True)
                self.s.broker.cancel(pending.request_id)
                self.s.audit.write(
                    "approval_not_posted",
                    platform=self.key.platform,
                    session=self.session_id,
                    tool=preview(self.s.redact(title), 120),
                    error=type(exc).__name__,
                )
                await self.notify(self.t("approval_not_posted"), color="red")
                return trust.refuse(options)
            if self.view is not None:
                self.view.waiting()
                if self.throttle is not None:
                    self.throttle.poke()
            response = await asyncio.shield(pending.future)
        except asyncio.CancelledError:
            self.s.broker.cancel(pending.request_id)
            raise
        finally:
            if self.view is not None:
                self.view.resumed()
                if self.throttle is not None:
                    self.throttle.poke()
        self.s.audit.write(
            "approval",
            platform=self.key.platform,
            session=self.session_id,
            tool=preview(self.s.redact(title), 120),
            outcome=pending.resolution.value if pending.resolution else "",
            actor=pending.actor,
        )
        return response

    async def _refuse_trust(self, tool_call: Any, options: list[Any]) -> RequestPermissionResponse:
        explanation = ""
        # Only the view of a turn that runs: after a turn, the view is that turn's answer
        # (``/new`` asks the question with no turn; review of PR 158, finding 17).
        if self.busy and self.view is not None and not self.view.tools and self.view.text:
            # The agent puts its explanation right before the question; it is not the answer.
            explanation = self.view.text
            self.view.text_parts.clear()
        self.s.audit.write(
            "trust_refused",
            platform=self.key.platform,
            session=self.session_id,
            project=trust.project_of(tool_call) or str(self.project.path),
            shape_ok=trust.looks_like_trust_request(tool_call) and trust.has_trust_options(options),
        )
        text = self.t("trust_rejected")
        await self.notify(f"{explanation}\n\n{text}" if explanation else text, color="orange")
        return trust.refuse(options)

    def _buttons(self, pending: Pending) -> list[Button]:
        out = []
        for option in pending.options:
            if option.kind == "allow_once":
                label, style = self.t("btn_allow_once"), "primary"
            elif option.kind == "reject_once":
                label, style = self.t("btn_reject"), "danger"
            else:
                label, style = option.name, "danger"
            out.append(
                Button(
                    label=label,
                    style=style,
                    value={
                        "a": "approve",
                        "r": pending.request_id,
                        "n": pending.nonce,
                        "o": option.option_id,
                    },
                )
            )
        return out

    async def _post_approval(self, pending: Pending) -> None:
        card, extra = approval_cards(
            t=self.t,
            request_md=pending.detail,
            redact=self.s.redact,
            buttons=self._buttons(pending),
            max_bytes=self.adapter.capabilities.max_card_bytes,
        )
        owner = self.s.auth.owner_id(self.key.platform)
        to_dm = not self.chat.is_dm and self.s.config.approvals_in_dm and bool(owner)
        if to_dm:
            for part in extra:
                await self.adapter.send_card_to_user(owner, part)
            message_id = await self.adapter.send_card_to_user(owner, card)
            await self.notify(self.t("approval_sent_to_dm"), color="orange")
        else:
            for part in extra:
                await self.send(part)
            message_id = await self.send(card)
        pending.card_targets.append((self.key.platform, message_id))
        self.s.store.open_card(self.key.platform, message_id, "approval", self.s.clock())

    def closed_approval_card(self, pending: Pending) -> Card:
        when = datetime.now().astimezone().strftime("%H:%M")
        who = self._who(pending.actor)
        elsewhere_key = {
            "allowed": "approval_elsewhere_allowed",
            "rejected": "approval_elsewhere_rejected",
        }
        line = {
            Resolution.ELSEWHERE: self.t(
                elsewhere_key.get(pending.elsewhere, "approval_elsewhere"), time=when
            ),
            Resolution.ALLOWED: self.t("approval_allowed", who=who, time=when),
            Resolution.REJECTED: self.t("approval_rejected", who=who, time=when),
            Resolution.TIMEOUT: self.t("approval_timeout"),
            Resolution.CANCELLED: self.t("approval_cancelled"),
        }.get(pending.resolution or Resolution.CANCELLED, "")
        title_key = {
            Resolution.ALLOWED: "approval_title_allowed",
            Resolution.REJECTED: "approval_title_rejected",
            Resolution.TIMEOUT: "approval_title_timeout",
            Resolution.ELSEWHERE: "approval_title_elsewhere",
        }.get(pending.resolution or Resolution.CANCELLED, "approval_title_cancelled")
        card, _ = approval_cards(
            t=self.t,
            request_md=pending.detail,
            redact=self.s.redact,
            buttons=[],
            status_line=f"**{line}**",
            title_key=title_key,
            max_bytes=self.adapter.capabilities.max_card_bytes,
        )
        return card

    def _who(self, actor: str) -> str:
        if not actor:
            return ""
        return "owner" if actor == self.s.auth.owner_id(self.key.platform) else actor

    # -- /btw ----------------------------------------------------------------------------------

    async def btw(self, question: str, message_id: str) -> None:
        self.anchor = message_id
        if question.strip().lower() == "end":
            self._btw_history, self._btw_until = [], 0.0
            for stream in list(self._btw.values()):
                if self.agent is not None and stream.status == "running":
                    with contextlib.suppress(Exception):
                        await self.agent.btw_cancel(self.session_id, stream.btw_id)
            await self.notify(self.t("btw_ended"))
            return
        if not question.strip():
            await self.notify(self.t("btw_usage"))
            return
        async with self._lock:
            if not self.busy and not await self.ensure_session():
                return
        agent = self.agent
        if agent is None or not agent.info.btw:
            await self.notify(self.t("btw_unsupported"))
            return
        now = time.monotonic()
        if now > self._btw_until:
            self._btw_history = []
        btw_id = uuid.uuid4().hex
        live = await self.adapter.send_live_card(
            self.chat,
            Card(title=self.t("btw_title"), color="purple", blocks=("...",)),
            reply_to=self._reply_to(),
        )
        stream = _BtwStream(btw_id=btw_id, card_id=live.ref)
        interval = live.interval or self.s.config.update_interval
        throttle = stream.throttle = Throttle(interval, lambda: self._update_btw(stream))
        self._btw[btw_id] = stream
        try:
            result = await agent.btw(
                self.session_id, btw_id, [text_block(question)], self._btw_history
            )
            if result.get("error"):
                stream.status, stream.error = "error", str(result.get("error"))
            elif stream.status == "running":
                stream.status = "done"
        except Exception as exc:
            stream.status, stream.error = "error", str(exc)
        finally:
            await throttle.close()
            stream.throttle = None
            self._btw.pop(btw_id, None)
            await self._final_update(lambda: self._update_btw(stream, final=True), "a /btw card")
        answer = "".join(stream.parts)
        if stream.status == "done" and answer:
            self._btw_history = _trim_history(
                [
                    *self._btw_history,
                    {"role": "user", "text": question},
                    {"role": "assistant", "text": answer},
                ]
            )
            self._btw_until = time.monotonic() + BTW_WINDOW_SECONDS

    async def _update_btw(self, stream: _BtwStream, *, final: bool = False) -> None:
        body = sanitize("".join(stream.parts), self.s.redact) or "..."
        blocks = [body]
        if stream.status == "error":
            blocks.append(self.t("btw_failed", error=sanitize(stream.error, self.s.redact)))
        color = {"running": "purple", "done": "purple", "error": "red"}[stream.status]
        await self.adapter.update_card(
            stream.card_id,
            Card(title=self.t("btw_title"), color=color, blocks=tuple(blocks)),
            final=final,
        )

    async def on_btw_update(self, params: dict[str, Any]) -> None:
        stream = self._btw.get(params.get("btwId", ""))
        if stream is None:
            return
        kind = params.get("kind")
        if kind == "text_delta" and isinstance(params.get("delta"), str):
            stream.parts.append(params["delta"])
        elif kind == "done":
            stream.status = "done"
        elif kind == "error":
            stream.status, stream.error = "error", str(params.get("error") or "")
        if stream.throttle is not None:
            stream.throttle.poke()

    # -- settings ------------------------------------------------------------------------------

    async def set_mode(self, mode: str) -> None:
        mode = mode.strip().lower()
        more = self._modes_beside_ask()
        if not mode:
            await self.notify(
                self.t("mode_current", mode=self.mode or self.desired_mode, more=more)
            )
            return
        if mode in ALWAYS_APPROVE_NAMES:
            await self._set_always_approve()
            return
        if mode == "auto" and not self.s.config.allow_auto:
            await self.notify(self.t("mode_refused_auto"), color="orange")
            return
        if mode not in ("ask", "auto"):
            await self.notify(self.t("mode_unknown", mode=mode, more=more), color="orange")
            return
        live = self.session_id and self.agent is not None and self.agent.alive
        if live and self.mode != mode:
            assert self.agent is not None
            try:
                await self.agent.set_mode(self.session_id, mode)
            except Exception:
                # The wanted mode stays as it was, so the next message is not refused for a
                # mode the session never reached (review of PR 158, N9).
                logger.warning("setting the mode of %s failed", self.session_id, exc_info=True)
                await self.notify(
                    self.t("mode_change_failed", target=mode, mode=self.mode or self.desired_mode),
                    color="orange",
                )
                return
            self.mode = mode
        self.desired_mode = mode
        await self.notify(self.t("mode_set", mode=mode))

    async def _set_always_approve(self) -> None:
        """``/mode always-approve``: from now on no tool call of this chat's session asks.

        The agent takes the mode only as a flag of the request that opens a session (X7), so a
        session that is open is opened again with the flag. That puts a new harness in the place
        of the old one, so it waits for an idle session. The way back is ``/mode ask``.

        Only the owner sends it (``Gateway._command``). In a group with other users the mode has
        three more rules, so that nothing they write runs with no question: the chat takes the
        owner's messages only while the mode is on (``owner_only``); the session is a new one,
        because an older session may hold what they wrote; and ``resume`` is refused.
        """
        if not self.s.config.allow_always_approve:
            await self.notify(self.t("mode_refused_always"), color="orange")
            return
        async with self._lock:
            # A message that waits for the next turn (``queued``) may be from someone whom the mode
            # does not hear: it must not start in the mode.
            if self.busy or self.queued:
                await self.notify(self.t("busy_later"), color="orange")
                return
            agent = self.agent
            live = bool(
                self.session_id
                and agent is not None
                and agent.alive
                and self.session_id in agent.sessions
            )
            shared = self.has_other_users
            renewed = (
                live
                and self.mode != ALWAYS_APPROVE
                and not self._blank
                and self._may_hold_what_others_wrote(self.session_id)
            )
            if live and self.mode != ALWAYS_APPROVE and not await self._reopen_always_approve():
                return
            self.desired_mode = ALWAYS_APPROVE
            self._audit_always_approve("command")
            await self.notify(
                self.t("mode_set_always_shared" if shared else "mode_set_always"), color="orange"
            )
            if renewed:
                await self.notify(self.t("mode_new_session_shared"), color="orange")

    async def _reopen_always_approve(self) -> bool:
        """Open the live session of this chat again, in ``always-approve``. ``False``: it did not
        go there (the user has been told); the chat keeps the mode it wanted before."""
        agent = self.agent
        assert agent is not None
        if self._blank or self._may_hold_what_others_wrote(self.session_id):
            # Nothing was written to the session, so it has no file, and the agent would take this
            # request as "open already, nothing to do" and drop the flag. There is nothing in it
            # to keep but the model and the thinking level (the agent holds a choice in memory
            # until the first message): the chat gets a new session (a new binding, a new id),
            # opened with the flag, and the choice goes to it. A group with other users gets a
            # new session also when the one that is open may hold what they wrote.
            chosen = self._chosen_options()
            previous, self.desired_mode = self.desired_mode, ALWAYS_APPROVE
            if await self.ensure_session(fresh=True, announce=False) and (
                self.mode == ALWAYS_APPROVE
            ):
                await self._choose_options(chosen)
                return True
            # Told by ``ensure_session``: the agent failed, or it did not take the flag (it
            # then put the chat back to ``ask``).
            if self.desired_mode == ALWAYS_APPROVE:
                self.desired_mode = previous
            return False
        try:
            start = await agent.resume_session(self.session_id, always_approve=True)
        except Exception as exc:
            # The wanted mode stays as it was (as for ``ask`` and ``auto`` above).
            logger.warning("opening %s again failed", self.session_id, exc_info=True)
            if getattr(exc, "reason", None) == "remote_client_forbidden":
                await self.notify(self.t("mode_refused_daemon"), color="orange")
                return False
            await self.notify(
                self.t(
                    "mode_change_failed",
                    target=ALWAYS_APPROVE,
                    mode=self.mode or self.desired_mode,
                ),
                color="orange",
            )
            return False
        self.mode = start.mode
        self.config_options = start.config_options
        if self.mode == ALWAYS_APPROVE:
            return True
        # The agent did not take the flag. The session is in the mode that it has now, and the
        # chat keeps the mode that it wanted before.
        await self.notify(
            self.t("mode_always_failed", mode=self.mode or self.t("mode_unknown_value")),
            color="orange",
        )
        await self._enforce_mode()
        return False

    def _option(self, category: str) -> Any | None:
        return next(
            (o for o in self.config_options if getattr(o, "category", None) == category), None
        )

    def _chosen_options(self) -> dict[str, str]:
        """The model and the thinking level of the session now, by category of option."""
        chosen: dict[str, str] = {}
        for category in CARRIED_OPTIONS:
            value = getattr(self._option(category), "current_value", "")
            if value:
                chosen[category] = str(value)
        return chosen

    async def _choose_options(self, chosen: dict[str, str]) -> None:
        """Give the session the model and the thinking level in ``chosen``, where it has other
        ones (a new session takes the place of one in which the owner chose them)."""
        assert self.agent is not None
        for category, value in chosen.items():
            option = self._option(category)
            if option is None or getattr(option, "current_value", "") == value:
                continue
            if value not in _option_values(option):
                continue
            try:
                updated = await self.agent.set_config_option(self.session_id, option.id, value)
            except Exception as exc:
                logger.warning("setting %s of %s failed", category, self.session_id, exc_info=True)
                await self.notify(self._failure_text(exc), color="red")
                continue
            if updated:
                self.config_options = updated

    async def option(self, category: str, label_key: str, value: str) -> None:
        label = self.t(label_key)
        async with self._lock:
            if not self.busy and not await self.ensure_session():
                return
        option = self._option(category)
        if option is None:
            await self.notify(self.t("option_missing", label=label))
            return
        values = _option_values(option)
        if not value.strip():
            await self.notify(
                self.t(
                    "option_list",
                    label=label,
                    current=getattr(option, "current_value", ""),
                    values=", ".join(values),
                )
            )
            return
        if value not in values:
            await self.notify(
                self.t("option_unknown", label=label, value=value, values=", ".join(values)),
                color="orange",
            )
            return
        assert self.agent is not None
        try:
            updated = await self.agent.set_config_option(self.session_id, option.id, value)
        except Exception as exc:
            await self.notify(self._failure_text(exc), color="red")
            return
        if updated:
            self.config_options = updated
        await self.notify(self.t("option_set", label=label, value=value))

    async def status(self) -> None:
        await self.notify(
            self.t(
                "status_line",
                project=self.project.name,
                session=self.session_id or self.t("session_none"),
                mode=self.mode or self.desired_mode,
                state=self.t("state_busy" if self.busy else "state_idle"),
            )
        )

    async def new_session(self) -> None:
        async with self._lock:
            if self.busy:
                await self.notify(self.t("busy_later"), color="orange")
                return
            if await self.ensure_session(fresh=True):
                await self.notify(self.t("new_session", project=self.project.name))

    async def list_sessions(self) -> list[Any]:
        agent = await self.s.pool.get(self.project)
        return await agent.list_sessions()

    async def resume(self, session_id: str, title: str) -> None:
        async with self._lock:
            if self.busy:
                await self.notify(self.t("busy_later"), color="orange")
                return
            if self.owner_only:
                # The session may hold what the others wrote, and it would run in the mode.
                await self.notify(self.t("resume_refused_always"), color="orange")
                return
            if any(key != self.key for key in self.s.store.keys_of_session(session_id)):
                # One session, one chat: two chats would write it in turn, and each would show
                # only its own turns (review of PR 158, item 11). Checked before the binding.
                await self.notify(self.t("resume_in_other_chat"), color="orange")
                return
            binding = self._binding()
            now = self.s.clock()
            self.s.store.put_binding(
                Binding(
                    self.key,
                    self.project.name,
                    session_id,
                    binding.created_at if binding else now,
                    now,
                )
            )
            if self.session_id:
                self.s.router.forget(self.session_id)
            self.session_id = ""
            if await self.ensure_session() and self.session_id == session_id:
                await self.notify(self.t("resume_done", title=title or session_id))

    # -- what other clients of the daemon do (``DaemonBackend``) ------------------------------

    async def start_external_turn(self) -> None:
        """Another client (desktop, ``zypi``) started a turn in this chat's session: the chat
        shows it in a turn card of its own, with a line that says where it came from. The text
        of that client's message is not posted (design §13.4)."""
        # Not under ``self._lock``: the daemon's events of this session wait for this call, and a
        # holder of the lock may wait for them (``ensure_session``). ``_start_turn`` looks at
        # ``busy`` again after its awaits.
        if self.busy or self.s.closing:
            return
        self.busy = True
        self.external = True
        self.stop_requested = False
        self._move_failed = False
        self.view = TurnView()
        self.view.elsewhere = True
        try:
            card, _ = self._turn_card()
            live = await self.adapter.send_live_card(self.chat, card, reply_to=self._reply_to())
        except Exception:
            logger.warning("showing a turn of another client failed", exc_info=True)
            self.busy = False
            self.external = False
            self.view = None
            return
        self.card_id = live.ref
        self.s.store.open_card(self.key.platform, self.card_id, "turn", self.s.clock())
        interval = live.interval or self.s.config.update_interval
        self.throttle = Throttle(interval, self._update_turn_card)
        self.throttle.poke()

    async def finish_external_turn(self, stop_reason: str | None, *, lost: bool = False) -> None:
        """The turn of another client ended (``lost``: the daemon lost it)."""
        if not (self.busy and self.external) or self.view is None:
            return
        if lost:
            self.view.fail(self.t("daemon_turn_lost"), plain=True)
        else:
            self.view.finish(stop_reason)
        await self._finish_turn()

    def replace_turn_text(self, text: str) -> None:
        """The answer so far, whole: events were missed, and the daemon's snapshot has it."""
        if self.busy and self.view is not None:
            self.view.replace_text(text)
            if self.throttle is not None:
                self.throttle.poke()

    def approval_resolved_elsewhere(self, request_id: str, decision: str | None) -> None:
        """Another client of the daemon answered the request first (design §13.5)."""
        pending = self.s.broker.resolve_elsewhere(request_id, decision)
        if pending is None:
            return
        self.s.audit.write(
            "approval",
            platform=self.key.platform,
            session=self.session_id,
            tool=preview(self.s.redact(pending.title), 120),
            outcome=f"elsewhere:{pending.elsewhere or 'unknown'}",
            actor="another-client",
        )

    async def trust_waiting(self, approval: Mapping[str, Any], waiting: bool) -> None:
        """The project-trust question of a daemon session. The chat does not answer it, and the
        daemon would refuse its answer: a local client answers (the user, 2026-12-10)."""
        request_id = str(approval.get("request_id") or "")
        if self.view is not None and self.busy:
            if waiting:
                self.view.waiting()
            else:
                self.view.resumed()
            if self.throttle is not None:
                self.throttle.poke()
        if waiting and request_id not in self._trust_note_sent:
            self._trust_note_sent.add(request_id)
            self.s.audit.write(
                "trust_waiting_local",
                platform=self.key.platform,
                session=self.session_id,
                project=str(self.project.path),
            )
            await self.notify(self.t("trust_waiting_local"), color="orange")

    def agent_exited(self) -> None:
        """The agent process is gone: open approvals end; the turn's prompt call fails by itself."""
        self.s.broker.cancel_session(self.key)
        for stream in self._btw.values():
            stream.status, stream.error = "error", self.t("agent_exited")
            if stream.throttle is not None:
                stream.throttle.poke()


def preview_text(blocks: list[Any]) -> str:
    """The text of a message's content blocks, for a short preview."""
    return preview(" ".join(getattr(b, "text", "") or "" for b in blocks).strip(), 60)


def _option_values(option: Any) -> list[str]:
    values: list[str] = []
    for item in getattr(option, "options", None) or []:
        if hasattr(item, "value"):
            values.append(item.value)
        for inner in getattr(item, "options", None) or []:
            if hasattr(inner, "value"):
                values.append(inner.value)
    return values


def _trim_history(history: list[dict[str, str]]) -> list[dict[str, str]]:
    history = history[-BTW_MAX_TURNS:]
    while history and sum(utf8_len(h["text"]) for h in history) > BTW_MAX_BYTES:
        history = history[2:] if len(history) > 1 else []
    return history


def is_recent(updated_at: Any, now: float) -> bool:
    """Whether a session changed in the last ten minutes (``updated_at`` is ISO 8601)."""
    if not isinstance(updated_at, str) or not updated_at:
        return False
    try:
        moment = datetime.fromisoformat(updated_at.replace("Z", "+00:00"))
    except ValueError:
        return False
    return now - moment.timestamp() < RECENT_SECONDS
