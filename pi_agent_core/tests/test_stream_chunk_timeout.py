"""The wait for the next chunk of an answer: ``Model.stream_chunk_timeout``.

LangChain ends a stream when no chunk comes for 120 seconds. A model that thinks at a high level
can stay silent for longer, and its answer was going well. So ``resolve_chat_model`` gives the
levels ``high``, ``xhigh`` and ``max`` more time. A model entry can set its own time, and the
variable ``LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S`` still counts. The sources, in order: the
model entry, then the variable, then the level.
"""

from __future__ import annotations

import importlib
import sys
import types
from typing import Any, ClassVar

import pytest

pytest.importorskip("langchain_openai")

from pi_agent_core.adapters.openai_reasoning import reasoning_chat_openai
from pi_agent_core.types import Model

ls_mod = importlib.import_module("pi_agent_core.adapters.langchain_stream")

ENV = "LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S"
GATEWAY = "http://llm-gw.example.test/v1"

# The seconds for each level (the maintainers' decision, 2026-12-10). A change of a number is a
# change of the behaviour of the agent: change it here on purpose, and in the docs.
LEVEL_SECONDS = {"high": 900.0, "xhigh": 1800.0, "max": 7200.0}


@pytest.fixture(autouse=True)
def _clean_environment(monkeypatch: pytest.MonkeyPatch):
    monkeypatch.delenv(ENV, raising=False)
    monkeypatch.delenv("DEEPSEEK_API_BASE", raising=False)


def gateway_model(
    *, reasoning: bool = True, stream_chunk_timeout: float | None = None, provider: str = "openai"
) -> Model:
    return Model(
        provider=provider,
        model_id="model-a",
        base_url=GATEWAY,
        reasoning=reasoning,
        stream_chunk_timeout=stream_chunk_timeout,
    )


def chunk_timeout(model: Model, level: str | None = None) -> float | None:
    """The limit that the chat model of ``resolve_chat_model`` has for each chunk."""
    return ls_mod.resolve_chat_model(model, "sk-test", level).stream_chunk_timeout  # type: ignore[arg-type]


def langchain_default() -> float | None:
    """The limit that LangChain gives a chat model when nobody asks for another."""
    return reasoning_chat_openai()(model="m", api_key="sk-test").stream_chunk_timeout


def test_langchain_ends_a_silent_stream_after_120_seconds_by_default():
    """The agent text says 120 seconds (agent.example.toml, ``Model``). This pins the number."""
    assert langchain_default() == 120.0


@pytest.mark.parametrize("level", [None, "off", "minimal", "low", "medium"])
def test_the_levels_below_high_keep_the_limit_of_langchain(level: str | None):
    assert chunk_timeout(gateway_model(), level) == langchain_default()


@pytest.mark.parametrize(("level", "seconds"), sorted(LEVEL_SECONDS.items()))
def test_a_high_level_gets_a_longer_limit(level: str, seconds: float):
    assert chunk_timeout(gateway_model(), level) == seconds


def test_the_table_of_levels_names_only_the_levels_that_need_more_time():
    assert ls_mod._STREAM_CHUNK_TIMEOUT_BY_LEVEL == LEVEL_SECONDS


@pytest.mark.parametrize("level", sorted(LEVEL_SECONDS))
def test_the_longer_limit_needs_a_model_that_can_reason(level: str):
    """As for the thinking parameters, both gates must be open: the model can reason, and the
    request asks for a level."""
    assert chunk_timeout(gateway_model(reasoning=False), level) == langchain_default()


def test_the_model_entry_replaces_the_limit_of_the_level():
    assert chunk_timeout(gateway_model(stream_chunk_timeout=45.0), "max") == 45.0
    # The entry is for the model, so it counts for a request with no level too.
    assert chunk_timeout(gateway_model(stream_chunk_timeout=45.0), None) == 45.0
    assert chunk_timeout(gateway_model(reasoning=False, stream_chunk_timeout=45.0), "high") == 45.0


def test_zero_in_the_model_entry_means_no_limit():
    """``0`` is a value, not "not set": LangChain does not end the stream then."""
    assert chunk_timeout(gateway_model(stream_chunk_timeout=0.0), "max") == 0.0
    assert chunk_timeout(gateway_model(stream_chunk_timeout=0.0), None) == 0.0


def test_the_variable_replaces_the_limit_of_the_level(monkeypatch: pytest.MonkeyPatch):
    """A user who set the variable chose the limit for the whole process. The agent keeps it."""
    monkeypatch.setenv(ENV, "300")

    assert chunk_timeout(gateway_model(), "max") == 300.0
    assert chunk_timeout(gateway_model(), None) == 300.0


def test_the_model_entry_replaces_the_variable(monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv(ENV, "300")

    assert chunk_timeout(gateway_model(stream_chunk_timeout=45.0), "max") == 45.0


@pytest.mark.parametrize("raw", ["", "   "])
def test_a_blank_variable_is_not_a_value(monkeypatch: pytest.MonkeyPatch, raw: str):
    monkeypatch.setenv(ENV, raw)

    assert chunk_timeout(gateway_model(), "max") == 7200.0


def test_a_chat_class_with_no_such_field_gets_no_argument(monkeypatch: pytest.MonkeyPatch):
    """An old ``langchain-openai`` has no ``stream_chunk_timeout``. LangChain would move an
    unknown argument into ``model_kwargs``, and the gateway would get it in the request."""
    seen: dict[str, Any] = {}

    class OldChat:
        model_fields: ClassVar[dict[str, Any]] = {}

        def __init__(self, **kwargs: Any) -> None:
            seen.update(kwargs)

    monkeypatch.setattr(ls_mod, "reasoning_chat_openai", lambda: OldChat)
    monkeypatch.setattr(ls_mod, "pass_lists_through", lambda chat: chat)

    ls_mod.resolve_chat_model(gateway_model(stream_chunk_timeout=45.0), "sk-test", "max")

    assert "stream_chunk_timeout" not in seen
    assert seen["model"] == "model-a"


class TestDeepSeekProvider:
    """The ``deepseek`` provider has its own chat class, and the same rules apply to it."""

    @pytest.fixture(autouse=True)
    def _langchain_deepseek(self):
        pytest.importorskip("langchain_deepseek")

    @pytest.mark.parametrize(("level", "seconds"), sorted(LEVEL_SECONDS.items()))
    def test_a_high_level_gets_a_longer_limit(self, level: str, seconds: float):
        assert chunk_timeout(gateway_model(provider="deepseek"), level) == seconds

    def test_a_low_level_keeps_the_limit_of_langchain(self):
        assert chunk_timeout(gateway_model(provider="deepseek"), "low") == 120.0

    def test_the_model_entry_replaces_the_limit_of_the_level(self):
        model = gateway_model(provider="deepseek", stream_chunk_timeout=45.0)

        assert chunk_timeout(model, "max") == 45.0


def test_the_provider_anthropic_gets_no_such_argument(monkeypatch: pytest.MonkeyPatch):
    """Only the chat classes of the OpenAI format have the field. The others never get it."""
    seen: dict[str, Any] = {}

    class FakeAnthropic:
        def __init__(self, **kwargs: Any) -> None:
            seen.update(kwargs)

    fake = types.ModuleType("langchain_anthropic")
    fake.ChatAnthropic = FakeAnthropic  # type: ignore[attr-defined]
    monkeypatch.setitem(sys.modules, "langchain_anthropic", fake)

    model = Model(
        provider="anthropic", model_id="claude-x", reasoning=True, stream_chunk_timeout=45.0
    )
    ls_mod.resolve_chat_model(model, "sk-test", "max")

    assert "stream_chunk_timeout" not in seen
    assert "model_kwargs" not in seen
