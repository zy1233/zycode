"""pi-computer-use: cross-platform background desktop computer use via ``cua-driver``.

Connects to ``cua-driver mcp`` over stdio, exposes audited ``cua_*`` tools with fail-closed
permission annotations, bounds screenshot tokens in context, and provides ``/computer-use``.
"""

from __future__ import annotations

import importlib
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from pi_agent_core.extensions import ExtensionAPI
    from pi_computer_use.manager import ComputerUseManager
    from pi_computer_use.settings import ComputerUseSettings

_EXPORTS: dict[str, tuple[str, str]] = {
    "ComputerUseManager": ("pi_computer_use.manager", "ComputerUseManager"),
    "ComputerUseSettings": ("pi_computer_use.settings", "ComputerUseSettings"),
}

__all__ = ["ComputerUseManager", "ComputerUseSettings", "activate"]


def activate(pi: ExtensionAPI) -> None:
    """Extension entry point: wire hooks, turn barrier, cleanup, and ``/computer-use``.

    No child process is started during ``activate()``; ``session_start`` checks persisted
    session state and ``[computer_use]`` configuration before launching ``cua-driver``.
    """
    from pi_computer_use.manager import ComputerUseManager
    from pi_computer_use.settings import ComputerUseSettings

    settings = ComputerUseSettings.from_mapping(pi.get_settings())
    manager = ComputerUseManager(pi, settings=settings)

    pi.on("session_start", manager.on_session_start)
    pi.on("context", manager.on_context)
    pi.add_turn_barrier(manager.wait_started)
    pi.register_cleanup(manager.close)

    async def computer_use_command(args: str) -> None:
        pi.send_message(await manager.command(args))

    pi.register_command(
        "computer-use",
        description=(
            "Inspect or control desktop computer use "
            "(/computer-use [status|on|off|reconnect|doctor|exposure <curated|deferred|all>])"
        ),
        handler=computer_use_command,
    )


def __getattr__(name: str) -> Any:
    target = _EXPORTS.get(name)
    if target is None:
        raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
    mod_name, attr_name = target
    value = getattr(importlib.import_module(mod_name), attr_name)
    globals()[name] = value
    return value


def __dir__() -> list[str]:
    return sorted(set(globals()) | set(__all__))
