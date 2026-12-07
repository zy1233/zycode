from __future__ import annotations

import importlib
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from pi_agent_core.adapters.langchain_convert import (
        convert_to_langchain,
        default_convert_to_llm,
    )
    from pi_agent_core.adapters.langchain_stream import langchain_stream, resolve_chat_model
    from pi_agent_core.adapters.langchain_tools import from_langchain_tool, from_langchain_tools

_EXPORTS: dict[str, tuple[str, str]] = {
    "convert_to_langchain": ("pi_agent_core.adapters.langchain_convert", "convert_to_langchain"),
    "default_convert_to_llm": (
        "pi_agent_core.adapters.langchain_convert",
        "default_convert_to_llm",
    ),
    "langchain_stream": ("pi_agent_core.adapters.langchain_stream", "langchain_stream"),
    "resolve_chat_model": ("pi_agent_core.adapters.langchain_stream", "resolve_chat_model"),
    "from_langchain_tool": ("pi_agent_core.adapters.langchain_tools", "from_langchain_tool"),
    "from_langchain_tools": ("pi_agent_core.adapters.langchain_tools", "from_langchain_tools"),
}

__all__ = [
    "convert_to_langchain",
    "default_convert_to_llm",
    "from_langchain_tool",
    "from_langchain_tools",
    "langchain_stream",
    "resolve_chat_model",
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
