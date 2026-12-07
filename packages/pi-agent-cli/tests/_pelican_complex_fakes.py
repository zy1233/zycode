"""A scripted model, a home and hidden references for the tests of the complex Pelican benchmark.

No test that uses this file calls a network or needs a key.
"""

from __future__ import annotations

import asyncio
import builtins
import io
import os
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import pytest
from _pelican_complex_golden import golden_svg

from pi_agent_cli.benchmarks.pelican_complex.trace import text_of
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import AssistantMessage, Usage
from pi_agent_core.types import (
    DoneEvent,
    ErrorEvent,
    LlmContext,
    Model,
    StartEvent,
    StreamOptions,
    TextDeltaEvent,
)

MODEL_LABEL = "openai:test-model"

# The names of the hidden files are long enough to be markers (see ``references.markers``).
REFERENCE_NAMES = ("hidden-pelican-one.svg", "hidden-pelican-two.svg")


# --- what the model does -------------------------------------------------------------------


@dataclass
class Reply:
    """The model answers with text."""

    text: str
    stop: str = "stop"  # the stop reason of the last message
    input_tokens: int = 1200
    output_tokens: int = 45000
    pieces: int = 3


@dataclass
class Calls:
    """The model asks for tools. Each item is a name and the arguments."""

    calls: tuple[tuple[str, dict[str, Any]], ...]


def call(name: str, **arguments: Any) -> Calls:
    return Calls(((name, arguments),))


@dataclass
class Fail:
    """The provider fails."""

    message: str = "the provider failed"


@dataclass
class Hang:
    """The model does not answer."""


Step = Reply | Calls | Fail | Hang


@dataclass
class Request:
    """What the model saw in one request."""

    model: Model
    system_prompt: str | None
    first_message: str
    messages: list[Any]
    tool_names: list[str]
    max_tokens: int | None
    reasoning: str | None
    variables: dict[str, str]  # the variables of the benchmark and PI_USE_MOCK, as they were


def _partial(model: Model, content: list[Any] | None = None) -> AssistantMessage:
    return AssistantMessage(
        content=content or [],
        api=model.api,
        provider=model.provider,
        model=model.model_id,
        usage=Usage(),
        stopReason="stop",
        timestamp=int(time.time() * 1000),
    )


def _pieces(text: str, count: int) -> list[str]:
    size = max(1, -(-len(text) // max(1, count)))
    return [text[start : start + size] for start in range(0, len(text), size)] or [""]


def _stream_reply(model: Model, step: Reply) -> AssistantMessageEventStream:
    stream = AssistantMessageEventStream()
    partial = _partial(model, [{"type": "text", "text": ""}])
    stream.push(StartEvent(partial=partial.model_copy(deep=True)))
    written = ""
    for piece in _pieces(step.text, step.pieces):
        written += piece
        partial.content = [{"type": "text", "text": written}]
        stream.push(TextDeltaEvent(partial=partial.model_copy(deep=True), delta=piece))
    partial.usage = Usage(
        input=step.input_tokens,
        output=step.output_tokens,
        totalTokens=step.input_tokens + step.output_tokens,
    )
    partial.stopReason = step.stop  # type: ignore[assignment]
    stream.push(DoneEvent(partial=partial.model_copy(deep=True), reason="stop"))
    stream.set_final_message(partial)
    stream.end()
    return stream


def _stream_calls(model: Model, step: Calls, number: int) -> AssistantMessageEventStream:
    stream = AssistantMessageEventStream()
    content = [
        {"type": "toolCall", "id": f"call_{number}_{index}", "name": name, "arguments": arguments}
        for index, (name, arguments) in enumerate(step.calls)
    ]
    partial = _partial(model, content)
    partial.stopReason = "toolUse"
    stream.push(StartEvent(partial=partial.model_copy(deep=True)))
    stream.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
    stream.set_final_message(partial)
    stream.end()
    return stream


def _stream_failure(model: Model, step: Fail) -> AssistantMessageEventStream:
    stream = AssistantMessageEventStream()
    partial = _partial(model)
    partial.stopReason = "error"
    partial.errorMessage = step.message
    stream.push(StartEvent(partial=partial.model_copy(deep=True)))
    stream.push(
        ErrorEvent(
            partial=partial.model_copy(deep=True), reason="error", error_message=step.message
        )
    )
    stream.set_final_message(partial)
    stream.end()
    return stream


class Script:
    """A ``StreamFn`` that follows a list of steps. The last step repeats when the list ends.

    ``log`` gets the word ``model`` at each request, so a test can say what came before it.
    """

    def __init__(self, *steps: Step, log: list[str] | None = None) -> None:
        self.steps = steps
        self.log = log
        self.requests: list[Request] = []

    async def __call__(
        self, model: Model, context: LlmContext, options: StreamOptions | None = None
    ) -> AssistantMessageEventStream:
        if self.log is not None:
            self.log.append("model")
        messages = list(context.messages)
        self.requests.append(
            Request(
                model=model,
                system_prompt=context.system_prompt,
                first_message=text_of(messages[0]) if messages else "",
                messages=messages,
                tool_names=[str(getattr(tool, "name", tool)) for tool in context.tools or []],
                max_tokens=getattr(options, "max_tokens", None),
                reasoning=getattr(options, "reasoning", None),
                variables={
                    name: value
                    for name, value in os.environ.items()
                    if name.upper().startswith("PELICAN_COMPLEX_") or name.upper() == "PI_USE_MOCK"
                },
            )
        )
        number = len(self.requests)
        step = self.steps[min(number, len(self.steps)) - 1]
        if isinstance(step, Hang):
            await asyncio.sleep(3600)
        if isinstance(step, Reply):
            return _stream_reply(model, step)
        if isinstance(step, Calls):
            return _stream_calls(model, step, number)
        if isinstance(step, Fail):
            return _stream_failure(model, step)
        raise AssertionError(f"unknown step {step!r}")


# --- the files -----------------------------------------------------------------------------


def make_home(folder: Path, *, extra: str = "", local_env: str | None = None) -> Path:
    """A pi home with a model set (a name only: the scripted model needs no key)."""
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "agent.toml").write_text(
        f'[model]\nprovider = "openai"\nid = "test-model"\n{extra}', encoding="utf-8"
    )
    if local_env is not None:
        (folder / "local.env").write_text(local_env, encoding="utf-8")
    return folder


def make_references(folder: Path) -> Path:
    """A folder with two pictures that score full points, and the text of both."""
    folder.mkdir(parents=True, exist_ok=True)
    for number, name in enumerate(REFERENCE_NAMES, 1):
        (folder / name).write_text(golden_svg(variant=number), encoding="utf-8", newline="\n")
    return folder


def answer(svg: str) -> str:
    """The reply of a model that puts the picture in a fence."""
    return f"Here is the picture.\n\n```svg\n{svg}\n```\n"


def watch_reads(monkeypatch: pytest.MonkeyPatch, folder: Path, log: list[str]) -> None:
    """Put ``read <name>`` in ``log`` each time a file in ``folder`` is opened.

    A list of a folder is not an opening of a file, and it is not noted.
    """

    def key(path: Path) -> str:
        return str(path.resolve()).replace("\\", "/").casefold()

    inside = key(folder) + "/"

    def note(file: object) -> None:
        try:
            path = Path(os.fspath(file))  # type: ignore[arg-type]
            if key(path).startswith(inside):
                log.append(f"read {path.name}")
        except (TypeError, ValueError, OSError):
            pass  # a file descriptor, or a value that is not a path

    real_path_open = Path.open
    real_open = builtins.open
    real_io_open = io.open

    def path_open(self: Path, *args: Any, **kwargs: Any) -> Any:
        note(self)
        return real_path_open(self, *args, **kwargs)

    def open_file(file: Any, *args: Any, **kwargs: Any) -> Any:
        note(file)
        return real_open(file, *args, **kwargs)

    def open_io(file: Any, *args: Any, **kwargs: Any) -> Any:
        note(file)
        return real_io_open(file, *args, **kwargs)

    monkeypatch.setattr(Path, "open", path_open)
    monkeypatch.setattr(builtins, "open", open_file)
    monkeypatch.setattr(io, "open", open_io)
