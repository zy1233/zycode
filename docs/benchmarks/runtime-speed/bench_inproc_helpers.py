"""Shared helpers for the benchmarks."""

from __future__ import annotations


def make_history(n: int, filler_repeat: int = 40):
    """n earlier messages: (user, assistant+toolCall, toolResult) triples, ~1 KB of text each."""
    from pi_agent_core.messages import AssistantMessage, ToolResultMessage, UserMessage

    out = []
    filler = "lorem ipsum dolor sit amet " * filler_repeat
    i = 0
    while len(out) < n:
        out.append(UserMessage(content=[{"type": "text", "text": f"question {i} {filler}"}]))
        out.append(
            AssistantMessage(
                content=[
                    {"type": "text", "text": f"answer {i} {filler}"},
                    {"type": "toolCall", "id": f"call_h{i}", "name": "ls", "arguments": {"path": "."}},
                ],
                provider="openai",
                model="fake",
                stopReason="toolUse",
            )
        )
        out.append(
            ToolResultMessage(
                toolCallId=f"call_h{i}",
                toolName="ls",
                content=[{"type": "text", "text": f"result {i} {filler}"}],
            )
        )
        i += 1
    return out[:n]
