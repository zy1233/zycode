"""Cost of each step that runs once per LLM call, as a function of the history length.

The sdk_transform column calls the OpenAI SDK's request walk directly. Since the SDK
pass-through (pi_agent_core/adapters/sdk_passthrough.py), a request of the adapter does not
pay it: the column shows the cost that the pass-through takes away.

Usage: python bench_percall.py [history=...]   (prints ms per step)
"""

from __future__ import annotations

import asyncio
import json
import sys
import tempfile
import time

sys.path.insert(0, __file__.rsplit("/", 1)[0])
from bench_inproc_helpers import make_history  # noqa: E402

OPTS = dict(item.split("=", 1) for item in sys.argv[1:])
SIZES = [int(x) for x in OPTS.get("history", "0,100,300,1000,3000").split(",")]


def timeit(fn, n: int = 5) -> float:
    best = float("inf")
    for _ in range(n):
        t0 = time.perf_counter()
        fn()
        best = min(best, time.perf_counter() - t0)
    return best * 1000


async def atimeit(fn, n: int = 5) -> float:
    best = float("inf")
    for _ in range(n):
        t0 = time.perf_counter()
        await fn()
        best = min(best, time.perf_counter() - t0)
    return best * 1000


async def main() -> None:
    from openai.types.chat import completion_create_params
    from openai._utils import async_maybe_transform

    from pi_agent_core.adapters.langchain_convert import agent_tool_to_lc_schema, convert_to_langchain
    from pi_agent_core.adapters.langchain_stream import resolve_chat_model
    from pi_agent_core.coding_tools import create_coding_tools
    from pi_agent_core.transform import transform_messages
    from pi_agent_core.types import Model
    from pi_agent_harness.session.session import _message_to_dict, build_session_context
    from pi_agent_harness.types import MessageEntry

    tmp = tempfile.mkdtemp()
    tools = create_coding_tools(tmp)
    model = Model(provider="openai", model_id="fake", base_url="http://127.0.0.1:9/v1")

    def schemas():
        out = []
        for t in tools:
            s = agent_tool_to_lc_schema(t)
            out.append(
                {
                    "type": "function",
                    "function": {"name": t.name, "description": t.description, "parameters": s},
                }
            )
        return out

    print(f"tools: {len(tools)}")
    print(f"schemas (x{len(tools)} tools): {timeit(schemas):.2f} ms")
    chat_holder = {}

    def resolve():
        chat_holder["chat"] = resolve_chat_model(model, "sk-fake", None)

    print(f"resolve_chat_model: {timeit(resolve):.2f} ms")
    tool_schemas = schemas()

    def bind():
        chat_holder["bound"] = chat_holder["chat"].bind_tools(tool_schemas)

    print(f"bind_tools: {timeit(bind):.2f} ms")
    print()
    print(
        "history | session_ctx | transform | to_langchain | lc_payload | sdk_transform | json | total"
    )
    for n in SIZES:
        history = make_history(n)
        entries = []
        parent = None
        for i, m in enumerate(history):
            e = MessageEntry(
                id=f"e{i}", parentId=parent, timestamp="2026-12-08T00:00:00.000Z",
                message=_message_to_dict(m),
            )
            entries.append(e)
            parent = e.id
        t_ctx = timeit(lambda: build_session_context(entries))
        msgs = build_session_context(entries).messages
        t_tr = timeit(lambda: transform_messages(msgs, model))
        tr = transform_messages(msgs, model)
        t_lc = timeit(lambda: convert_to_langchain(tr, "You are a benchmark.", model))
        lc = convert_to_langchain(tr, "You are a benchmark.", model)
        chat = chat_holder["chat"]
        t_payload = timeit(lambda: chat._get_request_payload(lc, tools=tool_schemas))
        payload = chat._get_request_payload(lc)
        payload["tools"] = tool_schemas
        payload["stream"] = True

        async def sdk():
            await async_maybe_transform(
                payload, completion_create_params.CompletionCreateParamsStreaming
            )

        t_sdk = await atimeit(sdk, 3)
        t_json = timeit(lambda: json.dumps(payload))
        total = t_ctx + t_tr + t_lc + t_payload + t_sdk + t_json
        print(
            f"{n:7d} | {t_ctx:11.2f} | {t_tr:9.2f} | {t_lc:12.2f} | {t_payload:10.2f} | "
            f"{t_sdk:13.2f} | {t_json:5.2f} | {total:.2f}"
        )


asyncio.run(main())
