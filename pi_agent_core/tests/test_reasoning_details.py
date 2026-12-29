"""``reasoning_details``: the thinking that a gateway gives encrypted goes back as it came.

Found when ``replay_reasoning`` was tried on ``meta/muse-ember-1.1`` through OpenRouter: the text of
the thinking is only a short summary, so the model did not get its thinking back. The whole of it
is in the encrypted entries of ``reasoning_details``. Each test of the chain runs on both paths,
``openai_native`` and LangChain, and for both chat classes that can send the thinking.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import httpx
import pytest

pytest.importorskip("langchain_openai")
pytest.importorskip("langchain_deepseek")

from pi_agent_core.adapters import reasoning_details
from pi_agent_core.adapters.langchain_convert import convert_to_langchain
from pi_agent_core.adapters.openai_native import LANGCHAIN_STREAM_ENV
from pi_agent_core.adapters.reasoning_details import (
    Collector,
    Gate,
    from_chunk,
    is_refusal,
    service_address,
    to_text,
)
from pi_agent_core.messages import AssistantMessage, ToolResultMessage, UserMessage
from pi_agent_core.tests.test_openai_native import (
    GATEWAY,
    TEXT,
    Server,
    chunk,
    install,
    ls_mod,
    now,
    usage_chunk,
)
from pi_agent_core.types import LlmContext, Model, StreamOptions

VECTORS = json.loads(
    (
        Path(__file__).resolve().parents[2] / "tests/conformance/providers/reasoning_details.json"
    ).read_text(encoding="utf-8")
)


@pytest.fixture(autouse=True)
def _clean_state(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("DEEPSEEK_API_BASE", raising=False)
    monkeypatch.setattr(ls_mod, "_REPLAY_REFUSED", set())
    monkeypatch.setattr(reasoning_details, "_REFUSED", {})


# ---- the cases that pi-rust reads too ------------------------------------------------


@pytest.mark.parametrize("case", VECTORS["collect"], ids=lambda c: c["name"])
def test_the_pieces_of_a_stream_become_entries(case: dict[str, Any]):
    kept = Collector()
    for delta in case["deltas"]:
        kept.add(from_chunk(to_text(delta)))
    assert kept.entries == case["entries"]


@pytest.mark.parametrize("case", VECTORS["address"], ids=lambda c: str(c["base_url"]))
def test_the_address(case: dict[str, Any]):
    model = Model(provider="openai", model_id="m", base_url=case["base_url"])
    assert service_address(model) == case["address"]


@pytest.mark.parametrize("case", VECTORS["refusal"], ids=lambda c: c["body"][:40])
def test_what_is_a_refusal(case: dict[str, Any]):
    assert is_refusal(case["status"], case["body"]) is case["refused"]


def test_the_session_file_has_the_same_text_as_pi_rust_and_the_estimate_counts_the_thinking():
    compaction = pytest.importorskip("pi_agent_harness.compaction")
    line = VECTORS["session"]["line"]
    message = AssistantMessage.model_validate_json(line)
    written = json.dumps(message.model_dump(exclude_none=True), separators=(",", ":"))
    # The same fields in the same order (Python writes a cost of 0 as 0.0).
    assert json.loads(written, object_pairs_hook=list) == json.loads(line, object_pairs_hook=list)
    assert compaction.estimate_message_tokens(message) == VECTORS["session"]["estimate"]
    raw = {**json.loads(line), "reasoningReplay": "not an object"}
    read = AssistantMessage.model_validate(raw)
    gate = Gate("https://openrouter.ai/api/v1", "meta/muse", 0)
    assert gate.details(message)
    assert gate.details(read) is None


# ---- the whole chain -----------------------------------------------------------------


def encrypted(data: str) -> dict[str, Any]:
    return {"type": "reasoning.encrypted", "data": data, "id": None,
            "format": "meta-responses-v1", "index": 0}  # fmt: skip


def thinking_call(data: str) -> list[dict]:
    """A tool call after a summary in two pieces and one encrypted entry, as OpenRouter streams."""

    def piece(text: str) -> dict:
        entry = {"type": "reasoning.summary", "summary": text, "format": "meta-responses-v1",
                 "index": 0}  # fmt: skip
        return chunk({"reasoning": text, "reasoning_details": [entry]})

    call = {"index": 0, "id": "call_9", "type": "function",
            "function": {"name": "read", "arguments": "{}"}}  # fmt: skip
    return [
        piece("Short "),
        piece("summary"),
        chunk({"reasoning_details": [encrypted(data)]}),
        chunk({"tool_calls": [call]}),
        chunk({}, "tool_calls"),
        usage_chunk(
            prompt_tokens=9,
            completion_tokens=3000,
            total_tokens=3009,
            completion_tokens_details={"reasoning_tokens": 2900},
        ),
    ]


def sent_details(data: str) -> list[dict[str, Any]]:
    summary = {"type": "reasoning.summary", "summary": "Short summary",
               "format": "meta-responses-v1", "index": 0}  # fmt: skip
    return [summary, encrypted(data)]


def error(status: int, message: str) -> httpx.Response:
    return httpx.Response(status, json={"error": {"message": message}})


REFUSES_ENCRYPTED = "The encrypted content for item rs_1 could not be verified."


class Chain:
    """Asks the adapter with a fake server behind it, and keeps the bodies of the requests."""

    def __init__(self, monkeypatch: pytest.MonkeyPatch, provider: str) -> None:
        self._monkeypatch = monkeypatch
        self.provider = provider

    def serve(self, *replies: Any) -> None:
        self.server = Server(list(replies))
        install(self._monkeypatch, self.server)

    def model(self, **changes: Any) -> Model:
        fields = {"provider": self.provider, "model_id": "muse", "base_url": GATEWAY,
                  "reasoning": True, "replay_reasoning": True, **changes}  # fmt: skip
        return Model(**fields)

    async def ask(self, model: Model, messages: list[Any]) -> AssistantMessage:
        stream = await ls_mod.langchain_stream(
            model,
            LlmContext(
                system_prompt=None,
                messages=messages or [UserMessage(content="go", timestamp=now())],
                tools=[],
            ),
            StreamOptions(reasoning="high", api_key="sk-test", retry_base_delay=0.001),
        )
        async for _ in stream:
            pass
        return await stream.message_result()

    def sent(self, at: int) -> list[dict[str, Any]]:
        """The assistant messages of request *at*."""
        messages = json.loads(self.server.bodies[at])["messages"]
        return [m for m in messages if m["role"] == "assistant"]


@pytest.fixture(params=["native", "langchain"])
def path(request: pytest.FixtureRequest, monkeypatch: pytest.MonkeyPatch) -> str:
    if request.param == "native":
        monkeypatch.delenv(LANGCHAIN_STREAM_ENV, raising=False)
    else:
        monkeypatch.setenv(LANGCHAIN_STREAM_ENV, "1")
    return request.param


@pytest.fixture(params=["openai", "deepseek"])
def chain(request: pytest.FixtureRequest, path: str, monkeypatch: pytest.MonkeyPatch) -> Chain:
    return Chain(monkeypatch, request.param)


def and_result(answer: AssistantMessage) -> list[Any]:
    """*answer* and the result of its call, as the loop puts them in the history."""
    result = ToolResultMessage(
        toolCallId="call_9",
        toolName="read",
        content=[{"type": "text", "text": "x"}],
        timestamp=now(),
    )
    return [answer, result]


@pytest.mark.asyncio
async def test_they_go_back_as_they_came_also_after_a_reload(chain: Chain):
    chain.serve(thinking_call("ONE"), thinking_call("TWO"), TEXT)
    first = await chain.ask(chain.model(), [])
    assert first.stopReason == "toolUse", first
    assert first.reasoningReplay == {"endpoint": GATEWAY, "details": sent_details("ONE")}
    assert first.content[0] == {"type": "thinking", "thinking": "Short summary"}
    history = and_result(first)
    history += and_result(await chain.ask(chain.model(), history))
    # The session file: the message is written and read again.
    history = [
        type(m).model_validate(json.loads(json.dumps(m.model_dump(exclude_none=True))))
        for m in history
    ]
    await chain.ask(chain.model(), history)

    one, two = chain.sent(2)
    for message, data in ((one, "ONE"), (two, "TWO")):
        assert message["reasoning_details"] == sent_details(data)
        assert message["tool_calls"][0]["id"] == "call_9"
        # The summary does not go as if it were the thinking.
        assert "reasoning_content" not in message


@pytest.mark.asyncio
async def test_without_the_switch_nothing_is_kept_and_nothing_goes_back(chain: Chain):
    chain.serve(thinking_call("ONE"), TEXT)
    model = chain.model(replay_reasoning=False)
    answer = await chain.ask(model, [])
    assert answer.reasoningReplay is None
    assert "reasoningReplay" not in answer.model_dump(exclude_none=True)
    # Also not from a history that has some.
    kept = answer.model_copy(
        update={"reasoningReplay": {"endpoint": GATEWAY, "details": sent_details("OLD")}}
    )
    await chain.ask(model, and_result(kept))
    assert "reasoning" not in str(chain.sent(1))


@pytest.mark.asyncio
@pytest.mark.parametrize("change", [{"model_id": "other"}, {"base_url": "http://other.test/v1"}])
async def test_another_model_or_address_never_gets_them(chain: Chain, change: dict[str, str]):
    chain.serve(thinking_call("ONE"), TEXT)
    answer = await chain.ask(chain.model(), [])
    assert answer.reasoningReplay
    await chain.ask(chain.model(**change), and_result(answer))
    (sent,) = chain.sent(1)
    assert "reasoning_details" not in sent
    assert sent["reasoning_content"] == ""  # nor the summary


def error_in_the_stream(message: str, code: int = 400) -> dict[str, Any]:
    """The error of a server that began its answer before the provider refused the request."""
    return chunk({"content": ""}, "error", error={"code": code, "message": message})


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "refusal",
    [
        error(400, REFUSES_ENCRYPTED),
        # OpenRouter can hide the words of the provider.
        error(400, "Provider returned error"),
        [error_in_the_stream("Provider returned error")],
    ],
    ids=["named", "hidden", "in-the-stream"],
)
async def test_refused_details_are_left_out_once_and_new_ones_go_back_again(
    chain: Chain, caplog: pytest.LogCaptureFixture, refusal: Any
):
    chain.serve(thinking_call("AZURE"), refusal, thinking_call("OPENAI"), TEXT)
    first = await chain.ask(chain.model(), [])
    first.timestamp -= 10
    history = and_result(first)
    second = await chain.ask(chain.model(), history)
    assert second.stopReason == "toolUse", second
    assert "with the thinking (reasoning_details) of the earlier" in caplog.text
    history += and_result(second)
    await chain.ask(chain.model(), history)

    assert len(chain.server.bodies) == 4  # one refusal, one more request
    assert chain.sent(1)[0]["reasoning_details"] == sent_details("AZURE")
    assert "reasoning_details" not in chain.sent(2)[0]
    old, new = chain.sent(3)
    assert "reasoning_details" not in old
    assert new["reasoning_details"] == sent_details("OPENAI")


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "broken",
    [
        [error_in_the_stream("upstream died", 502)],
        [chunk({"content": "Hal"}), error_in_the_stream("Provider returned error")],
    ],
    ids=["another-code", "after-the-first-chunk"],
)
async def test_another_error_in_the_stream_is_not_a_refusal(chain: Chain, broken: list[dict]):
    chain.serve(thinking_call("ONE"), broken, TEXT)
    first = await chain.ask(chain.model(), [])
    answer = await chain.ask(chain.model(), and_result(first))
    assert answer.stopReason == "error"
    assert len(chain.server.bodies) == 2
    await chain.ask(chain.model(), and_result(first))
    assert chain.sent(2)[0]["reasoning_details"] == sent_details("ONE")


OPENROUTER = "https://openrouter.ai/api/v1"


@pytest.mark.asyncio
async def test_openrouter_gets_them_with_no_setting(chain: Chain):
    chain.serve(thinking_call("ONE"), TEXT, TEXT)
    unset = chain.model(base_url=OPENROUTER, replay_reasoning=None)
    first = await chain.ask(unset, [])
    assert first.reasoningReplay == {"endpoint": OPENROUTER, "details": sent_details("ONE")}
    # A message whose text is all that there is: nothing says that it is not a summary.
    plain = AssistantMessage(
        content=[{"type": "thinking", "thinking": "a text"}, {"type": "text", "text": "Hm."}],
        provider=chain.provider,
        model="muse",
        timestamp=now(),
    )
    said = first.model_copy(
        update={"content": [first.content[0], {"type": "text", "text": "I read it."}]}
    )
    history = [plain, *and_result(first), said]
    await chain.ask(unset, history)
    old, new, last = chain.sent(1)
    assert "reasoning" not in str(old)
    assert "reasoning_content" not in new
    # The message is the one that ``replay_reasoning = true`` sends.
    await chain.ask(chain.model(base_url=OPENROUTER), history)
    assert chain.sent(2)[1:] == [new, last]
    assert last == {
        "role": "assistant",
        "content": "I read it.",
        "reasoning_details": sent_details("ONE"),
    }
    assert new["reasoning_details"] == sent_details("ONE")
    assert new["content"] == ""


@pytest.mark.asyncio
async def test_a_refusal_with_no_setting_changes_nothing_else(chain: Chain):
    chain.serve(thinking_call("ONE"), error(400, "Provider returned error"), TEXT)
    unset = chain.model(base_url=OPENROUTER, replay_reasoning=None)
    history = and_result(await chain.ask(unset, []))
    answer = await chain.ask(unset, history)
    assert answer.stopReason == "stop", answer
    # What an agent sends that never knew the entries.
    off = chain.model(base_url=OPENROUTER, replay_reasoning=False)
    await chain.ask(off, history)
    assert chain.sent(2) == chain.sent(3)


@pytest.mark.parametrize("case", VECTORS["default"], ids=str)
def test_who_gets_the_thinking(case: dict[str, Any]):
    model = Model(
        provider=case["provider"],
        model_id="m",
        base_url=case["base_url"],
        replay_reasoning=case["replay_reasoning"],
        reasoning=True,
    )
    assert ls_mod._replays_reasoning(model, case["level"]) is case["text"]
    assert ls_mod._keeps_details(model, case["level"]) is case["details"]


@pytest.mark.asyncio
async def test_a_second_refusal_of_the_same_request_is_an_error(chain: Chain):
    refusal = error(400, REFUSES_ENCRYPTED)
    chain.serve(thinking_call("ONE"), refusal, refusal, TEXT)
    first = await chain.ask(chain.model(), [])
    answer = await chain.ask(chain.model(), and_result(first))
    assert answer.stopReason == "error"
    assert len(chain.server.bodies) == 3
    # The request without the entries did not work, so they are not to blame.
    await chain.ask(chain.model(), and_result(first))
    assert chain.sent(3)[0]["reasoning_details"] == sent_details("ONE")


@pytest.mark.asyncio
async def test_an_endpoint_that_refuses_both_fields_is_asked_with_neither(chain: Chain):
    chain.serve(
        thinking_call("ONE"),
        error(422, "reasoning_details: Extra inputs are not permitted"),
        error(422, "reasoning_content: Extra inputs are not permitted"),
        TEXT,
    )
    first = await chain.ask(chain.model(), [])
    answer = await chain.ask(chain.model(), and_result(first))
    assert answer.stopReason == "stop", answer
    assert "reasoning" not in str(chain.sent(3))


@pytest.mark.asyncio
async def test_an_error_about_something_else_takes_nothing_away(chain: Chain):
    chain.serve(thinking_call("ONE"), error(400, "maximum context length is 8192 tokens"), TEXT)
    first = await chain.ask(chain.model(), [])
    answer = await chain.ask(chain.model(), and_result(first))
    assert answer.stopReason == "error"
    await chain.ask(chain.model(), and_result(first))
    assert chain.sent(2)[0]["reasoning_details"] == sent_details("ONE")


@pytest.mark.asyncio
async def test_a_cut_answer_keeps_none(chain: Chain):
    chain.serve(["not json"], TEXT)

    def broken() -> httpx.Response:
        first = json.dumps(chunk({"reasoning_details": [encrypted("HALF")]}))
        return httpx.Response(
            200,
            headers={"content-type": "text/event-stream"},
            content=f"data: {first}\n\ndata: {{broken\n\n".encode(),
        )

    chain.serve(broken)
    answer = await chain.ask(chain.model(), [])
    assert answer.stopReason == "error"
    assert answer.reasoningReplay is None


def test_the_third_refusal_keeps_all_of_them_out():
    model = Model(provider="openai", model_id="muse", base_url=GATEWAY)
    message = AssistantMessage(
        content=[],
        model="muse",
        timestamp=200,
        reasoningReplay={"endpoint": GATEWAY, "details": [encrypted("x")]},
    )

    def goes() -> bool:
        gate = Gate.of(model)
        assert gate is not None
        return gate.details(message) is not None

    def refuse(at: int) -> None:
        gate = Gate.of(model)
        assert gate is not None
        gate.remember_refusal(at)

    assert goes()
    refuse(200)
    assert goes()  # the answer to the refused request itself
    refuse(201)
    assert not goes()
    message.timestamp = 500
    assert goes()
    refuse(300)
    assert not goes()


def test_anthropic_never_gets_them():
    """Anthropic reads a ``signature`` as its own, so the entries are no field of a block."""
    message = AssistantMessage(
        content=[{"type": "thinking", "thinking": "a summary"}, {"type": "text", "text": "done"}],
        provider="anthropic",
        model="claude",
        timestamp=now(),
        reasoningReplay={"endpoint": GATEWAY, "details": [encrypted("SECRET")]},
    )
    model = Model(provider="anthropic", model_id="claude", base_url=GATEWAY, reasoning=True,
                  replay_reasoning=True)  # fmt: skip
    (sent,) = convert_to_langchain([message], model=model)
    assert "SECRET" not in repr(sent)
    assert "signature" not in repr(sent)


def test_deepseek_own_api_gets_the_text_that_there_is():
    message = AssistantMessage(
        content=[{"type": "thinking", "thinking": "the text"}, {"type": "text", "text": "done"}],
        provider="openai",
        model="deepseek-chat",
        timestamp=now(),
        reasoningReplay={"endpoint": GATEWAY, "details": [encrypted("x")]},
    )
    for replay in (False, True):
        model = Model(provider="deepseek", model_id="deepseek-chat", reasoning=True,
                      replay_reasoning=replay)  # fmt: skip
        (sent,) = convert_to_langchain([message], model=model)
        assert sent.additional_kwargs == {"reasoning_content": "the text"}
