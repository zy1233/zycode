"""The settings of the complex Pelican benchmark (no model, no network)."""

from __future__ import annotations

from dataclasses import FrozenInstanceError
from pathlib import Path

import pytest

from pi_agent_cli.benchmarks.pelican_complex.references import REFERENCES_ENV
from pi_agent_cli.benchmarks.pelican_complex.settings import (
    DEFAULT_TIMEOUT,
    ENV_HOME,
    ENV_MAX_TOKENS,
    ENV_MIN_SCORE,
    ENV_MODE,
    ENV_MODEL,
    ENV_OUT,
    ENV_PREFIX,
    ENV_THINKING,
    ENV_TIMEOUT,
    MODE_AGENT,
    MODE_MODEL,
    MODES,
    THINKING_LEVELS,
    Settings,
    SettingsError,
)


def test_every_variable_has_the_prefix_that_a_run_takes_out_of_the_environment() -> None:
    """``isolated_environment`` hides each variable that starts with the prefix."""
    names = (
        ENV_MODE,
        ENV_MODEL,
        ENV_THINKING,
        ENV_TIMEOUT,
        ENV_MAX_TOKENS,
        ENV_OUT,
        ENV_MIN_SCORE,
        ENV_HOME,
        REFERENCES_ENV,
    )
    assert ENV_PREFIX == "PELICAN_COMPLEX_"
    assert all(name.startswith(ENV_PREFIX) for name in names)
    assert len(set(names)) == len(names)


def test_the_defaults() -> None:
    settings = Settings()
    assert settings.mode == MODE_MODEL
    assert settings.model is None
    assert settings.thinking is None
    assert settings.timeout == DEFAULT_TIMEOUT
    assert settings.max_tokens is None
    assert settings.references is None
    assert settings.out_dir is None
    assert settings.min_score == 0.0
    assert settings.home is None
    assert MODES == (MODE_MODEL, MODE_AGENT)


def test_an_empty_environment_gives_the_defaults() -> None:
    assert Settings.from_environ({}) == Settings()
    assert (
        Settings.from_environ({ENV_MODE: "  ", ENV_TIMEOUT: "", REFERENCES_ENV: ""}) == Settings()
    )


def test_each_variable_sets_its_field(tmp_path: Path) -> None:
    settings = Settings.from_environ(
        {
            ENV_MODE: " agent ",
            ENV_MODEL: "some-model",
            ENV_THINKING: "high",
            ENV_TIMEOUT: "90.5",
            ENV_MAX_TOKENS: "8000",
            REFERENCES_ENV: "/refs/a.svg",
            ENV_OUT: str(tmp_path / "out"),
            ENV_MIN_SCORE: "55",
            ENV_HOME: str(tmp_path / "home"),
        }
    )
    assert settings == Settings(
        mode="agent",
        model="some-model",
        thinking="high",
        timeout=90.5,
        max_tokens=8000,
        references="/refs/a.svg",
        out_dir=tmp_path / "out",
        min_score=55.0,
        home=tmp_path / "home",
    )


def test_the_home_mark_is_expanded(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("USERPROFILE", str(tmp_path))
    settings = Settings.from_environ({ENV_HOME: "~/pi", ENV_OUT: "~/out"})
    assert settings.home == tmp_path / "pi"
    assert settings.out_dir == tmp_path / "out"


def test_the_references_are_kept_as_they_are() -> None:
    """The value is a list of paths. It is split later, and at one place only."""
    raw = "C:\\one dir\\a.svg;D:\\b.svg"
    assert Settings.from_environ({REFERENCES_ENV: raw}).references == raw


def test_the_environment_of_the_process_is_the_default_source(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv(ENV_MODE, "agent")
    monkeypatch.setenv(ENV_MAX_TOKENS, "123")
    settings = Settings.from_environ()
    assert settings.mode == "agent"
    assert settings.max_tokens == 123


@pytest.mark.parametrize(
    ("environ", "words"),
    [
        ({ENV_MODE: "chat"}, "mode must be one of model, agent"),
        ({ENV_THINKING: "extreme"}, "thinking level must be one of"),
        ({ENV_TIMEOUT: "0"}, "timeout must be more than 0"),
        ({ENV_TIMEOUT: "-5"}, "timeout must be more than 0"),
        ({ENV_TIMEOUT: "soon"}, f"{ENV_TIMEOUT} is not a number"),
        ({ENV_TIMEOUT: "nan"}, f"{ENV_TIMEOUT} is not a number"),
        ({ENV_TIMEOUT: "inf"}, f"{ENV_TIMEOUT} is not a number"),
        ({ENV_MAX_TOKENS: "0"}, "token limit must be 1 or more"),
        ({ENV_MAX_TOKENS: "1.5"}, f"{ENV_MAX_TOKENS} is not a whole number"),
        ({ENV_MAX_TOKENS: "-3"}, f"{ENV_MAX_TOKENS} is not a whole number"),
        ({ENV_MAX_TOKENS: "many"}, f"{ENV_MAX_TOKENS} is not a number"),
        ({ENV_MIN_SCORE: "101"}, "lowest score must be between 0 and 100"),
        ({ENV_MIN_SCORE: "-1"}, "lowest score must be between 0 and 100"),
        ({ENV_MIN_SCORE: "high"}, f"{ENV_MIN_SCORE} is not a number"),
    ],
)
def test_a_value_that_cannot_be_used_is_an_error_with_its_name(
    environ: dict[str, str], words: str
) -> None:
    with pytest.raises(SettingsError, match=words):
        Settings.from_environ(environ)


@pytest.mark.parametrize(
    "fields",
    [{"mode": "x"}, {"thinking": "x"}, {"timeout": 0}, {"max_tokens": 0}, {"min_score": 100.5}],
)
def test_the_fields_are_checked_when_they_are_set_in_code(fields: dict[str, object]) -> None:
    with pytest.raises(SettingsError):
        Settings(**fields)  # type: ignore[arg-type]


def test_every_thinking_level_is_accepted() -> None:
    assert {"off", "high"} <= set(THINKING_LEVELS)
    for level in THINKING_LEVELS:
        assert Settings(thinking=level).thinking == level
        assert Settings.from_environ({ENV_THINKING: level}).thinking == level


def test_the_limits_are_accepted() -> None:
    assert Settings(min_score=0).min_score == 0
    assert Settings(min_score=100).min_score == 100
    assert Settings(max_tokens=1).max_tokens == 1
    assert Settings(timeout=0.01).timeout == 0.01


def test_a_settings_object_does_not_change() -> None:
    with pytest.raises(FrozenInstanceError):
        Settings().mode = MODE_AGENT  # type: ignore[misc]
