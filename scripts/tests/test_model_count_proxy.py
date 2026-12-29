"""``scripts/model_count_proxy.py``: one count of tokens for every agent program."""

from __future__ import annotations

import http.client
import http.server
import importlib.util
import io
import json
import sys
import threading
import time
import urllib.error
import urllib.request
from collections.abc import Callable
from pathlib import Path
from types import ModuleType, SimpleNamespace
from typing import Any

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "model_count_proxy.py"
USAGE = {
    "prompt_tokens": 100,
    "completion_tokens": 7,
    "prompt_tokens_details": {"cached_tokens": 60},
}


@pytest.fixture
def mod(monkeypatch: pytest.MonkeyPatch) -> ModuleType:
    spec = importlib.util.spec_from_file_location("model_count_proxy", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    monkeypatch.setitem(sys.modules, spec.name, module)  # dataclass reads the annotations there
    spec.loader.exec_module(module)
    monkeypatch.delenv("OPENROUTER_API_KEY", raising=False)
    monkeypatch.setenv("NO_PROXY", "127.0.0.1")
    return module


class Provider:
    """The model's side. ``answers`` are (status, payload); a list payload is a stream."""

    def __init__(self, answers: list[tuple[int, Any]]):
        self.seen: list[tuple[dict[str, Any], str | None]] = []
        self.records: dict[str, Any] = {}  # what /generation knows
        provider = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args: Any) -> None:
                pass

            def do_GET(self) -> None:
                found = provider.records.get(self.path.partition("/generation?id=")[2])
                data = json.dumps({"data": found}).encode()
                self.send_response(200 if found else 404)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_POST(self) -> None:
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                provider.seen.append((body, self.headers.get("Authorization")))
                status, payload = answers[min(len(provider.seen), len(answers)) - 1]
                stream = isinstance(payload, list)
                kind = "text/event-stream" if stream else "application/json"
                data = stream_of(payload) if stream else json.dumps(payload).encode()
                self.send_response(status)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"


def stream_of(parts: list[dict[str, Any]]) -> bytes:
    lines = [": a comment", *(f"data: {json.dumps(part)}" for part in parts), "data: [DONE]"]
    return ("\n\n".join(lines) + "\n\n").encode()


Start = Callable[..., tuple[Any, Provider, Callable[..., tuple[int, bytes]]]]


@pytest.fixture
def start(mod: ModuleType, tmp_path: Path):
    """Give a proxy in front of a provider, and a function that sends one request."""
    opened: list[Any] = []

    def make(answers: list[tuple[int, Any]], **settings: Any):
        provider = Provider(answers)
        given = {"waits": (0.0,), "looks": (0.0,), "log": tmp_path / "log.jsonl", **settings}
        proxy = mod.CountProxy(mod.Settings(upstream=provider.url, model="real", **given))
        opened.extend((proxy.server, provider.server))
        direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))

        def send(run: str = "run-1", **body: Any) -> tuple[int, bytes]:
            url = f"{proxy.url(run)}/chat/completions"
            data = json.dumps({"model": "x", "messages": [], **body}).encode()
            try:
                with direct.open(urllib.request.Request(url, data), timeout=20) as answer:
                    return answer.status, answer.read()
            except urllib.error.HTTPError as error:
                return error.code, error.read()
            finally:
                proxy.settle(run, 20)  # the line of the log follows the answer

        return proxy, provider, send

    yield make
    for server in opened:
        server.shutdown()
        server.server_close()


def test_every_program_gets_the_same_model_effort_and_limit(start: Start, monkeypatch):
    _, provider, send = start([(200, {"usage": USAGE})])
    send(max_tokens=16384, reasoning_effort="low", thinking={"type": "off"}, temperature=0.5)
    send(max_completion_tokens=50)
    monkeypatch.setenv("OPENROUTER_API_KEY", "secret")
    send()
    (first, no_key), (title, _), (_, key) = provider.seen
    assert first == {
        "model": "real",
        "messages": [],
        "temperature": 0.5,
        "max_completion_tokens": 131_072,
        "reasoning": {"effort": "max"},
    }
    assert title["max_completion_tokens"] == 50
    assert (no_key, key) == (None, "Bearer secret")


def test_a_stream_goes_through_unchanged_and_is_counted(start: Start, tmp_path):
    parts = [
        {"provider": "P", "choices": [{"delta": {"content": "hi"}, "finish_reason": None}]},
        {"choices": [{"delta": {}, "finish_reason": "stop"}], "usage": USAGE},
    ]
    proxy, provider, send = start([(200, parts)])
    assert send(stream=True, tools=[{}]) == (200, stream_of(parts))
    assert provider.seen[0][0]["stream_options"] == {"include_usage": True}
    proxy.close()
    saved = json.loads((tmp_path / "log.jsonl").read_text(encoding="utf-8"))
    wanted = {"run": "run-1", "tools": 1, "input": 100, "cached": 60, "output": 7, "finish": "stop"}
    assert wanted.items() <= saved.items()
    assert "hi" not in json.dumps(saved)


def test_a_short_failure_is_tried_again_and_each_try_is_counted(mod, start: Start):
    proxy, _, send = start([(429, {"error": "busy"}), (200, {"usage": USAGE})])
    assert send()[0] == 200
    assert (proxy.sent, mod.total(proxy.records)["tries"]) == (2, 2)
    assert mod.total(proxy.records)["failed"] == 0


def test_a_lasting_failure_reaches_the_program_without_the_account(start: Start):
    proxy, provider, send = start([(503, {"error": "down", "user_id": "user_2abcdefghijk"})])
    status, text = send()
    assert (status, len(provider.seen)) == (503, 2)
    assert b"down" in text and b"2abcdefghijk" not in text
    assert proxy.stopped is None


@pytest.mark.parametrize("answer", [(400, {"error": "too long"}), (403, {"error": "flagged"})])
def test_a_refused_request_is_not_tried_again(start: Start, answer):
    proxy, provider, send = start([answer])
    assert (send()[0], len(provider.seen)) == (answer[0], 1)
    assert proxy.stopped is None


def test_the_error_text_does_not_name_the_page_of_the_key(mod: ModuleType):
    said = mod.scrubbed("Manage it using https://provider.example/default/keys/0123abcdef45 now")
    assert said == "Manage it using https://provider.example/default/keys/... now"


@pytest.mark.parametrize(
    ("answer", "settings", "reason"),
    [
        ((429, {"error": "Rate limit exceeded: free-models-per-day"}), {}, "daily limit"),
        ((403, {"error": "Key limit exceeded (weekly limit)"}), {}, "weekly limit"),
        ((402, {"error": "Insufficient credits"}), {}, "refused the key (402)"),
        ((401, {"error": "No auth credentials found"}), {}, "refused the key (401)"),
        ((200, {"usage": USAGE}), {"budget": 1}, "budget of 1"),
        ((200, {"usage": {**USAGE, "cost": 0.01}}), {"free": True}, "cost money"),
    ],
)
def test_the_test_stops_before_it_uses_or_costs_more(start: Start, answer, settings, reason):
    proxy, provider, send = start([answer], **settings)
    send()
    status, text = send()
    assert (status, len(provider.seen)) == (429, 1)
    assert reason in proxy.stopped and reason.encode() in text
    assert proxy.records[-1]["stopped"] == proxy.stopped


@pytest.mark.parametrize("stream", [True, False])
def test_the_tokens_are_counted_even_when_the_program_is_gone(start: Start, stream):
    proxy, _, _ = start([], free=True)
    part = {"usage": {**USAGE, "cost": 0.01}}

    class Answer(io.BytesIO):
        status = 200

    def gone(*args: Any) -> None:
        raise BrokenPipeError

    handler = SimpleNamespace(
        **dict.fromkeys(("send_response", "send_header", "end_headers"), lambda *args: None),
        wfile=SimpleNamespace(write=gone),
    )
    answer = Answer(
        f"data: {json.dumps(part)}\n\n".encode() if stream else json.dumps(part).encode()
    )
    answer.headers = {"Content-Type": "text/event-stream" if stream else "application/json"}
    record: dict[str, Any] = {}
    with pytest.raises(BrokenPipeError):
        proxy.pass_on(handler, answer, record)
    assert (record["input"], proxy.stopped) == (100, "a request to the free model cost money")


PRICED = {"max_cost": 0.5, "price": (1.0, 2.0), "max_output": 100_000}  # 0.2 for the output


def test_the_sum_cannot_pass_the_limit(start: Start):
    answers = [(200, {"usage": {**USAGE, "cost": cost}}) for cost in (0.15, 0.2, 0.05)]
    proxy, provider, send = start(answers, **PRICED)
    assert [send()[0] for _ in range(3)] == [200, 200, 429]
    assert len(provider.seen) == 2
    assert (proxy.spent, proxy.stopped) == (
        pytest.approx(0.35),
        "the next request could pass the limit of $0.5, $0.3500 is spent",
    )
    again, _, send = start(answers, **PRICED, spent=proxy.spent)
    assert send()[0] == 429
    assert "limit of $0.5" in again.stopped


def picture(characters: int) -> dict[str, Any]:
    url = "data:image/jpeg;base64," + "A" * characters
    return {"type": "image_url", "image_url": {"url": url}}


def test_the_text_of_a_picture_is_not_counted_as_tokens(start: Start):
    """replay-ab-2, 2026-12-29: 10 million characters of pictures, some 75,000 tokens, were held
    as 5 million tokens. That stopped the test with $0.22 of $0.6 spent."""
    limits = {"max_cost": 0.6, "price": (0.07, 0.35), "spent": 0.2234}
    proxy, provider, send = start([(200, {"usage": {**USAGE, "cost": 0.005}})], **limits)
    pictures = [picture(2_000_000) for _ in range(5)]
    status = send(messages=[{"role": "user", "content": pictures}])[0]
    assert (status, proxy.stopped, len(provider.seen)) == (200, None, 1)


def test_a_picture_holds_a_fixed_cost_and_the_text_beside_it_still_counts(mod, start: Start):
    """The limit stays safe: a picture is never free, and long text is held as before."""
    proxy, _, _ = start([], **{**PRICED, "max_output": 0})
    words = {"type": "text", "text": "x" * 1_000}

    def held(*content: dict[str, Any]) -> float:
        body = {"messages": [{"role": "tool", "content": list(content)}]}
        size = len(json.dumps(body))
        return proxy.highest({"characters": size, **mod.pictures(body)}) * 1e6

    plain = held(words)
    assert plain >= 500  # one token for two characters
    one, two = held(words, picture(400_000)), held(words, picture(400_000), picture(90))
    assert one - plain == pytest.approx(mod.PICTURE_TOKENS, abs=50)
    assert two - plain == pytest.approx(2 * mod.PICTURE_TOKENS, abs=100)
    # A data address that is only written in a text is text.
    said = {"type": "text", "text": picture(400_000)["image_url"]["url"]}
    assert held(said) >= 200_000


@pytest.mark.parametrize(("cost", "fits"), [(0.05, True), (0.45, False)])
def test_an_open_request_holds_its_highest_cost(start: Start, monkeypatch, cost, fits):
    proxy, _, _ = start([], **PRICED)
    first, second, third = ({"run": "r", "characters": 10, "tries": 0} for _ in range(3))
    assert proxy.admit(first) and proxy.admit(second)  # 0.2 each: a third one must wait
    waits: list[int] = []

    def wait() -> None:
        """The first two end while the third one waits."""
        waits.append(proxy.sent)
        proxy._held.clear()
        proxy.spent += cost

    monkeypatch.setattr(proxy._ended, "wait", wait)
    assert proxy.admit(third) is fits
    assert waits == [2]
    assert (proxy.stopped is None) is fits


def test_an_answer_that_nobody_priced_counts_with_its_highest_cost(mod, start: Start):
    proxy, _, send = start([(200, {"usage": USAGE})], **PRICED)
    send()
    assert proxy.spent == pytest.approx((100 * 1.0 + 7 * 2.0) / 1e6)
    assert mod.total(proxy.records)["cost_at_most"] == 1


def test_only_one_provider_may_answer(start: Start):
    more = {"provider": {"only": ["one"], "allow_fallbacks": False}}
    answers = [(200, {"usage": USAGE, "provider": name}) for name in ("One", "Two")]
    proxy, provider, send = start(answers, provider="One", more=more)
    assert [send()[0] for _ in range(3)] == [200, 200, 429]
    assert provider.seen[0][0]["provider"] == more["provider"]
    assert proxy.stopped == "Two answered, not One"


@pytest.mark.parametrize("known", [True, False])
def test_a_cut_answer_is_counted_from_the_record_of_the_provider(mod, start: Start, known):
    """The program leaves before the end, so the tokens at the end of the answer never come."""
    parts = [{"id": "gen-7", "choices": [{"delta": {"content": "hi"}}]}]
    proxy, provider, send = start([(200, parts)], **PRICED)
    data = {
        "native_tokens_prompt": 80,
        "native_tokens_cached": 0,
        "native_tokens_completion": 3,
        "total_cost": 0.01,
    }
    provider.records["gen-7"] = data if known else None
    send(stream=True)
    result = mod.total(proxy.records)
    if known:
        assert (result["input"], result["output"], result["cost"]) == (80, 3, 0.01)
        assert (result["looked_up"], result["not_counted"]) == (1, 0)
    else:
        assert (result["looked_up"], result["not_counted"], result["cost_at_most"]) == (0, 1, 1)
        assert proxy.spent > 0.2
    assert "gen-7" not in proxy.settings.log.read_text(encoding="utf-8")


def test_the_end_of_a_run_cuts_an_answer_that_nobody_reads(start: Start, monkeypatch, mod):
    """The program does not close its connection, and the model would go on for ever."""
    proxy, provider, _ = start([], **PRICED)
    begun, cut = threading.Event(), threading.Event()

    class Endless:
        status = 200
        headers = {"Content-Type": "text/event-stream", "X-Generation-Id": "gen-1"}  # noqa: RUF012

        def __enter__(self) -> Endless:
            return self

        def __exit__(self, *args: Any) -> None:
            cut.set()

        def __iter__(self) -> Any:
            while True:
                begun.set()
                yield b": wait\n\n" * 1000

    monkeypatch.setattr(proxy, "ask", lambda body: Endless())
    provider.records["gen-1"] = {"native_tokens_prompt": 9, "total_cost": 0.01}
    program = http.client.HTTPConnection("127.0.0.1", proxy.port)
    try:
        program.request("POST", "/run-1/v1/chat/completions", b"{}")
        assert begun.wait(20)
        proxy.end("run-1")
        result = mod.total(proxy.settle("run-1", 20))
        assert cut.is_set()
        assert (result["input"], result["cost"], result["looked_up"]) == (9, 0.01, 1)
        late = http.client.HTTPConnection("127.0.0.1", proxy.port, timeout=20)
        late.request("POST", "/run-1/v1/chat/completions", b"{}")
        with pytest.raises((http.client.HTTPException, OSError)):
            late.getresponse()
        late.close()
        assert proxy.sent == 1
    finally:
        program.close()


def test_a_run_is_summed_up_after_its_last_request(mod, tmp_path):
    """A program that is stopped at its time limit leaves a request behind."""
    asked, go_on = threading.Event(), threading.Event()

    class Slow(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args: Any) -> None:
            pass

        def do_POST(self) -> None:
            self.rfile.read(int(self.headers["Content-Length"]))
            asked.set()
            go_on.wait(20)
            data = json.dumps({"usage": USAGE}).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Slow)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    upstream = f"http://127.0.0.1:{server.server_address[1]}"
    proxy = mod.CountProxy(mod.Settings(upstream=upstream, model="m", log=tmp_path / "log.jsonl"))
    program = http.client.HTTPConnection("127.0.0.1", proxy.port)
    try:
        program.request("POST", "/run-1/v1/chat/completions", b"{}")
        assert asked.wait(20)
        begin = time.monotonic()
        assert proxy.settle("other", 20) == []  # an open request of one run stops no other
        assert mod.total(proxy.settle("run-1", 0))["not_counted"] == 1
        go_on.set()
        result = mod.total(proxy.settle("run-1", 20))
        assert (result["requests"], result["input"], result["not_counted"]) == (1, 100, 0)
        assert time.monotonic() - begin < 15  # no wait went on to its limit
    finally:
        go_on.set()
        program.close()
        proxy.close()
        server.shutdown()
        server.server_close()


def test_no_more_than_the_limit_in_a_minute(mod, start: Start, monkeypatch):
    proxy, _, _ = start([(200, {})], per_minute=2)
    clock = SimpleNamespace(now=100.0)

    def sleep(seconds: float) -> None:
        clock.now += seconds

    monkeypatch.setattr(mod, "time", SimpleNamespace(monotonic=lambda: clock.now, sleep=sleep))
    times = []
    for _ in range(5):
        assert proxy.admit()
        times.append(clock.now)
        clock.now += 1
    assert times == [100, 101, 160, 161, 220]


def test_the_sum_says_what_it_does_not_know(mod):
    rows = [
        {"tries": 1, "status": 200, "input": 10, "cached": None, "output": 1},
        {"tries": 1, "status": 200},
        {"tries": 1},  # still open
        {"tries": 3, "status": 503},
    ]
    result = mod.total(rows)
    assert (result["cached"], result["not_counted"], result["failed"]) == (None, 2, 1)
    assert (result["input"], result["requests"], result["tries"]) == (10, 4, 6)


def test_the_log_says_how_much_earlier_thinking_a_request_carries(mod):
    past = [{"role": "assistant", "content": "x"}, {"role": "user", "content": "y"}]
    with_text = [
        {"role": "assistant", "reasoning_content": "abc"},
        {"role": "assistant", "reasoning": "de"},
        {"role": "assistant", "reasoning_content": ""},
    ]
    assert set(mod.replayed({"messages": past}).values()) == {0}
    found = mod.replayed({"messages": past + with_text})
    assert (found["replayed_messages"], found["replayed_characters"]) == (2, 5)
    entries = [
        {"type": "reasoning.summary", "summary": "s"},
        {"type": "reasoning.encrypted", "data": "1234"},
    ]
    found = mod.replayed({"messages": [{"role": "assistant", "reasoning_details": entries}]})
    assert found == {
        "replayed_messages": 1,
        "replayed_characters": 0,
        "replayed_details": 1,
        "replayed_encrypted": 4,
    }
