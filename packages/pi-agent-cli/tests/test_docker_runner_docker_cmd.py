"""A busy Docker daemon must not read as "not available", and teardown must not raise.

``run_docker_sync`` asks ``get_docker_cmd`` for the prefix before each Docker command. That
probe ran ``docker version`` with a 5 s timeout every time. In a FrontierHarness run with two
trials busy (an image pull, a verifier), the probe timed out, ``teardown`` raised "Docker is not
available." from a ``finally`` block, and the whole run stopped. The shipped evaluator uses the
same probe to choose Docker or the local fallback for a trial.

Now a prefix that worked once is kept for the process, a miss is not kept, and ``teardown``
reports a failed removal instead of raising. These tests use fakes; they need no Docker.
"""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest

from pi_agent_cli.benchmarks import docker_runner
from pi_agent_cli.benchmarks.docker_runner import DockerContainerSession
from pi_agent_cli.benchmarks.models import BenchmarkTask


class _Probe:
    """A fake ``subprocess.run`` for ``docker version``: answers from ``results`` in order."""

    def __init__(self, *results: int | BaseException) -> None:
        self.results = list(results)
        self.calls: list[tuple[list[str], float | None]] = []

    def __call__(self, args: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
        timeout = kwargs.get("timeout")
        self.calls.append((list(args), timeout if isinstance(timeout, float | int) else None))
        result = self.results.pop(0)
        if isinstance(result, BaseException):
            raise result
        return subprocess.CompletedProcess(args, result, "", "")


@pytest.fixture
def probe(monkeypatch: pytest.MonkeyPatch):
    """Native docker on PATH, no WSL, and nothing found yet."""
    monkeypatch.setattr(docker_runner, "_docker_cmd_found", None)
    monkeypatch.setattr(
        docker_runner.shutil, "which", lambda name: "/usr/bin/docker" if name == "docker" else None
    )

    def install(*results: int | BaseException) -> _Probe:
        fake = _Probe(*results)
        monkeypatch.setattr(docker_runner.subprocess, "run", fake)
        return fake

    return install


def test_a_prefix_that_worked_is_kept(probe) -> None:
    fake = probe(0)
    assert docker_runner.get_docker_cmd() == ["docker"]
    assert docker_runner.get_docker_cmd() == ["docker"]
    assert len(fake.calls) == 1, "a second Docker command must not probe again"


def test_the_first_probe_waits_longer_than_five_seconds(probe) -> None:
    fake = probe(0)
    docker_runner.get_docker_cmd()
    assert fake.calls[0][0] == ["docker", "version"]
    assert (fake.calls[0][1] or 0) > 5


def test_a_timeout_is_not_kept(probe) -> None:
    fake = probe(subprocess.TimeoutExpired(["docker", "version"], 30), 0)
    assert docker_runner.get_docker_cmd() is None
    assert docker_runner.get_docker_cmd() == ["docker"], "a later probe must find the daemon"
    assert len(fake.calls) == 2


def test_a_daemon_that_does_not_answer_is_not_kept(probe) -> None:
    fake = probe(1, 0)
    assert docker_runner.get_docker_cmd() is None
    assert docker_runner.get_docker_cmd() == ["docker"]
    assert len(fake.calls) == 2


def test_the_caller_gets_a_copy(probe) -> None:
    probe(0)
    docker_runner.get_docker_cmd().append("--changed")  # type: ignore[union-attr]
    assert docker_runner.get_docker_cmd() == ["docker"]


def _session(tmp_path: Path) -> DockerContainerSession:
    task = BenchmarkTask(
        id="unit-teardown",
        name="unit-teardown",
        suite="terminal-bench",
        instruction="Do the thing.",
        task_dir=tmp_path / "task",
        metadata={"environment": {"docker_image": "example/img:1"}},
    )
    session = DockerContainerSession(task, tmp_path / "workspace", egress_mode="no-network")
    session.container_name = "fh-unit-teardown"
    session.is_running = True
    return session


def test_teardown_does_not_raise_when_docker_fails(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def fail(args: list[str], **_: object) -> subprocess.CompletedProcess[str]:
        raise RuntimeError("Docker is not available.")

    monkeypatch.setattr(docker_runner, "run_docker_sync", fail)
    session = _session(tmp_path)
    session.teardown()
    assert "not removed: Docker is not available." in capsys.readouterr().out
    assert session.is_running, "the container may still exist"


def test_teardown_reports_a_failed_removal(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def refuse(args: list[str], **_: object) -> subprocess.CompletedProcess[str]:
        rc, err = (1, "Error response from daemon: busy") if args[0] == "rm" else (0, "")
        return subprocess.CompletedProcess(args, rc, "", err)

    monkeypatch.setattr(docker_runner, "run_docker_sync", refuse)
    session = _session(tmp_path)
    session.teardown()
    out = capsys.readouterr().out
    assert "not removed: Error response from daemon: busy" in out
    assert "removed." not in out.replace("not removed", "")
    assert session.is_running


def test_teardown_removes_the_container(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    calls: list[list[str]] = []

    def ok(args: list[str], **_: object) -> subprocess.CompletedProcess[str]:
        calls.append(list(args))
        return subprocess.CompletedProcess(args, 0, "", "")

    monkeypatch.setattr(docker_runner, "run_docker_sync", ok)
    session = _session(tmp_path)
    session.teardown()
    assert ["rm", "-f", "fh-unit-teardown"] in calls
    assert not session.is_running
    assert "Container fh-unit-teardown removed." in capsys.readouterr().out
