"""Startup import isolation tests: keep CLI startup, ACP handshake, and session open fast."""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[3]

_PYTHONPATH = os.pathsep.join(
    str(p)
    for p in (
        REPO_ROOT,
        REPO_ROOT / "packages" / "pi-agent-harness",
        REPO_ROOT / "packages" / "pi-agent-cli",
        REPO_ROOT / "packages" / "pi-web-access",
        REPO_ROOT / "packages" / "pi-goal-x",
        REPO_ROOT / "packages" / "pi-dynamic-workflows",
        REPO_ROOT / "packages" / "pi-mcp",
        REPO_ROOT / "packages" / "pi-codemode",
        REPO_ROOT / "packages" / "pi-computer-use",
    )
)


def _run_python(
    code: str, *, extra_env: dict[str, str] | None = None
) -> subprocess.CompletedProcess[str]:
    env = {
        **os.environ,
        "PYTHONPATH": _PYTHONPATH,
        **(extra_env or {}),
    }
    return subprocess.run(
        [sys.executable, "-c", code],
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        stdin=subprocess.DEVNULL,
        timeout=60,
    )


def test_version_cli_does_not_import_heavy_modules(tmp_path: Path) -> None:
    code = """
import sys
from pi_agent_cli.__main__ import main

try:
    main(["--version"])
except SystemExit as exc:
    assert exc.code == 0

forbidden = {
    "acp",
    "pydantic",
    "pi_agent_core",
    "pi_agent_harness",
    "langchain_core",
    "langsmith",
    "httpx",
    "mcp",
}
loaded = sorted(m for m in forbidden if m in sys.modules)
assert not loaded, f"--version imported heavy modules: {loaded}"
"""
    res = _run_python(code, extra_env={"PI_HOME": str(tmp_path)})
    assert res.returncode == 0, res.stderr
    assert res.stdout.strip().startswith("pi-agent-cli ")


def test_main_module_import_stays_stdlib_only() -> None:
    code = """
import sys
import pi_agent_cli.__main__  # noqa: F401

forbidden = {
    "acp",
    "pydantic",
    "pi_agent_core",
    "pi_agent_harness",
    "pi_agent_cli.agent",
    "pi_agent_cli.headless",
    "pi_agent_cli.setup_command",
    "langchain_core",
    "httpx",
    "mcp",
}
loaded = sorted(m for m in forbidden if m in sys.modules)
assert not loaded, f"pi_agent_cli.__main__ eagerly imported: {loaded}"
"""
    res = _run_python(code)
    assert res.returncode == 0, res.stderr


def test_core_types_home_frozen_avoid_langchain() -> None:
    code = """
import sys
import pi_agent_core.types  # noqa: F401
import pi_agent_core.home  # noqa: F401
import pi_agent_core.frozen  # noqa: F401

forbidden = {
    "langchain_core",
    "langchain_openai",
    "langsmith",
    "httpx",
    "requests",
}
loaded = sorted(m for m in forbidden if m in sys.modules)
assert not loaded, f"pi_agent_core lightweight imports pulled in: {loaded}"
"""
    res = _run_python(code)
    assert res.returncode == 0, res.stderr


def test_acp_new_session_defers_llm_and_optional_extension_sdks(tmp_path: Path) -> None:
    (tmp_path / "agent.toml").write_text(
        '[model]\nprovider = "openai"\nid = "test-model"\napi_key_env = "TEST_KEY"\n',
        encoding="utf-8",
    )
    code = f"""
import asyncio
import sys
from pathlib import Path
from pi_agent_cli.agent import PiAcpAgent

home = Path({str(tmp_path)!r})
work = home / "work"
work.mkdir(parents=True, exist_ok=True)

async def run():
    agent = PiAcpAgent(home=home)
    await agent.initialize(1)
    await agent.new_session(cwd=str(work), mcp_servers=[])

asyncio.run(run())

forbidden = {{
    "langchain_core",
    "langchain_openai",
    "langchain_mcp_adapters",
    "langsmith",
    "mcp",
    "httpx",
    "anyio",
    "pathspec",
}}
loaded = sorted(m for m in forbidden if m in sys.modules)
assert not loaded, f"initialize + new_session eagerly imported: {{loaded}}"
"""
    res = _run_python(
        code,
        extra_env={"PI_HOME": str(tmp_path), "ZYCODE_HOME": str(tmp_path), "TEST_KEY": "not-a-key"},
    )
    assert res.returncode == 0, res.stderr


@pytest.mark.parametrize(
    "package",
    [
        "pi_agent_core",
        "pi_agent_core.adapters",
        "pi_agent_core.coding_tools",
        "pi_agent_harness",
        "pi_agent_cli",
    ],
)
def test_lazy_package_all_exports_resolve(package: str) -> None:
    code = f"""
import importlib
mod = importlib.import_module({package!r})
for name in mod.__all__:
    assert hasattr(mod, name), f"{{mod.__name__}} missing __all__ export {{name}}"
"""
    res = _run_python(code)
    assert res.returncode == 0, res.stderr


def test_main_trust_variable_is_the_one_extension_trust_reads() -> None:
    # `__main__` keeps its own copy so that it does not import `extension_trust` at start.
    from pi_agent_cli import __main__ as cli_main
    from pi_agent_cli.extension_trust import TRUST_ENV

    assert cli_main._TRUST_ENV == TRUST_ENV
