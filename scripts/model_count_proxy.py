"""One counter for the tokens of every agent program: a proxy in front of the model.

Each program counts its own tokens in its own way, and some leave out calls (a sub-agent, a
compaction). So a comparison sends all programs through this proxy, and only its numbers count.
It speaks ``/chat/completions`` and does four things:

* it sets the same model, reasoning effort and output limit on every request, whatever the
  program asked for. A request for fewer than 1,024 tokens (a title) keeps its limit, as in the
  FrontierHarness Arena;
* it writes one JSON line for each request: tokens, cached tokens, status, time. The first part
  of the path names the run (``http://HOST:PORT/RUN/v1``), so each request belongs to one run.
  Texts of the conversation are not saved. ``settle`` gives the lines of a run after its last
  request has ended: a program that is stopped at its time limit leaves one behind;
* it keeps to the limits of the provider: no more than ``per_minute`` requests in 60 seconds, no
  more than ``budget`` in all, and it tries again after a short failure, the same for all
  programs. Every try counts against both limits, because the provider counts it too;
* it stops (``stopped`` says why) at the end of the budget, at the provider's daily limit, and at
  the first request that cost money when ``free`` is set. Later requests get an error.

The programs hold no real key. The proxy sends the key from ``key_env``, or none when that
variable is not set (an environment that adds the key to outgoing requests by itself).
"""

from __future__ import annotations

import contextlib
import http.client
import http.server
import json
import os
import re
import threading
import time
import urllib.error
import urllib.request
from collections import deque
from collections.abc import Iterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

SIDE_CALL_TOKENS = 1024
# What a program may say about the effort and the output limit; the proxy sets its own.
REPLACED = (
    "reasoning",
    "reasoning_effort",
    "thinking",
    "enable_thinking",
    "max_tokens",
    "max_completion_tokens",
)
TRY_AGAIN = {408, 429, 500, 502, 503, 504, 520, 522, 524, 529}


@dataclass
class Settings:
    upstream: str
    model: str
    log: Path
    effort: str = "max"
    max_output: int = 131_072
    per_minute: int = 20
    budget: int | None = None
    free: bool = False
    key_env: str = "OPENROUTER_API_KEY"
    # Seconds before each new try. The last one is followed by the provider's own error.
    waits: tuple[float, ...] = (10, 20, 40, 60)
    timeout: float = 900
    more: dict[str, Any] = field(default_factory=dict)  # more fields for each request


def prepared(body: dict[str, Any], settings: Settings) -> dict[str, Any]:
    """The request as the model gets it."""
    asked = body.get("max_completion_tokens") or body.get("max_tokens")
    side_call = isinstance(asked, int) and asked < SIDE_CALL_TOKENS
    kept = {key: value for key, value in body.items() if key not in REPLACED}
    if body.get("stream"):
        kept["stream_options"] = {"include_usage": True}
    return {
        **kept,
        "model": settings.model,
        "max_completion_tokens": asked if side_call else settings.max_output,
        "reasoning": {"effort": settings.effort},
        **settings.more,
    }


def scrubbed(text: str) -> str:
    """An error text without account ids and keys: the log may be published."""
    text = re.sub(r"\b(user|org|key|sk)[_-][\w-]{6,}", r"\1_...", text)
    return " ".join(text.split())[:400]


def tokens(usage: Any) -> dict[str, Any]:
    """The counts of one answer. ``input`` includes the cached part."""
    if not isinstance(usage, dict):
        return {}
    prompt = usage.get("prompt_tokens_details") or {}
    completion = usage.get("completion_tokens_details") or {}
    cached = prompt.get("cached_tokens")
    if cached is None:
        cached = usage.get("prompt_cache_hit_tokens")
    return {
        "input": usage.get("prompt_tokens"),
        "cached": cached,  # None: the provider does not say
        "output": usage.get("completion_tokens"),
        "reasoning": completion.get("reasoning_tokens"),
        "cost": usage.get("cost"),
    }


class CountProxy:
    """The proxy. ``records`` holds the lines of the log of this process."""

    def __init__(self, settings: Settings, host: str = "127.0.0.1", port: int = 0):
        self.settings = settings
        self.records: list[dict[str, Any]] = []
        self.stopped: str | None = None
        self.sent = 0
        self._times: deque[float] = deque()
        self._lock = threading.Lock()
        self._open: list[dict[str, Any]] = []  # requests whose answer has not ended
        self._ended = threading.Condition(self._lock)
        settings.log.parent.mkdir(parents=True, exist_ok=True)
        proxy = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args: Any) -> None:
                pass

            def do_GET(self) -> None:
                proxy.reply(self, 200, {"object": "list", "data": [{"id": "model"}]})

            def do_POST(self) -> None:
                proxy.serve(self)

        self.server = http.server.ThreadingHTTPServer((host, port), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def url(self, run: str, host: str = "127.0.0.1") -> str:
        return f"http://{host}:{self.port}/{run}/v1"

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()

    def settle(self, run: str, limit: float) -> list[dict[str, Any]]:
        """The records of a run, once no request of it is open, or after ``limit`` seconds.

        A request that is open even then has no status and no tokens in its record.
        """

        def closed() -> bool:
            return all(r["run"] != run for r in self._open)

        with self._ended:
            self._ended.wait_for(closed, limit)
            return [dict(r) for r in (*self.records, *self._open) if r["run"] == run]

    # --- one request ---------------------------------------------------------------------

    def serve(self, handler: http.server.BaseHTTPRequestHandler) -> None:
        raw = handler.rfile.read(int(handler.headers.get("Content-Length") or 0))
        run, _, route = handler.path.split("?")[0].strip("/").partition("/")
        if not route.endswith("chat/completions"):
            self.reply(handler, 404, {"error": {"message": f"no route {handler.path}"}})
            return
        body = json.loads(raw)
        start = time.time()
        record: dict[str, Any] = {
            "run": run,
            "time": round(start, 1),
            "messages": len(body.get("messages") or []),
            "tools": len(body.get("tools") or []),
            "characters": len(raw),
            "tries": 0,
        }
        with self._lock:
            self._open.append(record)
        try:
            self.forward(handler, prepared(body, self.settings), record)
        except (BrokenPipeError, ConnectionResetError):
            record["error"] = "the connection closed before the end"
        finally:
            record["seconds"] = round(time.time() - start, 1)
            self.save(record)

    def forward(
        self,
        handler: http.server.BaseHTTPRequestHandler,
        body: dict[str, Any],
        record: dict[str, Any],
    ) -> None:
        status, text = 503, "no try"
        for wait in (*self.settings.waits, None):
            if not self.admit():
                status, text = 429, f"the test stopped: {self.stopped}"
                break
            record["tries"] += 1
            try:
                with self.ask(body) as answer:
                    self.pass_on(handler, answer, record)
                return
            except urllib.error.HTTPError as error:
                status, text = error.code, error.read().decode("utf-8", "replace")
            except (urllib.error.URLError, http.client.HTTPException, TimeoutError) as error:
                if "status" in record:  # a part of the answer is with the program already
                    record["error"] = scrubbed(str(error))
                    handler.close_connection = True
                    return
                status, text = 502, str(error)
            if status == 429 and "per-day" in text:
                self.stopped = "the provider's daily limit"
                break
            if status not in TRY_AGAIN or wait is None:
                break
            time.sleep(wait)
        record.update(status=status, error=scrubbed(text))
        if self.stopped:
            record["stopped"] = self.stopped
        self.reply(handler, status, {"error": {"message": record["error"], "code": status}})

    def admit(self) -> bool:
        """Wait for a free place under the limit per minute. False: the test has stopped."""
        while True:
            with self._lock:
                budget = self.settings.budget
                if self.stopped is None and budget is not None and self.sent >= budget:
                    self.stopped = f"the budget of {budget} requests is used"
                if self.stopped is not None:
                    return False
                now = time.monotonic()
                while self._times and now - self._times[0] >= 60:
                    self._times.popleft()
                if len(self._times) < self.settings.per_minute:
                    self._times.append(now)
                    self.sent += 1
                    return True
                pause = 60 - (now - self._times[0])
            time.sleep(max(pause, 0.01))

    def ask(self, body: dict[str, Any]) -> Any:
        headers = {"Content-Type": "application/json"}
        key = os.environ.get(self.settings.key_env)
        if key:
            headers["Authorization"] = f"Bearer {key}"
        url = f"{self.settings.upstream}/chat/completions"
        request = urllib.request.Request(url, json.dumps(body).encode(), headers)
        return urllib.request.urlopen(request, timeout=self.settings.timeout)

    def pass_on(
        self, handler: http.server.BaseHTTPRequestHandler, answer: Any, record: dict[str, Any]
    ) -> None:
        kind = answer.headers.get("Content-Type") or "application/json"
        record["status"] = answer.status
        handler.send_response(answer.status)
        handler.send_header("Content-Type", kind)
        handler.send_header("Connection", "close")
        handler.end_headers()
        handler.close_connection = True
        if "event-stream" not in kind:
            data = answer.read()
            self.note(json.loads(data), record)
            handler.wfile.write(data)
            return
        # Count first, then pass on: the program may be gone, or may send its next request at once.
        for line in answer:
            if line.startswith(b"data:") and b"[DONE]" not in line:
                with contextlib.suppress(ValueError):
                    self.note(json.loads(line[5:]), record)
            handler.wfile.write(line)
            handler.wfile.flush()

    def note(self, part: dict[str, Any], record: dict[str, Any]) -> None:
        """Take the numbers from an answer, or from one part of a stream."""
        if part.get("usage"):
            record.update(tokens(part["usage"]))
            if self.settings.free and record.get("cost"):
                self.stopped = "a request to the free model cost money"
        if part.get("provider"):
            record["provider"] = part["provider"]
        if part.get("error"):
            record["error"] = scrubbed(json.dumps(part["error"]))
        for choice in part.get("choices") or []:
            if choice.get("finish_reason"):
                record["finish"] = choice["finish_reason"]

    def reply(
        self, handler: http.server.BaseHTTPRequestHandler, status: int, payload: dict[str, Any]
    ) -> None:
        data = json.dumps(payload).encode()
        handler.send_response(status)
        handler.send_header("Content-Type", "application/json")
        handler.send_header("Content-Length", str(len(data)))
        handler.end_headers()
        handler.wfile.write(data)

    def save(self, record: dict[str, Any]) -> None:
        with self._ended:
            with self.settings.log.open("a", encoding="utf-8") as log:
                log.write(json.dumps(record, ensure_ascii=False) + "\n")
            self.records.append(record)
            self._open = [r for r in self._open if r is not record]
            self._ended.notify_all()


def total(records: Iterator[dict[str, Any]] | list[dict[str, Any]]) -> dict[str, Any]:
    """The sum of a run. ``cached`` is None when no answer named it."""
    rows = list(records)
    known = [r["cached"] for r in rows if r.get("cached") is not None]
    return {
        "requests": len(rows),
        "tries": sum(r["tries"] for r in rows),
        "input": sum(r.get("input") or 0 for r in rows),
        "cached": sum(known) if known else None,
        "output": sum(r.get("output") or 0 for r in rows),
        # Requests that the model began to answer, or still answers, and whose tokens nobody told
        # us: the program was stopped before the end. The sum is too low by these.
        "not_counted": sum(
            1 for r in rows if r.get("status", 200) == 200 and r.get("input") is None
        ),
        "failed": sum(1 for r in rows if r.get("status", 200) != 200),
        "cost": round(sum(r.get("cost") or 0 for r in rows), 6),
    }
