"""pi-agent-core for Python — agent runtime with LangChain LLM adapter."""

from __future__ import annotations

import importlib
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from pi_agent_core.adapters import (
        convert_to_langchain,
        default_convert_to_llm,
        langchain_stream,
        resolve_chat_model,
    )
    from pi_agent_core.agent import Agent
    from pi_agent_core.agent_loop import (
        agent_loop,
        agent_loop_continue,
        run_agent_loop,
        run_agent_loop_continue,
    )
    from pi_agent_core.messages import (
        AssistantMessage,
        Message,
        ToolResultMessage,
        UserMessage,
    )
    from pi_agent_core.transform import (
        downgrade_thinking,
        normalize_tool_call_ids,
        strip_unsupported_images,
        transform_messages,
    )
    from pi_agent_core.types import (
        AgentContext,
        AgentEvent,
        AgentLoopConfig,
        AgentMessage,
        AgentToolResult,
        ContextBudget,
        CostCalculator,
        MaxTurnsExceededError,
        Model,
        StreamFn,
    )

_EXPORTS: dict[str, tuple[str, str]] = {
    "convert_to_langchain": ("pi_agent_core.adapters", "convert_to_langchain"),
    "default_convert_to_llm": ("pi_agent_core.adapters", "default_convert_to_llm"),
    "langchain_stream": ("pi_agent_core.adapters", "langchain_stream"),
    "resolve_chat_model": ("pi_agent_core.adapters", "resolve_chat_model"),
    "Agent": ("pi_agent_core.agent", "Agent"),
    "agent_loop": ("pi_agent_core.agent_loop", "agent_loop"),
    "agent_loop_continue": ("pi_agent_core.agent_loop", "agent_loop_continue"),
    "run_agent_loop": ("pi_agent_core.agent_loop", "run_agent_loop"),
    "run_agent_loop_continue": ("pi_agent_core.agent_loop", "run_agent_loop_continue"),
    "AssistantMessage": ("pi_agent_core.messages", "AssistantMessage"),
    "Message": ("pi_agent_core.messages", "Message"),
    "ToolResultMessage": ("pi_agent_core.messages", "ToolResultMessage"),
    "UserMessage": ("pi_agent_core.messages", "UserMessage"),
    "downgrade_thinking": ("pi_agent_core.transform", "downgrade_thinking"),
    "normalize_tool_call_ids": ("pi_agent_core.transform", "normalize_tool_call_ids"),
    "strip_unsupported_images": ("pi_agent_core.transform", "strip_unsupported_images"),
    "transform_messages": ("pi_agent_core.transform", "transform_messages"),
    "AgentContext": ("pi_agent_core.types", "AgentContext"),
    "AgentEvent": ("pi_agent_core.types", "AgentEvent"),
    "AgentLoopConfig": ("pi_agent_core.types", "AgentLoopConfig"),
    "AgentMessage": ("pi_agent_core.types", "AgentMessage"),
    "AgentToolResult": ("pi_agent_core.types", "AgentToolResult"),
    "ContextBudget": ("pi_agent_core.types", "ContextBudget"),
    "CostCalculator": ("pi_agent_core.types", "CostCalculator"),
    "MaxTurnsExceededError": ("pi_agent_core.types", "MaxTurnsExceededError"),
    "Model": ("pi_agent_core.types", "Model"),
    "StreamFn": ("pi_agent_core.types", "StreamFn"),
}

__all__ = [
    "Agent",
    "AgentContext",
    "AgentEvent",
    "AgentLoopConfig",
    "AgentMessage",
    "AgentToolResult",
    "AssistantMessage",
    "ContextBudget",
    "CostCalculator",
    "MaxTurnsExceededError",
    "Message",
    "Model",
    "StreamFn",
    "ToolResultMessage",
    "UserMessage",
    "agent_loop",
    "agent_loop_continue",
    "convert_to_langchain",
    "default_convert_to_llm",
    "downgrade_thinking",
    "langchain_stream",
    "normalize_tool_call_ids",
    "resolve_chat_model",
    "run_agent_loop",
    "run_agent_loop_continue",
    "strip_unsupported_images",
    "transform_messages",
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
