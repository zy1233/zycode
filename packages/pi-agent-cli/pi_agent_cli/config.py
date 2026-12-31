"""`~/.pi-python/agent.toml` (Python ACP agent). Override with PI_HOME.

Do not put Python agent settings in ``config.toml`` — the Rust TUI reads that
file with its own typed schema and stops on keys like ``permission = \"ask\"``.
"""

from __future__ import annotations

import json
import math
import os
import sys
from collections.abc import Callable, Mapping
from dataclasses import dataclass, field, replace
from pathlib import Path
from typing import Any, Literal, get_args

from pi_agent_cli.pdd_kit import (
    DEFAULT_PDD_KIT_COMMAND,
    DEFAULT_PDD_KIT_TIMEOUT_SECONDS,
    MAX_PDD_KIT_TIMEOUT_SECONDS,
    MIN_PDD_KIT_TIMEOUT_SECONDS,
    PddKitConfig,
)
from pi_agent_cli.post_edit_checks import (
    DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES,
    DEFAULT_POST_EDIT_TIMEOUT_SECONDS,
    MAX_POST_EDIT_MAX_OUTPUT_BYTES,
    MAX_POST_EDIT_TIMEOUT_SECONDS,
    MIN_POST_EDIT_MAX_OUTPUT_BYTES,
    MIN_POST_EDIT_TIMEOUT_SECONDS,
    PostEditCheck,
    PostEditChecksConfig,
)
from pi_agent_core.coding_tools.bash import (
    DEFAULT_TIMEOUT_SECONDS as DEFAULT_BASH_TIMEOUT_SECONDS,
)
from pi_agent_core.coding_tools.bash import MAX_TIMEOUT_SECONDS
from pi_agent_core.home import pi_home
from pi_agent_core.types import ThinkingFormat, ThinkingLevel

PermissionMode = Literal["ask", "auto", "always-approve"]
# What to do about a project nobody has vouched for: ask the user, leave it alone, or trust it.
DefaultProjectTrust = Literal["ask", "never", "always"]

_VALID_PERMISSION: set[str] = {"ask", "auto", "always-approve"}
_VALID_DEFAULT_TRUST: set[str] = {"ask", "never", "always"}
# The levels come from the type, so a level that the core learns is valid here at once.
_THINKING_LEVELS: tuple[str, ...] = get_args(ThinkingLevel)
_VALID_THINKING: set[str] = set(_THINKING_LEVELS)
_THINKING_FORMATS: tuple[str, ...] = get_args(ThinkingFormat)
_VALID_THINKING_FORMATS: set[str] = set(_THINKING_FORMATS)

# ``pi_home`` (imported above and re-exported from here) is the one place that decides where
# pi-python keeps its files; the extension loader and the extensions use the same function.


def _parse_local_env_line(raw_line: str) -> tuple[str, str] | None:
    """``(name, value)`` of one ``local.env`` line, or ``None`` for a line that sets nothing."""
    line = raw_line.strip()
    if not line or line.startswith("#"):
        return None
    if line.startswith("export "):
        line = line[7:].strip()
    key, sep, value = line.partition("=")
    key = key.strip()
    if not sep or not key:
        return None
    value = value.strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
        value = value[1:-1]
    return key, value


def local_env_line_key(raw_line: str) -> str | None:
    """The variable name that one line of ``local.env`` sets (``None``: not an assignment)."""
    parsed = _parse_local_env_line(raw_line)
    return parsed[0] if parsed else None


def read_local_env(home: Path | str | None = None) -> dict[str, str]:
    """The ``KEY=value`` pairs of ``~/.pi-python/local.env``; the first line of a key counts.

    Nothing is read when the file is not there. The environment is not touched.
    """
    path = pi_home(home) / "local.env"
    if not path.is_file():
        return {}
    pairs: dict[str, str] = {}
    for raw_line in path.read_text(encoding="utf-8").splitlines():
        parsed = _parse_local_env_line(raw_line)
        if parsed is not None:
            pairs.setdefault(*parsed)
    return pairs


def load_local_env(home: Path | str | None = None) -> None:
    """Load ``~/.pi-python/local.env`` (KEY=value) without overwriting existing env."""
    for key, value in read_local_env(home).items():
        if key not in os.environ:
            os.environ[key] = value


def agent_config_path(home: Path | str | None = None) -> Path:
    return pi_home(home) / "agent.toml"


def legacy_config_path(home: Path | str | None = None) -> Path:
    """Legacy path; breaks the Rust TUI if it contains Python-only keys."""
    return pi_home(home) / "config.toml"


# The provider of a configuration that sets no model (``CliConfig``'s default). It is the name
# of the scripted test LLM (``PI_USE_MOCK=1``), not of a real provider.
MOCK_PROVIDER = "mock"


NO_MODEL = "No model is set."

# The variable that the SDK of a provider reads when it is given no key (see ``api_key_getter``).
STANDARD_KEY_ENV = {
    "openai": "OPENAI_API_KEY",
    "anthropic": "ANTHROPIC_API_KEY",
    "deepseek": "DEEPSEEK_API_KEY",
}


def no_model_message(home: Path | str | None = None) -> str:
    """What to tell a user whose configuration sets no model."""
    return (
        f"{NO_MODEL} Run the agent with --setup, "
        f"or add a [model] table to {agent_config_path(home)}."
    )


def expand_config_path(raw: str, *, cwd: str | Path) -> str:
    """Expand ~ and resolve relative skill/config paths against cwd."""
    expanded = os.path.expanduser(raw)
    path = Path(expanded)
    if not path.is_absolute():
        path = Path(cwd) / path
    return str(path.resolve())


def is_project_relative_path(raw: str) -> bool:
    """Does ``expand_config_path`` resolve *raw* against the project (cwd)?

    Such an entry points into whatever project is open, so what it finds is the project's
    own content, not the user's.
    """
    return not Path(os.path.expanduser(raw)).is_absolute()


@dataclass(frozen=True)
class ModelChoice:
    """One selectable model (the ``/model`` picker; ACP session config option ``model``).

    In ``[[models]]`` entries unset fields inherit from the default ``[model]`` table, but
    ``base_url`` / ``api_key_env`` / ``supports_images`` are only inherited when ``provider``
    is unset or equals the default provider (credentials never leak across providers).
    ``context_window``, ``thinking_format``, ``replay_reasoning``,
    ``stream_chunk_timeout_seconds`` and ``tokenizer`` are never inherited: each belongs to one
    model, and another model of the same provider or gateway can have another size, protocol,
    idea of the field ``reasoning_content``, pause between two chunks of an answer, or
    tokenizer.
    """

    id: str
    name: str | None = None
    provider: str | None = None
    base_url: str | None = None
    api_key_env: str | None = None
    supports_images: bool | None = None
    # The context window of the model, in tokens, as the user wrote it. ``None``: not written.
    # Only a model with a value gets a ``usage_update`` (``context_usage``), and only its value
    # reaches ``Model.context_window`` (``factory.model_for_choice``).
    context_window: int | None = None
    thinking_format: ThinkingFormat | None = None
    # Send the thinking of earlier assistant messages back to the endpoint
    # (``Model.replay_reasoning``). ``None``: not written, and the endpoint decides.
    replay_reasoning: bool | None = None
    # The seconds that the agent waits for the next chunk of an answer before it ends the stream
    # with an error (``Model.stream_chunk_timeout``). ``0``: no limit. ``None``: not written, and
    # the default applies (``resolve_chat_model``).
    stream_chunk_timeout_seconds: float | None = None
    # The tokenizer that ``pi/session/context`` counts with: a name of ``data/tokenizers.json``,
    # or ``"none"`` for the estimate. ``None``: not written, and the manifest picks one from the
    # model id (``token_count.tokenizer_for_model``).
    tokenizer: str | None = None


# The largest ``context_window`` that is accepted. It is far above any model that exists. A
# value above it is a typing error, and a client could not read it as a size.
MAX_CONTEXT_WINDOW = 1_000_000_000

# The largest ``stream_chunk_timeout_seconds`` that is accepted: one day. A longer wait is not a
# limit, and ``0`` is the way to say "no limit". A value above it is a typing error.
MAX_STREAM_CHUNK_TIMEOUT_SECONDS = 86_400.0

AutoClassifier = Literal["rules", "model"]

# What a ``bash`` call that Auto let through is held to (``[auto] bash_timeout_seconds`` and
# ``bash_max_output_mb``). Auto runs only commands that it can show to be harmless, and none of
# those should take minutes or print without end; the limits are what stops one that does.
DEFAULT_AUTO_BASH_TIMEOUT_SECONDS = 300.0
DEFAULT_AUTO_BASH_MAX_OUTPUT_MB = 64
# The model step (``[auto] timeout_seconds``): the seconds that one question to the model may
# take. A model that does not answer in this time is an ASK.
DEFAULT_AUTO_MODEL_TIMEOUT_SECONDS = 8.0
# The same for a model that thinks before it answers, when ``timeout_seconds`` is not set.
DEFAULT_AUTO_THINKING_TIMEOUT_SECONDS = 30.0
MAX_AUTO_MODEL_TIMEOUT_SECONDS = 120.0


@dataclass(frozen=True)
class AutoConfig:
    """The ``[auto]`` table of ``agent.toml``: settings of the Auto permission mode.

    It is read from the home file only, never from a file of the project: what a project can
    set, a project can loosen (invariant 9). ``classifier`` is ``"model"`` (the default) or
    ``"rules"``: with ``"model"`` a ``bash`` command that the rules cannot prove is judged by a
    model; with ``"rules"`` no model is called and such a command asks. ``model`` is the ``id`` of
    the ``[model]`` or ``[[models]]`` entry that judges (empty: the model of the session) and
    ``timeout_seconds`` is the time that it has to answer. ``thinking_timeout_seconds`` is that
    time for a model that thinks before it answers; it is no key of the file: a
    ``timeout_seconds`` in the file sets both. ``extra_roots`` are folders that count
    like the project folder; ``protected`` are globs that always ask, on top of the built-in
    list. A folder that is not absolute is kept as it is, so that Auto can see it is wrong and
    ask about every call. ``notes`` are values of ``agent.toml`` that were read and not used
    (also a ``permission`` that is not one of the three modes), as sentences for the user.
    ``problems`` are values that Auto cannot work with safely (an entry of ``protected`` that
    is not text, for example): while there is one, Auto asks about every call.
    """

    classifier: AutoClassifier = "model"
    model: str = ""
    timeout_seconds: float = DEFAULT_AUTO_MODEL_TIMEOUT_SECONDS
    thinking_timeout_seconds: float = DEFAULT_AUTO_THINKING_TIMEOUT_SECONDS
    extra_roots: tuple[str, ...] = ()
    protected: tuple[str, ...] = ()
    bash_timeout_seconds: float = DEFAULT_AUTO_BASH_TIMEOUT_SECONDS
    bash_max_output_mb: int = DEFAULT_AUTO_BASH_MAX_OUTPUT_MB
    notes: tuple[str, ...] = ()
    problems: tuple[str, ...] = ()


CodemodeMode = Literal["hybrid", "only"]
_VALID_CODEMODE_MODES: set[str] = {"hybrid", "only"}

DEFAULT_CODEMODE_TIMEOUT_SECONDS = 120.0
MIN_CODEMODE_TIMEOUT_SECONDS = 1.0
MAX_CODEMODE_TIMEOUT_SECONDS = 600.0
DEFAULT_CODEMODE_MAX_TOOL_CALLS = 100
MIN_CODEMODE_MAX_TOOL_CALLS = 1
MAX_CODEMODE_MAX_TOOL_CALLS = 500
DEFAULT_CODEMODE_MAX_OUTPUT_KB = 64
MIN_CODEMODE_MAX_OUTPUT_KB = 4
MAX_CODEMODE_MAX_OUTPUT_KB = 512


@dataclass(frozen=True)
class CodemodeConfig:
    """The ``[codemode]`` table of ``agent.toml``: code-execution tool & deferred tools.

    Read from the home file only, never from a project config (invariant 9).
    """

    enabled: bool = True
    mode: CodemodeMode = "hybrid"
    defer_mcp: bool = True
    require_approval: bool = True
    timeout_seconds: float = DEFAULT_CODEMODE_TIMEOUT_SECONDS
    max_tool_calls: int = DEFAULT_CODEMODE_MAX_TOOL_CALLS
    max_output_kb: int = DEFAULT_CODEMODE_MAX_OUTPUT_KB
    notes: tuple[str, ...] = ()

    def to_dict(self) -> dict[str, Any]:
        return {
            "enabled": self.enabled,
            "mode": self.mode,
            "defer_mcp": self.defer_mcp,
            "require_approval": self.require_approval,
            "timeout_seconds": self.timeout_seconds,
            "max_tool_calls": self.max_tool_calls,
            "max_output_kb": self.max_output_kb,
        }


BtwThinkingMode = Literal["off", "inherit"]
_VALID_BTW_THINKING: set[str] = {"off", "inherit"}
DEFAULT_BTW_TIMEOUT_SECONDS = 120.0
MIN_BTW_TIMEOUT_SECONDS = 5.0
MAX_BTW_TIMEOUT_SECONDS = 600.0


@dataclass(frozen=True)
class BtwConfig:
    """The ``[btw]`` table of ``agent.toml``: settings for ephemeral ``/btw`` side chats."""

    model: str = ""
    thinking: BtwThinkingMode = "off"
    timeout_seconds: float = DEFAULT_BTW_TIMEOUT_SECONDS
    notes: tuple[str, ...] = ()


DEFAULT_ADVISOR_MAX_CALLS_PER_TURN = 3
MAX_ADVISOR_MAX_CALLS_PER_TURN = 20
DEFAULT_ADVISOR_TIMEOUT_SECONDS = 120.0


@dataclass(frozen=True)
class AdvisorConfig:
    """The ``[advisor]`` table of ``agent.toml``: the ``advisor`` tool.

    The tool exists only when ``model`` names a model of ``[model]`` or ``[[models]]``: it
    sends the whole conversation to that model. Empty (the default) means no tool.
    ``max_calls_per_turn`` counts the calls from a prompt of the user to the agent's answer.
    ``thinking`` is the advisor's own thinking level; it reaches the provider only when the
    model can reason (``reasoning``).
    """

    model: str = ""
    thinking: ThinkingLevel = "off"
    max_calls_per_turn: int = DEFAULT_ADVISOR_MAX_CALLS_PER_TURN
    timeout_seconds: float = DEFAULT_ADVISOR_TIMEOUT_SECONDS
    notes: tuple[str, ...] = ()


DEFAULT_SWARM_WORKERS = 3
MAX_SWARM_WORKERS = 6
MAX_SWARM_WORKERS_LIMIT = 32
DEFAULT_SWARM_ROUNDS = 2
MAX_SWARM_ROUNDS = 3
DEFAULT_SWARM_TIMEOUT_SECONDS = 1800.0


@dataclass(frozen=True)
class SwarmConfig:
    """The ``[swarm]`` table of ``agent.toml``: the ``swarm`` tool (multi-agent M4, version 1).

    Off unless ``enabled``. ``workers`` is the default number of workers at the same time,
    ``max_workers`` the maximum number of parallel workers allowed (1 to 32, default 6),
    ``rounds`` the verifier's fix rounds, ``timeout_seconds`` the limit of one worker or
    verifier run. ``enabled`` makes the tool available in every turn; without it, the tool is
    there only while the user has swarm mode on (``/swarm <job>`` or ``/swarm on``). The other
    keys apply to both. ``pi-rust`` reads the same table.
    """

    enabled: bool = False
    workers: int = DEFAULT_SWARM_WORKERS
    max_workers: int = MAX_SWARM_WORKERS
    rounds: int = DEFAULT_SWARM_ROUNDS
    timeout_seconds: float = DEFAULT_SWARM_TIMEOUT_SECONDS
    notes: tuple[str, ...] = ()

    def to_dict(self) -> dict[str, Any]:
        return {
            "enabled": self.enabled,
            "workers": self.workers,
            "max_workers": self.max_workers,
            "rounds": self.rounds,
            "timeout_seconds": self.timeout_seconds,
        }


@dataclass(frozen=True)
class TaskToolConfig:
    """The ``[task]`` table of ``agent.toml``: ``enabled = false`` removes the ``task`` tool.

    On by default (the swarm comparison needs a run with no sub-agent tool). ``pi-rust`` reads
    the same table.
    """

    enabled: bool = True
    notes: tuple[str, ...] = ()


@dataclass(frozen=True)
class MemoryConfig:
    """The ``[memory]`` table of ``agent.toml``; ``pi-rust`` reads the same table.

    ``remember``: ``/remember`` and the ``remember`` tool (``pi_agent_cli.memory``). On: nothing
    is saved without the user's yes. ``search_sessions``: the tools ``search_sessions`` and
    ``read_session`` (``pi_agent_cli.session_search``). Off: they give text of old sessions to
    the model of this one.
    """

    remember: bool = True
    search_sessions: bool = False
    notes: tuple[str, ...] = ()


ComputerUsePermissionMode = Literal["standard", "bounded"]
ComputerUseExposure = Literal["curated", "deferred", "all"]
_VALID_COMPUTER_USE_PERMISSION_MODES: set[str] = {"standard", "bounded"}
_VALID_COMPUTER_USE_EXPOSURES: set[str] = {"curated", "deferred", "all"}

DEFAULT_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS = 30.0
MIN_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS = 1.0
MAX_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS = 300.0
DEFAULT_COMPUTER_USE_CALL_TIMEOUT_SECONDS = 60.0
MIN_COMPUTER_USE_CALL_TIMEOUT_SECONDS = 1.0
MAX_COMPUTER_USE_CALL_TIMEOUT_SECONDS = 600.0
DEFAULT_COMPUTER_USE_MAX_SCREENSHOTS = 4
MIN_COMPUTER_USE_MAX_SCREENSHOTS = 0
MAX_COMPUTER_USE_MAX_SCREENSHOTS = 50


@dataclass(frozen=True)
class ComputerUseConfig:
    """The ``[computer_use]`` table of ``agent.toml``: desktop automation via ``cua-driver``.

    Read from the home file only, never from a project config (invariant 9).
    """

    enabled: bool = False
    command: str = ""
    socket: str = ""
    direct: bool = False
    permission_mode: ComputerUsePermissionMode = "standard"
    capability_manifest: str = ""
    approve_capability_manifest: bool = False
    text_only: bool | None = None
    overlay: bool | None = None
    native_wayland: bool = False
    telemetry: bool = False
    exposure: ComputerUseExposure = "curated"
    startup_timeout_seconds: float = DEFAULT_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS
    call_timeout_seconds: float = DEFAULT_COMPUTER_USE_CALL_TIMEOUT_SECONDS
    max_screenshots_in_context: int = DEFAULT_COMPUTER_USE_MAX_SCREENSHOTS
    save_screenshots: bool = False
    notes: tuple[str, ...] = ()

    def to_dict(self) -> dict[str, Any]:
        return {
            "enabled": self.enabled,
            "command": self.command,
            "socket": self.socket,
            "direct": self.direct,
            "permission_mode": self.permission_mode,
            "capability_manifest": self.capability_manifest,
            "approve_capability_manifest": self.approve_capability_manifest,
            "text_only": self.text_only,
            "overlay": self.overlay,
            "native_wayland": self.native_wayland,
            "telemetry": self.telemetry,
            "exposure": self.exposure,
            "startup_timeout_seconds": self.startup_timeout_seconds,
            "call_timeout_seconds": self.call_timeout_seconds,
            "max_screenshots_in_context": self.max_screenshots_in_context,
            "save_screenshots": self.save_screenshots,
        }


@dataclass(frozen=True)
class CliConfig:
    permission: PermissionMode = "ask"
    provider: str = MOCK_PROVIDER
    model_id: str = "mock"
    base_url: str | None = None
    # The level of a new session and of a session with no saved level: ``session/load`` and
    # ``session/resume`` start a chat at the level saved in it (``_restored_thinking_level``).
    # With ``reasoning = false`` no saved level is used, and every session starts at this one.
    thinking_level: ThinkingLevel = "off"
    max_turns: int | None = None
    # Whether the agent compacts the context by itself. ``None``: not set, and then
    # ``factory.auto_compact_enabled`` decides.
    auto_compact: bool | None = None
    # ``auto_compact_window``: the most context, in tokens, before compaction, whatever the window
    # of the model (``factory.compaction_settings``). ``None``: not set (400,000).
    auto_compact_window: int | None = None
    api_key_env: str | None = None
    supports_images: bool | None = None
    # ``[model] context_window``: the window of the default model, in tokens. ``None``: not set
    # (see ``ModelChoice.context_window``).
    context_window: int | None = None
    # Whether the model can reason (``Model.reasoning``). ``None``: not set, and then asking
    # for a thinking level is taken as saying so (``model_reasoning``).
    reasoning: bool | None = None
    thinking_format: ThinkingFormat | None = None
    # ``[model] replay_reasoning``: send the thinking of earlier assistant messages back to the
    # endpoint of the default model (``Model.replay_reasoning``). ``None``: not set, and only
    # OpenRouter gets it.
    replay_reasoning: bool | None = None
    # ``[model] stream_chunk_timeout_seconds``: the seconds that the agent waits for the next chunk
    # of an answer of the default model (``ModelChoice.stream_chunk_timeout_seconds``). ``None``:
    # not set.
    stream_chunk_timeout_seconds: float | None = None
    # ``[model] tokenizer``: the tokenizer of the default model (``ModelChoice.tokenizer``).
    tokenizer: str | None = None
    skills_dirs: tuple[str, ...] = ()
    include_builtin_skills: bool = True
    disabled_skills: tuple[str, ...] = ()
    agent_command: str | None = None
    no_context_files: bool = False
    custom_system_prompt: str | None = None
    custom_system_prompt_file: str | None = None
    append_system_prompt: str | None = None
    append_system_prompt_file: str | None = None
    # ``[prompt] context_files_hint_bytes``: ``/context`` suggests moving rules into checks when
    # the project instruction files are larger than this together (rule U3); ``0``: no hint.
    context_files_hint_bytes: int = 8192
    git_enabled: bool = True
    git_timeout_seconds: float = 2.0
    git_max_status_lines: int = 40
    # Project-local extensions (<project>/.pi-python/extensions) run arbitrary Python when
    # loaded, and the project's saved workflows, prompt files and skills decide what the model
    # runs or is told. All are skipped unless the project is trusted; see ``extension_trust``.
    trust_project_extensions: bool = False
    trusted_projects: tuple[str, ...] = ()
    # ``None``: not set. Then the older ``trust_project_extensions`` decides ("always" if it is
    # on), and otherwise the answer is "ask". See ``extension_trust.effective_default_trust``.
    default_project_trust: DefaultProjectTrust | None = None
    models: tuple[ModelChoice, ...] = ()
    # ``[bash] timeout_seconds``: how long a command may run when the model gives no ``timeout``
    # and Auto sets no limit. ``None`` (``0`` in the file): no limit.
    bash_timeout_seconds: float | None = DEFAULT_BASH_TIMEOUT_SECONDS
    auto: AutoConfig = field(default_factory=AutoConfig)
    codemode: CodemodeConfig = field(default_factory=CodemodeConfig)
    btw: BtwConfig = field(default_factory=BtwConfig)
    advisor: AdvisorConfig = field(default_factory=AdvisorConfig)
    swarm: SwarmConfig = field(default_factory=SwarmConfig)
    task: TaskToolConfig = field(default_factory=TaskToolConfig)
    memory: MemoryConfig = field(default_factory=MemoryConfig)
    # ``[post_edit_checks]``: commands that run after ``edit`` and ``write`` (rule U1; off).
    post_edit_checks: PostEditChecksConfig = field(default_factory=PostEditChecksConfig)
    # ``[mcp_apps] enabled``: show the pages of MCP tools (``pi_agent_cli.mcp_apps``; off).
    mcp_apps: bool = False
    # ``[intelligent_ui] enabled``: let the model author ``iui`` views (X18; off).
    intelligent_ui: bool = False
    # ``[pdd_kit]``: the PDD Kit environment bridge (``pi_agent_cli.pdd_kit``; off).
    pdd_kit: PddKitConfig = field(default_factory=PddKitConfig)
    computer_use: ComputerUseConfig = field(default_factory=ComputerUseConfig)

    @property
    def model_reasoning(self) -> bool:
        """``Model.reasoning`` for the configured model.

        The adapter asks a provider to think only when the model can (this) and the request
        asks for it (``thinking_level`` other than ``off``). The level comes from the same
        file, so a user who sets one has said the model can reason, unless ``reasoning``
        says otherwise.
        """
        if self.reasoning is not None:
            return self.reasoning
        return self.thinking_level != "off"

    def default_choice(self) -> ModelChoice:
        """The ``[model]`` table as a fully-resolved choice."""
        return ModelChoice(
            id=self.model_id,
            provider=self.provider,
            base_url=self.base_url,
            api_key_env=self.api_key_env,
            supports_images=self.supports_images,
            context_window=self.context_window,
            thinking_format=self.thinking_format,
            replay_reasoning=self.replay_reasoning,
            stream_chunk_timeout_seconds=self.stream_chunk_timeout_seconds,
            tokenizer=self.tokenizer,
        )

    def model_choices(self) -> tuple[ModelChoice, ...]:
        """Selectable models: the default first, then ``[[models]]`` (resolved, unique by id)."""
        out = [self.default_choice()]
        seen = {self.model_id}
        for item in self.models:
            if item.id in seen:
                continue
            seen.add(item.id)
            same_provider = item.provider is None or item.provider == self.provider
            out.append(
                ModelChoice(
                    id=item.id,
                    name=item.name,
                    provider=item.provider or self.provider,
                    base_url=item.base_url
                    if item.base_url is not None or not same_provider
                    else self.base_url,
                    api_key_env=item.api_key_env
                    if item.api_key_env is not None or not same_provider
                    else self.api_key_env,
                    supports_images=item.supports_images
                    if item.supports_images is not None or not same_provider
                    else self.supports_images,
                    # Not inherited, not even from the same provider: see ``ModelChoice``.
                    context_window=item.context_window,
                    thinking_format=item.thinking_format,
                    replay_reasoning=item.replay_reasoning,
                    stream_chunk_timeout_seconds=item.stream_chunk_timeout_seconds,
                    tokenizer=item.tokenizer,
                )
            )
        return tuple(out)

    def auto_model_is_unknown(self) -> bool:
        """``[auto] model`` names an id that no ``[model]`` or ``[[models]]`` entry has. Empty
        means the model of the session, and that is never unknown. With such an id the model
        step has no model to ask, and every call that needs a judge asks (``model.no_model``)."""
        wanted = self.auto.model
        return bool(wanted) and all(choice.id != wanted for choice in self.model_choices())

    def advisor_choice(self) -> ModelChoice | None:
        """The model of the ``advisor`` tool, or ``None`` when there is no tool: no
        ``[advisor] model``, or one that no ``[model]`` or ``[[models]]`` entry has (rule R3 of
        the multi-agent spec: the advisor uses only a provider that the user configured)."""
        wanted = self.advisor.model
        if not wanted:
            return None
        for choice in self.model_choices():
            if choice.id == wanted:
                return choice
        return None

    def btw_model_is_unknown(self) -> bool:
        """``[btw] model`` names an id that no ``[model]`` or ``[[models]]`` entry has. Empty
        means the session model. When unknown, ``/btw`` falls back to the session model."""
        wanted = self.btw.model
        return bool(wanted) and all(choice.id != wanted for choice in self.model_choices())


COMPUTER_USE_OVERRIDE_ENV = "PI_COMPUTER_USE_CONFIG_JSON"


def _computer_use_override(
    environ: Mapping[str, str] | None,
) -> tuple[dict[str, Any] | None, str | None]:
    raw = (os.environ if environ is None else environ).get(COMPUTER_USE_OVERRIDE_ENV)
    if raw is None or not raw.strip():
        return None, None
    try:
        parsed = json.loads(raw)
    except ValueError:
        return None, f"{COMPUTER_USE_OVERRIDE_ENV} is not a valid JSON object, and it is ignored."
    if not isinstance(parsed, dict):
        return None, f"{COMPUTER_USE_OVERRIDE_ENV} is not a valid JSON object, and it is ignored."
    return parsed, None


def _merge_computer_use_override(
    data: dict[str, Any], override: dict[str, Any] | None
) -> tuple[dict[str, Any], tuple[str, ...]]:
    if override is None:
        return data, ()
    merged_data = dict(data)
    extra_notes: list[str] = []
    existing = merged_data.get("computer_use")
    if existing is None:
        cu_table: dict[str, Any] = {}
    elif isinstance(existing, dict):
        cu_table = dict(existing)
    else:
        extra_notes.append("computer_use in agent.toml is not a table, and it is ignored.")
        cu_table = {}
    for key, val in override.items():
        if not isinstance(key, str):
            continue
        if key in ("text_only", "overlay") and val is None:
            cu_table.pop(key, None)
        else:
            cu_table[key] = val
    merged_data["computer_use"] = cu_table
    return merged_data, tuple(extra_notes)


def load_config(
    home: Path | str | None = None, *, environ: Mapping[str, str] | None = None
) -> CliConfig:
    import tomllib

    agent_path = agent_config_path(home)
    if agent_path.is_file():
        data: dict[str, Any] = tomllib.loads(agent_path.read_text(encoding="utf-8"))
    else:
        legacy = legacy_config_path(home)
        data = tomllib.loads(legacy.read_text(encoding="utf-8")) if legacy.is_file() else {}

    override, override_note = _computer_use_override(environ)
    if not data and override is None and override_note is None:
        return CliConfig()

    merged_data, merge_notes = _merge_computer_use_override(data, override)
    cfg = _from_toml(merged_data)
    extra_notes = tuple(n for n in (*merge_notes, override_note) if n is not None)
    if extra_notes:
        cfg = replace(
            cfg,
            computer_use=replace(cfg.computer_use, notes=(*extra_notes, *cfg.computer_use.notes)),
            auto=replace(cfg.auto, notes=(*cfg.auto.notes, *extra_notes)),
        )
    return cfg


def api_key_getter(env_name: str | None, provider: str) -> Callable[[str], str | None] | None:
    """Build the ``get_api_key`` callback for a model of ``provider``.

    ``None`` when no ``env_name`` is configured. ``env_name`` is the key of ``provider`` only.
    Any other provider (e.g. a sub-agent routed elsewhere) gets ``None`` so its SDK falls back
    to its own standard env var (``ANTHROPIC_API_KEY`` ...) instead of receiving a credential
    meant for a different vendor.
    """
    if not env_name:
        return None

    def get_api_key(requested: str) -> str | None:
        if requested.casefold() != provider.casefold():
            return None
        return os.environ.get(env_name) or None

    return get_api_key


def make_get_api_key(
    config: CliConfig,
) -> Callable[[str], str | None] | None:
    """Build the ``get_api_key`` callback for the ``[model]`` default.

    ``None`` when no ``api_key_env`` is configured. ``api_key_env`` is the key of
    ``config.provider`` only (see ``api_key_getter``).
    """
    return api_key_getter(config.api_key_env, config.provider)


def config_problem(config: CliConfig, environ: Mapping[str, str] | None = None) -> str | None:
    """Why ``config`` cannot start a turn, as a sentence (``None``: nothing is missing).

    This looks at what the files say and uses no network: is a model set, and has the variable
    that holds its key a value? A key that the provider turns down is not found here. The
    scripted test LLM (``PI_USE_MOCK=1``) has no problem. The variable that the provider's SDK
    reads when it gets no key counts as a key too (``STANDARD_KEY_ENV``).
    """
    env = os.environ if environ is None else environ
    if env.get("PI_USE_MOCK") == "1":
        return None
    provider = config.provider.casefold()
    if provider == MOCK_PROVIDER:
        return NO_MODEL
    name = config.api_key_env
    if not name or env.get(name):
        return None
    standard = STANDARD_KEY_ENV.get(provider)
    if standard and env.get(standard):
        return None
    return f"The variable {name} has no value."


def _from_toml(data: dict[str, Any]) -> CliConfig:
    model = data.get("model") if isinstance(data.get("model"), dict) else {}
    skills = data.get("skills") if isinstance(data.get("skills"), dict) else {}
    agent = data.get("agent") if isinstance(data.get("agent"), dict) else {}
    prompt = data.get("prompt") if isinstance(data.get("prompt"), dict) else {}
    git = data.get("git") if isinstance(data.get("git"), dict) else {}
    extensions = data.get("extensions") if isinstance(data.get("extensions"), dict) else {}

    permission = data.get("permission", "ask")
    permission_note: str | None = None
    if not isinstance(permission, str) or permission not in _VALID_PERMISSION:
        permission_note = (
            'permission in agent.toml must be "ask", "auto" or "always-approve". '
            'The agent uses "ask".'
        )
        permission = "ask"
    thinking = data.get("thinking_level", "off")
    thinking_note: str | None = None
    if not isinstance(thinking, str) or thinking not in _VALID_THINKING:
        # No thinking, and the user is told. This was silent, so a typo looked like "off".
        thinking_note = (
            "thinking_level in agent.toml must be "
            + ", ".join(f'"{level}"' for level in _THINKING_LEVELS[:-1])
            + f' or "{_THINKING_LEVELS[-1]}". The agent uses "off".'
        )
        thinking = "off"
    max_turns = data.get("max_turns")
    if max_turns is not None:
        max_turns = int(max_turns)

    auto_compact_raw = data.get("auto_compact")
    auto_compact: bool | None = None
    compact_note: str | None = None
    if isinstance(auto_compact_raw, bool):
        auto_compact = auto_compact_raw
    elif auto_compact_raw is not None:
        compact_note = "auto_compact in agent.toml must be true or false, and it is ignored."

    auto_compact_window_raw = data.get("auto_compact_window")
    auto_compact_window: int | None = None
    compact_window_note: str | None = None
    if isinstance(auto_compact_window_raw, float) and auto_compact_window_raw.is_integer():
        auto_compact_window_raw = int(auto_compact_window_raw)
    if (
        isinstance(auto_compact_window_raw, int)
        and not isinstance(auto_compact_window_raw, bool)
        and 0 < auto_compact_window_raw <= MAX_CONTEXT_WINDOW
    ):
        auto_compact_window = auto_compact_window_raw
    elif auto_compact_window_raw is not None:
        compact_window_note = (
            "auto_compact_window in agent.toml must be a whole number of tokens from 1 to "
            f"{MAX_CONTEXT_WINDOW}, and it is ignored."
        )

    raw_paths = skills.get("paths") or skills.get("dirs") or []
    skills_dirs: tuple[str, ...] = ()
    if isinstance(raw_paths, list):
        skills_dirs = tuple(str(item) for item in raw_paths if str(item).strip())

    include_builtin_raw = skills.get("include_builtin")
    include_builtin_skills = True
    include_builtin_note: str | None = None
    if isinstance(include_builtin_raw, bool):
        include_builtin_skills = include_builtin_raw
    elif include_builtin_raw is not None:
        include_builtin_note = (
            "include_builtin in [skills] must be true or false, and it is ignored."
        )

    raw_disabled = skills.get("disabled") or []
    disabled_skills: tuple[str, ...] = ()
    disabled_skills_note: str | None = None
    if isinstance(raw_disabled, list):
        disabled_skills = tuple(str(item).strip() for item in raw_disabled if str(item).strip())
    elif raw_disabled is not None:
        disabled_skills_note = (
            "disabled in [skills] must be a list of skill names, and it is ignored."
        )

    supports_images_raw = model.get("supports_images")
    if supports_images_raw is None:
        supports_images_raw = data.get("supports_images")
    supports_images = bool(supports_images_raw) if supports_images_raw is not None else None

    # A ``context_window`` that cannot be used is dropped, and the user is told (``auto.notes``).
    window_notes: list[str] = []

    def _window(value: object, where: str) -> int | None:
        window, note = _context_window(value, where)
        if note is not None:
            window_notes.append(note)
        return window

    context_window_raw = model.get("context_window")
    if context_window_raw is None:
        context_window_raw = data.get("context_window")
    context_window = _window(context_window_raw, "[model]")

    reasoning_raw = model.get("reasoning")
    if reasoning_raw is None:
        reasoning_raw = data.get("reasoning")
    reasoning = _as_bool(reasoning_raw, False) if reasoning_raw is not None else None

    format_notes: list[str] = []

    def _model_thinking_format(value: object, where: str) -> ThinkingFormat | None:
        fmt, note = _thinking_format(value, where)
        if note is not None:
            format_notes.append(note)
        return fmt

    thinking_format_raw = model.get("thinking_format")
    if thinking_format_raw is None:
        thinking_format_raw = data.get("thinking_format")
    thinking_format = _model_thinking_format(thinking_format_raw, "[model]")

    def _model_replay_reasoning(value: object, where: str) -> bool | None:
        replay, note = _replay_reasoning(value, where)
        if note is not None:
            format_notes.append(note)
        return replay

    replay_reasoning_raw = model.get("replay_reasoning")
    if replay_reasoning_raw is None:
        replay_reasoning_raw = data.get("replay_reasoning")
    replay_reasoning = _model_replay_reasoning(replay_reasoning_raw, "[model]")

    def _model_stream_chunk_timeout(value: object, where: str) -> float | None:
        seconds, note = _stream_chunk_timeout(value, where)
        if note is not None:
            format_notes.append(note)
        return seconds

    # A key of this release: it has no older place at the top of the file.
    stream_chunk_timeout_seconds = _model_stream_chunk_timeout(
        model.get("stream_chunk_timeout_seconds"), "[model]"
    )

    def _model_tokenizer(value: object, where: str) -> str | None:
        name, note = _tokenizer(value, where)
        if note is not None:
            format_notes.append(note)
        return name

    tokenizer = _model_tokenizer(model.get("tokenizer"), "[model]")

    agent_command = agent.get("command")
    if agent_command is not None:
        agent_command = str(agent_command).strip() or None

    def _optional_str(value: object) -> str | None:
        if value is None:
            return None
        text = str(value).strip()
        return text or None

    raw_trusted = extensions.get("trusted_projects")
    trusted_projects: tuple[str, ...] = ()
    if isinstance(raw_trusted, list):
        trusted_projects = tuple(str(item).strip() for item in raw_trusted if str(item).strip())

    models: list[ModelChoice] = []
    raw_models = data.get("models")
    if isinstance(raw_models, list):
        for item in raw_models:
            if not isinstance(item, dict):
                continue
            model_id = _optional_str(item.get("id") or item.get("model_id"))
            if model_id is None:
                continue
            images = item.get("supports_images")
            models.append(
                ModelChoice(
                    id=model_id,
                    name=_optional_str(item.get("name")),
                    provider=_optional_str(item.get("provider")),
                    base_url=_optional_str(item.get("base_url")),
                    api_key_env=_optional_str(item.get("api_key_env")),
                    supports_images=bool(images) if images is not None else None,
                    context_window=_window(
                        item.get("context_window"), f'the "{model_id}" entry of [[models]]'
                    ),
                    thinking_format=_model_thinking_format(
                        item.get("thinking_format"), f'the "{model_id}" entry of [[models]]'
                    ),
                    replay_reasoning=_model_replay_reasoning(
                        item.get("replay_reasoning"), f'the "{model_id}" entry of [[models]]'
                    ),
                    stream_chunk_timeout_seconds=_model_stream_chunk_timeout(
                        item.get("stream_chunk_timeout_seconds"),
                        f'the "{model_id}" entry of [[models]]',
                    ),
                    tokenizer=_model_tokenizer(
                        item.get("tokenizer"), f'the "{model_id}" entry of [[models]]'
                    ),
                )
            )

    auto = _auto_config(data.get("auto"))
    leading_notes = [
        note
        for note in (
            permission_note,
            thinking_note,
            *window_notes,
            *format_notes,
            compact_note,
            compact_window_note,
            include_builtin_note,
            disabled_skills_note,
        )
        if note is not None
    ]
    if leading_notes:
        auto = replace(auto, notes=(*leading_notes, *auto.notes))
    codemode = _codemode_config(data.get("codemode"))
    if codemode.notes:
        auto = replace(auto, notes=(*auto.notes, *codemode.notes))
    btw = _btw_config(data.get("btw"))
    if btw.notes:
        auto = replace(auto, notes=(*auto.notes, *btw.notes))
    advisor = _advisor_config(data.get("advisor"))
    if advisor.notes:
        auto = replace(auto, notes=(*auto.notes, *advisor.notes))
    swarm = _swarm_config(data.get("swarm"))
    if swarm.notes:
        auto = replace(auto, notes=(*auto.notes, *swarm.notes))
    task = _task_tool_config(data.get("task"))
    if task.notes:
        auto = replace(auto, notes=(*auto.notes, *task.notes))
    bash_timeout_seconds, bash_notes = _bash_timeout_seconds(data.get("bash"))
    if bash_notes:
        auto = replace(auto, notes=(*auto.notes, *bash_notes))
    memory = _memory_config(data.get("memory"))
    if memory.notes:
        auto = replace(auto, notes=(*auto.notes, *memory.notes))
    mcp_apps, mcp_apps_notes = _mcp_apps_enabled(data.get("mcp_apps"))
    if mcp_apps_notes:
        auto = replace(auto, notes=(*auto.notes, *mcp_apps_notes))
    intelligent_ui, iui_notes = _intelligent_ui_enabled(data.get("intelligent_ui"))
    if iui_notes:
        auto = replace(auto, notes=(*auto.notes, *iui_notes))
    post_edit_checks = _post_edit_checks_config(data.get("post_edit_checks"))
    if post_edit_checks.notes:
        auto = replace(auto, notes=(*auto.notes, *post_edit_checks.notes))
    pdd_kit = _pdd_kit_config(data.get("pdd_kit"))
    if pdd_kit.notes:
        auto = replace(auto, notes=(*auto.notes, *pdd_kit.notes))
    computer_use = _computer_use_config(data.get("computer_use"))
    if computer_use.notes:
        auto = replace(auto, notes=(*auto.notes, *computer_use.notes))

    config = CliConfig(
        permission=permission,  # type: ignore[arg-type]
        provider=str(model.get("provider") or data.get("provider") or MOCK_PROVIDER),
        model_id=str(model.get("id") or model.get("model_id") or data.get("model_id") or "mock"),
        base_url=model.get("base_url") or data.get("base_url"),
        thinking_level=thinking,  # type: ignore[arg-type]
        max_turns=max_turns,
        auto_compact=auto_compact,
        auto_compact_window=auto_compact_window,
        api_key_env=model.get("api_key_env") or data.get("api_key_env"),
        supports_images=supports_images,
        context_window=context_window,
        reasoning=reasoning,
        thinking_format=thinking_format,
        replay_reasoning=replay_reasoning,
        stream_chunk_timeout_seconds=stream_chunk_timeout_seconds,
        tokenizer=tokenizer,
        skills_dirs=skills_dirs,
        include_builtin_skills=include_builtin_skills,
        disabled_skills=disabled_skills,
        agent_command=agent_command,
        no_context_files=bool(prompt.get("no_context_files", False)),
        custom_system_prompt=_optional_str(prompt.get("custom_system_prompt")),
        custom_system_prompt_file=_optional_str(prompt.get("custom_system_prompt_file")),
        append_system_prompt=_optional_str(prompt.get("append_system_prompt")),
        append_system_prompt_file=_optional_str(prompt.get("append_system_prompt_file")),
        context_files_hint_bytes=max(0, _as_int(prompt.get("context_files_hint_bytes"), 8192)),
        git_enabled=_as_bool(git.get("enabled"), True),
        git_timeout_seconds=_as_float(git.get("timeout_seconds"), 2.0),
        git_max_status_lines=_as_int(git.get("max_status_lines"), 40),
        trust_project_extensions=_as_bool(extensions.get("trust_project_extensions"), False),
        trusted_projects=trusted_projects,
        default_project_trust=_default_project_trust(extensions.get("default_project_trust")),
        models=tuple(models),
        bash_timeout_seconds=bash_timeout_seconds,
        auto=auto,
        codemode=codemode,
        btw=btw,
        advisor=advisor,
        swarm=swarm,
        mcp_apps=mcp_apps,
        intelligent_ui=intelligent_ui,
        task=task,
        memory=memory,
        post_edit_checks=post_edit_checks,
        pdd_kit=pdd_kit,
        computer_use=computer_use,
    )
    if config.auto_model_is_unknown():
        note = (
            f'model in [auto] is "{auto.model}", which is not the id of a model in [model] or '
            "[[models]]. The model step cannot run, and Auto asks about every command that the "
            "rules cannot prove."
        )
        config = replace(config, auto=replace(config.auto, notes=(*config.auto.notes, note)))
    if config.advisor.model and config.advisor_choice() is None:
        note = (
            f'model in [advisor] is "{advisor.model}", which is not the id of a model in '
            "[model] or [[models]]. The advisor tool is off."
        )
        config = replace(
            config,
            advisor=replace(config.advisor, notes=(*config.advisor.notes, note)),
            auto=replace(config.auto, notes=(*config.auto.notes, note)),
        )
    if config.btw_model_is_unknown():
        note = (
            f'model in [btw] is "{btw.model}", which is not the id of a model in [model] or '
            "[[models]]. /btw falls back to the session model."
        )
        config = replace(
            config,
            btw=replace(config.btw, notes=(*config.btw.notes, note)),
            auto=replace(config.auto, notes=(*config.auto.notes, note)),
        )
    return config


_AUTO_KEYS = frozenset(
    {
        "classifier",
        "model",
        "timeout_seconds",
        "extra_roots",
        "protected",
        "bash_timeout_seconds",
        "bash_max_output_mb",
    }
)


def _auto_config(value: object) -> AutoConfig:
    """The ``[auto]`` table. A value that cannot be used is dropped, and ``notes`` names it.

    Dropping is the safe side for what loosens Auto (a folder in ``extra_roots``, a limit). What
    tightens Auto (an entry of ``protected``) is not dropped silently: it goes to ``problems``,
    and Auto asks about every call until the file is right.
    """
    if value is None:
        return AutoConfig()
    if not isinstance(value, dict):
        return AutoConfig(notes=("auto in agent.toml is not a table, and it is ignored.",))
    notes: list[str] = []
    problems: list[str] = []
    for key in value:
        if key not in _AUTO_KEYS:
            notes.append(f'The key "{key}" in [auto] is not known, and it is ignored.')

    # A value that is not one of the two names is read as "rules": the side that sends nothing
    # to a model.
    classifier: AutoClassifier = "model"
    raw_classifier = value.get("classifier")
    if raw_classifier is not None:
        name = raw_classifier.strip().lower() if isinstance(raw_classifier, str) else ""
        if name in ("model", "rules"):
            classifier = name  # type: ignore[assignment]
        else:
            classifier = "rules"
            notes.append('classifier in [auto] must be "rules" or "model". Auto uses "rules".')

    judge = ""
    raw_model = value.get("model")
    if raw_model is not None:
        if isinstance(raw_model, str):
            judge = raw_model.strip()
        else:
            notes.append(
                "model in [auto] must be the id of a model of this file, as text. Auto uses the "
                "model of the session."
            )

    model_timeout = DEFAULT_AUTO_MODEL_TIMEOUT_SECONDS
    thinking_timeout = DEFAULT_AUTO_THINKING_TIMEOUT_SECONDS
    raw_model_timeout = value.get("timeout_seconds")
    if raw_model_timeout is not None:
        if (
            isinstance(raw_model_timeout, (int, float))
            and not isinstance(raw_model_timeout, bool)
            and 0 < raw_model_timeout <= MAX_AUTO_MODEL_TIMEOUT_SECONDS
        ):
            model_timeout = thinking_timeout = float(raw_model_timeout)
        else:
            notes.append(
                "timeout_seconds in [auto] must be a number above 0 and not above "
                f"{int(MAX_AUTO_MODEL_TIMEOUT_SECONDS)}. "
                f"Auto uses {DEFAULT_AUTO_MODEL_TIMEOUT_SECONDS:g} seconds."
            )

    extra_roots: list[str] = []
    raw_roots = value.get("extra_roots")
    if isinstance(raw_roots, list):
        for item in raw_roots:
            if isinstance(item, str) and item.strip():
                extra_roots.append(os.path.expanduser(item.strip()))
            else:
                notes.append(
                    "An entry of extra_roots in [auto] is not a folder, and it is ignored."
                )
    elif raw_roots is not None:
        notes.append("extra_roots in [auto] must be a list of folders, and it is ignored.")

    protected: list[str] = []
    raw_protected = value.get("protected")
    if isinstance(raw_protected, list):
        for item in raw_protected:
            if not isinstance(item, str):
                problems.append("An entry of protected in [auto] is not text.")
            elif item.strip():
                protected.append(os.path.expanduser(item.strip()))
            else:
                notes.append("An entry of protected in [auto] is empty, and it is ignored.")
    elif raw_protected is not None:
        problems.append("protected in [auto] must be a list of globs.")

    timeout = DEFAULT_AUTO_BASH_TIMEOUT_SECONDS
    raw_timeout = value.get("bash_timeout_seconds")
    if raw_timeout is not None:
        if (
            isinstance(raw_timeout, (int, float))
            and not isinstance(raw_timeout, bool)
            and 0 < raw_timeout <= MAX_TIMEOUT_SECONDS
        ):
            timeout = float(raw_timeout)
        else:
            notes.append(
                "bash_timeout_seconds in [auto] must be a number above 0 and not above "
                f"{int(MAX_TIMEOUT_SECONDS)}. "
                f"Auto uses {DEFAULT_AUTO_BASH_TIMEOUT_SECONDS:g} seconds."
            )

    max_output_mb = DEFAULT_AUTO_BASH_MAX_OUTPUT_MB
    raw_output = value.get("bash_max_output_mb")
    if raw_output is not None:
        if isinstance(raw_output, int) and not isinstance(raw_output, bool) and raw_output >= 1:
            max_output_mb = raw_output
        else:
            notes.append(
                "bash_max_output_mb in [auto] must be a whole number of 1 or more. "
                f"Auto uses {DEFAULT_AUTO_BASH_MAX_OUTPUT_MB} MB."
            )

    return AutoConfig(
        classifier=classifier,
        model=judge,
        timeout_seconds=model_timeout,
        thinking_timeout_seconds=thinking_timeout,
        extra_roots=tuple(extra_roots),
        protected=tuple(protected),
        bash_timeout_seconds=timeout,
        bash_max_output_mb=max_output_mb,
        notes=tuple(notes),
        problems=tuple(problems),
    )


_CODEMODE_KEYS = frozenset(
    {
        "enabled",
        "mode",
        "defer_mcp",
        "require_approval",
        "timeout_seconds",
        "max_tool_calls",
        "max_output_kb",
    }
)


def _codemode_config(value: object) -> CodemodeConfig:
    """The ``[codemode]`` table. Invalid entries fall back to defaults and record ``notes``."""
    if value is None:
        return CodemodeConfig()
    if not isinstance(value, dict):
        return CodemodeConfig(notes=("codemode in agent.toml is not a table, and it is ignored.",))
    notes: list[str] = []
    for key in value:
        if key not in _CODEMODE_KEYS:
            notes.append(f'The key "{key}" in [codemode] is not known, and it is ignored.')

    def _bool_opt(name: str, default: bool) -> bool:
        raw = value.get(name)
        if raw is None:
            return default
        if isinstance(raw, bool):
            return raw
        notes.append(
            f"{name} in [codemode] must be true or false. The agent uses "
            f"{'true' if default else 'false'}."
        )
        return default

    enabled = _bool_opt("enabled", True)
    defer_mcp = _bool_opt("defer_mcp", True)
    require_approval = _bool_opt("require_approval", True)

    mode: CodemodeMode = "hybrid"
    raw_mode = value.get("mode")
    if raw_mode is not None:
        normalized = raw_mode.strip().lower() if isinstance(raw_mode, str) else ""
        if normalized in _VALID_CODEMODE_MODES:
            mode = normalized  # type: ignore[assignment]
        else:
            notes.append('mode in [codemode] must be "hybrid" or "only". The agent uses "hybrid".')

    timeout_seconds = DEFAULT_CODEMODE_TIMEOUT_SECONDS
    raw_timeout = value.get("timeout_seconds")
    if raw_timeout is not None:
        if (
            isinstance(raw_timeout, (int, float))
            and not isinstance(raw_timeout, bool)
            and MIN_CODEMODE_TIMEOUT_SECONDS <= float(raw_timeout) <= MAX_CODEMODE_TIMEOUT_SECONDS
        ):
            timeout_seconds = float(raw_timeout)
        else:
            notes.append(
                f"timeout_seconds in [codemode] must be a number from "
                f"{int(MIN_CODEMODE_TIMEOUT_SECONDS)} to {int(MAX_CODEMODE_TIMEOUT_SECONDS)}. "
                f"The agent uses {DEFAULT_CODEMODE_TIMEOUT_SECONDS:g} seconds."
            )

    max_tool_calls = DEFAULT_CODEMODE_MAX_TOOL_CALLS
    raw_calls = value.get("max_tool_calls")
    if raw_calls is not None:
        if (
            isinstance(raw_calls, int)
            and not isinstance(raw_calls, bool)
            and MIN_CODEMODE_MAX_TOOL_CALLS <= raw_calls <= MAX_CODEMODE_MAX_TOOL_CALLS
        ):
            max_tool_calls = raw_calls
        else:
            notes.append(
                f"max_tool_calls in [codemode] must be a whole number from "
                f"{MIN_CODEMODE_MAX_TOOL_CALLS} to {MAX_CODEMODE_MAX_TOOL_CALLS}. "
                f"The agent uses {DEFAULT_CODEMODE_MAX_TOOL_CALLS}."
            )

    max_output_kb = DEFAULT_CODEMODE_MAX_OUTPUT_KB
    raw_output_kb = value.get("max_output_kb")
    if raw_output_kb is not None:
        if (
            isinstance(raw_output_kb, int)
            and not isinstance(raw_output_kb, bool)
            and MIN_CODEMODE_MAX_OUTPUT_KB <= raw_output_kb <= MAX_CODEMODE_MAX_OUTPUT_KB
        ):
            max_output_kb = raw_output_kb
        else:
            notes.append(
                f"max_output_kb in [codemode] must be a whole number from "
                f"{MIN_CODEMODE_MAX_OUTPUT_KB} to {MAX_CODEMODE_MAX_OUTPUT_KB}. "
                f"The agent uses {DEFAULT_CODEMODE_MAX_OUTPUT_KB} KB."
            )

    return CodemodeConfig(
        enabled=enabled,
        mode=mode,
        defer_mcp=defer_mcp,
        require_approval=require_approval,
        timeout_seconds=timeout_seconds,
        max_tool_calls=max_tool_calls,
        max_output_kb=max_output_kb,
        notes=tuple(notes),
    )


_BTW_KEYS = frozenset({"model", "thinking", "timeout_seconds"})


def _btw_config(value: object) -> BtwConfig:
    """The ``[btw]`` table. Invalid entries fall back to defaults and record ``notes``."""
    if value is None:
        return BtwConfig()
    if not isinstance(value, dict):
        return BtwConfig(notes=("btw in agent.toml is not a table, and it is ignored.",))
    notes: list[str] = []
    for key in value:
        if key not in _BTW_KEYS:
            notes.append(f'The key "{key}" in [btw] is not known, and it is ignored.')

    model = ""
    raw_model = value.get("model")
    if raw_model is not None:
        if isinstance(raw_model, str):
            model = raw_model.strip()
        else:
            notes.append("model in [btw] must be a string. The agent uses the session model.")

    thinking: BtwThinkingMode = "off"
    raw_thinking = value.get("thinking")
    if raw_thinking is not None:
        normalized = raw_thinking.strip().lower() if isinstance(raw_thinking, str) else ""
        if normalized in _VALID_BTW_THINKING:
            thinking = normalized  # type: ignore[assignment]
        else:
            notes.append('thinking in [btw] must be "off" or "inherit". The agent uses "off".')

    timeout_seconds = DEFAULT_BTW_TIMEOUT_SECONDS
    raw_timeout = value.get("timeout_seconds")
    if raw_timeout is not None:
        if (
            isinstance(raw_timeout, (int, float))
            and not isinstance(raw_timeout, bool)
            and MIN_BTW_TIMEOUT_SECONDS <= float(raw_timeout) <= MAX_BTW_TIMEOUT_SECONDS
        ):
            timeout_seconds = float(raw_timeout)
        else:
            notes.append(
                f"timeout_seconds in [btw] must be a number from "
                f"{int(MIN_BTW_TIMEOUT_SECONDS)} to {int(MAX_BTW_TIMEOUT_SECONDS)}. "
                f"The agent uses {DEFAULT_BTW_TIMEOUT_SECONDS:g} seconds."
            )

    return BtwConfig(
        model=model,
        thinking=thinking,
        timeout_seconds=timeout_seconds,
        notes=tuple(notes),
    )


def _mcp_apps_enabled(value: object) -> tuple[bool, tuple[str, ...]]:
    """``enabled`` of the ``[mcp_apps]`` table (off by default), and what is wrong with it.
    ``pi-rust`` reads the same table."""
    if value is None:
        return False, ()
    if not isinstance(value, dict):
        return False, ("mcp_apps in agent.toml is not a table, and it is ignored.",)
    notes = [
        f'The key "{key}" in [mcp_apps] is not known, and it is ignored.'
        for key in value
        if key != "enabled"
    ]
    enabled = value.get("enabled", False)
    if not isinstance(enabled, bool):
        notes.append("enabled in [mcp_apps] must be true or false. MCP Apps are off.")
        enabled = False
    return enabled, tuple(notes)


def _intelligent_ui_enabled(value: object) -> tuple[bool, tuple[str, ...]]:
    """``enabled`` of the ``[intelligent_ui]`` table (off by default), and what is wrong with it.
    ``pi-rust`` reads the same table."""
    if value is None:
        return False, ()
    if not isinstance(value, dict):
        return False, ("intelligent_ui in agent.toml is not a table, and it is ignored.",)
    notes = [
        f'The key "{key}" in [intelligent_ui] is not known, and it is ignored.'
        for key in value
        if key != "enabled"
    ]
    enabled = value.get("enabled", False)
    if not isinstance(enabled, bool):
        notes.append("enabled in [intelligent_ui] must be true or false. Intelligent UI is off.")
        enabled = False
    return enabled, tuple(notes)


_SWARM_KEYS = frozenset({"enabled", "workers", "max_workers", "rounds", "timeout_seconds"})


def _swarm_int(
    value: dict[str, Any], key: str, default: int, low: int, high: int, notes: list[str]
) -> int:
    raw = value.get(key)
    if raw is None:
        return default
    if isinstance(raw, int) and not isinstance(raw, bool) and low <= raw <= high:
        return raw
    notes.append(
        f"{key} in [swarm] must be a whole number from {low} to {high}. The swarm uses {default}."
    )
    return default


def _swarm_config(value: object) -> SwarmConfig:
    """The ``[swarm]`` table. Invalid entries fall back to defaults and record ``notes``."""
    if value is None:
        return SwarmConfig()
    if not isinstance(value, dict):
        return SwarmConfig(notes=("swarm in agent.toml is not a table, and it is ignored.",))
    notes: list[str] = []
    for key in value:
        if key == "prefer":
            notes.append(
                'The key "prefer" in [swarm] was removed, and it is ignored. To turn on swarm '
                "mode, type /swarm on or /swarm <job>."
            )
        elif key not in _SWARM_KEYS:
            notes.append(f'The key "{key}" in [swarm] is not known, and it is ignored.')
    raw_enabled = value.get("enabled")
    enabled = raw_enabled is True
    if raw_enabled is not None and not isinstance(raw_enabled, bool):
        notes.append("enabled in [swarm] must be true or false. The swarm uses false.")
    max_workers = _swarm_int(
        value, "max_workers", MAX_SWARM_WORKERS, 1, MAX_SWARM_WORKERS_LIMIT, notes
    )
    default_workers = min(DEFAULT_SWARM_WORKERS, max_workers)
    workers = _swarm_int(value, "workers", default_workers, 1, max_workers, notes)
    rounds = _swarm_int(value, "rounds", DEFAULT_SWARM_ROUNDS, 0, MAX_SWARM_ROUNDS, notes)
    timeout = DEFAULT_SWARM_TIMEOUT_SECONDS
    raw_timeout = value.get("timeout_seconds")
    if raw_timeout is not None:
        if (
            isinstance(raw_timeout, (int, float))
            and not isinstance(raw_timeout, bool)
            and raw_timeout > 0
        ):
            timeout = float(raw_timeout)
        else:
            notes.append(
                "timeout_seconds in [swarm] must be a number above 0. "
                f"The swarm uses {DEFAULT_SWARM_TIMEOUT_SECONDS:g}."
            )
    return SwarmConfig(
        enabled=enabled,
        workers=workers,
        max_workers=max_workers,
        rounds=rounds,
        timeout_seconds=timeout,
        notes=tuple(notes),
    )


def _task_tool_config(value: object) -> TaskToolConfig:
    """The ``[task]`` table: only ``enabled``."""
    if value is None:
        return TaskToolConfig()
    if not isinstance(value, dict):
        return TaskToolConfig(notes=("task in agent.toml is not a table, and it is ignored.",))
    notes = [
        f'The key "{key}" in [task] is not known, and it is ignored.'
        for key in value
        if key != "enabled"
    ]
    raw = value.get("enabled")
    enabled = True
    if isinstance(raw, bool):
        enabled = raw
    elif raw is not None:
        notes.append("enabled in [task] must be true or false. The task tool stays on.")
    return TaskToolConfig(enabled=enabled, notes=tuple(notes))


def _bash_timeout_seconds(value: object) -> tuple[float | None, tuple[str, ...]]:
    """The ``[bash]`` table: ``timeout_seconds``, and the notes about what cannot be used.

    ``0`` in the file is ``None``, no limit."""
    default = DEFAULT_BASH_TIMEOUT_SECONDS
    if value is None:
        return default, ()
    if not isinstance(value, dict):
        return default, ("bash in agent.toml is not a table, and it is ignored.",)
    notes = [
        f'The key "{key}" in [bash] is not known, and it is ignored.'
        for key in value
        if key != "timeout_seconds"
    ]
    raw = value.get("timeout_seconds")
    if raw is None:
        return default, tuple(notes)
    if (
        isinstance(raw, (int, float))
        and not isinstance(raw, bool)
        and 0 <= raw <= MAX_TIMEOUT_SECONDS
    ):
        return float(raw) or None, tuple(notes)
    notes.append(
        "timeout_seconds in [bash] must be 0 (no limit) or a number not above "
        f"{int(MAX_TIMEOUT_SECONDS)}. The agent uses {default:g} seconds."
    )
    return default, tuple(notes)


def _memory_config(value: object) -> MemoryConfig:
    """The ``[memory]`` table: ``remember`` and ``search_sessions``."""
    if value is None:
        return MemoryConfig()
    if not isinstance(value, dict):
        return MemoryConfig(notes=("memory in agent.toml is not a table, and it is ignored.",))
    defaults = {"remember": True, "search_sessions": False}
    notes = [
        f'The key "{key}" in [memory] is not known, and it is ignored.'
        for key in value
        if key not in defaults
    ]
    flags = dict(defaults)
    for key, default in defaults.items():
        raw = value.get(key)
        if isinstance(raw, bool):
            flags[key] = raw
        elif raw is not None:
            stays = "on" if default else "off"
            notes.append(f"{key} in [memory] must be true or false. It stays {stays}.")
    return MemoryConfig(**flags, notes=tuple(notes))


_ADVISOR_KEYS = frozenset({"model", "thinking", "max_calls_per_turn", "timeout_seconds"})


def _advisor_config(value: object) -> AdvisorConfig:
    """The ``[advisor]`` table. Invalid entries fall back to defaults and record ``notes``."""
    if value is None:
        return AdvisorConfig()
    if not isinstance(value, dict):
        return AdvisorConfig(notes=("advisor in agent.toml is not a table, and it is ignored.",))
    notes: list[str] = []
    for key in value:
        if key not in _ADVISOR_KEYS:
            notes.append(f'The key "{key}" in [advisor] is not known, and it is ignored.')

    model = ""
    raw_model = value.get("model")
    if raw_model is not None:
        if isinstance(raw_model, str):
            model = raw_model.strip()
        else:
            notes.append("model in [advisor] must be a string. The advisor tool is off.")

    thinking: ThinkingLevel = "off"
    raw_thinking = value.get("thinking")
    if raw_thinking is not None:
        normalized = raw_thinking.strip().lower() if isinstance(raw_thinking, str) else ""
        if normalized in _VALID_THINKING:
            thinking = normalized  # type: ignore[assignment]
        else:
            notes.append(
                "thinking in [advisor] must be one of "
                + ", ".join(f'"{level}"' for level in _THINKING_LEVELS)
                + '. The advisor uses "off".'
            )

    max_calls = DEFAULT_ADVISOR_MAX_CALLS_PER_TURN
    raw_max = value.get("max_calls_per_turn")
    if raw_max is not None:
        if (
            isinstance(raw_max, int)
            and not isinstance(raw_max, bool)
            and 1 <= raw_max <= MAX_ADVISOR_MAX_CALLS_PER_TURN
        ):
            max_calls = raw_max
        else:
            notes.append(
                f"max_calls_per_turn in [advisor] must be a whole number from 1 to "
                f"{MAX_ADVISOR_MAX_CALLS_PER_TURN}. The agent uses "
                f"{DEFAULT_ADVISOR_MAX_CALLS_PER_TURN}."
            )

    timeout_seconds = DEFAULT_ADVISOR_TIMEOUT_SECONDS
    raw_timeout = value.get("timeout_seconds")
    if raw_timeout is not None:
        if (
            isinstance(raw_timeout, (int, float))
            and not isinstance(raw_timeout, bool)
            and MIN_BTW_TIMEOUT_SECONDS <= float(raw_timeout) <= MAX_BTW_TIMEOUT_SECONDS
        ):
            timeout_seconds = float(raw_timeout)
        else:
            notes.append(
                f"timeout_seconds in [advisor] must be a number from "
                f"{int(MIN_BTW_TIMEOUT_SECONDS)} to {int(MAX_BTW_TIMEOUT_SECONDS)}. "
                f"The agent uses {DEFAULT_ADVISOR_TIMEOUT_SECONDS:g} seconds."
            )

    return AdvisorConfig(
        model=model,
        thinking=thinking,
        max_calls_per_turn=max_calls,
        timeout_seconds=timeout_seconds,
        notes=tuple(notes),
    )


_POST_EDIT_CHECKS_KEYS = frozenset({"enabled", "commands", "timeout_seconds", "max_output_bytes"})


def _post_edit_checks_config(value: object) -> PostEditChecksConfig:
    """The ``[post_edit_checks]`` table. Invalid entries fall back to defaults and record
    ``notes``; ``pi-rust`` reads it with the same notes (``read_post_edit_checks``)."""
    if value is None:
        return PostEditChecksConfig()
    if not isinstance(value, dict):
        return PostEditChecksConfig(
            notes=("post_edit_checks in agent.toml is not a table, and it is ignored.",)
        )
    notes: list[str] = []
    for key in value:
        if key not in _POST_EDIT_CHECKS_KEYS:
            notes.append(f'The key "{key}" in [post_edit_checks] is not known, and it is ignored.')

    enabled = False
    raw_enabled = value.get("enabled")
    if raw_enabled is not None:
        if isinstance(raw_enabled, bool):
            enabled = raw_enabled
        else:
            notes.append("enabled in [post_edit_checks] must be true or false. The checks are off.")

    commands: list[PostEditCheck] = []
    raw_commands = value.get("commands")
    if raw_commands is not None:
        if not isinstance(raw_commands, list):
            notes.append(
                "commands in [post_edit_checks] must be a list of tables "
                "([[post_edit_checks.commands]]), and it is ignored."
            )
            raw_commands = []
        for number, entry in enumerate(raw_commands, start=1):
            files = entry.get("files") if isinstance(entry, dict) else None
            command = entry.get("command") if isinstance(entry, dict) else None
            if (
                isinstance(files, str)
                and files.strip()
                and isinstance(command, str)
                and command.strip()
            ):
                commands.append(PostEditCheck(files=files.strip(), command=command.strip()))
            else:
                notes.append(
                    f"Entry {number} of [[post_edit_checks.commands]] needs the strings files "
                    "and command, and it is ignored."
                )

    timeout_seconds = DEFAULT_POST_EDIT_TIMEOUT_SECONDS
    raw_timeout = value.get("timeout_seconds")
    if raw_timeout is not None:
        if (
            isinstance(raw_timeout, (int, float))
            and not isinstance(raw_timeout, bool)
            and MIN_POST_EDIT_TIMEOUT_SECONDS <= float(raw_timeout) <= MAX_POST_EDIT_TIMEOUT_SECONDS
        ):
            timeout_seconds = float(raw_timeout)
        else:
            notes.append(
                f"timeout_seconds in [post_edit_checks] must be a number from "
                f"{int(MIN_POST_EDIT_TIMEOUT_SECONDS)} to {int(MAX_POST_EDIT_TIMEOUT_SECONDS)}. "
                f"The agent uses {DEFAULT_POST_EDIT_TIMEOUT_SECONDS:g} seconds."
            )

    max_output_bytes = DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES
    raw_max = value.get("max_output_bytes")
    if raw_max is not None:
        if (
            isinstance(raw_max, int)
            and not isinstance(raw_max, bool)
            and MIN_POST_EDIT_MAX_OUTPUT_BYTES <= raw_max <= MAX_POST_EDIT_MAX_OUTPUT_BYTES
        ):
            max_output_bytes = raw_max
        else:
            notes.append(
                f"max_output_bytes in [post_edit_checks] must be a whole number from "
                f"{MIN_POST_EDIT_MAX_OUTPUT_BYTES} to {MAX_POST_EDIT_MAX_OUTPUT_BYTES}. "
                f"The agent uses {DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES}."
            )

    return PostEditChecksConfig(
        enabled=enabled,
        commands=tuple(commands),
        timeout_seconds=timeout_seconds,
        max_output_bytes=max_output_bytes,
        notes=tuple(notes),
    )


_PDD_KIT_KEYS = frozenset({"enabled", "command", "timeout_seconds", "mcp", "pldb"})


def _pdd_kit_config(value: object) -> PddKitConfig:
    """The ``[pdd_kit]`` table. Invalid entries fall back to defaults and record ``notes``;
    ``pi-rust`` reads it with the same notes (``read_pdd_kit``)."""
    if value is None:
        return PddKitConfig()
    if not isinstance(value, dict):
        return PddKitConfig(notes=("pdd_kit in agent.toml is not a table, and it is ignored.",))
    notes: list[str] = []
    for key in value:
        if key not in _PDD_KIT_KEYS:
            notes.append(f'The key "{key}" in [pdd_kit] is not known, and it is ignored.')

    enabled = False
    raw_enabled = value.get("enabled")
    if raw_enabled is not None:
        if isinstance(raw_enabled, bool):
            enabled = raw_enabled
        else:
            notes.append("enabled in [pdd_kit] must be true or false. The PDD Kit bridge is off.")

    mcp = True
    raw_mcp = value.get("mcp")
    if raw_mcp is not None:
        if isinstance(raw_mcp, bool):
            mcp = raw_mcp
        else:
            notes.append(
                "mcp in [pdd_kit] must be true or false. The agent starts the PDD Kit MCP server."
            )

    pldb = False
    raw_pldb = value.get("pldb")
    if raw_pldb is not None:
        if isinstance(raw_pldb, bool):
            pldb = raw_pldb
        else:
            notes.append("pldb in [pdd_kit] must be true or false. The paper search (pldb) is off.")

    command = DEFAULT_PDD_KIT_COMMAND
    raw_command = value.get("command")
    if raw_command is not None:
        if isinstance(raw_command, str) and raw_command.strip().startswith(("/", "~/")):
            command = raw_command.strip()
        else:
            notes.append(
                "command in [pdd_kit] must be an absolute path or a path that starts with ~/. "
                f"The agent uses {DEFAULT_PDD_KIT_COMMAND}."
            )

    timeout_seconds = DEFAULT_PDD_KIT_TIMEOUT_SECONDS
    raw_timeout = value.get("timeout_seconds")
    if raw_timeout is not None:
        if (
            isinstance(raw_timeout, (int, float))
            and not isinstance(raw_timeout, bool)
            and MIN_PDD_KIT_TIMEOUT_SECONDS <= float(raw_timeout) <= MAX_PDD_KIT_TIMEOUT_SECONDS
        ):
            timeout_seconds = float(raw_timeout)
        else:
            notes.append(
                f"timeout_seconds in [pdd_kit] must be a number from "
                f"{int(MIN_PDD_KIT_TIMEOUT_SECONDS)} to {int(MAX_PDD_KIT_TIMEOUT_SECONDS)}. "
                f"The agent uses {int(DEFAULT_PDD_KIT_TIMEOUT_SECONDS)} seconds."
            )

    return PddKitConfig(
        enabled=enabled,
        command=command,
        timeout_seconds=timeout_seconds,
        mcp=mcp,
        pldb=pldb,
        notes=tuple(notes),
    )


_COMPUTER_USE_KEYS = frozenset(
    {
        "enabled",
        "command",
        "socket",
        "direct",
        "permission_mode",
        "capability_manifest",
        "approve_capability_manifest",
        "text_only",
        "overlay",
        "native_wayland",
        "telemetry",
        "exposure",
        "startup_timeout_seconds",
        "call_timeout_seconds",
        "max_screenshots_in_context",
        "save_screenshots",
    }
)


def _computer_use_config(value: object) -> ComputerUseConfig:
    """The ``[computer_use]`` table. Invalid entries fall back to defaults and record ``notes``."""
    if value is None:
        return ComputerUseConfig()
    if not isinstance(value, dict):
        return ComputerUseConfig(
            notes=("computer_use in agent.toml is not a table, and it is ignored.",)
        )
    notes: list[str] = []
    for key in value:
        if key not in _COMPUTER_USE_KEYS:
            notes.append(f'The key "{key}" in [computer_use] is not known, and it is ignored.')

    def _bool_opt(name: str, default: bool) -> bool:
        raw = value.get(name)
        if raw is None:
            return default
        if isinstance(raw, bool):
            return raw
        notes.append(
            f"{name} in [computer_use] must be true or false. The agent uses "
            f"{'true' if default else 'false'}."
        )
        return default

    def _opt_bool_opt(name: str) -> bool | None:
        raw = value.get(name)
        if raw is None:
            return None
        if isinstance(raw, bool):
            return raw
        notes.append(f"{name} in [computer_use] must be true or false, and it is ignored.")
        return None

    def _str_opt(name: str) -> str:
        raw = value.get(name)
        if raw is None:
            return ""
        if isinstance(raw, str):
            return raw.strip()
        notes.append(f"{name} in [computer_use] must be a string, and it is ignored.")
        return ""

    enabled = _bool_opt("enabled", False)
    command = _str_opt("command")
    socket = _str_opt("socket")
    direct = _bool_opt("direct", False)
    approve_capability_manifest = _bool_opt("approve_capability_manifest", False)
    text_only = _opt_bool_opt("text_only")
    overlay = _opt_bool_opt("overlay")
    native_wayland = _bool_opt("native_wayland", False)
    telemetry = _bool_opt("telemetry", False)
    save_screenshots = _bool_opt("save_screenshots", False)

    permission_mode: ComputerUsePermissionMode = "standard"
    raw_perm = value.get("permission_mode")
    if raw_perm is not None:
        normalized_perm = raw_perm.strip().lower() if isinstance(raw_perm, str) else ""
        if normalized_perm in _VALID_COMPUTER_USE_PERMISSION_MODES:
            permission_mode = normalized_perm  # type: ignore[assignment]
        else:
            notes.append(
                'permission_mode in [computer_use] must be "standard" or "bounded". '
                'The agent uses "standard".'
            )

    capability_manifest = _str_opt("capability_manifest")

    exposure: ComputerUseExposure = "curated"
    raw_exposure = value.get("exposure")
    if raw_exposure is not None:
        normalized_exp = raw_exposure.strip().lower() if isinstance(raw_exposure, str) else ""
        if normalized_exp in _VALID_COMPUTER_USE_EXPOSURES:
            exposure = normalized_exp  # type: ignore[assignment]
        else:
            notes.append(
                'exposure in [computer_use] must be "curated", "deferred", or "all". '
                'The agent uses "curated".'
            )

    startup_timeout_seconds = DEFAULT_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS
    raw_startup = value.get("startup_timeout_seconds")
    if raw_startup is not None:
        if (
            isinstance(raw_startup, (int, float))
            and not isinstance(raw_startup, bool)
            and math.isfinite(float(raw_startup))
            and MIN_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS
            <= float(raw_startup)
            <= MAX_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS
        ):
            startup_timeout_seconds = float(raw_startup)
        else:
            notes.append(
                f"startup_timeout_seconds in [computer_use] must be a number from "
                f"{int(MIN_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS)} to "
                f"{int(MAX_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS)}. "
                f"The agent uses {DEFAULT_COMPUTER_USE_STARTUP_TIMEOUT_SECONDS:g} seconds."
            )

    call_timeout_seconds = DEFAULT_COMPUTER_USE_CALL_TIMEOUT_SECONDS
    raw_call = value.get("call_timeout_seconds")
    if raw_call is not None:
        if (
            isinstance(raw_call, (int, float))
            and not isinstance(raw_call, bool)
            and math.isfinite(float(raw_call))
            and MIN_COMPUTER_USE_CALL_TIMEOUT_SECONDS
            <= float(raw_call)
            <= MAX_COMPUTER_USE_CALL_TIMEOUT_SECONDS
        ):
            call_timeout_seconds = float(raw_call)
        else:
            notes.append(
                f"call_timeout_seconds in [computer_use] must be a number from "
                f"{int(MIN_COMPUTER_USE_CALL_TIMEOUT_SECONDS)} to "
                f"{int(MAX_COMPUTER_USE_CALL_TIMEOUT_SECONDS)}. "
                f"The agent uses {DEFAULT_COMPUTER_USE_CALL_TIMEOUT_SECONDS:g} seconds."
            )

    max_screenshots_in_context = DEFAULT_COMPUTER_USE_MAX_SCREENSHOTS
    raw_shots = value.get("max_screenshots_in_context")
    if raw_shots is not None:
        if (
            isinstance(raw_shots, int)
            and not isinstance(raw_shots, bool)
            and MIN_COMPUTER_USE_MAX_SCREENSHOTS <= raw_shots <= MAX_COMPUTER_USE_MAX_SCREENSHOTS
        ):
            max_screenshots_in_context = raw_shots
        else:
            notes.append(
                f"max_screenshots_in_context in [computer_use] must be a whole number from "
                f"{MIN_COMPUTER_USE_MAX_SCREENSHOTS} to {MAX_COMPUTER_USE_MAX_SCREENSHOTS}. "
                f"The agent uses {DEFAULT_COMPUTER_USE_MAX_SCREENSHOTS}."
            )

    if socket and direct:
        notes.append(
            "socket and direct in [computer_use] cannot both be set "
            "(--socket and --direct are mutually exclusive)."
        )
    if capability_manifest and is_project_relative_path(capability_manifest):
        notes.append(
            "capability_manifest in [computer_use] must be an absolute or ~ path, "
            "never project-relative."
        )
    if permission_mode == "bounded":
        if socket:
            notes.append(
                'permission_mode = "bounded" in [computer_use] cannot be enforced with socket '
                "(--socket connects to an external daemon that ignores child env vars)."
            )
        if sys.platform == "darwin" and not direct:
            notes.append(
                'permission_mode = "bounded" in [computer_use] requires direct = true on macOS '
                "(default proxy mode delegates to CuaDriver.app, which ignores child env vars; "
                "direct = true uses the host process's Accessibility and Screen Recording grants)."
            )
        if not capability_manifest or not approve_capability_manifest:
            notes.append(
                'permission_mode = "bounded" in [computer_use] requires both '
                "capability_manifest and approve_capability_manifest = true."
            )

    return ComputerUseConfig(
        enabled=enabled,
        command=command,
        socket=socket,
        direct=direct,
        permission_mode=permission_mode,
        capability_manifest=capability_manifest,
        approve_capability_manifest=approve_capability_manifest,
        text_only=text_only,
        overlay=overlay,
        native_wayland=native_wayland,
        telemetry=telemetry,
        exposure=exposure,
        startup_timeout_seconds=startup_timeout_seconds,
        call_timeout_seconds=call_timeout_seconds,
        max_screenshots_in_context=max_screenshots_in_context,
        save_screenshots=save_screenshots,
        notes=tuple(notes),
    )


def _default_project_trust(value: object) -> DefaultProjectTrust | None:
    """``ask``, ``never`` or ``always``; anything else is treated as if it were not set, so a
    typo never quietly picks a side."""
    if not isinstance(value, str):
        return None
    text = value.strip().lower()
    return text if text in _VALID_DEFAULT_TRUST else None  # type: ignore[return-value]


def _context_window(value: object, where: str) -> tuple[int | None, str | None]:
    """The ``context_window`` of one model: ``(tokens, None)``, or ``(None, note)``.

    The value is a whole number from 1 to ``MAX_CONTEXT_WINDOW``. A key that is not there gives
    ``(None, None)``. Any other value cannot be used: it is dropped, and the note says so. The
    agent then sends no context size for that model, and it does not guess one. A TOML float
    with no fraction (``1.28e5``) is a whole number; a boolean is not.
    """
    if value is None:
        return None, None
    if isinstance(value, float) and value.is_integer():
        value = int(value)
    if isinstance(value, int) and not isinstance(value, bool) and 0 < value <= MAX_CONTEXT_WINDOW:
        return value, None
    return None, (
        f"context_window of {where} must be a whole number of tokens from 1 to "
        f"{MAX_CONTEXT_WINDOW}. The agent ignores it and sends no context size for that model."
    )


def _thinking_format(value: object, where: str) -> tuple[ThinkingFormat | None, str | None]:
    """The ``thinking_format`` of one model (``"openai"`` / ``"gemini"``), or ``(None, note)``."""
    if value is None:
        return None, None
    if isinstance(value, str):
        normalized = value.strip().lower()
        if normalized in _VALID_THINKING_FORMATS:
            return normalized, None  # type: ignore[return-value]
    return None, f'thinking_format of {where} must be "openai" or "gemini". It is ignored.'


def _replay_reasoning(value: object, where: str) -> tuple[bool | None, str | None]:
    """The ``replay_reasoning`` of one model: ``(value, None)``, or ``(None, note)``.

    Only ``true`` and ``false`` are values. It is a setting that sends more to the endpoint, so
    a text such as ``"yes"`` is not read as ``true``: it is dropped, and the note says so. With
    no value, ``None``: the endpoint decides (``Model.replay_reasoning``).
    """
    if value is None:
        return None, None
    if isinstance(value, bool):
        return value, None
    return None, f"replay_reasoning of {where} must be true or false. It is ignored."


def _stream_chunk_timeout(value: object, where: str) -> tuple[float | None, str | None]:
    """The ``stream_chunk_timeout_seconds`` of one model: ``(seconds, None)``, or ``(None, note)``.

    The value is a number from 0 to ``MAX_STREAM_CHUNK_TIMEOUT_SECONDS``, and ``0`` means no
    limit. A key that is not there gives ``(None, None)``. Any other value cannot be used: a
    text, a boolean, a negative number, ``inf`` and ``nan`` are dropped, and the note says so. The
    default limit of the agent then applies to that model. The agent never guesses a number for
    a value that it cannot read.
    """
    if value is None:
        return None, None
    if (
        isinstance(value, int | float)
        and not isinstance(value, bool)
        and 0 <= value <= MAX_STREAM_CHUNK_TIMEOUT_SECONDS
    ):
        return float(value), None
    return None, (
        f"stream_chunk_timeout_seconds of {where} must be a number of seconds from 0 to "
        f"{MAX_STREAM_CHUNK_TIMEOUT_SECONDS:g} (0 means no limit). The agent ignores it and uses "
        "the default limit for that model."
    )


def _tokenizer(value: object, where: str) -> tuple[str | None, str | None]:
    """The ``tokenizer`` of one model: ``(name, None)``, or ``(None, note)``.

    The value is a name of ``data/tokenizers.json`` or ``"none"``. A key that is not there
    gives ``(None, None)``: the manifest picks a tokenizer from the model id. Any other value is
    dropped, and the note says so.
    """
    if value is None:
        return None, None
    from pi_agent_cli.token_count import TOKENIZER_NONE, tokenizer_names

    names = tokenizer_names()
    if isinstance(value, str) and (value == TOKENIZER_NONE or value in names):
        return value, None
    return None, (
        f'tokenizer of {where} must be one of {", ".join(names)} or "{TOKENIZER_NONE}". '
        "It is ignored, and the agent picks the tokenizer from the model id."
    )


def _as_bool(value: object, default: bool) -> bool:
    if value is None:
        return default
    if isinstance(value, bool):
        return value
    if isinstance(value, str):
        return value.strip().lower() in {"1", "true", "yes", "on"}
    return bool(value)


def _as_float(value: object, default: float) -> float:
    if value is None:
        return default
    try:
        return float(value)
    except (TypeError, ValueError):
        return default


def _as_int(value: object, default: int) -> int:
    if value is None:
        return default
    try:
        return int(value)
    except (TypeError, ValueError):
        return default
