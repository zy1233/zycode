"""HarnessSubagentExecutor — spawn real subagents via independent AgentHarness instances."""

from __future__ import annotations

import asyncio
import contextlib
import copy
import json
import logging
import time
import uuid
from collections.abc import Callable, Mapping, Sequence
from typing import Any

from pi_agent_core.coding_tools.bash import (
    DEFAULT_TIMEOUT_SECONDS as DEFAULT_BASH_TIMEOUT_SECONDS,
)
from pi_dynamic_workflows.model_routing import resolve_tier
from pi_dynamic_workflows.paths import resolve_subagent_cwd
from pi_dynamic_workflows.runtime import AgentResult, SubagentExecutor

logger = logging.getLogger(__name__)


def _parse_model_id(model_id: str, parent_model: Any) -> Any:
    """Parse ``"provider/model_id"`` into a ``Model``, falling back to parent settings.

    A bare id (no ``/``) means "same provider as the parent". The endpoint (``base_url``)
    belongs to the provider, not the model: it carries over when the provider is the
    parent's and is dropped otherwise, so the parent's gateway never fronts another vendor.
    Model-specific capabilities (``supports_images``, ``reasoning``) are not inherited.
    ``thinking_format``, ``replay_reasoning`` and ``stream_chunk_timeout`` belong to one model
    entry and are preserved only when the resolved subagent model is the exact same model as
    *parent_model* (same provider and model id).
    """
    from pi_agent_core.types import Model

    provider, sep, name = model_id.partition("/")
    if not sep:
        provider, name = parent_model.provider, model_id
    same_provider = provider.casefold() == str(parent_model.provider).casefold()
    same_model = same_provider and name == getattr(parent_model, "model_id", None)
    return Model(
        provider=parent_model.provider if same_provider else provider,
        model_id=name,
        api=parent_model.api,
        context_window=parent_model.context_window,
        base_url=getattr(parent_model, "base_url", None) if same_provider else None,
        thinking_format=getattr(parent_model, "thinking_format", None) if same_model else None,
        replay_reasoning=getattr(parent_model, "replay_reasoning", None) if same_model else None,
        stream_chunk_timeout=(
            getattr(parent_model, "stream_chunk_timeout", None) if same_model else None
        ),
    )


def _extract_text(message: Any) -> str:
    """Pull plain text from an AssistantMessage."""
    content = getattr(message, "content", None)
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(
            block.get("text", "")
            for block in content
            if isinstance(block, dict) and block.get("type") == "text"
        )
    return ""


def _failure_of(message: Any) -> str | None:
    """Why the last model call of a run failed, or ``None`` when it gave an answer.

    A ``StreamFn`` reports a provider error (a timeout, a 4xx or 5xx answer, a broken
    connection) in its stream and does not raise (invariant 4). The harness then ends the run
    with an assistant message whose ``stopReason`` is ``"error"`` (or ``"aborted"``) and whose
    ``errorMessage`` says why. ``harness.prompt()`` returns that message as it returns an
    answer, so a run that only looks at its text takes the failure for an empty answer.
    """
    reason = getattr(message, "stopReason", None)
    if reason == "error":
        return getattr(message, "errorMessage", None) or "the model call failed"
    if reason == "aborted":
        return getattr(message, "errorMessage", None) or "the model call was aborted"
    return None


_USAGE_FIELDS = ("input", "output", "cacheRead", "cacheWrite", "totalTokens", "reasoningTokens")


class _UsageTotal:
    """The usage of one sub-agent run: the sum over its assistant messages.

    The final assistant message alone (what ``harness.prompt()`` returns) holds only the
    last turn. A run with tool calls has one assistant message per turn, and each one was
    billed. Each message's own ``usage`` is already final (invariant 6 is per message), so
    the messages are added up. A run that times out or fails keeps what its finished
    messages used.
    """

    def __init__(self) -> None:
        self.fields = dict.fromkeys(_USAGE_FIELDS, 0)
        self.cost_total = 0.0
        self.messages = 0

    def listener(self, event: Any, _signal: Any = None) -> None:
        if getattr(event, "type", None) != "message_end":
            return
        message = getattr(event, "message", None)
        if getattr(message, "role", None) != "assistant":
            return
        usage = getattr(message, "usage", None)
        if usage is None:
            return
        self.messages += 1
        for name in _USAGE_FIELDS:
            self.fields[name] += int(getattr(usage, name, 0) or 0)
        cost = getattr(usage, "cost", None)
        self.cost_total += float(getattr(cost, "total", 0) or 0)

    @property
    def tokens_used(self) -> int:
        return self.fields["input"] + self.fields["output"]

    def as_dict(self) -> dict[str, Any]:
        return {**self.fields, "costTotal": self.cost_total}


def _tool_start_listener(callback: Callable[[str, Any], None]) -> Callable[..., None]:
    def listener(event: Any, _signal: Any = None) -> None:
        if getattr(event, "type", None) != "tool_execution_start":
            return
        try:
            callback(str(getattr(event, "tool_name", "")), getattr(event, "args", None))
        except Exception:
            logger.warning("on_tool_start callback failed", exc_info=True)

    return listener


def _event_listener(callback: Callable[[Any], None]) -> Callable[..., None]:
    _stream_events = (
        "message_update",
        "message_end",
        "tool_execution_start",
        "tool_execution_end",
    )

    def listener(event: Any, _signal: Any = None) -> None:
        if getattr(event, "type", None) not in _stream_events:
            return
        try:
            callback(event)
        except Exception:
            logger.warning("on_event callback failed", exc_info=True)

    return listener


def _model_name(model: Any) -> str:
    return f"{getattr(model, 'provider', '')}/{getattr(model, 'model_id', '')}"


class HarnessSubagentExecutor(SubagentExecutor):
    """Spawn real subagents backed by independent AgentHarness instances.

    Each ``run_agent()`` call creates a fresh in-memory session and an
    ``AgentHarness`` that runs a single prompt-to-completion cycle.
    When *worktree_manager* is provided, each subagent runs in an
    isolated git worktree that is cleaned up after completion.

    A sub-agent's harness is new and carries none of the parent session's hooks, so by
    itself its ``bash``/``edit``/``write`` calls would run outside the parent's
    permission policy. *tool_call_gate* (the parent harness's ``check_tool_call``, via
    the bridge) closes that gap: every tool call a sub-agent makes is put through it
    before it runs. Time spent waiting for a verdict (a permission prompt) counts
    against ``timeout_ms``. The calls that one assistant message makes run one after the
    other, each one asked about just before it runs: a verdict that looks at files (the
    Auto mode does) must not be given before an earlier call has changed them. With no gate
    there is no policy to inherit and sub-agents run unrestricted (and in parallel).

    *bash_limits_for_call* is how the permission layer's time and output limits reach the Bash
    tool of a sub-agent: the tool asks it, just before a command starts, with the id that the
    gate was given for that call (``subagent-<run>:<id>``, the one the layer keyed its answer
    by). Without it the tool has its default limit only.

    *bash_default_timeout_seconds* stops a command of a sub-agent that nothing else limits, as in
    the parent's own Bash tool; ``None`` is no limit.

    *bash_session_env* is asked by the Bash tool of a sub-agent just before a command starts,
    as the parent's own Bash tool asks it: the variables that the session adds to its commands
    (the PDD Kit environment). Without it the commands get the process environment only.
    """

    def __init__(
        self,
        *,
        stream_fn: Any,
        parent_model: Any,
        cwd: str = ".",
        get_api_key: Any | None = None,
        tiers: dict[str, str] | None = None,
        worktree_manager: Any | None = None,
        tool_call_gate: Any | None = None,
        bash_limits_for_call: Any | None = None,
        bash_session_env: Any | None = None,
        bash_default_timeout_seconds: float | None = DEFAULT_BASH_TIMEOUT_SECONDS,
    ) -> None:
        self._stream_fn = stream_fn
        self._parent_model = parent_model
        self._cwd = cwd
        self._get_api_key = get_api_key
        self._tiers = tiers
        self._worktree_manager = worktree_manager
        self._tool_call_gate = tool_call_gate
        self._bash_limits_for_call = bash_limits_for_call
        self._bash_session_env = bash_session_env
        self._bash_default_timeout_seconds = bash_default_timeout_seconds

    def with_worktree_manager(self, worktree_manager: Any) -> HarnessSubagentExecutor:
        """The same executor, with each sub-agent running in a worktree of *worktree_manager*.

        A copy rather than a re-construction: nothing configured on this executor (the
        gate above all) can be dropped by forgetting to pass it along.
        """
        derived = copy.copy(self)
        derived._worktree_manager = worktree_manager
        return derived

    @property
    def parent_provider(self) -> str | None:
        """The provider of the session's model, which a sub-agent's model may share."""
        provider = getattr(self._parent_model, "provider", None)
        return str(provider) if provider is not None else None

    @property
    def gated(self) -> bool:
        """Whether each tool call of a sub-agent goes through the session's gate."""
        return self._tool_call_gate is not None

    def _tool_call_hook(
        self,
        cwd: str,
        label: str | None,
        run_id: str,
        local_names: frozenset[str] = frozenset(),
        origin_extra: Mapping[str, Any] | None = None,
    ) -> Any:
        """A ``tool_call`` hook that puts one sub-agent run's calls through the gate.

        Tool call ids come from the model (``call_1``, ...) and repeat across sub-agents
        and the parent session, while a permission prompt is keyed by id, so each run gets
        its own prefix (*run_id*). The gate's verdict is returned as is; if it raises, the harness
        fails the call (an error result), so "no answer" is never taken as "allowed".
        """
        gate = self._tool_call_gate
        origin: dict[str, Any] = {"kind": "subagent", "cwd": cwd}
        if label:
            origin["label"] = label
        if origin_extra:
            origin.update(origin_extra)

        async def authorize(event: Any) -> Any:
            if event.toolName in local_names:
                return None  # a local tool (``run_agent``): nothing on the machine to judge
            return await gate(
                f"{run_id}:{event.toolCallId}",
                event.toolName,
                dict(event.input),
                origin=dict(origin),
            )

        return authorize

    def _resolve_model(self, tier: str | None, model: str | None) -> Any:
        if model:
            return _parse_model_id(model, self._parent_model)
        if tier:
            resolved = resolve_tier(tier, self._tiers, provider=self._parent_model.provider)
            if resolved:
                return _parse_model_id(resolved, self._parent_model)
        return self._parent_model

    async def run_agent(
        self,
        prompt: str,
        *,
        tier: str | None = None,
        model: str | None = None,
        label: str | None = None,
        phase: str | None = None,
        timeout_ms: float | None = None,
        schema: dict[str, Any] | None = None,
        cwd: str | None = None,
        tools: Sequence[str] | None = None,
        system_prompt: str | None = None,
        on_tool_start: Callable[[str, Any], None] | None = None,
        on_event: Callable[[Any], None] | None = None,
        origin_extra: Mapping[str, Any] | None = None,
        local_tools: Sequence[Any] | None = None,
    ) -> AgentResult:
        """Run one sub-agent to the end of its prompt.

        *tools* keeps only the coding tools of these names (a name that is not one of them is
        ignored: the list can only remove tools). *system_prompt* replaces the default system
        prompt of the sub-agent's harness. *on_tool_start* is called with the name and the
        arguments of each tool call of the sub-agent, as it starts; an error in it is logged
        and does not stop the run.

        *local_tools* are more tools for the sub-agent (``AgentTool`` objects) that only read
        or change state in this process: no files, no commands, no network (the ``board``
        tool of ``swarm``). Their calls do not go through the session's gate, because there
        is nothing on the machine for the gate to judge. A local tool with the name of a coding
        tool is refused: it would take that tool's place outside the gate.
        """
        start = time.monotonic()
        effective_model = self._resolve_model(tier, model)
        # Whoever calls this (the runtime does its own check first), the directory a
        # sub-agent works in is this executor's to vouch for: inside its project or not at all.
        effective_cwd = resolve_subagent_cwd(cwd, self._cwd) if cwd else self._cwd

        wt_path: str | None = None
        if self._worktree_manager is not None:
            try:
                wt_path = await self._worktree_manager.create()
                effective_cwd = wt_path
            except Exception as wt_exc:
                logger.warning(
                    "Worktree creation failed — cannot guarantee isolation",
                    exc_info=True,
                )
                return AgentResult(
                    error=f"worktree creation failed: {wt_exc}",
                    duration_ms=(time.monotonic() - start) * 1000,
                )

        try:
            return await self._run_in(
                prompt,
                effective_model=effective_model,
                effective_cwd=effective_cwd,
                wt_path=wt_path,
                label=label,
                phase=phase,
                timeout_ms=timeout_ms,
                schema=schema,
                start=start,
                tools=tools,
                system_prompt=system_prompt,
                on_tool_start=on_tool_start,
                on_event=on_event,
                origin_extra=origin_extra,
                local_tools=local_tools,
            )
        finally:
            # The worktree this call created goes with the call, whatever ended it: an
            # answer, a timeout, an error, a cancel. Only an answer's changes were applied.
            if wt_path is not None:
                await self._remove_worktree(wt_path)

    async def _run_in(
        self,
        prompt: str,
        *,
        effective_model: Any,
        effective_cwd: str,
        wt_path: str | None,
        label: str | None,
        phase: str | None,
        timeout_ms: float | None,
        schema: dict[str, Any] | None,
        start: float,
        tools: Sequence[str] | None = None,
        system_prompt: str | None = None,
        on_tool_start: Callable[[str, Any], None] | None = None,
        on_event: Callable[[Any], None] | None = None,
        origin_extra: Mapping[str, Any] | None = None,
        local_tools: Sequence[Any] | None = None,
    ) -> AgentResult:
        """One sub-agent run in *effective_cwd* (the worktree, when *wt_path* is set)."""
        from pi_agent_core.coding_tools import create_all_tools, create_bash_tool
        from pi_agent_harness.agent_harness import AgentHarness
        from pi_agent_harness.env import LocalExecutionEnv
        from pi_agent_harness.session.memory_storage import MemorySessionStorage
        from pi_agent_harness.session.session import Session

        storage = await MemorySessionStorage.create()
        session = Session(storage)
        env = LocalExecutionEnv(effective_cwd)
        run_id = f"subagent-{uuid.uuid4().hex[:8]}"
        tools_by_name = create_all_tools(effective_cwd)
        limits_for_call = self._bash_limits_for_call
        limits_for_run: Any | None = None
        if self._tool_call_gate is not None and limits_for_call is not None:
            # Only with a gate: the limits belong to the calls the gate let through.
            def limits_of_this_run(tool_call_id: str) -> Any:
                return limits_for_call(f"{run_id}:{tool_call_id}")

            limits_for_run = limits_of_this_run

        tools_by_name["bash"] = create_bash_tool(
            effective_cwd,
            prepare_env=self._bash_session_env,
            limits_for_call=limits_for_run,
            default_timeout_seconds=self._bash_default_timeout_seconds,
        )
        if tools is not None:
            allowed = set(tools)
            tools_by_name = {name: t for name, t in tools_by_name.items() if name in allowed}
        local_names: frozenset[str] = frozenset()
        if local_tools:
            coding_names = set(create_all_tools(effective_cwd))
            for tool in local_tools:
                if tool.name in coding_names or tool.name in local_names:
                    raise ValueError(f"local tool {tool.name!r} has the name of another tool")
                local_names = local_names | {tool.name}
                tools_by_name[tool.name] = tool

        harness = AgentHarness(
            session=session,
            model=effective_model,
            stream_fn=self._stream_fn,
            get_api_key=self._get_api_key,
            env=env,
            tools=list(tools_by_name.values()),
            system_prompt=system_prompt,
        )
        total = _UsageTotal()
        harness.subscribe(total.listener)
        if on_event is not None:
            # Subscribe before on_tool_start so X16 tool_start is buffered before log() drains.
            harness.subscribe(_event_listener(on_event))
        if on_tool_start is not None:
            harness.subscribe(_tool_start_listener(on_tool_start))
        model_name = _model_name(effective_model)
        if self._tool_call_gate is not None:
            harness.on(
                "tool_call",
                self._tool_call_hook(effective_cwd, label, run_id, local_names, origin_extra),
            )
            # The gate judges a call by the files as they are when it is asked. In parallel
            # mode it is asked about every call of one assistant message before any of them
            # runs, so a later call is judged on files that an earlier call is about to change.
            harness.tool_execution = "sequential"

        prompt_text = prompt
        if phase:
            prompt_text = f"[Phase: {phase}]\n\n{prompt}"
        if schema:
            schema_str = json.dumps(schema, indent=2)
            prompt_text += (
                f"\n\nRespond with JSON matching this schema:\n```json\n{schema_str}\n```"
            )

        try:
            if timeout_ms:
                task = asyncio.ensure_future(harness.prompt(prompt_text))
                try:
                    done, _ = await asyncio.wait([task], timeout=timeout_ms / 1000)
                except asyncio.CancelledError:
                    # ``asyncio.wait`` does not cancel what it waits for: without this, a
                    # cancel of this call (a cancelled turn) left the sub-agent running.
                    task.cancel()
                    await asyncio.gather(task, return_exceptions=True)
                    raise
                if not done:
                    task.cancel()
                    # gather, not ``suppress(CancelledError)``: a cancel of *this* call while
                    # it waits here must still get through.
                    await asyncio.gather(task, return_exceptions=True)
                    elapsed = (time.monotonic() - start) * 1000
                    return AgentResult(
                        error="timeout",
                        duration_ms=elapsed,
                        tokens_used=total.tokens_used,
                        usage=total.as_dict(),
                        model=model_name,
                    )
                assistant = task.result()
            else:
                assistant = await harness.prompt(prompt_text)
        except Exception as exc:
            logger.warning("Subagent failed: %s", exc, exc_info=True)
            return AgentResult(
                error=str(exc),
                duration_ms=(time.monotonic() - start) * 1000,
                tokens_used=total.tokens_used,
                usage=total.as_dict(),
                model=model_name,
            )

        text = _extract_text(assistant)

        failure = _failure_of(assistant)
        if failure is not None:
            # Not an answer: the caller gets the error, and a worktree's changes are not
            # applied (the worktree is removed by ``run_agent``).
            logger.warning("Subagent model call failed: %s", failure)
            return AgentResult(
                text=text or None,
                error=failure,
                duration_ms=(time.monotonic() - start) * 1000,
                tokens_used=total.tokens_used,
                usage=total.as_dict(),
                model=model_name,
            )

        structured = None
        if schema and text:
            with contextlib.suppress(json.JSONDecodeError):
                structured = json.loads(text)

        if wt_path is not None and self._worktree_manager is not None:
            try:
                await self._worktree_manager.apply_changes(wt_path)
            except Exception:
                logger.warning(
                    "Worktree apply_changes failed for %s — changes may be lost",
                    wt_path,
                    exc_info=True,
                )

        return AgentResult(
            text=text,
            structured=structured,
            tokens_used=total.tokens_used,
            duration_ms=(time.monotonic() - start) * 1000,
            usage=total.as_dict(),
            model=model_name,
        )

    async def _remove_worktree(self, wt_path: str) -> None:
        """Remove *wt_path*; a failure is logged, never raised over the run's own outcome."""
        if self._worktree_manager is None:
            return
        try:
            await self._worktree_manager.cleanup(wt_path)
        except Exception:
            logger.warning("Worktree cleanup failed for %s", wt_path, exc_info=True)
