"""Keeps the developer's own environment out of the tests.

``PI_HOME`` moves every pi-python user-level file (config, extensions, sessions, workflows).
Tests build their own homes, mostly by pointing ``Path.home()`` at a temporary directory, and
must not find the real one instead: a shell that exports ``PI_HOME`` (a WSL shell sharing the
Windows home, say) made four tests fail on Linux while they passed on a clean machine. A test
that needs ``PI_HOME`` sets it itself; that happens after this fixture has run.

``PI_TRUST_PROJECT_EXTENSIONS`` is the same kind of leak: a developer who exports it to run
their own projects headlessly would find every "the project is not trusted" test passing or
failing depending on the shell.
"""

from __future__ import annotations

import os

import pytest

_AMBIENT = ("ZYCODE_HOME", "PI_HOME", "GROK_HOME", "PI_TRUST_PROJECT_EXTENSIONS")


@pytest.fixture(autouse=True)
def _no_ambient_pi_environment(monkeypatch: pytest.MonkeyPatch) -> None:
    for name in _AMBIENT:
        monkeypatch.delenv(name, raising=False)


# Hypothesis (the property tests): the same examples on every run. A check that an agent can
# pass by running it again is no check, so a plain run is deterministic: no random seed, no
# example database, no time limit per example (a slow CI machine must not fail a test).
# ``HYPOTHESIS_PROFILE=explore`` searches more widely with random examples; a failure that it
# finds prints the input, and that input goes into the test as an ``@example``.
try:
    from hypothesis import settings
except ImportError:  # the [dev] extra is not installed: no property tests to configure
    pass
else:
    settings.register_profile("deterministic", derandomize=True, database=None, deadline=None)
    settings.register_profile("explore", max_examples=2000, deadline=None)
    settings.load_profile(os.environ.get("HYPOTHESIS_PROFILE") or "deterministic")
