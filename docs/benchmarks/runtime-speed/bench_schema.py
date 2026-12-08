"""Time agent_tool_to_lc_schema for all built-in coding tools (once per LLM call in the adapter)."""

import json
import tempfile
import time

from pi_agent_core.adapters.langchain_convert import agent_tool_to_lc_schema
from pi_agent_core.coding_tools import create_all_tools

tools = list(create_all_tools(tempfile.mkdtemp()).values())
for t in tools:
    agent_tool_to_lc_schema(t)  # warm up
best = float("inf")
for _ in range(50):
    t0 = time.perf_counter()
    for t in tools:
        agent_tool_to_lc_schema(t)
    best = min(best, time.perf_counter() - t0)
print(json.dumps({"tools": len(tools), "ms_per_call": round(best * 1000, 3)}))
