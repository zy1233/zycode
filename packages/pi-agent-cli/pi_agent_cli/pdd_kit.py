"""The PDD Kit environment bridge (``[pdd_kit]``; P1a of
``docs/specs/2026-12-20-pdd-kit-integration-research.md``).

PDD Kit's skills need its environment in every shell: the pinned Verus first on ``PATH``, its
Z3 in ``VERUS_Z3_PATH``, and the ``pdd-kit`` command. Agents with a session-start hook load it
there; an agent without one makes the model load it inline before each command
(``eval "$(pdd-kit tool env)"``), which Auto asks about every time. With ``[pdd_kit] enabled``,
the session runs ``pdd-kit tool env --shell sh`` itself, in its own folder, and adds the result
to every ``bash`` call of that session only (:class:`PddKitBridge`): ``os.environ`` does not
change, so two sessions of one process never see each other's.

The output is never run by a shell. Only two kinds of lines are read, as PDD Kit's
``formatSessionEnvironment`` writes them, only the names it writes, and only paths outside the
project, because they go first on ``PATH``. Any other line drops the whole output.

After a ``bash`` call that installs or checks a backend (``pdd-kit tool <backend> install``,
``pdd-kit tool <backend> ready``, ``pdd-kit update``), the session loads the environment again
and says so in that call's result. The system prompt is not built again for it.

``[pdd_kit] mcp`` (on by default) also gives the session ``pdd-kit mcp``, PDD Kit's MCP server of
``ast_grep`` and ``pdd_status``, and ``[pdd_kit] pldb`` (off by default) the remote paper search
that the ``pl-research`` skill names (:func:`mcp_servers`). They join the servers the client
passed, so every client gets them; a server of the same name that the client passed wins. Their
tools are never deferred behind ``tool_search``: the skills tell the model to call them.

``pi-rust`` has the same bridge, with the same texts (``crates/zycode-acp/src/pdd_kit.rs``).
"""

from __future__ import annotations

import asyncio
import contextlib
import os
import re
import sys
from collections.abc import Callable, Sequence
from dataclasses import dataclass, field
from enum import Enum
from pathlib import Path
from typing import Any

from pi_agent_core.extensions import ClientMcpServer

__all__ = [
    "ALLOWED_NAMES",
    "AST_GREP_TOOL",
    "DEFAULT_PDD_KIT_COMMAND",
    "DEFAULT_PDD_KIT_TIMEOUT_SECONDS",
    "MAX_PDD_KIT_TIMEOUT_SECONDS",
    "MCP_SERVER",
    "MIN_PDD_KIT_TIMEOUT_SECONDS",
    "PLDB_SERVER",
    "PLDB_URL",
    "Loaded",
    "PddKitBridge",
    "PddKitConfig",
    "PddKitUnavailable",
    "PddStatus",
    "SessionEnv",
    "load",
    "make_reload_hook",
    "mcp_servers",
    "parse_env_lines",
    "prompt_block",
    "reload_line",
    "serves_ast_grep",
    "verus_status",
    "wants_reload",
]

DEFAULT_PDD_KIT_COMMAND = "~/.local/bin/pdd-kit"
DEFAULT_PDD_KIT_TIMEOUT_SECONDS = 30.0
MIN_PDD_KIT_TIMEOUT_SECONDS = 1.0
MAX_PDD_KIT_TIMEOUT_SECONDS = 120.0

#: The name of PDD Kit's own MCP server: the model sees its tools as ``mcp__pdd-kit__<tool>``.
MCP_SERVER = "pdd-kit"
#: The tool name of ``ast_grep`` for the model.
AST_GREP_TOOL = "mcp__pdd-kit__ast_grep"
#: The name of the remote paper search (``pldbServer`` of PDD Kit's ``session.ts``).
PLDB_SERVER = "pldb"
#: Where it is (``pldbServer.url``): read-only, with no sign-in. The words of a search go there.
PLDB_URL = "https://pldb.kirancodes.me/mcp"

#: The names ``pdd-kit tool env`` writes (``sessionEnvironment`` of PDD Kit's ``session.ts``, and
#: the Rust that it can pin, ``archivedRust`` of ``account.ts``), besides ``PATH``.
ALLOWED_NAMES = (
    "VERUS_Z3_PATH",
    "PDD_KIT_LSC_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "RUSTUP_AUTO_INSTALL",
)
#: The names whose value is a path, which must be absolute and outside the project.
PATH_NAMES = ("VERUS_Z3_PATH", "PDD_KIT_LSC_HOME", "RUSTUP_HOME")

_TOOLCHAIN = re.compile(r"[A-Za-z0-9._-]+")
_SPLIT = re.compile(r"[\s;&|()]+")


@dataclass(frozen=True)
class PddKitConfig:
    """``[pdd_kit]`` of ``agent.toml``. Off by default; read from the home file only.

    *command* is the ``pdd-kit`` program: an absolute path or a ``~`` path, never a bare name,
    so a file in the project cannot stand in for it. *mcp* (on by default) also starts
    ``pdd-kit mcp``, the server of ``ast_grep``; *pldb* (off by default) adds the remote paper
    search of the ``pl-research`` skill. Both count only while *enabled* is true.
    """

    enabled: bool = False
    command: str = DEFAULT_PDD_KIT_COMMAND
    timeout_seconds: float = DEFAULT_PDD_KIT_TIMEOUT_SECONDS
    mcp: bool = True
    pldb: bool = False
    notes: tuple[str, ...] = field(default=(), compare=False)


class PddStatus(Enum):
    """What the session knows of PDD Kit's environment."""

    #: Loaded, and the pinned Verus is the first folder on ``PATH``.
    VERUS_READY = "verus_ready"
    #: Loaded, but no pinned Verus is installed yet (``tool env`` names no Verus folder).
    VERUS_NOT_INSTALLED = "verus_not_installed"


@dataclass(frozen=True)
class SessionEnv:
    """What one session adds to the environment of its ``bash`` calls."""

    path_prepend: tuple[str, ...] = ()
    vars: tuple[tuple[str, str], ...] = ()

    def is_empty(self) -> bool:
        return not self.path_prepend and not self.vars

    def pairs(self, base_path: str | None) -> dict[str, str]:
        """The variables to set: the folders go first on *base_path*, then the other names."""
        out: dict[str, str] = {}
        if self.path_prepend:
            parts = list(self.path_prepend)
            if base_path:
                parts.append(base_path)
            out["PATH"] = os.pathsep.join(parts)
        out.update(self.vars)
        return out


@dataclass(frozen=True)
class Loaded:
    """The result of one load."""

    env: SessionEnv
    status: PddStatus


class PddKitUnavailable(Exception):
    """Nothing was loaded; the message says why, in one sentence for the user."""


async def load(config: PddKitConfig, cwd: str | Path) -> Loaded:
    """Run ``pdd-kit tool env --shell sh`` in *cwd* and read its lines.

    Raises :class:`PddKitUnavailable` with a sentence for the user when nothing was loaded.
    """
    if sys.platform == "win32":
        raise PddKitUnavailable(
            "The PDD Kit bridge ([pdd_kit] in agent.toml) does not run on Windows yet, "
            "so this session has no PDD Kit environment."
        )
    command = Path(os.path.expanduser(config.command))
    output = await _run_tool_env(command, Path(cwd), config.timeout_seconds)
    project = _real_or_same(Path(cwd))
    env = parse_env_lines(output, project)
    return Loaded(env=env, status=verus_status(env))


async def _run_tool_env(command: Path, cwd: Path, timeout_seconds: float) -> str:
    shown = str(command)
    if not command.is_file():
        raise PddKitUnavailable(
            f"The PDD Kit bridge found no program at {shown}, "
            "so this session has no PDD Kit environment."
        )
    try:
        process = await asyncio.create_subprocess_exec(
            str(command),
            "tool",
            "env",
            "--shell",
            "sh",
            cwd=str(cwd),
            env=dict(os.environ),
            stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
            # Its own process group, so a stop reaches what it started too (``_stop``).
            start_new_session=True,
        )
    except OSError as exc:
        raise PddKitUnavailable(
            f"The PDD Kit bridge could not start {shown} ({exc}), "
            "so this session has no PDD Kit environment."
        ) from exc
    try:
        stdout, _ = await asyncio.wait_for(process.communicate(), timeout_seconds)
    except TimeoutError:
        await _stop(process)
        raise PddKitUnavailable(
            f"pdd-kit tool env did not finish in {int(timeout_seconds)} seconds, "
            "so this session has no PDD Kit environment."
        ) from None
    except asyncio.CancelledError:
        _kill_group(process)
        raise
    code = process.returncode
    if code != 0:
        if code is not None and code >= 0:
            status = f"exit status: {code}"
        else:
            status = f"signal: {-(code or 0)}"
        raise PddKitUnavailable(
            f"pdd-kit tool env ended with {status}, so this session has no PDD Kit environment."
        )
    try:
        return stdout.decode("utf-8")
    except UnicodeDecodeError:
        raise PddKitUnavailable(
            "pdd-kit tool env printed text that is not UTF-8, "
            "so this session has no PDD Kit environment."
        ) from None


def _kill_group(process: asyncio.subprocess.Process) -> None:
    try:
        os.killpg(process.pid, 9)
    except (OSError, AttributeError):
        with contextlib.suppress(ProcessLookupError):
            process.kill()


async def _stop(process: asyncio.subprocess.Process) -> None:
    _kill_group(process)
    await process.wait()


def parse_env_lines(text: str, project: Path) -> SessionEnv:
    """Read the ``export`` lines of ``pdd-kit tool env --shell sh``. Every line must be one of:

    - ``export PATH='<folder>':'<folder>':"$PATH"``
    - ``export <NAME>='<value>'``, with ``NAME`` one of :data:`ALLOWED_NAMES`

    where a quoted word is sh single quoting, a quote inside written ``'\\''``. Each folder, and
    each value that is a path, must be absolute and outside *project*. Empty output is an empty
    environment. Anything else raises :class:`PddKitUnavailable`.
    """

    def refuse(why: str) -> PddKitUnavailable:
        return PddKitUnavailable(
            f"pdd-kit tool env printed {why}, "
            "so the PDD Kit bridge loaded nothing for this session."
        )

    path_prepend: list[str] = []
    variables: list[tuple[str, str]] = []
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        if not line.startswith("export "):
            raise refuse("a line that is not an export line")
        rest = line[len("export ") :]
        name, eq, value = rest.partition("=")
        if not eq:
            raise refuse("an export line with no value")
        if name == "PATH":
            if path_prepend:
                raise refuse("two PATH lines")
            folders = _read_path_value(value)
            if folders is None:
                raise refuse("a PATH line in a form the bridge does not read")
            for folder in folders:
                if ":" in folder or not _usable_path(folder, project):
                    raise refuse("a PATH folder that is not absolute or is inside the project")
            path_prepend = folders
        elif name in ALLOWED_NAMES:
            read = _read_sh_word(value)
            if read is None or read[1] != len(value):
                raise refuse("a value in a form the bridge does not read")
            word = read[0]
            if not _value_ok(name, word, project):
                raise refuse("a value that the bridge does not take")
            if any(existing == name for existing, _ in variables):
                raise refuse("a name twice")
            variables.append((name, word))
        else:
            raise refuse("a name that the bridge does not take")
    return SessionEnv(path_prepend=tuple(path_prepend), vars=tuple(variables))


def _read_path_value(value: str) -> list[str] | None:
    """``'<folder>':'<folder>':"$PATH"``: the folders, in order."""
    folders: list[str] = []
    rest = value
    while True:
        read = _read_sh_word(rest)
        if read is None:
            return None
        word, end = read
        folders.append(word)
        rest = rest[end:]
        if not rest.startswith(":"):
            return None
        rest = rest[1:]
        if rest == '"$PATH"':
            return folders


def _read_sh_word(text: str) -> tuple[str, int] | None:
    """One sh word made of single-quoted parts and ``\\'``, from the start of *text*: the word
    and the index where it ends. ``None`` when *text* does not start with one."""
    word: list[str] = []
    i = 0
    parts = 0
    while True:
        rest = text[i:]
        if rest.startswith("'"):
            close = rest.find("'", 1)
            if close < 0:
                return None
            word.append(rest[1:close])
            i += close + 1
        elif rest.startswith("\\'"):
            word.append("'")
            i += 2
        else:
            break
        parts += 1
    return ("".join(word), i) if parts else None


def _has_control(value: str) -> bool:
    return any(ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F for c in value)


def _value_ok(name: str, value: str, project: Path) -> bool:
    if not value or _has_control(value):
        return False
    if name in PATH_NAMES:
        return _usable_path(value, project)
    if name == "RUSTUP_TOOLCHAIN":
        return _TOOLCHAIN.fullmatch(value) is not None
    if name == "RUSTUP_AUTO_INSTALL":
        return value in ("0", "1")
    return False


def _usable_path(value: str, project: Path) -> bool:
    """An absolute path with no control character, outside *project* once links are followed
    (a path that does not exist yet is taken as written)."""
    path = Path(value)
    if not path.is_absolute() or _has_control(value):
        return False
    real = _real_or_same(path)
    return not (real == project or project in real.parents)


def _real_or_same(path: Path) -> Path:
    try:
        return path.resolve(strict=True)
    except (OSError, RuntimeError):
        return path


def verus_status(env: SessionEnv) -> PddStatus:
    """Ready when the first folder on ``PATH`` holds ``verus`` and ``cargo-verus`` (the check of
    PDD Kit's ``pdd-setup`` skill): ``tool env`` puts a Verus folder first only after it found the
    pinned release there."""
    if env.path_prepend:
        first = Path(env.path_prepend[0])
        if (first / "verus").is_file() and (first / "cargo-verus").is_file():
            return PddStatus.VERUS_READY
    return PddStatus.VERUS_NOT_INSTALLED


def mcp_servers(
    config: PddKitConfig, from_client: Sequence[ClientMcpServer]
) -> list[ClientMcpServer]:
    """The MCP servers that ``[pdd_kit]`` adds to those of the client, in this order:
    ``pdd-kit mcp`` with *mcp*, then pldb with *pldb*.

    None while the bridge is off, none on Windows (where the bridge does not run either), and no
    ``pdd-kit mcp`` when there is no program at *command* (the bridge already says so). A server
    whose name the client already passed is not added: the client's is used. ``pdd-kit mcp``
    starts in the session's folder, as every stdio server does, so ``ast_grep`` resolves a
    relative path from there. ``pi-rust`` adds the same (``pdd_kit::mcp_servers``).
    """
    if not config.enabled or sys.platform == "win32":
        return []
    taken = {server.name for server in from_client}
    servers: list[ClientMcpServer] = []
    command = os.path.expanduser(config.command)
    if config.mcp and MCP_SERVER not in taken and Path(command).is_file():
        servers.append(
            ClientMcpServer(name=MCP_SERVER, transport="stdio", command=command, args=("mcp",))
        )
    if config.pldb and PLDB_SERVER not in taken:
        servers.append(ClientMcpServer(name=PLDB_SERVER, transport="http", url=PLDB_URL))
    return servers


def serves_ast_grep(servers: Sequence[ClientMcpServer]) -> bool:
    """Whether the session has PDD Kit's ``ast_grep``, from the servers it was given."""
    return any(server.name == MCP_SERVER for server in servers)


#: The line of the prompt block when the session has ``pdd-kit mcp``: the skills say
#: ``ast_grep``, and the model sees the tool under its MCP name.
_AST_GREP_LINE = (
    "\nThe tool that PDD Kit's skills call `ast_grep` is `mcp__pdd-kit__ast_grep` here; "
    "use it for structural code search before text search."
)


def prompt_block(status: PddStatus, ast_grep: bool = False) -> str:
    """The text the system prompt ends with while the bridge has loaded the environment. The
    same words are in ``pi-rust``."""
    verus = (
        "The pinned Verus is ready: it is first on PATH."
        if status is PddStatus.VERUS_READY
        else "The pinned Verus is not installed yet."
    )
    return (
        "PDD Kit environment: zycode loaded `pdd-kit tool env` for this session, "
        "and every `bash` call gets it.\n"
        f"{verus}\n"
        "Do not load the environment yourself: no `eval` and no `pdd-kit tool env` in a command.\n"
        "Run `cargo-verus` and `verus` by name; do not compute the pinned folder from PATH.\n"
        "After `pdd-kit tool <backend> install` or `ready`, zycode loads the environment again "
        "and says so in that call's result.\n"
        "For a request to verify or prove code, start with the `pdd-kit-manual` skill."
        + (_AST_GREP_LINE if ast_grep else "")
    )


def reload_line(outcome: Loaded | PddKitUnavailable) -> str:
    """The line added to the result of a call that reloaded the environment."""
    if isinstance(outcome, PddKitUnavailable):
        return (
            f"PDD Kit environment was not reloaded: {outcome} "
            "The session keeps the environment it had."
        )
    if outcome.status is PddStatus.VERUS_READY:
        return (
            "PDD Kit environment reloaded for this session: "
            "the pinned Verus is ready (first on PATH)."
        )
    return "PDD Kit environment reloaded for this session: the pinned Verus is not installed yet."


def wants_reload(command: str) -> bool:
    """Whether a ``bash`` command installs or checks a PDD Kit backend, so the environment can
    have changed: ``pdd-kit tool <backend> install``, ``pdd-kit tool <backend> ready`` or
    ``pdd-kit update``, with ``pdd-kit`` by name or by a path that ends in it."""
    words = [w.strip("\"'") for w in _SPLIT.split(command) if w]
    for i, word in enumerate(words):
        if word != "pdd-kit" and not word.endswith("/pdd-kit"):
            continue
        following = words[i + 1] if i + 1 < len(words) else None
        if following == "update":
            return True
        if following == "tool" and i + 3 < len(words) and words[i + 3] in ("install", "ready"):
            return True
    return False


class PddKitBridge:
    """One session's bridge: the environment its ``bash`` calls get, and what the prompt says.

    Built with :meth:`start`, which loads once; ``None`` from it means the bridge is off or
    loaded nothing (the reason goes to *notify*).
    """

    def __init__(self, config: PddKitConfig, cwd: str, loaded: Loaded) -> None:
        self._config = config
        self._cwd = cwd
        self._env = loaded.env
        self.status = loaded.status

    @classmethod
    async def start(
        cls,
        config: PddKitConfig,
        cwd: str,
        notify: Callable[[str], Any] | None = None,
    ) -> PddKitBridge | None:
        if not config.enabled:
            return None
        try:
            loaded = await load(config, cwd)
        except PddKitUnavailable as exc:
            if notify is not None:
                notify(str(exc))
            return None
        return cls(config, cwd, loaded)

    def env(self) -> dict[str, str]:
        """The variables for one ``bash`` call, read when the call starts."""
        return self._env.pairs(os.environ.get("PATH"))

    def prompt_block(self, ast_grep: bool = False) -> str:
        return prompt_block(self.status, ast_grep)

    async def reload(self) -> str:
        """Load again; on success the new environment replaces the old one. The line for the
        result of the call that asked for it."""
        try:
            loaded = await load(self._config, self._cwd)
        except PddKitUnavailable as exc:
            return reload_line(exc)
        self._env = loaded.env
        self.status = loaded.status
        return reload_line(loaded)


def make_reload_hook(bridge: PddKitBridge) -> Callable[[Any], Any]:
    """A ``tool_result`` hook: after a successful ``bash`` call that :func:`wants_reload`, load
    the environment again and add the line that says so to the result."""

    async def on_tool_result(event: Any) -> dict[str, Any] | None:
        if getattr(event, "toolName", None) != "bash" or getattr(event, "isError", False):
            return None
        params = getattr(event, "input", None)
        command = (
            params.get("command") if isinstance(params, dict) else getattr(params, "command", None)
        )
        if not isinstance(command, str) or not wants_reload(command):
            return None
        line = await bridge.reload()
        content = list(getattr(event, "content", None) or [])
        content.append({"type": "text", "text": line})
        return {"content": content}

    return on_tool_result
