"""A fake OpenAI-compatible chat-completions server that streams as fast as it can.

POST /v1/chat/completions (stream=true) answers with server-sent events, the way the OpenAI API
does. The reply depends on the request:

* while the request holds fewer than TOOL_TURNS messages of role "tool" after its last user
  message, the reply is TEXT_TOKENS_PER_TOOL_TURN text deltas and then one tool call
  (TOOL_NAME / TOOL_ARGS), so each prompt starts a new tool loop;
* after that, the reply is FINAL_TOKENS text deltas and finish_reason "stop".

Settings come from the environment (FAKE_*). It prints the port on stdout, then serves until killed.
No network outside 127.0.0.1.
"""

from __future__ import annotations

import asyncio
import json
import os
import sys

TOOL_TURNS = int(os.environ.get("FAKE_TOOL_TURNS", "0"))
TEXT_TOKENS_PER_TOOL_TURN = int(os.environ.get("FAKE_TOOL_TURN_TOKENS", "20"))
FINAL_TOKENS = int(os.environ.get("FAKE_FINAL_TOKENS", "200"))
TOKEN = os.environ.get("FAKE_TOKEN", "word ")
TOOL_NAME = os.environ.get("FAKE_TOOL_NAME", "ls")
TOOL_ARGS = os.environ.get("FAKE_TOOL_ARGS", '{"path": "."}')
ARG_FRAGMENT = int(os.environ.get("FAKE_ARG_FRAGMENT", "8"))
# Optional delay per token in seconds (0 = as fast as possible), and before the first byte.
TOKEN_DELAY = float(os.environ.get("FAKE_TOKEN_DELAY", "0"))
TTFT = float(os.environ.get("FAKE_TTFT", "0"))

_HEAD = {"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 0, "model": "fake"}


def _event(choices: list, usage: dict | None = None) -> bytes:
    body = dict(_HEAD, choices=choices)
    if usage is not None:
        body["usage"] = usage
    return b"data: " + json.dumps(body, separators=(",", ":")).encode() + b"\n\n"


def _delta(delta: dict, finish: str | None = None) -> bytes:
    return _event([{"index": 0, "delta": delta, "finish_reason": finish}])


TEXT_CHUNK = _delta({"content": TOKEN})
ROLE_CHUNK = _delta({"role": "assistant", "content": ""})


def _reply(tool_messages: int, prompt_chars: int) -> list[bytes]:
    out = [ROLE_CHUNK]
    if tool_messages < TOOL_TURNS:
        out += [TEXT_CHUNK] * TEXT_TOKENS_PER_TOOL_TURN
        call_id = f"call_{tool_messages}"
        out.append(
            _delta(
                {
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": call_id,
                            "type": "function",
                            "function": {"name": TOOL_NAME, "arguments": ""},
                        }
                    ]
                }
            )
        )
        for i in range(0, len(TOOL_ARGS), ARG_FRAGMENT):
            frag = TOOL_ARGS[i : i + ARG_FRAGMENT]
            out.append(_delta({"tool_calls": [{"index": 0, "function": {"arguments": frag}}]}))
        out.append(_delta({}, "tool_calls"))
        completion = TEXT_TOKENS_PER_TOOL_TURN + 10
    else:
        out += [TEXT_CHUNK] * FINAL_TOKENS
        out.append(_delta({}, "stop"))
        completion = FINAL_TOKENS
    prompt_tokens = max(1, prompt_chars // 4)
    out.append(
        _event(
            [],
            usage={
                "prompt_tokens": prompt_tokens,
                "completion_tokens": completion,
                "total_tokens": prompt_tokens + completion,
            },
        )
    )
    out.append(b"data: [DONE]\n\n")
    return out


async def _read_request(reader: asyncio.StreamReader) -> tuple[str, str, bytes] | None:
    line = await reader.readline()
    if not line:
        return None
    method, path, _ = line.decode().split(" ", 2)
    length = 0
    while True:
        header = await reader.readline()
        if header in (b"\r\n", b"\n", b""):
            break
        name, _, value = header.decode().partition(":")
        if name.strip().lower() == "content-length":
            length = int(value.strip())
    body = await reader.readexactly(length) if length else b""
    return method, path, body


async def _handle(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    try:
        while True:
            request = await _read_request(reader)
            if request is None:
                break
            _method, path, body = request
            if not path.rstrip("/").endswith("/chat/completions"):
                payload = b'{"data":[]}'
                writer.write(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: "
                    + str(len(payload)).encode()
                    + b"\r\n\r\n"
                    + payload
                )
                await writer.drain()
                continue
            data = json.loads(body or b"{}")
            messages = data.get("messages", [])
            # Tool results since the last user message: each prompt starts a new tool loop.
            last_user = max(
                (i for i, m in enumerate(messages) if m.get("role") == "user"), default=-1
            )
            tool_messages = sum(1 for m in messages[last_user + 1 :] if m.get("role") == "tool")
            chunks = _reply(tool_messages, len(body))
            writer.write(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n"
                b"transfer-encoding: chunked\r\ncache-control: no-cache\r\n\r\n"
            )
            if TTFT:
                await asyncio.sleep(TTFT)
            for chunk in chunks:
                writer.write(b"%x\r\n%s\r\n" % (len(chunk), chunk))
                if TOKEN_DELAY:
                    await writer.drain()
                    await asyncio.sleep(TOKEN_DELAY)
            writer.write(b"0\r\n\r\n")
            await writer.drain()
    except (ConnectionError, asyncio.IncompleteReadError):
        pass
    finally:
        writer.close()


async def main() -> None:
    server = await asyncio.start_server(_handle, "127.0.0.1", int(os.environ.get("FAKE_PORT", "0")))
    port = server.sockets[0].getsockname()[1]
    print(port, flush=True)
    sys.stdout.close()
    async with server:
        await server.serve_forever()


if __name__ == "__main__":
    asyncio.run(main())
