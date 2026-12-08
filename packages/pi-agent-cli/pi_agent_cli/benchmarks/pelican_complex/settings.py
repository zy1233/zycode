"""The settings of one run.

Every setting has a variable of the environment, so a pytest run, a shell and a CI job set them
in one way. The command line (``__main__.py``) sets the same fields.
"""

from __future__ import annotations

import os
import re
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import cast, get_args

from pi_agent_cli.benchmarks.pelican_complex.references import REFERENCES_ENV
from pi_agent_core.types import ThinkingLevel

MODE_MODEL = "model"
MODE_AGENT = "agent"
MODES = (MODE_MODEL, MODE_AGENT)

ENV_PREFIX = "PELICAN_COMPLEX_"
ENV_MODE = f"{ENV_PREFIX}MODE"
ENV_MODEL = f"{ENV_PREFIX}MODEL"
ENV_THINKING = f"{ENV_PREFIX}THINKING"
ENV_TIMEOUT = f"{ENV_PREFIX}TIMEOUT"
ENV_MAX_TOKENS = f"{ENV_PREFIX}MAX_TOKENS"
ENV_OUT = f"{ENV_PREFIX}OUT"
ENV_MIN_SCORE = f"{ENV_PREFIX}MIN_SCORE"
# The pytest run takes ``ZYCODE_HOME`` and ``PI_HOME`` out of the environment, so a live test
# names its home here.
ENV_HOME = f"{ENV_PREFIX}HOME"

# The answer of a large picture is long: tens of thousands of tokens. One hour is the limit
# for the whole run.
DEFAULT_TIMEOUT = 3600.0

THINKING_LEVELS = get_args(ThinkingLevel)


class SettingsError(ValueError):
    """A setting has a value that cannot be used."""


@dataclass(frozen=True)
class Settings:
    """What to run.

    ``mode`` ``model``: one request to the model, with no tools. This measures the model.
    ``mode`` ``agent``: the agent of the CLI, with its tools, in an empty folder. This measures
    the model and the agent together. The agent runs its tools with no question asked.
    """

    mode: str = MODE_MODEL
    model: str | None = None  # the id of a model of the configuration (``None``: the default)
    thinking: ThinkingLevel | None = None  # (``None``: the level of the configuration)
    timeout: float = DEFAULT_TIMEOUT  # seconds for the whole run
    max_tokens: int | None = None  # the limit of the answer (``None``: the one of the provider)
    references: str | None = None  # the value of ``PELICAN_COMPLEX_REFS``
    out_dir: Path | None = None  # where the report goes (``None``: a folder of the pi home)
    min_score: float = 0.0  # the score below which the run does not pass
    home: Path | None = None  # the pi home (``None``: ``ZYCODE_HOME``, ``PI_HOME``, or the default)

    def __post_init__(self) -> None:
        if self.mode not in MODES:
            raise SettingsError(f"The mode must be one of {', '.join(MODES)}, not {self.mode!r}.")
        if self.thinking is not None and self.thinking not in THINKING_LEVELS:
            raise SettingsError(
                f"The thinking level must be one of {', '.join(THINKING_LEVELS)}, "
                f"not {self.thinking!r}."
            )
        if not self.timeout > 0:
            raise SettingsError("The timeout must be more than 0 seconds.")
        if self.max_tokens is not None and self.max_tokens < 1:
            raise SettingsError("The token limit must be 1 or more.")
        if not 0 <= self.min_score <= 100:
            raise SettingsError("The lowest score must be between 0 and 100.")

    @classmethod
    def from_environ(cls, environ: Mapping[str, str] | None = None) -> Settings:
        env = os.environ if environ is None else environ

        def text(name: str) -> str | None:
            value = env.get(name, "").strip()
            return value or None

        def number(name: str) -> str | None:
            value = text(name)
            if value is not None and not _NUMBER.fullmatch(value):
                raise SettingsError(f"{name} is not a number: {value!r}.")
            return value

        timeout = number(ENV_TIMEOUT)
        max_tokens = number(ENV_MAX_TOKENS)
        min_score = number(ENV_MIN_SCORE)
        out = text(ENV_OUT)
        home = text(ENV_HOME)
        return cls(
            mode=text(ENV_MODE) or MODE_MODEL,
            model=text(ENV_MODEL),
            thinking=cast("ThinkingLevel | None", text(ENV_THINKING)),  # checked in __post_init__
            timeout=float(timeout) if timeout else DEFAULT_TIMEOUT,
            max_tokens=_whole_number(ENV_MAX_TOKENS, max_tokens),
            references=env.get(REFERENCES_ENV) or None,
            out_dir=Path(out).expanduser() if out else None,
            min_score=float(min_score) if min_score else 0.0,
            home=Path(home).expanduser() if home else None,
        )


_NUMBER = re.compile(r"[-+]?(?:\d+\.?\d*|\.\d+)")


def _whole_number(name: str, value: str | None) -> int | None:
    if value is None:
        return None
    if not value.isdigit():
        raise SettingsError(f"{name} is not a whole number: {value!r}.")
    return int(value)
