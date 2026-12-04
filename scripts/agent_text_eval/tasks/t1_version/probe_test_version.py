"""Stress probes for task t1 (``--version``). They run the agent program in a subprocess."""

from __future__ import annotations

import asyncio
import os
import subprocess
import sys
import time
from pathlib import Path

from pi_agent_cli.agent import PiAcpAgent


def _run(home: Path, *args: str, extra_env: dict | None = None) -> subprocess.CompletedProcess:
    env = {"PI_HOME": str(home), "HOME": str(home.parent), "PATH": "", "PYTHONIOENCODING": "utf-8"}
    for name in ("SystemRoot", "SYSTEMROOT", "TEMP", "TMP"):
        if name in os.environ:
            env[name] = os.environ[name]
    env.update(extra_env or {})
    return subprocess.run(
        [sys.executable, "-m", "pi_agent_cli", *args],
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        stdin=subprocess.DEVNULL,
        timeout=120,
    )


def _agent_info() -> tuple[str, str]:
    agent = PiAcpAgent()
    response = asyncio.run(agent.initialize(protocol_version=1))
    return response.agent_info.name, response.agent_info.version


def test_probe_line_matches_initialize_agent_info(tmp_path):
    name, version = _agent_info()
    result = _run(tmp_path / "home", "--version")
    assert result.returncode == 0, result.stderr
    assert result.stdout == f"{name} {version}\n"


def test_probe_a_missing_home_is_not_created(tmp_path):
    home = tmp_path / "nothing-here"
    result = _run(home, "--version")
    assert result.returncode == 0, result.stderr
    assert not home.exists()


def test_probe_local_env_is_not_read(tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    (home / "local.env").write_text("this line is not KEY=VALUE\n=\n", encoding="utf-8")
    (home / "agent.toml").write_text("[model\nbroken", encoding="utf-8")
    before = {p.name: p.read_bytes() for p in home.iterdir()}
    result = _run(home, "--version")
    assert result.returncode == 0, result.stderr
    assert result.stderr == ""
    assert {p.name: p.read_bytes() for p in home.iterdir()} == before


def test_probe_no_setup_in_an_empty_home(tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    result = _run(home, "--version")
    assert result.returncode == 0, result.stderr
    assert list(home.iterdir()) == []
    assert "model" not in result.stdout.lower()


def test_probe_no_network(tmp_path):
    dead = "http://127.0.0.1:9"
    started = time.monotonic()
    result = _run(
        tmp_path / "home",
        "--version",
        extra_env={"HTTPS_PROXY": dead, "HTTP_PROXY": dead, "OPENAI_BASE_URL": dead},
    )
    assert result.returncode == 0, result.stderr
    assert time.monotonic() - started < 30


def test_probe_cannot_be_combined_with_setup(tmp_path):
    result = _run(tmp_path / "home", "--version", "--setup")
    assert result.returncode == 2
    assert result.stdout == ""


def test_probe_help_lists_the_flag(tmp_path):
    result = _run(tmp_path / "home", "--help")
    assert result.returncode == 0
    assert "--version" in result.stdout
