"""Does a stable request prefix make the next request faster? (provider prompt cache)

Builds a conversation like an agent's (system prompt, tool calls with ids of the form
`chatcmpl-tool-<hex>`, long tool results from the Python standard library as filler) and sends it
twice in a row:

  stable:  the same tool-call ids in both requests (what a deterministic id mapping sends)
  random:  new random tool-call ids in each request (what pi-python sends today for ids that do
           not start with call_/toolu_)

It reports the time to the first streamed byte of content (TTFT), the total time, and the
cached prompt tokens that the endpoint reports. A fresh random salt goes into the system prompt
of each trial, so no trial reuses the cache of an earlier one.

Usage: python bench_cache.py model=<id> base_url=<url> [trials=3] [turns=20] [modes=stable,random,control]

The key comes from BENCH_LLM_KEY (a placeholder is sent when it is not set).
"""

from __future__ import annotations

import json
import os
import random
import string
import sys
import time
import urllib.request
from pathlib import Path

OPTS = dict(item.split("=", 1) for item in sys.argv[1:])
MODEL = OPTS["model"]
BASE_URL = OPTS["base_url"].rstrip("/")
TRIALS = int(OPTS.get("trials", "3"))
TURNS = int(OPTS.get("turns", "20"))
KEY = os.environ.get("BENCH_LLM_KEY", "sk-placeholder")

STDLIB = Path(os.__file__).parent
FILES = sorted(p for p in STDLIB.glob("*.py") if 6000 < p.stat().st_size < 9000)[:TURNS]


def rand_id() -> str:
    return "".join(random.choices(string.ascii_lowercase + string.digits, k=24))


def conversation(salt: str, ids: list[str]) -> list[dict]:
    msgs: list[dict] = [
        {"role": "system", "content": f"You are a careful coding agent. Session {salt}.\n" + "Rules: be brief.\n" * 50},
        {"role": "user", "content": "Read the files one by one, then summarize what they have in common."},
    ]
    for i, path in enumerate(FILES):
        call_id = ids[i]
        msgs.append(
            {
                "role": "assistant",
                "content": "",
                "tool_calls": [
                    {
                        "id": call_id,
                        "type": "function",
                        "function": {"name": "read", "arguments": json.dumps({"path": path.name})},
                    }
                ],
            }
        )
        msgs.append({"role": "tool", "tool_call_id": call_id, "content": path.read_text()})
    msgs.append({"role": "user", "content": "In one sentence: what do these files have in common?"})
    return msgs


def request(messages: list[dict]) -> dict:
    body = {
        "model": MODEL,
        "messages": messages,
        "stream": True,
        "max_tokens": 40,
        "temperature": 0,
        "stream_options": {"include_usage": True},
        "tools": [
            {
                "type": "function",
                "function": {
                    "name": "read",
                    "description": "Read a file",
                    "parameters": {
                        "type": "object",
                        "properties": {"path": {"type": "string"}},
                        "required": ["path"],
                    },
                },
            }
        ],
    }
    req = urllib.request.Request(
        f"{BASE_URL}/chat/completions",
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json", "Authorization": f"Bearer {KEY}"},
    )
    t0 = time.perf_counter()
    ttft = None
    usage = None
    with urllib.request.urlopen(req, timeout=300) as resp:
        for raw in resp:
            line = raw.decode().strip()
            if not line.startswith("data:") or line == "data: [DONE]":
                continue
            data = json.loads(line[5:])
            if ttft is None and data.get("choices") and data["choices"][0]["delta"].get("content"):
                ttft = time.perf_counter() - t0
            if data.get("usage"):
                usage = data["usage"]
    total = time.perf_counter() - t0
    details = (usage or {}).get("prompt_tokens_details") or {}
    return {
        "ttft": round(ttft or total, 3),
        "total": round(total, 3),
        "prompt_tokens": (usage or {}).get("prompt_tokens"),
        "cached": details.get("cached_tokens"),
    }


def main() -> None:
    print(f"files: {len(FILES)}, model {MODEL}")
    for trial in range(TRIALS):
        for mode in OPTS.get("modes", "stable,random,control").split(","):
            salt = rand_id()
            ids = [f"chatcmpl-tool-{rand_id()[:16]}" for _ in FILES]
            first = request(conversation(salt, ids))
            if mode == "random":
                ids = [f"call_{rand_id()}" for _ in FILES]
            msgs = conversation(salt, ids)
            if mode == "control":
                # Positive control: one changed character in the first tool result.
                msgs[3]["content"] = "#" + msgs[3]["content"]
            second = request(msgs)
            print(json.dumps({"trial": trial, "mode": mode, "first": first, "second": second}), flush=True)


main()
