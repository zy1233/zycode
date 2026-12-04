"""pi-computer-use: cross-platform background desktop computer use via ``cua-driver``.

Connects to ``cua-driver mcp`` over stdio, exposes audited ``cua_*`` tools with fail-closed
permission annotations, bounds screenshot tokens in context, and provides ``/computer-use``.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pi_computer_use.manager import ComputerUseManager
from pi_computer_use.settings import ComputerUseSettings

if TYPE_CHECKING:
    from pi_agent_core.extensions import ExtensionAPI

__all__ = ["ComputerUseManager", "ComputerUseSettings", "activate"]


def activate(pi: ExtensionAPI) -> None:
    """Extension entry point: wire hooks, turn barrier, cleanup, and ``/computer-use``.

    No child process is started during ``activate()``; ``session_start`` checks persisted
    session state and ``[computer_use]`` configuration before launching ``cua-driver``.
    """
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
