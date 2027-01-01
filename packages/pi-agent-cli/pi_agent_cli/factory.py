"""Build an AgentHarness bound to coding tools and a JSONL session."""

from __future__ import annotations

import asyncio
import inspect
import logging
import os
import threading
import time
import tomllib
from collections.abc import Awaitable, Callable, Iterable, Sequence
from concurrent.futures import Future
from dataclasses import replace
from pathlib import Path
from typing import Any

from pi_agent_cli.builtin_skills import load_builtin_skills
from pi_agent_cli.config import (
    MOCK_PROVIDER,
    CliConfig,
    ModelChoice,
    api_key_getter,
    expand_config_path,
    is_project_relative_path,
    no_model_message,
    pi_home,
)
from pi_agent_cli.create_harness import build_coding_agent_harness_system_prompt
from pi_agent_cli.extension_trust import ProjectTrust, project_extensions_trusted
from pi_agent_cli.intelligent_ui import render_prompt as render_intelligent_ui_prompt
from pi_agent_cli.mcp_apps import AppStore
from pi_agent_cli.memory import Memory, create_remember_tool
from pi_agent_cli.pdd_kit import (
    MCP_SERVER,
    PLDB_SERVER,
    PddKitBridge,
    make_reload_hook,
    serves_ast_grep,
)
from pi_agent_cli.plan_mode import PlanHost, create_plan_tools
from pi_agent_cli.post_edit_checks import make_post_edit_hook
from pi_agent_cli.prompt_options import load_system_prompt_options
from pi_agent_cli.session_search import SessionSearch, create_session_search_tools
from pi_agent_core.coding_tools import create_all_tools
from pi_agent_core.coding_tools.bash import (
    DEFAULT_TIMEOUT_SECONDS as DEFAULT_BASH_TIMEOUT_SECONDS,
)
from pi_agent_core.coding_tools.bash import BashLimits, create_bash_tool
from pi_agent_core.coding_tools.path_utils import normalize_host_path
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import AssistantMessage, Usage
from pi_agent_core.types import (
    ErrorEvent,
    LlmContext,
    Model,
    StreamFn,
    StreamOptions,
    ThinkingLevel,
)
from pi_agent_harness import AgentHarness, AgentHarnessResources, LocalExecutionEnv, Session
from pi_agent_harness.compaction import CompactionSettings
from pi_agent_harness.skills import load_skills
from pi_agent_harness.types import Skill

logger = logging.getLogger(__name__)


def _detect_vlm_support(provider: str, model_id: str, configured: bool | None = None) -> bool:
    """Auto-detect vision (VLM) support based on provider and model name.

    If ``configured`` is explicitly provided, it takes precedence.
    Known text-only providers (DeepSeek, SiliconFlow via DeepSeek) default to
    False unless the model name contains a VLM indicator (``vl``, ``vision``,
    ``4.1flash``, ``omni``).
    All other providers default to True (OpenAI, Anthropic, etc.).
    """
    if configured is not None:
        return configured
    _TEXT_ONLY_PROVIDERS = {"deepseek", "siliconflow"}
    mid = model_id.lower()
    if provider.lower() in _TEXT_ONLY_PROVIDERS:
        return any(kw in mid for kw in ("vl", "vision", "4.1flash", "omni"))
    return True


def model_for_choice(choice: ModelChoice, *, reasoning: bool = False) -> Model:
    """Harness ``Model`` for a resolved ``ModelChoice``.

    The choice is the ``[model]`` default or a ``[[models]]`` entry. ``reasoning`` (whether
    the model can think, ``CliConfig.model_reasoning``) is a property of the whole session
    configuration, so every choice gets the same value.

    ``Model.context_window`` is set only when the choice has a ``context_window``. A choice
    with none keeps the default of the core (128,000), which is a placeholder: compaction uses
    it, and ``context_usage`` never sends it to a client.

    ``Model.stream_chunk_timeout`` is the ``stream_chunk_timeout_seconds`` of the choice. A choice
    with none leaves it unset, and ``resolve_chat_model`` then picks the limit for the level.
    """
    provider = choice.provider or "mock"
    model = Model(
        provider=provider,
        model_id=choice.id,
        base_url=choice.base_url,
        supports_images=_detect_vlm_support(provider, choice.id, choice.supports_images),
        reasoning=reasoning,
        thinking_format=choice.thinking_format,
        replay_reasoning=choice.replay_reasoning,
        stream_chunk_timeout=choice.stream_chunk_timeout_seconds,
    )
    if choice.context_window is not None:
        model.context_window = choice.context_window
    return model


# With ``auto_compact`` not set, a session of this many turns (``max_turns``) or more compacts by
# itself. This was the only rule before the key existed, and the benchmark path relies on it.
AUTO_COMPACT_MIN_TURNS = 30


def auto_compact_enabled(config: CliConfig, choice: ModelChoice) -> bool:
    """Whether the agent compacts the context by itself for ``choice``.

    ``auto_compact`` in agent.toml decides when it is set. When it is not set, compaction is on
    for a model with a declared ``context_window`` (the agent knows when the context is full),
    and for a session with ``max_turns`` of ``AUTO_COMPACT_MIN_TURNS`` or more. A model with no
    window in a session with no such limit does not compact by itself: its window is the
    placeholder of the core, and the agent does not guess one.
    """
    if config.auto_compact is not None:
        return config.auto_compact
    if config.max_turns is not None and config.max_turns >= AUTO_COMPACT_MIN_TURNS:
        return True
    return choice.context_window is not None


# Where compaction starts, as in Claude Code (2026-12): the context is compacted when it reaches
# the auto-compact window less the room for the model's answer (20,000 tokens) and a buffer
# (13,000 tokens). The window is the model's context window, but at most 400,000 tokens: a model
# with a window of 1,000,000 tokens compacts near 367,000 tokens. ``auto_compact_window`` in
# agent.toml changes the most (Claude Code: ``CLAUDE_CODE_AUTO_COMPACT_WINDOW``).
AUTO_COMPACT_WINDOW = 400_000
AUTO_COMPACT_RESERVE = 20_000 + 13_000


def compaction_settings(
    choice: ModelChoice, *, auto_compact: bool, auto_compact_window: int | None = None
) -> CompactionSettings:
    """Compaction limits for ``choice``.

    Compaction starts when the context is larger than the auto-compact window, which is the
    model's window but not more than ``auto_compact_window`` (``AUTO_COMPACT_WINDOW`` when it is
    not set), less ``AUTO_COMPACT_RESERVE``. That is Claude Code's default: 167,000 tokens of a
    200,000-token window (83.5%), and about 367,000 tokens of a 1,000,000-token window.

    A small window keeps a share of itself instead: at most a quarter of the window stays free,
    and at most a third is kept as it is (``keep_recent_tokens``, 20,000 tokens or less). Without
    these shares, the limit for compaction of a small window falls below the part that is kept,
    and compaction would run again after every turn. A choice with no window uses the
    placeholder of the core (``model_for_choice``), as the harness does.
    """
    window = choice.context_window or Model(provider="mock", model_id="m").context_window
    compact_window = min(window, auto_compact_window or AUTO_COMPACT_WINDOW)
    start = max(1, compact_window - min(AUTO_COMPACT_RESERVE, compact_window // 4))
    defaults = CompactionSettings()
    return CompactionSettings(
        auto_compact=auto_compact,
        # The harness compacts when the context is larger than ``window - reserve_tokens``.
        reserve_tokens=max(1, window - start),
        keep_recent_tokens=max(1, min(defaults.keep_recent_tokens, compact_window // 3)),
    )


def api_key_for_choice(choice: ModelChoice) -> Callable[[str], str | None] | None:
    """``get_api_key`` callback for a resolved ``ModelChoice``, scoped to its provider."""
    return api_key_getter(choice.api_key_env, choice.provider or "mock")


# The preload of a warm standby agent (``start_stream_preload``): done when its thread has ended.
_stream_preload: Future[None] | None = None


def preload_stream_modules(provider: str) -> None:
    """Import what the first LLM request with ``provider`` imports (``_lazy_langchain_stream``)."""
    import pi_agent_core.adapters.langchain_stream as adapter

    adapter.preload_chat_model(provider)


def start_stream_preload(provider: str | None) -> bool:
    """Import the LLM SDK of ``provider`` in a background thread, once for each process.

    For the warm standby agent of zycode-daemon (``ZYCODE_WARM_STANDBY``): it calls this after
    ``initialize``, while it waits for a session, so that the first prompt does not wait about a
    second for LangChain and the provider SDK. The setup of a session imports none of these
    modules (``test_startup_imports``), so it can run at the same time. The first LLM request
    waits until the thread has ended (``wait_for_stream_preload``), so the two never import the
    same module at the same time. A failure is only logged: the request imports again and
    reports it. Nothing is done for the scripted LLM (``PI_USE_MOCK``) or a model that is not
    set. The return value tells whether a thread started.
    """
    global _stream_preload
    if _stream_preload is not None or os.environ.get("PI_USE_MOCK") == "1":
        return False
    if not provider or provider.casefold() == MOCK_PROVIDER:
        return False
    done: Future[None] = Future()
    # A running future cannot be cancelled, so a request that is cancelled while it waits does
    # not cancel the wait of another one.
    done.set_running_or_notify_cancel()

    def run() -> None:
        try:
            preload_stream_modules(provider)
        except Exception:
            logger.debug("could not import the LLM SDK in advance", exc_info=True)
        finally:
            done.set_result(None)

    _stream_preload = done
    threading.Thread(target=run, name="pi-stream-preload", daemon=True).start()
    return True


async def wait_for_stream_preload() -> None:
    """Return when no preload thread is importing (at once when none was started)."""
    done = _stream_preload
    if done is not None and not done.done():
        await asyncio.wrap_future(done)


async def _lazy_langchain_stream(
    model: Model, context: LlmContext, options: StreamOptions
) -> AssistantMessageEventStream:
    """Defer importing LangChain and provider SDKs until the first real LLM request."""
    await wait_for_stream_preload()
    import pi_agent_core.adapters.langchain_stream as adapter

    result = adapter.langchain_stream(model, context, options)
    return await result if inspect.isawaitable(result) else result


def default_stream_fn() -> StreamFn:
    import os

    if os.environ.get("PI_USE_MOCK") == "1":
        from pi_agent_core.tests.mock_stream import mock_text_stream

        return mock_text_stream
    return _say_when_no_model(_lazy_langchain_stream)


def _say_when_no_model(inner: StreamFn) -> StreamFn:
    """``inner``, except that the ``mock`` provider gets an error that says what is wrong.

    A configuration that sets no model falls back to ``mock``. LangChain has no such provider,
    and what it says is about a missing package (``pip install langchain``), which sends the
    user the wrong way.
    """

    async def stream(
        model: Model, context: LlmContext, options: StreamOptions
    ) -> AssistantMessageEventStream:
        if model.provider.casefold() == MOCK_PROVIDER:
            return _error_stream(model, no_model_message())
        result = inner(model, context, options)
        return await result if inspect.isawaitable(result) else result

    return stream


def _error_stream(model: Model, text: str) -> AssistantMessageEventStream:
    """A stream that ends at once with an ``error`` (what a stream function does, never raises)."""
    message = AssistantMessage(
        content=[],
        api=model.api,
        provider=model.provider,
        model=model.model_id,
        usage=Usage(),
        stopReason="error",
        errorMessage=text,
        timestamp=int(time.time() * 1000),
    )
    stream = AssistantMessageEventStream()
    stream.push(
        ErrorEvent(partial=message.model_copy(deep=True), reason="error", error_message=text)
    )
    stream.set_final_message(message)
    stream.end()
    return stream


async def load_session_resources(
    *, cwd: str | Path, config: CliConfig, trusted: bool | None = None
) -> AgentHarnessResources:
    cwd_s = str(Path(normalize_host_path(str(cwd))).resolve())
    # An entry relative to the project (".pi/skills") finds the project's own skills, and a
    # skill's text goes into the system prompt: only for a trusted project. Absolute and
    # ``~`` entries are the user's own. The session says whether the project is trusted (the
    # user may have said yes in a prompt); without that the configuration decides.
    if trusted is None:
        trusted = project_extensions_trusted(config, cwd_s)
    entries = [item for item in config.skills_dirs if trusted or not is_project_relative_path(item)]
    if not config.include_builtin_skills and not entries:
        return AgentHarnessResources()

    env = LocalExecutionEnv(cwd_s)
    by_name: dict[str, Skill] = {}
    if config.include_builtin_skills:
        builtin_result = await load_builtin_skills(env)
        for skill in builtin_result.skills:
            by_name[skill.name] = skill
    if entries:
        paths = [Path(expand_config_path(item, cwd=cwd_s)).as_posix() for item in entries]
        result = await load_skills(env, paths)
        for skill in result.skills:
            by_name[skill.name] = skill
    for disabled in getattr(config, "disabled_skills", ()):
        by_name.pop(disabled, None)
    if not by_name:
        return AgentHarnessResources()
    return AgentHarnessResources(skills=sorted(by_name.values(), key=lambda skill: skill.name))


def _build_tools(
    *,
    cwd: str,
    session_id: str,
    session_file: str,
    harness_holder: dict[str, AgentHarness | None],
    bash_limits: Callable[[str], BashLimits | None] | None = None,
    session_env: Callable[[], dict[str, str]] | None = None,
    bash_timeout_seconds: float | None = DEFAULT_BASH_TIMEOUT_SECONDS,
) -> list[Any]:
    def prepare_pi_env() -> dict[str, str]:
        # The PDD Kit environment of this session (``pi_agent_cli.pdd_kit``), whatever the rest.
        extra = session_env() if session_env is not None else {}
        harness = harness_holder.get("harness")
        if harness is None:
            return extra
        env: dict[str, str] = {
            "PI_SESSION_ID": session_id,
            "PI_SESSION_FILE": session_file,
            "PI_PROVIDER": harness.model.provider,
            "PI_MODEL": harness.model.model_id,
        }
        if harness.thinking_level:
            env["PI_REASONING_LEVEL"] = str(harness.thinking_level)
        env.update(extra)
        return env

    tools_dict = create_all_tools(cwd)
    tools_dict["bash"] = create_bash_tool(
        cwd,
        expose_session_environment=True,
        prepare_env=prepare_pi_env,
        limits_for_call=bash_limits,
        default_timeout_seconds=bash_timeout_seconds,
    )
    return list(tools_dict.values())


def _advisor_for(
    config: CliConfig,
    stream_fn: StreamFn,
    harness_holder: dict[str, AgentHarness | None],
) -> Any:
    """The session's ``AdvisorTool``, or ``None`` when ``[advisor]`` names no configured model.

    The advisor is off unless the user configures it: it sends the whole conversation to
    another model (``pi_agent_cli.advisor``).
    """
    choice = config.advisor_choice()
    if choice is None:
        return None
    from pi_agent_cli.advisor import AdvisorSettings, AdvisorTool

    settings = config.advisor
    model = model_for_choice(
        choice, reasoning=config.reasoning is not False and settings.thinking != "off"
    )

    async def snapshot() -> Any:
        harness = harness_holder.get("harness")
        if harness is None:
            raise RuntimeError("the session is not ready")
        return await harness.snapshot_context_for_btw()

    return AdvisorTool(
        AdvisorSettings(
            model=model,
            get_api_key=api_key_for_choice(choice),
            thinking_level=settings.thinking,
            max_calls_per_turn=settings.max_calls_per_turn,
            timeout_seconds=settings.timeout_seconds,
        ),
        stream_fn=stream_fn,
        snapshot=snapshot,
    )


def _merge_tools_by_name(*groups: Iterable[Any]) -> list[Any]:
    """Union of tool groups keyed by name; a later group wins on a name collision."""
    merged: dict[str, Any] = {}
    for group in groups:
        for tool in group:
            merged[tool.name] = tool
    return list(merged.values())


async def create_session_harness(
    *,
    session: Session,
    cwd: str | Path,
    config: CliConfig,
    stream_fn: StreamFn,
    resources: AgentHarnessResources | None = None,
    on_tool_call: Callable[[Any], Any | Awaitable[Any]] | None = None,
    on_tool_result: Callable[[Any], Any | Awaitable[Any]] | None = None,
    home: Path | None = None,
    tools: list[Any] | None = None,
    extensions: list[Any] | None = None,
    trust: ProjectTrust | None = None,
    model_choice: ModelChoice | None = None,
    thinking_level: ThinkingLevel | None = None,
    bash_limits: Callable[[str], BashLimits | None] | None = None,
    on_note: Callable[[str], Any] | None = None,
    ask_user_question: Callable[[dict[str, Any]], Awaitable[Any]] | None = None,
    plan: PlanHost | None = None,
    memory: Memory | None = None,
    session_search: SessionSearch | None = None,
    mcp_apps: AppStore | None = None,
    intelligent_ui_components: Sequence[str] | None = None,
) -> AgentHarness:
    """Build the harness for one session.

    *ask_user_question*: sends a form question to the client and gives back its result. When
    it is given (the client announced ``elicitation.form``), the session has the
    ``ask_user_question`` tool. A workflow sub-agent never has it.

    *plan*: Plan mode of the session (``plan_mode``). When it is given, the session has the tools
    ``enter_plan`` and ``submit_plan``; a workflow sub-agent never has them. It learns here
    whether the PDD Kit environment is loaded.

    *memory* and *session_search*: with them, the session has the tools ``remember``, and
    ``search_sessions`` and ``read_session``. A workflow sub-agent never has them.

    *trust*: whether the project's own extensions, saved workflows, prompt files and skills may
    be used. It is read again whenever the system prompt is built, so an answer given after
    the session started takes effect on the next turn (extensions are the exception: they load
    once, so the caller passes the answer on with ``AgentHarness.set_trust_project_extensions``
    before that; the workflows follow it, being read by the extension that turns them into
    commands as it loads). Without one, the configuration decides.

    *model_choice*: the model to start with, for a session that was last used with another
    one (``/model``). Without one, the ``[model]`` table decides.

    *thinking_level*: the level to start with, for a session that was last used at another one
    (``thinking_level`` of ``session/set_config_option``). It is set on the harness without a
    write to the session. ``Model.reasoning`` follows it as it follows a live change (the
    ``reasoning`` setting wins when there is one). Without one, ``thinking_level`` of the
    configuration decides.

    *bash_limits*: asked by the Bash tool, with the tool call id, just before it starts a
    command; the answer is the limits of that call (Auto's, for a call that it let through).
    Not used with *tools*. The Bash tool of a workflow sub-agent asks it too, with the id that
    the gate saw (``subagent-<run>:<id>``).

    *on_note*: gets a line for the user about this session's setup, such as why the PDD Kit
    bridge (``[pdd_kit]``) loaded nothing. The caller decides when it is shown.
    """
    cwd_s = str(Path(normalize_host_path(str(cwd))).resolve())
    home_path = pi_home(home)
    metadata = await session.get_metadata()
    session_id = metadata.id
    session_file = str(getattr(metadata, "path", "") or "")

    harness_holder: dict[str, AgentHarness | None] = {"harness": None}
    # Only for the tools built here: a caller that brings its own has its own environment.
    pdd = await PddKitBridge.start(config.pdd_kit, cwd_s, notify=on_note) if tools is None else None
    tools_list = (
        tools
        if tools is not None
        else _build_tools(
            cwd=cwd_s,
            session_id=session_id,
            session_file=session_file,
            harness_holder=harness_holder,
            bash_limits=bash_limits,
            bash_timeout_seconds=config.bash_timeout_seconds,
            session_env=pdd.env if pdd is not None else None,
        )
    )
    advisor = _advisor_for(config, stream_fn, harness_holder)
    if advisor is not None:
        from pi_agent_cli.advisor import create_advisor_tool

        tools_list = [*tools_list, create_advisor_tool(advisor)]
    if ask_user_question is not None:
        from pi_agent_cli.ask_user_question import create_ask_user_question_tool

        tools_list = [*tools_list, create_ask_user_question_tool(session_id, ask_user_question)]
    if memory is not None:
        tools_list = [*tools_list, create_remember_tool(memory)]
    if session_search is not None:
        tools_list = [*tools_list, *create_session_search_tools(session_search)]
    if plan is not None:
        plan.state.pdd = pdd is not None
        tools_list = [*tools_list, *create_plan_tools(plan)]
    resolved_resources = resources or AgentHarnessResources()
    choice = model_choice or config.default_choice()
    level: ThinkingLevel = thinking_level or config.thinking_level
    if thinking_level is None or config.reasoning is not None:
        reasoning = config.model_reasoning
    else:
        reasoning = level != "off"
    model = model_for_choice(choice, reasoning=reasoning)

    async def system_prompt_callback(ctx: dict[str, Any]) -> str:
        active_tools = ctx.get("active_tools") or tools_list
        active_names = [tool.name for tool in active_tools]
        # Prompt snippets/guidelines are looked up by name in this table. Extension tools
        # are registered after `tools_list` is fixed and the harness passes no "tools" key,
        # so they only exist in `active_tools`; without them every extension tool would be
        # exposed to the LLM but silently missing from the prompt.
        all_tools = _merge_tools_by_name(tools_list, ctx.get("tools") or (), active_tools)
        # Reads prompt files and runs `git` (up to a few seconds on a slow filesystem). On the
        # event loop that froze everything else in the process, ACP cancellation and
        # permission replies included.
        options = await asyncio.to_thread(
            load_system_prompt_options,
            cwd=cwd_s,
            config=config,
            resources=ctx.get("resources") or resolved_resources,
            home=home_path,
            trusted=trust.trusted if trust is not None else None,
        )
        avatar_block = _read_avatar_persona_block(home_path)
        if avatar_block:
            appended = [t for t in (options.append_system_prompt, avatar_block) if t]
            options = replace(options, append_system_prompt="\n\n".join(appended))
        if pdd is not None:
            # After ``append_system_prompt``, as in pi-rust (``PromptOptions::pdd_kit``).
            # The servers are final by the time the prompt is built (``set_client_mcp_servers``
            # comes before the first turn).
            built = harness_holder["harness"]
            ast_grep = built is not None and serves_ast_grep(built.client_mcp_servers)
            appended = [t for t in (options.append_system_prompt, pdd.prompt_block(ast_grep)) if t]
            options = replace(options, append_system_prompt="\n\n".join(appended))
        if intelligent_ui_components is not None:
            has_ask = (
                "ask_user_question" in active_names
                if active_names is not None
                else any(getattr(tool, "name", None) == "ask_user_question" for tool in all_tools)
            )
            iui_block = render_intelligent_ui_prompt(
                intelligent_ui_components, has_ask_user_question=has_ask
            )
            if iui_block:
                appended = [t for t in (options.append_system_prompt, iui_block) if t]
                options = replace(options, append_system_prompt="\n\n".join(appended))
        return build_coding_agent_harness_system_prompt(
            cwd=cwd_s,
            tools=all_tools,
            active_tool_names=active_names,
            deferred_tool_names=ctx.get("deferred_tool_names") or (),
            system_prompt_options=options,
        )

    auto_compact = auto_compact_enabled(config, choice)
    harness = AgentHarness(
        session=session,
        model=model,
        stream_fn=stream_fn,
        env=LocalExecutionEnv(cwd_s),
        tools=tools_list,
        resources=resolved_resources,
        get_api_key=api_key_for_choice(choice),
        system_prompt=system_prompt_callback,
        thinking_level=level,
        max_turns=config.max_turns,
        compaction=compaction_settings(
            choice,
            auto_compact=auto_compact,
            auto_compact_window=config.auto_compact_window,
        ),
        auto_discover_extensions=True,
        trust_project_extensions=(
            trust.trusted if trust is not None else project_extensions_trusted(config, cwd_s)
        ),
        home=home_path,
        extensions=extensions or [],
    )
    harness_holder["harness"] = harness
    if advisor is not None:
        harness.subscribe(advisor.listener)
    harness.bash_limits_for_call = bash_limits
    harness.bash_default_timeout_seconds = config.bash_timeout_seconds
    if pdd is not None:
        harness.bash_session_env = pdd.env
    harness.set_extension_settings("pi-codemode", config.codemode.to_dict())
    harness.set_extension_settings(
        "pi-mcp",
        {
            "defer_mcp": config.codemode.enabled and config.codemode.defer_mcp,
            # The servers of ``[pdd_kit]``: the skills call their tools by name (E5 of the P1b
            # design), so they are never behind ``tool_search``.
            "direct_servers": [MCP_SERVER, PLDB_SERVER] if config.pdd_kit.enabled else [],
            # Where the calls of tools with a page are kept (X17). Without it: no pages.
            **({"apps": mcp_apps} if mcp_apps is not None else {}),
        },
    )
    harness.set_extension_settings(
        "pi-dynamic-workflows",
        {"task": {"enabled": config.task.enabled}, "swarm": config.swarm.to_dict()},
    )
    harness.set_extension_settings(
        "pi-computer-use",
        {
            **config.computer_use.to_dict(),
            "model_supports_images": model.supports_images,
        },
    )
    if on_tool_call is not None:
        harness.on("tool_call", on_tool_call)
    if on_tool_result is not None:
        harness.on("tool_result", on_tool_result)
    if pdd is not None:
        # Before the post-edit checks: those look at ``edit`` and ``write``, this at ``bash``.
        harness.on("tool_result", make_reload_hook(pdd))
    if config.post_edit_checks.active:
        # Registered last, so its result is the one that the harness keeps (``_emit_hook``).
        # The checks run commands in the project: only in a trusted project (Invariant 9).
        def checks_trusted() -> bool:
            if trust is not None:
                return trust.trusted
            return project_extensions_trusted(config, cwd_s)

        harness.on(
            "tool_result",
            make_post_edit_hook(
                config.post_edit_checks,
                cwd_s,
                checks_trusted,
                session_env=pdd.env if pdd is not None else None,
            ),
        )
    return harness


_DEFAULT_AVATAR_NAME = "Pipi"


def _read_avatar_persona_block(home: Path) -> str | None:
    """Render ``## Assistant Identity`` from ``<home>/agent.toml`` ``[avatar]`` when customized."""
    config_path = home / "agent.toml"
    if not config_path.is_file():
        return None
    try:
        parsed = tomllib.loads(config_path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return None
    table = parsed.get("avatar")
    if not isinstance(table, dict):
        return None
    raw_name = table.get("name")
    raw_persona = table.get("persona")
    if raw_name is None:
        name = _DEFAULT_AVATAR_NAME
    elif isinstance(raw_name, str):
        name = raw_name.strip()
    else:
        name = ""
    persona = raw_persona.strip() if isinstance(raw_persona, str) else ""
    custom_name = bool(name) and name != _DEFAULT_AVATAR_NAME
    if not custom_name and not persona:
        return None
    lines = ["## Assistant Identity"]
    if name:
        lines.append(f'Your display name is "{name}".')
    if persona:
        lines.append(persona)
    return "\n".join(lines)
