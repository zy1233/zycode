"""The warm standby of zycode-daemon imports its LLM SDK while it waits for a session.

The daemon sets ``ZYCODE_WARM_STANDBY=1`` on its standby agent only
(``crates/zycode-daemon/tests/warm_standby.rs``). Without the variable, nothing changes: a plain
ACP start imports the SDK at the first prompt (``test_startup_imports.py``).
"""

from __future__ import annotations

import asyncio
import logging
import os
import subprocess
import sys
import threading
from pathlib import Path

import pytest

from pi_agent_cli import factory
from pi_agent_cli.agent import PiAcpAgent

REPO_ROOT = Path(__file__).resolve().parents[3]
_PYTHONPATH = os.pathsep.join(
    str(p)
    for p in (
        REPO_ROOT,
        REPO_ROOT / "packages" / "pi-agent-harness",
        REPO_ROOT / "packages" / "pi-agent-cli",
    )
)


@pytest.fixture(autouse=True)
def _no_preload_yet(monkeypatch):
    """Each test starts as a new process does: no preload has started."""
    monkeypatch.setattr(factory, "_stream_preload", None)
    monkeypatch.delenv("PI_USE_MOCK", raising=False)


def _start_a_preload_that_waits(monkeypatch) -> threading.Event:
    """Start a preload whose thread runs until the returned event is set."""
    release = threading.Event()
    monkeypatch.setattr(factory, "preload_stream_modules", lambda provider: release.wait(10))
    assert factory.start_stream_preload("openai")
    return release


def test_a_standby_agent_imports_the_sdk_after_initialize_and_a_session_opens_meanwhile(
    tmp_path: Path,
) -> None:
    # A new process, so that the modules it has imported can be seen.
    (tmp_path / "agent.toml").write_text(
        '[model]\nprovider = "openai"\nid = "test-model"\napi_key_env = "TEST_KEY"\n',
        encoding="utf-8",
    )
    code = f"""
import asyncio
import sys
from pathlib import Path
from pi_agent_cli import factory
from pi_agent_cli.agent import PiAcpAgent

home = Path({str(tmp_path)!r})
work = home / "work"
work.mkdir(parents=True, exist_ok=True)

async def run():
    agent = PiAcpAgent(home=home, warm_standby=True)
    await agent.initialize(1)
    assert factory._stream_preload is not None, "initialize started no preload"
    # The session opens while the thread imports.
    await agent.new_session(cwd=str(work), mcp_servers=[])
    await factory.wait_for_stream_preload()

asyncio.run(run())
missing = [m for m in ("pi_agent_core.adapters.langchain_stream", "langchain_openai")
           if m not in sys.modules]
assert not missing, f"the preload did not import: {{missing}}"
"""
    env = {
        **os.environ,
        "PYTHONPATH": _PYTHONPATH,
        "PI_HOME": str(tmp_path),
        "ZYCODE_HOME": str(tmp_path),
        "TEST_KEY": "not-a-key",
    }
    env.pop("PI_USE_MOCK", None)
    res = subprocess.run(
        [sys.executable, "-c", code],
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        stdin=subprocess.DEVNULL,
        timeout=120,
    )
    assert res.returncode == 0, res.stderr


async def test_an_agent_that_is_not_a_standby_starts_no_preload(tmp_path: Path) -> None:
    agent = PiAcpAgent(home=tmp_path)
    await agent.initialize(1)
    assert factory._stream_preload is None


async def test_a_standby_with_its_own_stream_function_starts_no_preload(tmp_path: Path) -> None:
    async def stream_fn(model, context, options):  # pragma: no cover - never called
        raise AssertionError

    agent = PiAcpAgent(home=tmp_path, stream_fn=stream_fn, warm_standby=True)
    await agent.initialize(1)
    assert factory._stream_preload is None


def test_the_entry_point_takes_the_variable_away(tmp_path: Path, monkeypatch) -> None:
    from pi_agent_cli import __main__ as cli_main

    seen: dict[str, object] = {}

    async def fake_serve(agent: PiAcpAgent) -> None:
        seen["standby"] = agent._preload_stream
        seen["env"] = os.environ.get(cli_main.WARM_STANDBY_ENV)

    monkeypatch.setattr(cli_main, "serve", fake_serve)
    monkeypatch.setenv("PI_HOME", str(tmp_path))
    monkeypatch.setenv("ZYCODE_HOME", str(tmp_path))
    monkeypatch.setenv(cli_main.WARM_STANDBY_ENV, "1")
    asyncio.run(cli_main._amain())
    # Nothing that the agent starts (a tool, a nested agent) takes itself for a standby.
    assert seen == {"standby": True, "env": None}

    monkeypatch.setenv(cli_main.WARM_STANDBY_ENV, "0")
    asyncio.run(cli_main._amain())
    assert seen == {"standby": False, "env": None}


def test_the_preload_starts_once_and_not_for_the_scripted_llm_or_no_model(monkeypatch) -> None:
    calls: list[str] = []
    monkeypatch.setattr(factory, "preload_stream_modules", calls.append)
    assert not factory.start_stream_preload(None)
    assert not factory.start_stream_preload("mock")
    monkeypatch.setenv("PI_USE_MOCK", "1")
    assert not factory.start_stream_preload("openai")
    monkeypatch.delenv("PI_USE_MOCK")
    assert factory.start_stream_preload("openai")
    assert not factory.start_stream_preload("deepseek")
    asyncio.run(factory.wait_for_stream_preload())
    assert calls == ["openai"]


async def test_a_preload_that_fails_is_only_logged(monkeypatch, caplog) -> None:
    def fail(provider: str) -> None:
        raise ImportError("no module named langchain_openai")

    monkeypatch.setattr(factory, "preload_stream_modules", fail)
    caplog.set_level(logging.DEBUG, logger=factory.logger.name)
    assert factory.start_stream_preload("openai")
    await factory.wait_for_stream_preload()
    assert "could not import the LLM SDK in advance" in caplog.text


async def test_the_first_request_waits_until_the_preload_has_ended(monkeypatch) -> None:
    import pi_agent_core.adapters.langchain_stream as adapter

    release = _start_a_preload_that_waits(monkeypatch)
    requests: list[str] = []

    async def fake_stream(model, context, options):
        requests.append(model)
        return "stream"

    monkeypatch.setattr(adapter, "langchain_stream", fake_stream)
    request = asyncio.create_task(factory._lazy_langchain_stream("m", None, None))
    await asyncio.sleep(0.05)
    assert requests == [], "the request did not wait for the preload"
    release.set()
    assert await asyncio.wait_for(request, 5) == "stream"
    assert requests == ["m"]


async def test_a_cancelled_request_does_not_end_the_wait_of_another(monkeypatch) -> None:
    release = _start_a_preload_that_waits(monkeypatch)
    done = factory._stream_preload
    assert done is not None
    first = asyncio.create_task(factory.wait_for_stream_preload())
    second = asyncio.create_task(factory.wait_for_stream_preload())
    await asyncio.sleep(0.01)
    first.cancel()
    await asyncio.sleep(0.01)
    assert not done.cancelled()
    assert not second.done()
    release.set()
    await asyncio.wait_for(second, 5)
    assert done.result() is None
