"""In-process runtime benchmark of pi-python, layer by layer, with no real LLM.

Layers:
  L0  core   run_agent_loop + a cheap scripted StreamFn (no LangChain, no HTTP)
  L1  adapter run_agent_loop + langchain_stream + ChatOpenAI -> fake SSE server on 127.0.0.1
  L2  harness AgentHarness + JSONL session file + langchain_stream -> fake SSE server

Scenarios:
  stream   one turn, N text deltas, no tool call
  tools    K turns that each stream T deltas and call `ls`, then a final answer
  history  one short turn on top of H earlier messages (user/assistant/toolResult)

Usage: python bench_inproc.py <layer> <scenario> [key=value ...]
Prints one JSON line with wall and CPU seconds.
"""

from __future__ import annotations

import asyncio
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def _args() -> tuple[str, str, dict[str, str]]:
    layer, scenario, *rest = sys.argv[1:]
    opts = dict(item.split("=", 1) for item in rest)
    return layer, scenario, opts


LAYER, SCENARIO, OPTS = _args()
TOKENS = int(OPTS.get("tokens", "2000"))
TOOL_TURNS = int(OPTS.get("tool_turns", "20"))
TOOL_TURN_TOKENS = int(OPTS.get("tool_turn_tokens", "20"))
HISTORY = int(OPTS.get("history", "1000"))
REPEAT = int(OPTS.get("repeat", "3"))
TOKEN = OPTS.get("token", "word ")
PROFILE = OPTS.get("profile")


def _scenario_env() -> dict[str, str]:
    if SCENARIO == "stream":
        return {"FAKE_TOOL_TURNS": "0", "FAKE_FINAL_TOKENS": str(TOKENS)}
    if SCENARIO == "tools":
        return {
            "FAKE_TOOL_TURNS": str(TOOL_TURNS),
            "FAKE_TOOL_TURN_TOKENS": str(TOOL_TURN_TOKENS),
            "FAKE_FINAL_TOKENS": "50",
        }
    if SCENARIO == "history":
        return {"FAKE_TOOL_TURNS": "0", "FAKE_FINAL_TOKENS": "50"}
    raise SystemExit(f"unknown scenario {SCENARIO}")


def start_server() -> tuple[subprocess.Popen, int]:
    env = {**os.environ, **_scenario_env(), "FAKE_TOKEN": TOKEN}
    proc = subprocess.Popen(
        [sys.executable, str(HERE / "fake_openai.py")], stdout=subprocess.PIPE, env=env
    )
    port = int(proc.stdout.readline())
    return proc, port


def make_history(n: int):
    """n earlier messages: (user, assistant+toolCall, toolResult) triples, ~1 KB of text each."""
    from pi_agent_core.messages import AssistantMessage, ToolResultMessage, UserMessage

    out = []
    filler = "lorem ipsum dolor sit amet " * 40  # ~1 KB
    i = 0
    while len(out) < n:
        out.append(UserMessage(content=[{"type": "text", "text": f"question {i} {filler}"}]))
        out.append(
            AssistantMessage(
                content=[
                    {"type": "text", "text": f"answer {i} {filler}"},
                    {
                        "type": "toolCall",
                        "id": f"call_h{i}",
                        "name": "ls",
                        "arguments": {"path": "."},
                    },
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


# --------------------------------------------------------------------------------------------
# L0: a scripted StreamFn that does as little as the adapter's contract allows.


def scripted_stream_fn():
    from pi_agent_core.event_stream import AssistantMessageEventStream
    from pi_agent_core.messages import AssistantMessage, Usage
    from pi_agent_core.types import (
        DoneEvent,
        StartEvent,
        TextDeltaEvent,
        TextEndEvent,
        TextStartEvent,
        ToolCallDeltaEvent,
        ToolCallEndEvent,
        ToolCallStartEvent,
    )

    env = _scenario_env()
    tool_turns = int(env["FAKE_TOOL_TURNS"])
    per_turn = int(env.get("FAKE_TOOL_TURN_TOKENS", "0"))
    final = int(env["FAKE_FINAL_TOKENS"])

    async def stream_fn(model, context, options=None):
        stream = AssistantMessageEventStream()
        tool_count = sum(1 for m in context.messages if getattr(m, "role", None) == "toolResult")
        tool_turn = tool_count < tool_turns
        n = per_turn if tool_turn else final
        partial = AssistantMessage(content=[], provider=model.provider, model=model.model_id)

        async def produce():
            stream.push(StartEvent(partial=partial))
            text = ""
            stream.push(TextStartEvent(partial=partial))
            for _ in range(n):
                text += TOKEN
                partial.content = [{"type": "text", "text": text}]
                stream.push(TextDeltaEvent(partial=partial, delta=TOKEN))
                await asyncio.sleep(0)
            stream.push(TextEndEvent(partial=partial, content=text))
            if tool_turn:
                call = {
                    "type": "toolCall",
                    "id": f"call_{tool_count}",
                    "name": "ls",
                    "arguments": {"path": "."},
                }
                stream.push(ToolCallStartEvent(partial=partial, content_index=1))
                stream.push(ToolCallDeltaEvent(partial=partial, delta="{}", content_index=1))
                partial.content = [*partial.content, call]
                partial.stopReason = "toolUse"
                stream.push(ToolCallEndEvent(partial=partial, tool_call=call, content_index=1))
            partial.usage = Usage(input=10, output=n, totalTokens=10 + n)
            stream.push(DoneEvent(partial=partial, reason="toolUse" if tool_turn else "stop"))
            stream.set_final_message(partial)
            stream.end()

        stream._task = asyncio.create_task(produce())
        return stream

    return stream_fn


# --------------------------------------------------------------------------------------------


async def run_loop_layer(stream_fn, model, workdir: str) -> dict:
    from pi_agent_core.adapters.langchain_convert import default_convert_to_llm
    from pi_agent_core.agent_loop import run_agent_loop
    from pi_agent_core.coding_tools import create_coding_tools
    from pi_agent_core.messages import UserMessage
    from pi_agent_core.types import AgentContext, AgentLoopConfig

    tools = create_coding_tools(workdir)
    history = make_history(HISTORY) if SCENARIO == "history" else []
    counts = {"events": 0, "updates": 0}

    async def sink(event):
        counts["events"] += 1
        if event.type == "message_update":
            counts["updates"] += 1

    config = AgentLoopConfig(model=model, convert_to_llm=default_convert_to_llm, api_key="sk-fake")
    context = AgentContext(system_prompt="You are a benchmark.", messages=list(history), tools=tools)
    prompt = UserMessage(content=[{"type": "text", "text": "go"}])
    t0, c0 = time.perf_counter(), time.process_time()
    new = await run_agent_loop([prompt], context, config, sink, None, stream_fn)
    wall, cpu = time.perf_counter() - t0, time.process_time() - c0
    return {"wall": wall, "cpu": cpu, "messages": len(new), **counts}


async def run_harness_layer(stream_fn, model, workdir: str) -> dict:
    from pi_agent_core.coding_tools import create_coding_tools
    from pi_agent_harness import AgentHarness, Session
    from pi_agent_harness.session.jsonl_storage import JsonlSessionStorage

    tools = create_coding_tools(workdir)
    path = Path(workdir) / "sessions" / "s.jsonl"
    path.parent.mkdir(parents=True, exist_ok=True)
    storage = await JsonlSessionStorage.create_path(path, cwd=workdir, session_id="bench")
    session = Session(storage)
    if SCENARIO == "history":
        for message in make_history(HISTORY):
            await session.append_message(message)
    harness = AgentHarness(
        session=session,
        model=model,
        stream_fn=stream_fn,
        tools=tools,
        system_prompt="You are a benchmark.",
        get_api_key=lambda provider: "sk-fake",
        home=workdir,
    )
    counts = {"events": 0, "updates": 0}

    async def on_event(event, signal=None):
        counts["events"] += 1
        if getattr(event, "type", None) == "message_update":
            counts["updates"] += 1

    harness.subscribe(on_event)
    t0, c0 = time.perf_counter(), time.process_time()
    await harness.prompt("go")
    wall, cpu = time.perf_counter() - t0, time.process_time() - c0
    await harness.close()
    return {"wall": wall, "cpu": cpu, "bytes": path.stat().st_size, **counts}


async def one_run(port: int | None) -> dict:
    from pi_agent_core.types import Model

    with tempfile.TemporaryDirectory() as workdir:
        for i in range(10):
            Path(workdir, f"file{i}.txt").write_text("x\n")
        if LAYER == "core":
            model = Model(provider="openai", model_id="fake")
            return await run_loop_layer(scripted_stream_fn(), model, workdir)
        model = Model(provider="openai", model_id="fake", base_url=f"http://127.0.0.1:{port}/v1")
        if LAYER == "adapter":
            return await run_loop_layer(None, model, workdir)
        if LAYER == "harness":
            from pi_agent_core.adapters.langchain_stream import langchain_stream

            return await run_harness_layer(langchain_stream, model, workdir)
        if LAYER == "harness-core":
            return await run_harness_layer(scripted_stream_fn(), model, workdir)
    raise SystemExit(f"unknown layer {LAYER}")


async def amain() -> None:
    server = None
    port = None
    if LAYER in ("adapter", "harness"):
        server, port = start_server()
    try:
        # One warm-up run: imports, first connection, caches.
        await one_run(port)
        runs = []
        for _ in range(REPEAT):
            if PROFILE:
                import cProfile
                import pstats

                prof = cProfile.Profile()
                prof.enable()
                runs.append(await one_run(port))
                prof.disable()
                prof.dump_stats(PROFILE)
                pstats.Stats(prof).sort_stats("cumulative").print_stats(45)
                break
            runs.append(await one_run(port))
        best = min(runs, key=lambda r: r["wall"])
        print(
            json.dumps(
                {
                    "layer": LAYER,
                    "scenario": SCENARIO,
                    "opts": OPTS,
                    "best": best,
                    "walls": [round(r["wall"], 4) for r in runs],
                }
            )
        )
    finally:
        if server is not None:
            server.kill()


if __name__ == "__main__":
    asyncio.run(amain())
