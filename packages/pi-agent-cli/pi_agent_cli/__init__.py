"""Standard ACP agent over AgentHarness.

The agent also uses a few items beyond standard ACP, for example ``pi/session/delete`` and
``pi/yolo_mode_changed``. ``docs/specs/2026-11-05-acp-extension-registry.md`` lists all of them.
"""

from __future__ import annotations

import importlib
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from pi_agent_cli.agent import PiAcpAgent
    from pi_agent_cli.config import (
        CliConfig,
        expand_config_path,
        load_config,
        make_get_api_key,
        pi_home,
    )

_EXPORTS: dict[str, tuple[str, str]] = {
    "PiAcpAgent": ("pi_agent_cli.agent", "PiAcpAgent"),
    "CliConfig": ("pi_agent_cli.config", "CliConfig"),
    "expand_config_path": ("pi_agent_cli.config", "expand_config_path"),
    "load_config": ("pi_agent_cli.config", "load_config"),
    "make_get_api_key": ("pi_agent_cli.config", "make_get_api_key"),
    "pi_home": ("pi_agent_cli.config", "pi_home"),
}

__all__ = [
    "CliConfig",
    "PiAcpAgent",
    "expand_config_path",
    "load_config",
    "make_get_api_key",
    "pi_home",
]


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
