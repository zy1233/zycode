"""The CLI never set ``Model.reasoning``, so ``thinking_level`` did nothing through it (P6-03).

The adapter asks a provider to think only when the model can reason (``Model.reasoning``) and
the request asks for it (a thinking level other than ``off``). The CLI took the level from its
configuration and built every model with ``reasoning=False``: on OpenAI and Anthropic the level
was dropped, and on DeepSeek's own API, which thinks unless told not to, it was always told not
to. Now the configuration carries both.
"""

from __future__ import annotations

from pathlib import Path

import pytest

from pi_agent_cli.config import CliConfig
from pi_agent_cli.factory import create_session_harness, default_stream_fn
from pi_agent_harness import JsonlSessionRepo


async def build_model(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, config: CliConfig):
    monkeypatch.setenv("PI_USE_MOCK", "1")
    monkeypatch.setenv("PI_HOME", str(tmp_path))
    session = await JsonlSessionRepo(tmp_path / "sessions").create({"cwd": str(tmp_path)})
    harness = await create_session_harness(
        session=session,
        cwd=tmp_path,
        config=config,
        stream_fn=default_stream_fn(),
        home=tmp_path,
    )
    return harness


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("config", "reasons"),
    [
        (CliConfig(), False),
        (CliConfig(thinking_level="off"), False),
        (CliConfig(thinking_level="high"), True),
        (CliConfig(thinking_level="xhigh"), True),
        (CliConfig(thinking_level="max"), True),
        (CliConfig(thinking_level="high", reasoning=False), False),
        (CliConfig(thinking_level="off", reasoning=True), True),
    ],
)
async def test_the_harness_model_reasons_as_configured(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, config: CliConfig, reasons: bool
):
    harness = await build_model(tmp_path, monkeypatch, config)

    assert harness.model.reasoning is reasons
    assert harness.thinking_level == config.thinking_level


@pytest.mark.asyncio
async def test_the_harness_model_keeps_thinking_format(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    config = CliConfig(
        provider="openai",
        model_id="google/models/gemini-4-hydrogen",
        thinking_level="high",
        thinking_format="gemini",
    )
    harness = await build_model(tmp_path, monkeypatch, config)

    assert harness.model.thinking_format == "gemini"
    assert harness.model.reasoning is True


@pytest.mark.asyncio
@pytest.mark.parametrize("replays", [True, False])
async def test_the_harness_model_keeps_replay_reasoning(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, replays: bool
):
    config = CliConfig(
        provider="openai",
        model_id="deepseek-flash",
        base_url="http://gw.test/v1",
        thinking_level="high",
        replay_reasoning=replays,
    )
    harness = await build_model(tmp_path, monkeypatch, config)

    assert harness.model.replay_reasoning is replays
    assert harness.model.reasoning is True


@pytest.mark.asyncio
async def test_the_harness_model_does_not_replay_reasoning_unless_asked(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    config = CliConfig(provider="openai", model_id="deepseek-flash", thinking_level="high")

    harness = await build_model(tmp_path, monkeypatch, config)

    assert harness.model.replay_reasoning is False


@pytest.mark.asyncio
@pytest.mark.parametrize("seconds", [600.0, 0.0, None])
async def test_the_harness_model_keeps_stream_chunk_timeout(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, seconds: float | None
):
    """``0`` (no limit) and ``None`` (not set) reach the model as they are written."""
    config = CliConfig(
        provider="openai",
        model_id="model-a",
        base_url="http://gw.test/v1",
        thinking_level="high",
        stream_chunk_timeout_seconds=seconds,
    )
    harness = await build_model(tmp_path, monkeypatch, config)

    assert harness.model.stream_chunk_timeout == seconds
    assert harness.model.reasoning is True


def test_the_model_of_a_choice_keeps_its_own_stream_chunk_timeout():
    from pi_agent_cli.config import ModelChoice
    from pi_agent_cli.factory import model_for_choice

    config = CliConfig(
        provider="openai",
        model_id="main",
        stream_chunk_timeout_seconds=600.0,
        models=(
            ModelChoice(id="slow", stream_chunk_timeout_seconds=1800.0),
            ModelChoice(id="plain"),
        ),
    )

    choices = config.model_choices()
    models = [model_for_choice(choice) for choice in choices]

    assert [(m.model_id, m.stream_chunk_timeout) for m in models] == [
        ("main", 600.0),
        ("slow", 1800.0),
        ("plain", None),  # not inherited from the default entry
    ]
