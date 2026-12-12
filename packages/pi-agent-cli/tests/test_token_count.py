"""Real token counts for ``pi/session/context`` (ACP extension X13): ``token_count``.

Record: ``docs/specs/2026-12-12-context-breakdown.md``, section 7. The rules under test:

* The manifest picks a tokenizer from the model id (the last part after ``/``, lower case, the
  first prefix that matches). ``tokenizer`` in the config overrides it; ``none`` turns it off.
* The texts that the breakdown reads give the same estimate as compaction: the estimate stays
  the default, with the same numbers.
* A tokenizer counts the same texts. A part with an image stays an estimate in part, and says
  ``estimate``. pi-rust gives the same numbers for the same case (``token_count.rs``).
* A tokenizer file is downloaded once, from ``HF_ENDPOINT``, at the pinned revision, and its
  SHA-256 is checked. ``ZYCODE_TOKENIZER_DOWNLOAD=0`` turns downloads off. A slow download goes
  on in the background, and the answer says ``downloading``.
* The provider count is by difference from a base request, is kept by the hash of the request,
  and falls back to the local count with the note ``provider_failed``.
"""

from __future__ import annotations

import asyncio
import hashlib
import json
import threading
from collections import OrderedDict
from dataclasses import replace
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

import pytest
from acp import RequestError
from test_context_breakdown import PROJECT, SCHEMA, _Tool
from test_context_usage import Script, make_agent, make_config

from pi_agent_cli.config import _from_toml
from pi_agent_cli.context_usage import (
    CONTEXT_PARTS,
    context_breakdown,
    context_breakdown_result,
    context_texts,
    count_context,
    estimate_parts,
)
from pi_agent_cli.token_count import (
    AnthropicCounter,
    Manifest,
    ProviderError,
    TokenizerSpec,
    TokenizerStore,
    load_tokenizer_file,
    manifest,
    tokenizer_for_model,
)
from pi_agent_core.messages import AssistantMessage, ToolResultMessage, Usage, UserMessage
from pi_agent_harness.compaction import estimate_message_tokens
from pi_agent_harness.messages import (
    BashExecutionMessage,
    BranchSummaryMessage,
    CompactionSummaryMessage,
    CustomMessage,
)

REPO = Path(__file__).resolve().parents[3]
TINY = REPO / "crates" / "zycode-acp" / "tests" / "data" / "tiny_tokenizer.json"
TINY_SHA = hashlib.sha256(TINY.read_bytes()).hexdigest()
# Chinese text, so the tokenizer merges more than one byte into a token.
CHINESE = "你好，世界。请读取这个文件，然后写出结果。"  # noqa: RUF001
REVISION = "0123456789abcdef0123456789abcdef01234567"


def _table(sha256: str | None = TINY_SHA) -> Manifest:
    spec = TokenizerSpec("tiny", "Tiny", "test/tiny", REVISION, "tokenizer.json", sha256)
    return Manifest(tokenizers={"tiny": spec}, models=(("tiny-", "tiny"),))


def _store(tmp_path: Path, **kwargs: Any) -> TokenizerStore:
    return TokenizerStore(
        tmp_path / "cache", table=_table(kwargs.pop("sha256", TINY_SHA)), **kwargs
    )


def _cached_store(tmp_path: Path) -> TokenizerStore:
    store = _store(tmp_path, env={"ZYCODE_TOKENIZER_DOWNLOAD": "0"})
    path = store.path(store.table.tokenizers["tiny"])
    path.parent.mkdir(parents=True)
    path.write_bytes(TINY.read_bytes())
    return store


# --- The manifest -------------------------------------------------------------------------


def test_the_manifest_is_whole():
    table = manifest()
    assert table.tokenizers and table.models
    for spec in table.tokenizers.values():
        assert len(spec.revision) == 40 and int(spec.revision, 16) >= 0
        assert spec.sha256 is None or len(spec.sha256) == 64
        assert spec.file.endswith(".json")
    for prefix, name in table.models:
        assert prefix == prefix.lower() and name in table.tokenizers


@pytest.mark.parametrize(
    ("model_id", "expected"),
    [
        ("gpt-4o-mini", "o200k"),
        ("openai/gpt-4.1", "o200k"),
        ("gpt-5-codex", "o200k"),
        ("o3-mini", "o200k"),
        ("gpt-4-turbo", "cl100k"),
        ("gpt-3.5-turbo", "cl100k"),
        ("deepseek-ai/DeepSeek-V3.1", "deepseek-v3"),
        ("deepseek-r1-distill", "deepseek-v3"),
        ("Qwen/Qwen3.5-9B", "qwen3.5"),
        ("qwen3-coder-plus", "qwen3"),
        ("qwen2.5-72b-instruct", "qwen3"),
        # No tokenizer is published, or the id does not say which version it is.
        ("claude-sonnet-4-5", None),
        ("deepseek-chat", None),
        ("qwen-max", None),
        ("mock", None),
    ],
)
def test_the_manifest_picks_the_tokenizer_from_the_model_id(model_id, expected):
    assert tokenizer_for_model(model_id, None) == expected


def test_the_config_overrides_the_manifest():
    assert tokenizer_for_model("deepseek-chat", "deepseek-v3") == "deepseek-v3"
    assert tokenizer_for_model("gpt-4o", "none") is None
    assert tokenizer_for_model("gpt-4o", "no-such-tokenizer") is None


def test_the_tokenizer_of_a_model_is_read_and_never_inherited():
    config = _from_toml(
        {
            "model": {"provider": "openai", "id": "deepseek-chat", "tokenizer": "deepseek-v3"},
            "models": [
                {"id": "other"},
                {"id": "local", "tokenizer": "none"},
                {"id": "typo", "tokenizer": "o300k"},
            ],
        }
    )
    choices = {choice.id: choice for choice in config.model_choices()}
    assert choices["deepseek-chat"].tokenizer == "deepseek-v3"
    assert choices["other"].tokenizer is None
    assert choices["local"].tokenizer == "none"
    assert choices["typo"].tokenizer is None
    assert any('tokenizer of the "typo" entry' in note for note in config.auto.notes)


# --- The texts ----------------------------------------------------------------------------


def _other_messages() -> list[Any]:
    image = {"type": "image", "data": "AAAA", "mimeType": "image/png"}
    return [
        UserMessage(content=[{"type": "text", "text": "look"}, image], timestamp=1),
        BashExecutionMessage(command="ls -la", output="a.txt\nb.txt", exitCode=0, timestamp=1),
        CustomMessage(customType="note", content="from an extension", display=True, timestamp=1),
        BranchSummaryMessage(summary="the other branch", fromId="x", timestamp=1),
        {"role": "custom", "content": "raw", "summary": "and a summary"},
    ]


def test_the_texts_give_the_estimate_of_compaction():
    messages = _other_messages()
    texts = context_texts("", [], messages)
    parts = estimate_parts(texts)
    in_user = [m for m in messages if not isinstance(m, BranchSummaryMessage)]
    assert parts["user_messages"] == (sum(estimate_message_tokens(m) for m in in_user), 4)
    assert parts["summaries"] == (estimate_message_tokens(messages[3]), 1)
    assert texts["user_messages"].images == 1
    assert "ls -la" in texts["user_messages"].texts


# --- The tokenizer ------------------------------------------------------------------------


def _parity_case() -> tuple[str, list[_Tool], list[Any]]:
    """The case that ``token_count.rs`` of pi-rust counts too, with the same numbers."""
    assistant = AssistantMessage(
        content=[
            {"type": "thinking", "thinking": "Read the file first."},
            {"type": "text", "text": "I read the file."},
            {"type": "toolCall", "id": "c1", "name": "read", "arguments": {"path": "x"}},
        ],
        usage=Usage(input=10, totalTokens=10),
        stopReason="toolUse",
        timestamp=1,
    )
    image = {"type": "image", "data": "AAAA", "mimeType": "image/png"}
    messages = [
        CompactionSummaryMessage(summary="be kind be brief", tokensBefore=1, timestamp=1),
        UserMessage(
            content=[{"type": "text", "text": CHINESE}, image],
            timestamp=1,
        ),
        assistant,
        ToolResultMessage(
            toolCallId="c1",
            toolName="read",
            content=[{"type": "text", "text": "The tool returns the content of the file as text."}],
            timestamp=1,
        ),
    ]
    system = "You are an expert coding assistant. Read a file and write the result." + PROJECT
    return system, [_Tool("read", SCHEMA)], messages


# The numbers of the tiny tokenizer (crates/zycode-acp/tests/data/tiny_tokenizer.json) for the
# parity case. ``the_tokenizer_counts_as_pi_python_does`` in token_count.rs has the same table.
PARITY = {
    "system_prompt": (22, 0),
    "context_files": (118, 2),
    "skills": (0, 0),
    "tool_definitions": (26, 1),
    "user_messages": (1218, 1),
    "assistant_text": (6, 0),
    "reasoning": (8, 0),
    "tool_calls": (8, 1),
    "tool_results": (12, 1),
    "summaries": (7, 1),
}


@pytest.mark.asyncio
async def test_the_tokenizer_counts_each_part(tmp_path):
    system, tools, messages = _parity_case()
    texts = context_texts(system, tools, messages)
    counter = load_tokenizer_file(TINY)

    counted = await count_context(texts, model_id="tiny-model", store=_cached_store(tmp_path))

    assert counted.counter == {"method": "tokenizer", "tokenizer": "tiny"}
    assert counted.parts == PARITY
    for part in CONTEXT_PARTS:
        item = texts[part]
        assert counted.parts[part][0] == sum(counter.count(item.texts)) + 1200 * item.images
    assert counted.methods["user_messages"] == "estimate"  # it has an image
    assert {counted.methods[p] for p in CONTEXT_PARTS if p != "user_messages"} == {"tokenizer"}
    result = context_breakdown_result(
        "s1", counted.parts, used=None, size=None, methods=counted.methods, counter=counted.counter
    )
    assert result["estimator"] == "chars/4"
    assert result["counter"]["tokenizer"] == "tiny"
    assert result["parts"][0] == {"kind": "system_prompt", "tokens": 22, "method": "tokenizer"}
    assert result["estimatedTokens"] == sum(tokens for tokens, _ in PARITY.values())


@pytest.mark.asyncio
async def test_without_a_tokenizer_the_estimate_stays(tmp_path):
    system, tools, messages = _parity_case()
    texts = context_texts(system, tools, messages)

    counted = await count_context(texts, model_id="mock", store=_cached_store(tmp_path))

    assert counted.parts == context_breakdown(system, tools, messages)
    assert set(counted.methods.values()) == {"estimate"}
    assert counted.counter == {"method": "estimate", "note": "no_tokenizer"}


# --- The download -------------------------------------------------------------------------


class _Server:
    """A Hugging Face mirror on localhost that serves the tiny tokenizer."""

    def __init__(self, delay: float = 0.0) -> None:
        self.paths: list[str] = []
        self.release = threading.Event()
        if delay == 0.0:
            self.release.set()
        body = TINY.read_bytes()
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                outer.paths.append(self.path)
                outer.release.wait(5)
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *args: Any) -> None:
                pass

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    @property
    def endpoint(self) -> str:
        return f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def __enter__(self) -> _Server:
        self.thread.start()
        return self

    def __exit__(self, *exc: object) -> None:
        self.release.set()
        self.httpd.shutdown()
        self.httpd.server_close()


@pytest.mark.asyncio
async def test_a_tokenizer_is_downloaded_once_and_checked(tmp_path):
    with _Server() as server:
        store = _store(tmp_path, env={"HF_ENDPOINT": server.endpoint})
        first = await store.get("tiny")
        second = await store.get("tiny")
    assert first.counter is not None and second.counter is first.counter
    assert server.paths == [f"/test/tiny/resolve/{REVISION}/tokenizer.json"]
    assert store.path(store.table.tokenizers["tiny"]).read_bytes() == TINY.read_bytes()
    assert store.path(store.table.tokenizers["tiny"]).name == "tiny-0123456789ab.json"


@pytest.mark.asyncio
async def test_a_file_with_another_sha256_is_not_kept(tmp_path):
    with _Server() as server:
        store = _store(tmp_path, env={"HF_ENDPOINT": server.endpoint}, sha256="0" * 64)
        loaded = await store.get("tiny")
    assert loaded.counter is None and loaded.note == "download_failed"
    assert "SHA-256" in (loaded.detail or "")
    assert not store.cache_dir.exists() or not any(store.cache_dir.iterdir())


@pytest.mark.asyncio
async def test_downloads_can_be_turned_off(tmp_path):
    store = _store(tmp_path, env={"ZYCODE_TOKENIZER_DOWNLOAD": "0"})
    loaded = await store.get("tiny")
    assert (loaded.counter, loaded.note) == (None, "download_off")


@pytest.mark.asyncio
async def test_a_slow_download_goes_on_and_the_answer_says_so(tmp_path):
    with _Server(delay=1.0) as server:
        store = _store(tmp_path, env={"HF_ENDPOINT": server.endpoint}, wait_seconds=0.05)
        system, tools, messages = _parity_case()
        counted = await count_context(
            context_texts(system, tools, messages), model_id="tiny-1", store=store
        )
        assert counted.counter == {"method": "estimate", "tokenizer": "tiny", "note": "downloading"}
        server.release.set()
        for _ in range(100):
            loaded = await store.get("tiny")
            if loaded.counter is not None:
                break
            await asyncio.sleep(0.05)
    assert loaded.counter is not None
    assert len(server.paths) == 1  # the second request waited for the same download


# --- The provider -------------------------------------------------------------------------


class _FakeProvider:
    """``count_tokens``: 7 for the base request, plus one token for 4 characters of system
    prompt, plus one for 10 characters of tool definitions."""

    def __init__(self, fail: bool = False) -> None:
        self.bodies: list[dict[str, Any]] = []
        self.fail = fail

    async def __call__(self, body: dict[str, Any]) -> int:
        if self.fail:
            raise ProviderError("HTTP 429 from the provider: rate limited")
        self.bodies.append(body)
        tools = json.dumps(body.get("tools", []))
        return 7 + len(body.get("system", "")) // 4 + (len(tools) // 10 if "tools" in body else 0)


@pytest.mark.asyncio
async def test_the_provider_counts_each_part_by_difference(tmp_path):
    system, tools, messages = _parity_case()
    texts = context_texts(system, tools, messages)
    call = _FakeProvider()
    cache: OrderedDict[str, int] = OrderedDict()
    tool_defs = [{"name": "read", "description": "Read a file", "input_schema": SCHEMA}]

    counted = await count_context(
        texts,
        mode="provider",
        model_id="claude-x",
        provider=AnthropicCounter("claude-x", call, cache),
        tools=tool_defs,
    )

    assert counted.counter == {"method": "provider"}
    assert counted.parts["system_prompt"][0] == len(texts["system_prompt"].texts[0]) // 4
    assert counted.parts["tool_definitions"] == (len(json.dumps(tool_defs)) // 10, 1)
    assert counted.parts["skills"] == (0, 0)
    assert counted.parts["user_messages"][0] == len(texts["user_messages"].texts[0]) // 4 + 1200
    assert counted.methods["user_messages"] == "estimate"
    assert counted.methods["tool_results"] == "provider"
    assert all(body["model"] == "claude-x" for body in call.bodies)
    assert {"messages": [{"role": "user", "content": "."}], "model": "claude-x"} in call.bodies
    asked = len(call.bodies)

    again = await count_context(
        texts,
        mode="provider",
        model_id="claude-x",
        provider=AnthropicCounter("claude-x", call, cache),
        tools=tool_defs,
    )
    assert again.parts == counted.parts
    assert len(call.bodies) == asked  # nothing changed, so nothing is asked again


@pytest.mark.asyncio
async def test_a_failed_provider_count_falls_back_to_the_tokenizer(tmp_path):
    system, tools, messages = _parity_case()
    counted = await count_context(
        context_texts(system, tools, messages),
        mode="provider",
        model_id="tiny-model",
        store=_cached_store(tmp_path),
        provider=AnthropicCounter("tiny-model", _FakeProvider(fail=True)),
    )
    assert counted.parts == PARITY
    assert counted.counter == {
        "method": "tokenizer",
        "tokenizer": "tiny",
        "note": "provider_failed",
        "detail": "HTTP 429 from the provider: rate limited",
    }


@pytest.mark.asyncio
async def test_a_provider_with_no_count_endpoint_says_so(tmp_path):
    counted = await count_context(
        context_texts("p" * 40, [], []), mode="provider", model_id="mock", provider=None
    )
    assert counted.counter == {"method": "estimate", "note": "provider_unsupported"}


# --- Over the agent ------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_the_agent_refuses_an_unknown_count(tmp_path):
    agent, _ = make_agent(tmp_path, Script())
    session_id = (await agent.new_session(cwd=str(tmp_path))).session_id
    with pytest.raises(RequestError):
        await agent.ext_method("pi/session/context", {"sessionId": session_id, "count": "all"})


@pytest.mark.asyncio
async def test_the_agent_asks_anthropic_only_when_the_client_asks(tmp_path):
    config = replace(make_config(), provider="anthropic", model_id="claude-x", api_key_env="NO_KEY")
    agent, _ = make_agent(tmp_path, Script(), config)
    call = _FakeProvider()
    agent._count_call = lambda base_url, api_key: call
    session_id = (await agent.new_session(cwd=str(tmp_path))).session_id

    local = await agent.ext_method("pi/session/context", {"sessionId": session_id})
    assert call.bodies == []
    assert local["counter"] == {"method": "estimate", "note": "no_tokenizer"}

    exact = await agent.ext_method(
        "pi/session/context", {"sessionId": session_id, "count": "provider"}
    )
    assert exact["counter"] == {"method": "provider"}
    assert {row["method"] for row in exact["parts"]} == {"provider"}
    assert call.bodies and all("tools" in b or "system" in b or b["messages"] for b in call.bodies)
    tool_bodies = [b for b in call.bodies if "tools" in b]
    assert tool_bodies and all(t["name"] and "input_schema" in t for t in tool_bodies[0]["tools"])


@pytest.mark.asyncio
async def test_the_agent_says_when_the_provider_cannot_count(tmp_path):
    agent, _ = make_agent(tmp_path, Script())
    session_id = (await agent.new_session(cwd=str(tmp_path))).session_id
    result = await agent.ext_method(
        "pi/session/context", {"sessionId": session_id, "count": "provider"}
    )
    assert result["counter"] == {"method": "estimate", "note": "provider_unsupported"}
