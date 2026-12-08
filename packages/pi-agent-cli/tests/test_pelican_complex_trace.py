"""The record of a run: answers, tool calls, tokens and times (no model, no network)."""

from __future__ import annotations

import json
from types import SimpleNamespace

import pytest

from pi_agent_cli.benchmarks.pelican_complex import trace as trace_module
from pi_agent_cli.benchmarks.pelican_complex.references import Marker, find_contact
from pi_agent_cli.benchmarks.pelican_complex.trace import (
    Trace,
    UsageTotals,
    text_of,
    thinking_size,
)
from pi_agent_core.messages import Usage


def event(kind: str, **fields: object) -> SimpleNamespace:
    return SimpleNamespace(type=kind, **fields)


def assistant(text: str, **usage: int) -> SimpleNamespace:
    return SimpleNamespace(
        role="assistant", content=[{"type": "text", "text": text}], usage=Usage(**usage)
    )


def thinking_message(thinking: str, text: str = "") -> SimpleNamespace:
    """An answer that is being written: the thinking comes first, then the text."""
    content: list[dict[str, str]] = [{"type": "thinking", "thinking": thinking}]
    if text:
        content.append({"type": "text", "text": text})
    return SimpleNamespace(role="assistant", content=content, usage=Usage())


class Clock:
    def __init__(self) -> None:
        self.now = 0.0

    def __call__(self) -> float:
        return self.now


# --- the text in a value -------------------------------------------------------------------


@pytest.mark.parametrize(
    ("value", "expected"),
    [
        (None, ""),
        ("plain", "plain"),
        (42, "42"),
        ({"type": "text", "text": "in a block"}, "in a block"),
        ({"type": "image", "data": "AAAA"}, ""),
        ({"type": "thinking", "thinking": "private"}, ""),
        ({"type": "toolCall", "name": "read", "arguments": {"path": "a"}}, ""),
        ({"content": [{"type": "text", "text": "inner"}]}, "inner"),
        ({"other": 1}, ""),
        ([{"type": "text", "text": "a"}, {"type": "image"}, "b"], "ab"),
        (("x", "y"), "xy"),
        (SimpleNamespace(content="from an object"), "from an object"),
        (SimpleNamespace(content=[{"type": "text", "text": "list"}]), "list"),
    ],
)
def test_text_of(value: object, expected: str) -> None:
    assert text_of(value) == expected


def test_text_of_a_message_does_not_show_thinking_or_calls() -> None:
    message = SimpleNamespace(
        content=[
            {"type": "thinking", "thinking": "the plan"},
            {"type": "text", "text": "the answer"},
            {"type": "toolCall", "id": "1", "name": "write", "arguments": {"content": "x"}},
        ]
    )
    assert text_of(message) == "the answer"


@pytest.mark.parametrize(
    ("value", "expected"),
    [
        (None, 0),
        ("plain", 0),
        (SimpleNamespace(content="a string"), 0),
        (SimpleNamespace(content=[{"type": "text", "text": "abc"}]), 0),
        (SimpleNamespace(content=[{"type": "thinking", "thinking": "abcd"}]), 4),
        (
            {
                "content": [
                    {"type": "thinking", "thinking": "ab"},
                    {"type": "thinking", "thinking": "cd"},
                ]
            },
            4,
        ),
        (SimpleNamespace(content=[{"type": "thinking", "thinking": None}]), 0),
        (SimpleNamespace(content=[{"type": "thinking"}, "x", 5]), 0),
    ],
)
def test_thinking_size(value: object, expected: int) -> None:
    assert thinking_size(value) == expected


# --- the tokens ----------------------------------------------------------------------------


def test_the_tokens_of_each_answer_are_added() -> None:
    totals = UsageTotals()
    totals.add(Usage(input=10, output=20, cacheRead=3, reasoningTokens=4))
    totals.add(Usage(input=1, output=2))
    totals.add(None)
    assert totals.to_dict() == {
        "requests": 3,
        "input_tokens": 11,
        "output_tokens": 22,
        "cache_read_tokens": 3,
        "reasoning_tokens": 4,
        "cost": 0.0,
    }


# --- the events ----------------------------------------------------------------------------


def test_an_answer_is_kept_when_it_ends_and_its_tokens_are_counted() -> None:
    trace = Trace()
    first, second = assistant("one", input=5, output=7), assistant("two", input=1, output=1)
    trace.listener(event("message_end", message=first))
    trace.listener(event("message_end", message=SimpleNamespace(role="user", content="hi")))
    trace.listener(event("message_end", message=second))
    assert trace.messages == [first, second]
    assert trace.usage.input == 6
    assert trace.usage.output == 8
    assert trace.usage.requests == 2


def test_the_text_so_far_is_kept_until_the_answer_ends() -> None:
    trace = Trace()
    assert trace.partial == ""
    writing = assistant("half of an answ")
    trace.listener(
        event("message_update", message=writing, assistant_message_event=event("text_delta"))
    )
    assert trace.partial == "half of an answ"
    trace.listener(event("message_end", message=assistant("the answer")))
    assert trace.partial == ""


def test_the_time_of_the_first_text_is_the_time_of_the_first_delta() -> None:
    clock = Clock()
    trace = Trace(clock=clock)
    assert trace.first_token_seconds is None
    trace.start()
    clock.now = 2.0
    trace.listener(
        event("message_update", message=assistant(""), assistant_message_event=event("start"))
    )
    assert trace.first_token_seconds is None  # a start is not text
    clock.now = 5.0
    trace.listener(
        event("message_update", message=assistant("a"), assistant_message_event=event("text_delta"))
    )
    clock.now = 9.0
    trace.listener(
        event(
            "message_update", message=assistant("ab"), assistant_message_event=event("text_delta")
        )
    )
    assert trace.first_token_seconds == 5.0


def test_thinking_counts_as_a_first_token() -> None:
    clock = Clock()
    trace = Trace(clock=clock)
    trace.start()
    clock.now = 3.0
    trace.listener(
        event(
            "message_update",
            message=assistant(""),
            assistant_message_event=event("thinking_delta"),
        )
    )
    assert trace.first_token_seconds == 3.0


def test_the_seconds_of_a_run() -> None:
    clock = Clock()
    trace = Trace(clock=clock)
    assert trace.seconds == 0.0
    clock.now = 100.0
    trace.start()
    clock.now = 112.5
    assert trace.seconds == 12.5  # not ended: it runs
    trace.finish()
    clock.now = 500.0
    assert trace.seconds == 12.5


def test_a_progress_line_comes_at_most_once_in_each_interval() -> None:
    clock = Clock()
    lines: list[str] = []
    trace = Trace(clock=clock, progress=lines.append, progress_every=10.0)
    trace.start()

    def update(text: str) -> None:
        trace.listener(
            event(
                "message_update",
                message=assistant(text),
                assistant_message_event=event("text_delta"),
            )
        )

    clock.now = 4.0
    update("a" * 1000)
    assert lines == []
    clock.now = 10.0
    update("a" * 12345)
    assert lines == ["10 s, 12,345 characters of text so far"]
    clock.now = 15.0
    update("a" * 20000)
    assert len(lines) == 1
    clock.now = 21.0
    update("a" * 30000)
    assert lines[-1] == "21 s, 30,000 characters of text so far"
    assert len(lines) == 2


def test_the_progress_line_shows_the_thinking_before_the_first_text() -> None:
    """A model that thinks for minutes has no text yet. A live run looked dead at "0 characters"."""
    clock = Clock()
    lines: list[str] = []
    trace = Trace(clock=clock, progress=lines.append, progress_every=10.0)
    trace.start()
    clock.now = 12.0
    trace.listener(
        event(
            "message_update",
            message=thinking_message("t" * 41200),
            assistant_message_event=event("thinking_delta"),
        )
    )
    assert lines == ["12 s, 0 characters of text, 41,200 of thinking so far"]
    assert trace.partial_thinking == 41200
    clock.now = 25.0
    trace.listener(
        event(
            "message_update",
            message=thinking_message("t" * 41200, "a" * 300),
            assistant_message_event=event("text_delta"),
        )
    )
    assert lines[-1] == "25 s, 300 characters of text, 41,200 of thinking so far"
    trace.listener(event("message_end", message=assistant("done")))
    assert trace.partial_thinking == 0


def test_no_progress_function_is_no_progress() -> None:
    clock = Clock()
    trace = Trace(clock=clock, progress=None)
    trace.start()
    clock.now = 1000.0
    trace.listener(
        event("message_update", message=assistant("x"), assistant_message_event=event("text_delta"))
    )
    assert trace.partial == "x"


# --- the tools -----------------------------------------------------------------------------


def run_tool(trace: Trace, name: str, arguments: object, result: object, *, error: bool = False):
    trace.listener(event("tool_execution_start", tool_call_id="c1", tool_name=name, args=arguments))
    trace.listener(
        event(
            "tool_execution_end",
            tool_call_id="c1",
            tool_name=name,
            result=result,
            is_error=error,
        )
    )


def test_a_tool_call_has_its_arguments_as_json_and_its_result_as_text() -> None:
    trace = Trace()
    run_tool(
        trace,
        "read",
        {"path": "图.svg"},
        SimpleNamespace(content=[{"type": "text", "text": "<svg/>"}]),
    )
    [tool] = trace.tools
    assert tool.name == "read"
    assert json.loads(tool.arguments) == {"path": "图.svg"}
    assert "图" in tool.arguments  # not escaped
    assert tool.result == "<svg/>"
    assert tool.done
    assert not tool.is_error


def test_a_tool_error_is_marked() -> None:
    trace = Trace()
    run_tool(trace, "bash", {"command": "false"}, "exit 1", error=True)
    assert trace.tools[0].is_error


def test_a_tool_that_is_still_running_is_not_done() -> None:
    trace = Trace()
    trace.listener(event("tool_execution_start", tool_call_id="c1", tool_name="bash", args={}))
    assert [tool.done for tool in trace.tools] == [False]


def test_a_result_with_no_start_is_still_kept() -> None:
    trace = Trace()
    trace.listener(
        event("tool_execution_end", tool_call_id="x", tool_name="ls", result="a b", is_error=False)
    )
    assert [(tool.name, tool.result, tool.done) for tool in trace.tools] == [("ls", "a b", True)]


def test_two_calls_with_two_ids() -> None:
    trace = Trace()
    for number in ("a", "b"):
        trace.listener(
            event("tool_execution_start", tool_call_id=number, tool_name="ls", args={"n": number})
        )
    trace.listener(
        event("tool_execution_end", tool_call_id="b", tool_name="ls", result="B", is_error=False)
    )
    trace.listener(
        event("tool_execution_end", tool_call_id="a", tool_name="ls", result="A", is_error=False)
    )
    assert [(tool.result, tool.done) for tool in trace.tools] == [("A", True), ("B", True)]


def test_an_argument_that_is_text_is_kept_as_it_is() -> None:
    trace = Trace()
    run_tool(trace, "bash", "ls -la", "")
    assert trace.tools[0].arguments == "ls -la"


def test_an_argument_that_json_cannot_write_is_kept_as_text() -> None:
    trace = Trace()
    run_tool(trace, "x", {"value": {1, 2}}, "")
    assert "value" in trace.tools[0].arguments


def test_a_very_long_call_and_result_are_cut(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(trace_module, "MAX_KEPT", 50)
    trace = Trace()
    run_tool(trace, "write", {"content": "x" * 500}, "y" * 500)
    [tool] = trace.tools
    assert len(tool.arguments) == 50
    assert len(tool.result) == 50


def test_the_texts_name_each_call_and_leave_out_an_empty_result() -> None:
    trace = Trace()
    run_tool(trace, "ls", {"path": "."}, "a.svg")
    run_tool(trace, "write", {"path": "b.svg"}, "")
    assert list(trace.texts()) == [
        ("tool call 1 (ls), arguments", '{"path": "."}'),
        ("tool call 1 (ls), result", "a.svg"),
        ("tool call 2 (write), arguments", '{"path": "b.svg"}'),
    ]


def test_a_windows_path_in_a_call_is_found_by_the_contact_check() -> None:
    """The call is kept as JSON (two backslashes for one). The check must still find the path."""
    trace = Trace()
    run_tool(trace, "ls", {"path": "C:\\Users\\someone\\private pelicans"}, "")
    assert "C:\\\\Users" in trace.tools[0].arguments
    found = [Marker("reference folder", "c:/users/someone/private pelicans")]
    assert [item.kind for item in find_contact(found, trace.texts())] == ["reference folder"]


def test_events_of_other_kinds_are_ignored() -> None:
    trace = Trace()
    trace.listener(event("agent_start"))
    trace.listener(event("turn_end"))
    trace.listener(SimpleNamespace())
    assert trace.messages == []
    assert trace.tools == []
    assert trace.usage.requests == 0
