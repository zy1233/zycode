"""Session lifecycle, dynamic tool exposure, context pruning, and ``/computer-use`` command."""

from __future__ import annotations

import asyncio
import contextlib
import logging
import re
from pathlib import Path
from typing import TYPE_CHECKING, Any

from pi_agent_core.extensions import ToolDefinition
from pi_agent_core.types import AgentToolResult
from pi_computer_use.context import prune_computer_use_screenshots
from pi_computer_use.policy import (
    CURATED_CORE_TOOLS,
    annotations_for_tool,
    execution_mode_for_tool,
    prompt_guidelines_for_tool,
    prompt_snippet_for_tool,
    public_name,
)
from pi_computer_use.settings import (
    BARRIER_WAIT,
    ComputerUseSettings,
    ExposureMode,
    build_child_env,
    effective_no_overlay,
    effective_text_only,
    resolve_driver_binary,
    validate_launch_policy,
)
from pi_computer_use.tools import normalize_tool_schema

if TYPE_CHECKING:
    from mcp.types import Tool

    from pi_agent_core.extensions import ExtensionAPI
    from pi_computer_use.connection import CuaDriverConnection

logger = logging.getLogger(__name__)

STATE_ENTRY_TYPE = "pi.computer_use_state"

_INSTALL_HINT = (
    "Install cua-driver with one of:\n"
    '  macOS / Linux: /bin/bash -c "$(curl -fsSL https://cua.ai/driver/install.sh)"\n'
    "  Windows (PS):  irm https://cua.ai/driver/install.ps1 | iex\n"
    '  Python wheel:  pip install "pi-computer-use-py[bundled]" (or pip install cua-driver)\n'
    "Or set [computer_use].command in ~/.pi-python/agent.toml or PI_CUA_DRIVER_CMD."
)

_SAFE_SESSION_RE = re.compile(r"[^a-zA-Z0-9_.-]")


class ComputerUseManager:
    """Owns the ``cua-driver`` connection and registered ``cua_*`` tools for one session."""

    def __init__(self, pi: ExtensionAPI, *, settings: ComputerUseSettings) -> None:
        self._pi = pi
        self._settings = settings
        self.enabled: bool = settings.enabled
        self.exposure: ExposureMode = settings.exposure
        self._taken: set[str] = set()
        self._public: dict[str, str] = {}
        self._said: set[str] = set()
        self._connection: CuaDriverConnection | None = None
        self._binary: str | None = None
        self._binary_source: str = "missing"
        self._last_error: str | None = None

    @property
    def registered_tool_names(self) -> list[str]:
        return sorted(self._public.values())

    def _safe_cwd(self) -> str | None:
        try:
            return self._pi.cwd
        except RuntimeError:
            return None

    def _screenshot_dir(self) -> Path:
        try:
            session_id = self._pi.session_id
        except RuntimeError:
            session_id = "session"
        safe_id = _SAFE_SESSION_RE.sub("_", session_id)[:80] or "session"
        return self._pi.home / "cache" / "computer-use" / safe_id

    def _say(self, kind: str, text: str) -> None:
        if kind in self._said:
            return
        self._said.add(kind)
        try:
            self._pi.notify(text)
        except Exception:
            logger.warning("pi-computer-use: could not notify user (%s)", kind)

    def on_session_start(self, _event: Any = None) -> None:
        """Restore persisted ``/computer-use`` toggles and start the driver when enabled."""
        try:
            entries = self._pi.get_custom_entries(STATE_ENTRY_TYPE)
        except RuntimeError:
            entries = []
        for entry in entries:
            data = getattr(entry, "data", None)
            if not isinstance(data, dict):
                continue
            if isinstance(data.get("enabled"), bool):
                self.enabled = data["enabled"]
            exp = data.get("exposure")
            if exp in ("curated", "deferred", "all"):
                self.exposure = exp

        if self.enabled:
            self.start_background()

    def _make_connection(self, binary: str) -> CuaDriverConnection:
        from pi_computer_use.connection import CuaDriverConnection

        return CuaDriverConnection(
            binary=binary,
            settings=self._settings,
            cwd=self._safe_cwd(),
            home=self._pi.home,
            on_ready=self._on_ready,
            on_event=self._on_connection_event,
            screenshot_dir=self._screenshot_dir(),
        )

    def start_background(self) -> bool:
        """Validate policy/binary and start ``cua-driver`` in a background task."""
        policy_error = validate_launch_policy(self._settings)
        if policy_error is not None:
            self._last_error = policy_error
            self._say("policy", policy_error)
            return False

        binary, source = resolve_driver_binary(self._settings)
        self._binary = binary
        self._binary_source = source
        if binary is None:
            self._last_error = "cua-driver binary not found."
            self._say(
                "missing-binary",
                "Computer use is enabled, but `cua-driver` was not found. "
                "Run /computer-use status for installation instructions.",
            )
            return False

        self._last_error = None
        if self._connection is None:
            self._connection = self._make_connection(binary)
        else:
            self._connection.update_binary(binary, self._settings)
        self._connection.start()
        return True

    async def wait_started(self) -> None:
        """Hold the first turn briefly while ``cua-driver`` finishes initializing."""
        conn = self._connection
        if not self.enabled or conn is None:
            return
        if not conn.is_starting or conn.barrier_spent:
            return
        watcher = asyncio.ensure_future(conn.wait_started())
        try:
            await asyncio.wait({watcher}, timeout=BARRIER_WAIT)
        finally:
            watcher.cancel()
        if conn.is_starting:
            conn.barrier_spent = True
            self._say(
                "slow",
                "cua-driver is still starting. Computer-use tools will join in a later turn.",
            )

    async def close(self) -> None:
        if self._connection is not None:
            await self._connection.close()

    def _on_connection_event(self, _conn: CuaDriverConnection, kind: str, text: str) -> None:
        self._last_error = text
        self._say(kind, text)

    def _has_discovery_tool(self) -> bool:
        get_active = getattr(self._pi, "get_active_tools", None)
        if not callable(get_active):
            return False
        try:
            active = set(get_active())
        except Exception:
            return False
        return bool(active & {"codemode", "tool_search"})

    def _should_defer(self, raw_tool: str) -> bool:
        if self.exposure == "all":
            return False
        if not self._has_discovery_tool():
            return False
        if self.exposure == "deferred":
            return True
        return raw_tool not in CURATED_CORE_TOOLS

    def _on_ready(self, connection: CuaDriverConnection, tools: dict[str, Tool]) -> None:
        for raw_tool, mcp_tool in tools.items():
            if raw_tool in self._public:
                continue
            name = public_name(raw_tool, self._taken)
            try:
                self._pi.register_tool(
                    self._definition(
                        connection,
                        raw_tool,
                        name,
                        mcp_tool,
                        deferred=self._should_defer(raw_tool),
                    )
                )
            except Exception:
                self._taken.discard(name)
                logger.warning("cua-driver: could not register tool %r", raw_tool, exc_info=True)
                continue
            self._public[raw_tool] = name
        self._sync_tool_exposure()

    def _sync_tool_exposure(self) -> None:
        if not self._public:
            return
        all_names = list(self._public.values())
        try:
            if not self.enabled:
                self._pi.activate_tools(all_names, undefer=True)
                self._pi.deactivate_tools(all_names, defer=False)
                return

            active_names = [pub for raw, pub in self._public.items() if not self._should_defer(raw)]
            deferred_names = [pub for raw, pub in self._public.items() if self._should_defer(raw)]
            if active_names:
                self._pi.activate_tools(active_names, undefer=True)
            if deferred_names:
                self._pi.deactivate_tools(deferred_names, defer=True)
        except RuntimeError:
            pass

    @staticmethod
    def _definition(
        connection: CuaDriverConnection,
        raw_tool: str,
        public: str,
        mcp_tool: Tool,
        *,
        deferred: bool,
    ) -> ToolDefinition:
        async def execute(
            tool_call_id: str,
            params: Any,
            signal: Any | None = None,
            on_update: Any | None = None,
        ) -> AgentToolResult:
            args = dict(params) if isinstance(params, dict) else {}
            return await connection.call(raw_tool, args, signal)

        description = (mcp_tool.description or "").strip()
        if not description:
            description = f'Cua Driver tool "{raw_tool}".'

        return ToolDefinition(
            name=public,
            description=description,
            parameters=normalize_tool_schema(mcp_tool.inputSchema),
            execute=execute,
            label=f"cua: {raw_tool}",
            prompt_snippet=prompt_snippet_for_tool(raw_tool),
            prompt_guidelines=prompt_guidelines_for_tool(raw_tool),
            execution_mode=execution_mode_for_tool(raw_tool),
            annotations=annotations_for_tool(raw_tool),
            deferred=deferred,
        )

    def on_context(self, event: Any) -> dict[str, Any] | None:
        """Evict older computer-use screenshots beyond ``max_screenshots_in_context``."""
        messages = getattr(event, "messages", None)
        if not isinstance(messages, list):
            return None
        names = set(self._public.values()) or None
        pruned, evicted = prune_computer_use_screenshots(
            messages,
            max_screenshots=self._settings.max_screenshots_in_context,
            tool_names=names,
        )
        if evicted <= 0:
            return None
        return {"messages": pruned}

    def _persist_state(self) -> None:
        with contextlib.suppress(RuntimeError):
            self._pi.append_entry(
                STATE_ENTRY_TYPE,
                {"enabled": self.enabled, "exposure": self.exposure},
            )

    async def command(self, args: str) -> str:
        """Handle ``/computer-use [status|on|off|reconnect|doctor|exposure ...]``."""
        tokens = args.strip().split()
        sub = tokens[0].lower() if tokens else "status"

        if sub in ("status", ""):
            return await self.status()

        if sub == "on":
            policy_error = validate_launch_policy(self._settings)
            if policy_error is not None:
                self._last_error = policy_error
                return f"Cannot enable computer use: {policy_error}"
            binary, source = resolve_driver_binary(self._settings)
            self._binary = binary
            self._binary_source = source
            if binary is None:
                self._last_error = "cua-driver binary not found."
                return f"Cannot enable computer use: `cua-driver` was not found.\n\n{_INSTALL_HINT}"

            self.enabled = True
            self._last_error = None
            if self._connection is None:
                self._connection = self._make_connection(binary)
                self._connection.start()
                await self._connection.wait_started()
            else:
                self._connection.update_binary(binary, self._settings)
                if self._connection.state != "ready":
                    await self._connection.reconnect()
            self._sync_tool_exposure()
            self._persist_state()
            return await self.status()

        if sub == "off":
            self.enabled = False
            self._sync_tool_exposure()
            if self._connection is not None:
                await self._connection.stop()
            self._persist_state()
            return "Computer use disabled for this session."

        if sub == "reconnect":
            if not self.enabled:
                return "Computer use is disabled. Run `/computer-use on` to enable it."
            policy_error = validate_launch_policy(self._settings)
            if policy_error is not None:
                self._last_error = policy_error
                return f"Cannot reconnect computer use: {policy_error}"
            binary, source = resolve_driver_binary(self._settings)
            self._binary = binary
            self._binary_source = source
            if binary is None:
                self._last_error = "cua-driver binary not found."
                return (
                    f"Cannot reconnect computer use: `cua-driver` was not found.\n\n{_INSTALL_HINT}"
                )
            if self._connection is None:
                self._connection = self._make_connection(binary)
                self._connection.start()
                await self._connection.wait_started()
            else:
                from pi_computer_use.connection import ConnectionUnavailable

                self._connection.update_binary(binary, self._settings)
                try:
                    await self._connection.reconnect()
                except ConnectionUnavailable as exc:
                    return str(exc)
            self._sync_tool_exposure()
            return await self.status()

        if sub == "doctor":
            return await self.doctor()

        if sub == "exposure":
            if len(tokens) != 2 or tokens[1].lower() not in ("curated", "deferred", "all"):
                return "Usage: /computer-use exposure <curated|deferred|all>"
            self.exposure = tokens[1].lower()  # type: ignore[assignment]
            self._sync_tool_exposure()
            self._persist_state()
            return f"Computer use tool exposure set to `{self.exposure}`.\n\n{await self.status()}"

        return (
            "Usage: /computer-use [status|on|off|reconnect|doctor|exposure <curated|deferred|all>]"
        )

    async def status(self) -> str:
        """Return a human-readable summary of ``cua-driver`` state and tool counts."""
        binary, source = resolve_driver_binary(self._settings)
        self._binary = binary
        self._binary_source = source

        version: str | None = None
        if binary is not None:
            from pi_computer_use.connection import probe_binary_version

            version = await probe_binary_version(binary, build_child_env(self._settings))

        conn = self._connection
        if conn is not None and conn.state == "ready":
            await conn.probe()

        conn_state = conn.state if conn is not None else "stopped"
        if conn is not None and conn.error and conn.state in ("failed", "dead"):
            conn_state = f"{conn.state} ({conn.error})"

        active_count = 0
        deferred_count = 0
        if self.enabled and self._public:
            for raw in self._public:
                if self._should_defer(raw):
                    deferred_count += 1
                else:
                    active_count += 1

        policy_error = validate_launch_policy(self._settings)
        profile_line = f"Permission profile: {self._settings.permission_mode}"
        if policy_error is not None and self._settings.permission_mode == "bounded":
            profile_line += " (inactive: blocked by policy error)"

        lines = [
            f"Computer use: {'enabled' if self.enabled else 'disabled'}",
            f"Connection: {conn_state}",
            profile_line,
            (
                f"Exposure: {self.exposure} "
                f"(active: {active_count}, deferred: {deferred_count}, "
                f"discovered: {len(self._public)})"
            ),
            (
                f"Modes: text_only={effective_text_only(self._settings)}, "
                f"no_overlay={effective_no_overlay(self._settings)}, "
                f"telemetry={'on' if self._settings.telemetry else 'off'}"
            ),
        ]
        if binary is not None:
            ver_part = f" ({version})" if version else ""
            lines.append(f"Binary: {binary}{ver_part} [source: {source}]")
        else:
            lines.append(f"Binary: not found\n{_INSTALL_HINT}")

        if conn is not None and conn.log_path is not None:
            lines.append(f"Log: {conn.log_path}")

        if policy_error is not None:
            lines.append(f"Policy error: {policy_error}")
        elif self._last_error and conn_state == "stopped":
            lines.append(f"Last error: {self._last_error}")

        return "\n".join(lines)

    async def doctor(self) -> str:
        """Run ``health_report`` over MCP when connected, or ``cua-driver doctor`` otherwise."""
        policy_error = validate_launch_policy(self._settings)
        binary, source = resolve_driver_binary(self._settings)
        self._binary = binary
        self._binary_source = source

        profile_desc = self._settings.permission_mode
        if policy_error is not None and self._settings.permission_mode == "bounded":
            profile_desc = f"{profile_desc} (inactive)"
        header = [f"Computer use doctor (enabled={self.enabled}, profile={profile_desc})"]
        if policy_error is not None:
            header.append(f"Policy error: {policy_error}")

        conn = self._connection
        if conn is not None and conn.state == "ready" and "health_report" in conn._tools:
            try:
                result = await conn.call("health_report", {}, None)
                body = "\n".join(
                    str(b.get("text", ""))
                    for b in result.content
                    if b.get("type") == "text" and str(b.get("text", "")).strip()
                )
                header.append(f"Binary: {binary} [source: {source}]")
                if body:
                    header.append(body)
                return "\n".join(header)
            except Exception as exc:
                header.append(f"MCP health_report failed ({exc}); falling back to CLI doctor.")

        if binary is None:
            header.append(f"Binary: not found\n\n{_INSTALL_HINT}")
            return "\n".join(header)

        from pi_computer_use.connection import run_cli_doctor

        code, output = await run_cli_doctor(binary, build_child_env(self._settings))
        header.append(f"Binary: {binary} [source: {source}]")
        header.append(f"Exit code: {code}")
        if output:
            header.append(output)
        return "\n".join(header)
