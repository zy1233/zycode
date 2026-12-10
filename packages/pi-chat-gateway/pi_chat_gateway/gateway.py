"""The gateway: chat events in, runners and agents behind, cards out.

Every incoming event goes through the same gate, in this order: seen before (dropped); a
pairing code in a direct chat; the tenant; may this person talk here (``Authorizer``); in a
group, is the bot mentioned. Whatever fails the gate is dropped without an answer, so a
stranger learns nothing. Taps on buttons go through the same tenant and person checks.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import logging
import os
import time
import uuid
from collections.abc import Iterable, Mapping
from dataclasses import replace
from pathlib import Path
from typing import Any

from acp.helpers import image_block, text_block

from pi_agent_cli.config import read_local_env

from .acp_client import GatewayClient, SessionRouter
from .agent_env import agent_environment, login_shell_environment
from .approvals import ApprovalBroker, Pending, TapResult
from .audit import AuditLog
from .backend import AgentPool, AgentProcess, resolve_agent_command
from .commands import BUTTON_COMMANDS, Command, parse_command
from .config import GatewayConfig, ProjectConfig, all_secret_values
from .daemon_backend import DaemonBackend
from .identity import Authorizer, Pairing, PairResult, Sender
from .platforms.base import (
    ActionReply,
    Chat,
    ImageTooLarge,
    InboundAction,
    InboundMessage,
    PlatformAdapter,
)
from .projects import FolderError, is_direct_child, make_folder, valid_name
from .render.cards import Button, Card, help_card, notice_card
from .render.text import Redactor, preview, sanitize
from .runner import Services, SessionRunner, TurnSlots, is_recent
from .store import Binding, BindingKey, Store
from .texts import Texts

logger = logging.getLogger(__name__)

HOUSEKEEPING_SECONDS = 60.0
IGNORED_EVERY = 3600.0  # one ``ignored`` audit line per sender and chat in this time
RESUME_LIST_LIMIT = 10


class Gateway:
    def __init__(
        self,
        config: GatewayConfig,
        credentials: Mapping[str, Mapping[str, str]],
        adapters: Iterable[PlatformAdapter],
        *,
        store: Store | None = None,
        base_env: Mapping[str, str] | None = None,
        agent_command: tuple[str, ...] | None = None,
        daemon_command: tuple[str, ...] | None = None,
    ) -> None:
        self.config = config
        self.t = Texts(config.language)
        secrets = all_secret_values(credentials)
        local_values = [v for v in read_local_env(config.home).values() if v]
        self.redact = Redactor([*secrets, *local_values])
        self.store = store or Store(config.home)
        self.audit = AuditLog(config.home)
        self.auth = Authorizer(config, self.store)
        self.pairing = Pairing(self.store)
        self.router = SessionRouter()
        self.client = GatewayClient(self.router)
        if base_env is None:
            base_env = (
                login_shell_environment() if config.env_mode == "login-shell" else None
            ) or dict(os.environ)
        env = agent_environment(
            base=base_env, secrets=secrets, extra=config.agent_env, home=config.home
        )
        self.pool: AgentPool | DaemonBackend
        if config.backend == "daemon":
            # The sessions of the local zycode-daemon; the gateway is a remote client (§13).
            self.pool = DaemonBackend(config, router=self.router, env=env, command=daemon_command)
        else:
            self.pool = AgentPool(
                config,
                client=self.client,
                command=agent_command or resolve_agent_command(config),
                env=env,
                on_exit=self._agent_exited,
            )
        self.broker = ApprovalBroker(
            timeout=config.approval_timeout, on_closed=self._approval_closed
        )
        self.adapters: dict[str, PlatformAdapter] = {a.id: a for a in adapters}
        self.services = Services(
            config=config,
            t=self.t,
            redact=self.redact,
            store=self.store,
            audit=self.audit,
            auth=self.auth,
            pool=self.pool,
            router=self.router,
            broker=self.broker,
            adapters=self.adapters,
            slots=TurnSlots(config.max_active_turns),
        )
        self.runners: dict[BindingKey, SessionRunner] = {}
        self._dm_projects: dict[tuple[str, str], str] = {}
        self._background: set[asyncio.Task[Any]] = set()
        self._stopped = asyncio.Event()
        self._ignored: dict[tuple[str, str, str], float] = {}

    # -- life cycle ----------------------------------------------------------------------------

    async def start(self) -> None:
        for platform in self.config.platforms:
            if platform.id not in self.adapters:
                raise ValueError(f"no adapter for platform {platform.id!r}")
        # Read before any event comes in, so that no card of this process is on the list.
        left_open = {pid: self.store.open_cards(pid) for pid in self.adapters}
        for adapter in self.adapters.values():
            await adapter.start(self)
        self._spawn(self.close_left_open_cards(left_open))
        self._spawn(self._housekeeping())

    async def run_forever(self) -> None:
        await self.start()
        try:
            await self._stopped.wait()
        finally:
            await self.close()

    def stop(self) -> None:
        self._stopped.set()

    async def close(self) -> None:
        self.services.closing = True
        for adapter in self.adapters.values():
            with contextlib.suppress(Exception):
                await adapter.stop()
        for task in list(self._background):
            task.cancel()
        await self.pool.close_all()
        self.store.close()

    def _spawn(self, coroutine: Any) -> None:
        task = asyncio.get_running_loop().create_task(coroutine)
        self._background.add(task)
        task.add_done_callback(self._background.discard)

    async def _housekeeping(self) -> None:
        while True:
            await asyncio.sleep(HOUSEKEEPING_SECONDS)
            try:
                await self.pool.reap_idle(self._project_busy)
                self.store.prune(time.time())
            except Exception:
                logger.warning("housekeeping failed", exc_info=True)

    def _project_busy(self, project: str) -> bool:
        return any(r.busy for r in self.runners.values() if r.project.name == project)

    def _agent_exited(self, agent: AgentProcess) -> None:
        for runner in self.runners.values():
            if runner.agent is agent:
                runner.agent_exited()

    # -- messages ------------------------------------------------------------------------------

    async def on_message(self, message: InboundMessage) -> None:
        try:
            await self._on_message(message)
        except Exception:
            logger.exception("handling a message failed")

    async def _on_message(self, message: InboundMessage) -> None:
        adapter = self.adapters.get(message.platform)
        if adapter is None:
            return
        command = parse_command(message.text)
        sender = Sender(message.platform, message.tenant, message.sender_id)
        pairing = command is not None and command.name == "pair"
        if not pairing and not self.auth.may_talk(
            sender, message.chat.chat_id, is_dm=message.chat.is_dm
        ):
            # Before the dedupe: what strangers send fills no table (review of PR 158, item 16).
            self._audit_ignored(message)
            return
        if not self.store.first_time(
            f"{message.platform}:{message.event_id or message.message_id}", time.time()
        ):
            return
        if pairing:
            assert command is not None
            await self._pair(adapter, message, command.arg)
            return
        if not message.chat.is_dm and not message.mentions_bot:
            return
        if message.chat.is_dm and self.auth.is_owner(sender):
            owner = self.store.owner(message.platform)
            if owner is not None and owner.dm_chat_id != message.chat.chat_id:
                self.store.update_owner_dm(message.platform, message.chat.chat_id)

        runner, message = await self._runner_for(adapter, message, command)
        if runner is None:
            return
        if command is not None:
            await self._command(runner, sender, command.name, command.arg, message)
            return
        if runner.owner_only and not self.auth.is_owner(sender):
            # The session runs in ``always-approve``, and what this person writes would run with
            # no question (design 6.2, item 3). Only the owner gives it tasks until ``/mode ask``.
            await runner.turn_away(sender)
            return
        if message.has_files:
            await runner.notify(self.t("file_unsupported"), color="orange")
        blocks = await self._blocks(runner, adapter, message)
        if blocks:
            await runner.submit(blocks, message.message_id, message.text, sender=sender)

    def _audit_ignored(self, message: InboundMessage) -> None:
        """One ``ignored`` line per sender and chat an hour, not one per message: a stranger in
        a busy group would fill the log (review of PR 158, item 16)."""
        key = (message.platform, message.sender_id, message.chat.chat_id)
        now = time.monotonic()
        if now - self._ignored.get(key, -IGNORED_EVERY) < IGNORED_EVERY:
            return
        if len(self._ignored) > 4096:
            self._ignored = {k: v for k, v in self._ignored.items() if now - v < IGNORED_EVERY}
        self._ignored[key] = now
        self.audit.write(
            "ignored",
            platform=message.platform,
            user=message.sender_id,
            chat=message.chat.chat_id,
            reason="not allowed",
        )

    async def _pair(self, adapter: PlatformAdapter, message: InboundMessage, code: str) -> None:
        chat = message.chat
        sender = Sender(message.platform, message.tenant, message.sender_id)
        owner = self.store.owner(message.platform)
        if not chat.is_dm or (owner is not None and not self.auth.is_owner(sender)):
            # No answer outside a direct chat, and none to anyone once there is an owner: an
            # answer would tell a stranger that the bot is a zycode gateway, and whether it has
            # an owner (review of PR 158, item 18). The owner hears "taken".
            self.audit.write(
                "pair",
                platform=message.platform,
                user=message.sender_id,
                result="ignored_not_dm" if not chat.is_dm else "ignored_has_owner",
            )
            return
        result = self.pairing.attempt(
            platform=message.platform,
            user_id=message.sender_id,
            tenant=message.tenant,
            dm_chat_id=chat.chat_id,
            code=code,
        )
        self.audit.write(
            "pair", platform=message.platform, user=message.sender_id, result=result.value
        )
        key = {
            PairResult.OK: "pair_ok",
            PairResult.BAD: "pair_bad",
            PairResult.LOCKED: "pair_locked",
            PairResult.TAKEN: "pair_taken",
        }[result]
        color = "green" if result is PairResult.OK else "orange"
        await adapter.send_card(chat, notice_card(self.t, self.t(key), color=color))

    def _key_for(self, message: InboundMessage) -> BindingKey:
        chat = message.chat
        if chat.is_dm:
            return BindingKey(chat.platform, chat.chat_id, "")
        adapter = self.adapters.get(chat.platform)
        if adapter is not None and not adapter.capabilities.threads:
            # A platform without threads (WeCom): the group has one current session, like a
            # direct chat; a mention does not start a new one.
            return BindingKey(chat.platform, chat.chat_id, "")
        return BindingKey(chat.platform, chat.chat_id, chat.thread_id or message.message_id)

    # -- projects ------------------------------------------------------------------------------

    def projects(self) -> tuple[ProjectConfig, ...]:
        """The projects of chat.toml, then the ones that the chat made (``/project new``)."""
        return (*self.config.projects, *self._chat_projects())

    def project(self, name: str) -> ProjectConfig | None:
        """A project by its name: chat.toml first (the exact name), then the chat's own."""
        found = self.config.project(name)
        if found is not None or not name:
            return found
        wanted = name.lower()
        return next((p for p in self._chat_projects() if p.name.lower() == wanted), None)

    def _chat_projects(self) -> list[ProjectConfig]:
        """The projects that the chat made and that are still there.

        Each call looks at the folder again. A folder that is gone, or that a link now replaces,
        is not a project; a name that chat.toml has takes the place of the chat's own.
        """
        root = self.config.projects_root
        if root is None:
            return []
        taken = {p.name.lower() for p in self.config.projects}
        return [
            ProjectConfig(name, Path(path))
            for name, path in self.store.chat_projects()
            if name.lower() not in taken and is_direct_child(root, Path(path))
        ]

    def _names(self) -> str:
        return ", ".join(p.name for p in self.projects())

    def _remembered_project(self, chat: Chat, key: BindingKey) -> ProjectConfig | None:
        """The project of a direct chat when it says none: its last choice, the one in its
        binding, or the only one there is."""
        chosen = self.project(self._dm_projects.get((chat.platform, chat.chat_id), ""))
        if chosen is not None:
            return chosen
        binding = self.store.binding(key)
        bound = self.project(binding.project) if binding is not None else None
        if bound is not None:
            return bound
        projects = self.projects()
        return projects[0] if len(projects) == 1 else None

    async def _project_for(
        self, adapter: PlatformAdapter, message: InboundMessage, key: BindingKey, command: Any
    ) -> tuple[ProjectConfig | None, InboundMessage]:
        chat = message.chat
        if not chat.is_dm:
            channel = self.config.channel(chat.platform, chat.chat_id)
            return (self.config.project(channel.project) if channel else None), message
        text = message.text.strip()
        if text.startswith("#"):
            name, _, rest = text[1:].partition(" ")
            project = self.project(name)
            if project is not None:
                runner = self.runners.get(key)
                if runner is not None and runner.busy and runner.project.name != project.name:
                    # As ``/project``: a turn of the other project runs (review of PR 158, 13).
                    await runner.notify(self.t("busy_later"), color="orange")
                    return None, message
                self._dm_projects[(chat.platform, chat.chat_id)] = project.name
                return project, _with_text(message, rest.strip())
        remembered = self._remembered_project(chat, key)
        if remembered is not None:
            return remembered, message
        if command is not None and command.name == "help":
            return None, message
        await adapter.send_card(
            chat, notice_card(self.t, self.t("choose_project", names=self._names()))
        )
        return None, message

    async def _runner_for(
        self, adapter: PlatformAdapter, message: InboundMessage, command: Any
    ) -> tuple[SessionRunner | None, InboundMessage]:
        """The runner of the chat or thread, and the message without a leading ``#project``."""
        key = self._key_for(message)
        if command is not None and command.name in ("project", "projects"):
            await self._project_command(adapter, message, key, command)
            return None, message
        project, message = await self._project_for(adapter, message, key, command)
        if project is None:
            if command is not None and command.name == "help":
                await adapter.send_card(message.chat, self._help_card(message.chat, key, ()))
            return None, message
        runner = self.runners.get(key)
        if runner is None or runner.project.name != project.name:
            chat = Chat(
                message.chat.platform,
                message.chat.chat_id,
                message.chat.is_dm,
                "" if message.chat.is_dm else key.thread_key,
            )
            runner = SessionRunner(self.services, key, chat, project)
            self.runners[key] = runner
        return runner, message

    async def _tell(
        self, adapter: PlatformAdapter, chat: Chat, key: str, *, color: str = "grey", **values: Any
    ) -> None:
        """A notice that the gateway itself writes (no runner is needed for it)."""
        text = self.t(key, **values)
        await adapter.send_card(chat, notice_card(self.t, text, redact=self.redact, color=color))

    async def _project_command(
        self, adapter: PlatformAdapter, message: InboundMessage, key: BindingKey, command: Command
    ) -> None:
        """``/project`` and ``/projects``: list the projects, pick one, make one or forget one."""
        chat = message.chat
        if not chat.is_dm:
            await self._tell_fixed_project(adapter, chat)
            return
        arg = command.arg.strip()
        if command.name == "projects" or not arg:
            await self._list_projects(adapter, chat, key)
            return
        verb, _, rest = arg.partition(" ")
        verb, rest = verb.lower(), rest.strip()
        # A project that chat.toml names "new" is still picked by its name.
        if self.project(arg) is None and verb in ("new", "remove", "rm", "delete"):
            if not rest:
                await self._tell(adapter, chat, "project_usage")
            elif verb == "new":
                await self._new_project(adapter, message, key, rest)
            else:
                await self._remove_project(adapter, message, rest)
            return
        await self._choose_project(adapter, message, key, arg)

    async def _tell_fixed_project(self, adapter: PlatformAdapter, chat: Chat) -> None:
        channel = self.config.channel(chat.platform, chat.chat_id)
        await self._tell(adapter, chat, "project_fixed", name=channel.project if channel else "")

    async def _list_projects(self, adapter: PlatformAdapter, chat: Chat, key: BindingKey) -> None:
        current = self._remembered_project(chat, key)
        made = self._chat_projects()
        lines = []
        for project in (*self.config.projects, *made):
            marks = []
            if current is not None and project.name == current.name:
                marks.append(self.t("project_mark_current"))
            if project in made:
                marks.append(self.t("project_mark_chat"))
            lines.append(f"- {project.name} {' '.join(marks)}".rstrip())
        text = self.t("projects_list", lines="\n".join(lines)) + "\n\n" + self.t("project_usage")
        await adapter.send_card(chat, notice_card(self.t, text, redact=self.redact))

    async def _choose_project(
        self, adapter: PlatformAdapter, message: InboundMessage, key: BindingKey, name: str
    ) -> None:
        chat = message.chat
        if not chat.is_dm:
            await self._tell_fixed_project(adapter, chat)
            return
        project = self.project(name.strip())
        if project is None:
            await adapter.send_card(
                chat,
                notice_card(self.t, self.t("unknown_project", name=name, names=self._names())),
            )
            return
        runner = self.runners.get(key)
        if runner is not None and runner.busy:
            await runner.notify(self.t("busy_later"), color="orange")
            return
        self._dm_projects[(chat.platform, chat.chat_id)] = project.name
        if runner is not None and runner.project.name != project.name:
            del self.runners[key]
        binding = self.store.binding(key)
        if binding is not None and binding.project != project.name:
            self.store.put_binding(Binding(key, project.name, "", binding.created_at, time.time()))
        await adapter.send_card(chat, notice_card(self.t, self.t("project_set", name=project.name)))

    async def _new_project(
        self, adapter: PlatformAdapter, message: InboundMessage, key: BindingKey, name: str
    ) -> None:
        """``/project new <name>``: a folder of that name under ``projects_root``, as a project.

        The chat gives a name and never a path (design §4.4). Only the owner may do this; in a
        direct chat that is everyone who gets this far, and the check is made again here.
        """
        chat = message.chat
        sender = Sender(message.platform, message.tenant, message.sender_id)
        if not self.auth.is_owner(sender):
            self.audit.write(
                "refused", platform=sender.platform, user=sender.user_id, command="project new"
            )
            return
        root = self.config.projects_root
        if root is None:
            await self._tell(adapter, chat, "project_new_off", color="orange")
            return
        if not valid_name(name):
            await self._tell(adapter, chat, "project_name_bad", color="orange")
            return
        if any(p.name.lower() == name.lower() for p in self.projects()):
            await self._tell(adapter, chat, "project_exists", color="orange", name=name)
            return
        for old, _ in self.store.chat_projects():
            if old.lower() == name.lower():
                # A registration whose folder is gone (or is not a project any more): the new
                # project takes its name.
                self.store.remove_chat_project(old)
        try:
            made = await asyncio.to_thread(make_folder, root, name)
        except FolderError as exc:
            await self._tell(adapter, chat, exc.key, color="orange", name=name, error=exc.detail)
            return
        if not self.store.add_chat_project(name, str(made.path), time.time()):
            await self._tell(adapter, chat, "project_exists", color="orange", name=name)
            return
        self.audit.write(
            "project_created",
            platform=sender.platform,
            user=sender.user_id,
            project=name,
            created=made.created,
        )
        await self._tell(
            adapter,
            chat,
            "project_created" if made.created else "project_adopted",
            color="green",
            name=name,
        )
        await self._choose_project(adapter, message, key, name)

    async def _remove_project(
        self, adapter: PlatformAdapter, message: InboundMessage, name: str
    ) -> None:
        """``/project remove <name>``: forget a project that the chat made.

        Only the registration goes. The folder and its files stay: the chat can make a
        project, never delete data. A project of chat.toml is not the chat's to remove.
        """
        chat = message.chat
        sender = Sender(message.platform, message.tenant, message.sender_id)
        if not self.auth.is_owner(sender):
            self.audit.write(
                "refused", platform=sender.platform, user=sender.user_id, command="project remove"
            )
            return
        wanted = name.lower()
        if any(p.name.lower() == wanted for p in self.config.projects):
            await self._tell(adapter, chat, "project_remove_config", color="orange", name=name)
            return
        stored = next((n for n, _ in self.store.chat_projects() if n.lower() == wanted), None)
        if stored is None:
            await self._tell(adapter, chat, "project_remove_unknown", color="orange", name=name)
            return
        if self._project_busy(stored):
            await self._tell(adapter, chat, "project_in_use", color="orange", name=stored)
            return
        self.store.remove_chat_project(stored)
        for runner_key in [k for k, r in self.runners.items() if r.project.name == stored]:
            runner = self.runners.pop(runner_key)
            if runner.session_id:
                self.router.forget(runner.session_id)
        for chat_key, chosen in list(self._dm_projects.items()):
            if chosen == stored:
                del self._dm_projects[chat_key]
        self.store.forget_project_bindings(stored)
        await self.pool.drop(stored)
        self.audit.write(
            "project_removed", platform=sender.platform, user=sender.user_id, project=stored
        )
        await self._tell(adapter, chat, "project_removed", color="green", name=stored)

    async def _command(
        self, runner: SessionRunner, sender: Sender, name: str, arg: str, message: InboundMessage
    ) -> None:
        owner = self.auth.is_owner(sender)
        runner.anchor = message.message_id
        if name == "help":
            await runner.send(self._help_card(runner.chat, runner.key, runner.commands))
        elif name == "status":
            await runner.status()
        elif name == "btw":
            await runner.btw(arg, message.message_id)
        elif name == "stop":
            await runner.stop()
        elif not owner:
            self.audit.write("refused", platform=sender.platform, user=sender.user_id, command=name)
        elif name == "new":
            await runner.new_session()
        elif name == "sessions" or (name == "resume" and not arg):
            await self._resume_list(runner)
        elif name == "resume":
            await self._resume_number(runner, arg)
        elif name == "mode":
            await runner.set_mode(arg)
        elif name == "model":
            await runner.option("model", "label_model", arg)
        elif name == "thinking":
            await runner.option("thought_level", "label_thinking", arg)

    async def _resume_list(self, runner: SessionRunner) -> None:
        try:
            sessions = await runner.list_sessions()
        except Exception as exc:
            await runner.notify(self.t("agent_failed", error=str(exc)), color="red")
            return
        if not runner.chat.is_dm:
            # A group sees only the sessions that it had: the titles of the owner's other
            # sessions (a direct chat, VS Code) are not for the group (review of PR 158, item 11).
            own = self.store.sessions_of_chat(runner.key.platform, runner.key.chat_id)
            sessions = [s for s in sessions if s.session_id in own]
        if not sessions:
            runner.listed = []
            await runner.notify(self.t("resume_none" if runner.chat.is_dm else "resume_none_group"))
            return
        now = time.time()
        lines, buttons, listed = [], [], []
        for index, info in enumerate(sessions[:RESUME_LIST_LIMIT], start=1):
            # The first words of a session from anywhere (VS Code, another chat): the rules of
            # posted text apply (review of PR 158, finding 12).
            raw = preview(getattr(info, "title", None) or info.session_id, 60)
            title = sanitize(raw, self.redact)
            tags = " ".join(
                tag
                for tag in (
                    self.t("resume_current") if info.session_id == runner.session_id else "",
                    self.t("resume_recent")
                    if is_recent(getattr(info, "updated_at", None), now)
                    else "",
                )
                if tag
            )
            lines.append(f"{index}. {title} {tags}".rstrip())
            listed.append((info.session_id, title))
            buttons.append(
                Button(
                    label=f"{self.t('resume_button')} {index}",
                    value={
                        "a": "resume",
                        "s": info.session_id,
                        "c": runner.key.chat_id,
                        "k": runner.key.thread_key,
                        "x": title,
                    },
                )
            )
        runner.listed = listed
        card = Card(
            title=f"{self.t('title')} · {self.t('resume_title')}",
            color="blue",
            blocks=("\n".join(lines),),
            buttons=tuple(buttons),
            note=self.t("resume_hint"),
        )
        await runner.send(card)

    async def _resume_number(self, runner: SessionRunner, arg: str) -> None:
        """``/resume <number>``: the session that had this number on the last ``/sessions``."""
        listed = runner.listed
        if not listed:
            await runner.notify(self.t("resume_no_list"), color="orange")
            return
        number = int(arg) if arg.isascii() and arg.isdigit() else 0
        if not 1 <= number <= len(listed):
            await runner.notify(
                self.t("resume_bad_number", number=arg, count=len(listed)), color="orange"
            )
            return
        session_id, title = listed[number - 1]
        await runner.resume(session_id, title)

    def _help_card(self, chat: Chat, key: BindingKey, agent_commands: Iterable[str]) -> Card:
        return help_card(
            self.t,
            chat_id=key.chat_id,
            thread_key=key.thread_key,
            is_dm=chat.is_dm,
            agent_commands=agent_commands,
            redact=self.redact,
        )

    async def _blocks(
        self, runner: SessionRunner, adapter: PlatformAdapter, message: InboundMessage
    ) -> list[Any]:
        blocks: list[Any] = []
        if message.text.strip():
            blocks.append(text_block(message.text))
        limit = self.config.max_image_bytes
        for image in message.images:
            try:
                data, mime = await adapter.download_image(image, max_bytes=limit)
            except ImageTooLarge:
                await runner.notify(
                    self.t("image_too_large", limit=limit // (1024 * 1024)), color="orange"
                )
                continue
            except Exception:
                logger.warning("downloading an image failed", exc_info=True)
                await runner.notify(self.t("image_failed"), color="orange")
                continue
            if len(data) > limit:
                await runner.notify(
                    self.t("image_too_large", limit=limit // (1024 * 1024)), color="orange"
                )
                continue
            blocks.append(image_block(base64.b64encode(data).decode("ascii"), mime))
        return blocks

    # -- taps ----------------------------------------------------------------------------------

    async def on_action(self, action: InboundAction) -> ActionReply:
        try:
            return await self._on_action(action)
        except Exception:
            logger.exception("handling a tap failed")
            return ActionReply(toast=self.t("approval_gone"), level="error")

    async def _on_action(self, action: InboundAction) -> ActionReply:
        if action.event_id and not self.store.first_time(
            f"{action.platform}:{action.event_id}", time.time()
        ):
            return ActionReply()
        sender = Sender(action.platform, action.tenant, action.actor_id)
        if not self.auth.tenant_ok(action.platform, action.tenant):
            return ActionReply(toast=self.t("approval_forbidden"), level="error")
        kind = action.value.get("a")
        if kind == "approve":
            return self._tap_approval(sender, action)
        if kind == "resume":
            return await self._tap_resume(sender, action)
        if kind == "cmd":
            return self._tap_command(sender, action)
        return ActionReply()

    def _tap_approval(self, sender: Sender, action: InboundAction) -> ActionReply:
        value = action.value
        result, pending = self.broker.tap(
            request_id=value.get("r", ""),
            nonce=value.get("n", ""),
            option_id=value.get("o", ""),
            actor=sender.user_id,
            may_approve=lambda p: self.auth.may_approve(sender, p.chat_id),
        )
        if result is TapResult.OK and pending is not None:
            runner = self._runner_of(pending)
            card = runner.closed_approval_card(pending) if runner else None
            return ActionReply(toast=self.t("approval_ok"), level="success", card=card)
        if result is TapResult.FORBIDDEN:
            self.audit.write(
                "approval_forbidden",
                platform=sender.platform,
                user=sender.user_id,
                request=value.get("r", ""),
            )
            return ActionReply(toast=self.t("approval_forbidden"), level="error")
        return ActionReply(toast=self.t("approval_gone"), level="warning")

    async def _tap_resume(self, sender: Sender, action: InboundAction) -> ActionReply:
        if not self.auth.is_owner(sender):
            return ActionReply(toast=self.t("approval_forbidden"), level="error")
        value = action.value
        key = BindingKey(sender.platform, value.get("c", ""), value.get("k", ""))
        runner = self.runners.get(key)
        if runner is None:
            return ActionReply(toast=self.t("approval_gone"), level="warning")
        # Only a session of the list that this chat was shown last: the button's value comes
        # back from the platform, and the tap must not name any other session (item 11).
        listed = dict(runner.listed)
        session_id = value.get("s", "")
        if session_id not in listed:
            return ActionReply(toast=self.t("approval_gone"), level="warning")
        self._spawn(runner.resume(session_id, listed[session_id]))
        return ActionReply(toast=self.t("approval_ok"), level="success")

    def _tap_command(self, sender: Sender, action: InboundAction) -> ActionReply:
        """A tap on a button of the help card runs that command, as if the person typed it.

        The command goes through ``on_message``, so it passes the same gate as typed text: the
        person must be allowed to talk in that chat, and an owner-only command still is.
        """
        value = action.value
        name, chat_id, thread = value.get("n"), value.get("c"), value.get("k")
        # The value comes back from the platform: take only what has the shape of ours.
        if name not in BUTTON_COMMANDS or not isinstance(chat_id, str) or not chat_id:
            return ActionReply()
        is_dm = value.get("d") == "1"
        if not self.auth.may_talk(sender, chat_id, is_dm=is_dm):
            return ActionReply(toast=self.t("approval_forbidden"), level="error")
        thread_id = thread if isinstance(thread, str) and not is_dm else ""
        event = action.event_id or uuid.uuid4().hex
        message = InboundMessage(
            platform=action.platform,
            tenant=action.tenant,
            chat=Chat(action.platform, chat_id, is_dm, thread_id),
            # The card is a message of the chat: a reply to it lands in the same thread.
            message_id=action.message_id or f"tap-{event}",
            sender_id=action.actor_id,
            text=f"/{name}",
            event_id=f"cmd:{event}",
            mentions_bot=True,  # a tap is addressed to the bot
        )
        self._spawn(self.on_message(message))
        return ActionReply(toast=self.t("tap_command_ok"), level="success")

    def _runner_of(self, pending: Pending) -> SessionRunner | None:
        key = pending.session_key
        return self.runners.get(key) if isinstance(key, BindingKey) else None

    def _approval_closed(self, pending: Pending) -> None:
        if not self.services.closing:
            # On shutdown the card stays open: the next start marks it interrupted.
            for platform_id, message_id in pending.card_targets:
                self.store.close_card(platform_id, message_id)
        runner = self._runner_of(pending)
        if runner is None:
            return
        card = runner.closed_approval_card(pending)
        for platform_id, message_id in pending.card_targets:
            adapter = self.adapters.get(platform_id)
            if adapter is not None:
                self._spawn(_update_quietly(adapter, message_id, card))

    async def close_left_open_cards(self, left_open: Mapping[str, list[tuple[str, str]]]) -> None:
        """Mark the cards that a previous process left changing as interrupted.

        Live run 2026-11-29: the gateway was killed while a turn waited for an approval, and
        its card said "waiting for approval" for good. The turn and the request died with that
        process (the agent is its child), so nothing is waiting any more. The store keeps no
        message text, so the card says only that the turn was interrupted.
        """
        for platform_id, cards in left_open.items():
            adapter = self.adapters[platform_id]
            for message_id, kind in cards:
                title_key = "approval_title_interrupted" if kind == "approval" else ""
                title = self.t(title_key) if title_key else self.t("status_interrupted")
                card = Card(
                    title=f"{self.t('title')} · {title}",
                    color="grey",
                    blocks=(self.t("interrupted_by_restart"),),
                    summary=title,
                )
                try:
                    # final: a turn card that streamed (Feishu: a CardKit entity) stops streaming.
                    await adapter.update_card(message_id, card, final=True)
                except Exception:
                    logger.info("closing a card left open failed", exc_info=True)
                self.store.close_card(platform_id, message_id)


def _with_text(message: InboundMessage, text: str) -> InboundMessage:
    return replace(message, text=text)


async def _update_quietly(adapter: PlatformAdapter, message_id: str, card: Card) -> None:
    try:
        await adapter.update_card(message_id, card)
    except Exception:
        logger.info("updating a closed approval card failed", exc_info=True)
