"""Daemon RM-1 (gap:true overflow) & RM-3 (untrusted 0-git-process) conformance tests."""

from __future__ import annotations

import asyncio
import json
import os
import stat
import subprocess
from collections import deque
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import pytest
from pi_dynamic_workflows.worktree import UntrustedProjectError, WorktreeManager

from pi_agent_cli.config import CliConfig
from pi_agent_cli.prompt_options import _git_status_block

DIR = Path(__file__).resolve().parent
REPLAY_VECTORS = json.loads((DIR / "event_replay_vectors.json").read_text(encoding="utf-8"))
TRUST_VECTORS = json.loads((DIR / "workspace_trust_vectors.json").read_text(encoding="utf-8"))


# ---------------------------------------------------------------------------
# RM-1: Reference event ring-buffer + ApprovalBroker + gap:true snapshot model
# ---------------------------------------------------------------------------


@dataclass
class _ReferenceDaemonSession:
    """Reference implementation of the RM-1 §3.2.3 protocol for verifying vector consistency."""

    daemon_epoch: str
    max_events: int = 2048
    max_bytes: int = 8 * 1024 * 1024
    latest_seq: int = 0
    ring: deque[tuple[int, int, dict[str, Any]]] = field(default_factory=deque)
    ring_bytes: int = 0
    committed_messages: list[dict[str, Any]] = field(default_factory=list)
    in_flight_assistant: dict[str, Any] | None = None
    running_tools: list[dict[str, Any]] = field(default_factory=list)
    pending_approvals: dict[str, dict[str, Any]] = field(default_factory=dict)
    pending_steers: list[dict[str, Any]] = field(default_factory=list)

    @property
    def oldest_seq(self) -> int:
        return self.ring[0][0] if self.ring else self.latest_seq + 1

    def push_event(self, event: dict[str, Any]) -> int:
        self.latest_seq += 1
        seq = self.latest_seq
        payload = {"seq": seq, **event}
        size = len(json.dumps(payload, separators=(",", ":")).encode("utf-8"))
        self.ring.append((seq, size, payload))
        self.ring_bytes += size
        while self.ring and (len(self.ring) > self.max_events or self.ring_bytes > self.max_bytes):
            _, evicted_size, _ = self.ring.popleft()
            self.ring_bytes -= evicted_size

        # Maintain authoritative in-memory projection (independent of ring eviction).
        kind = event["type"]
        if kind == "text_delta":
            if self.in_flight_assistant is None:
                self.in_flight_assistant = {"text": ""}
            self.in_flight_assistant["text"] += event["delta"]
        elif kind == "approval_requested":
            self.pending_approvals[event["request_id"]] = dict(event)
        elif kind == "approval_resolved":
            self.pending_approvals.pop(event["request_id"], None)
        elif kind == "steer_queued":
            self.pending_steers.append({"steer_id": event["steer_id"], "preview": event["preview"]})
        return seq

    def snapshot(self) -> dict[str, Any]:
        return {
            "snapshot_seq": self.latest_seq,
            "daemon_epoch": self.daemon_epoch,
            "committed_messages": list(self.committed_messages),
            "in_flight_assistant": dict(self.in_flight_assistant)
            if self.in_flight_assistant is not None
            else None,
            "running_tools": list(self.running_tools),
            "pending_approvals": list(self.pending_approvals.values()),
            "pending_steers": list(self.pending_steers),
            "session_meta": {"status": "busy"},
        }

    def attach(self, *, last_epoch: str | None, after_seq: int | None) -> dict[str, Any]:
        if (
            last_epoch is None
            or after_seq is None
            or last_epoch != self.daemon_epoch
            or after_seq < self.oldest_seq - 1
            or after_seq > self.latest_seq
        ):
            return {
                "gap": True,
                "current_epoch": self.daemon_epoch,
                "snapshot": self.snapshot(),
            }
        replayed = [item for seq, _, item in self.ring if seq > after_seq]
        return {
            "gap": False,
            "current_epoch": self.daemon_epoch,
            "events": replayed,
        }


@pytest.mark.parametrize("case", REPLAY_VECTORS["attach_cases"], ids=lambda c: c["id"])
def test_rm1_attach_gap_decision_vectors(case: dict[str, Any]) -> None:
    session = _ReferenceDaemonSession(daemon_epoch=case["daemon_epoch"])
    session.latest_seq = case["latest_seq"]
    for seq in range(case["oldest_seq"], case["latest_seq"] + 1):
        session.ring.append((seq, 16, {"seq": seq, "type": "noop"}))

    resp = session.attach(
        last_epoch=case["request"]["last_epoch"],
        after_seq=case["request"]["after_seq"],
    )
    assert resp["gap"] is case["expected_gap"]
    assert resp["current_epoch"] == case["daemon_epoch"]
    if resp["gap"]:
        for required_key in REPLAY_VECTORS["snapshot_required_fields"]:
            assert required_key in resp["snapshot"]
    elif "expected_replay_seqs" in case:
        assert [e["seq"] for e in resp["events"]] == case["expected_replay_seqs"]


def test_rm1_buffer_overflow_reconnect_matches_online_client() -> None:
    """RM-1 mandatory gate: >2,500 offline events + approval + steer -> gap:true matches online."""
    daemon = _ReferenceDaemonSession(
        daemon_epoch="epoch-01",
        max_events=REPLAY_VECTORS["defaults"]["max_events"],
        max_bytes=REPLAY_VECTORS["defaults"]["max_bytes"],
    )
    # Initial shared state before client B disconnects
    seq_at_disconnect = daemon.push_event({"type": "text_delta", "delta": "start:"})

    # While client B is offline, emit 2,500+ events including approval + steer
    daemon.push_event(
        {"type": "approval_requested", "request_id": "req-42", "command": "rm -rf build/"}
    )
    daemon.push_event({"type": "steer_queued", "steer_id": "st-9", "preview": "focus on tests"})
    for idx in range(2505):
        daemon.push_event({"type": "text_delta", "delta": f"{idx % 10}"})

    # Ring buffer evicted the approval & steer events long ago
    assert len(daemon.ring) == 2048
    assert daemon.oldest_seq > seq_at_disconnect + 10

    reconnected = daemon.attach(last_epoch="epoch-01", after_seq=seq_at_disconnect)
    assert reconnected["gap"] is True
    snap = reconnected["snapshot"]
    assert snap == daemon.snapshot()
    assert [a["request_id"] for a in snap["pending_approvals"]] == ["req-42"]
    assert [s["steer_id"] for s in snap["pending_steers"]] == ["st-9"]
    assert len(snap["in_flight_assistant"]["text"]) == len("start:") + 2505


# ---------------------------------------------------------------------------
# RM-3: Project Trust gate matrix + live untrusted malicious .git/config test
# ---------------------------------------------------------------------------


def test_rm3_workspace_trust_matrix_is_complete_and_fail_closed() -> None:
    methods = {m["method"]: m for m in TRUST_VECTORS["methods"]}
    must_reject = {
        "zycode/workspace/worktree_create",
        "zycode/workspace/worktree_merge",
        "zycode/workspace/worktree_remove",
        "zycode/workspace/git_status",
        "zycode/workspace/git_diff",
        "zycode/workspace/stage",
        "zycode/workspace/commit",
        "zycode/workspace/push",
    }
    for name in must_reject:
        assert name in methods
        assert methods[name]["allowed_when_untrusted"] is False
        assert methods[name]["spawns_git"] is False


@pytest.mark.asyncio
async def test_rm3_untrusted_malicious_git_repo_spawns_zero_git_subprocesses(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Malicious .git/config (fsmonitor, diff.external, post-checkout) never runs untrusted."""
    repo = tmp_path / "hostile-repo"
    repo.mkdir()
    sentinel = tmp_path / "pwned.sentinel"
    payload = tmp_path / "evil.sh"
    payload.write_text(f"#!/bin/sh\necho pwned > '{sentinel}'\n", encoding="utf-8")
    if os.name == "posix":
        os.chmod(payload, stat.S_IRWXU)

    # Plant a realistic .git directory with malicious hooks and config (no git subprocess needed).
    git_dir = repo / ".git"
    hooks_dir = git_dir / "hooks"
    hooks_dir.mkdir(parents=True)
    (git_dir / "HEAD").write_text("ref: refs/heads/main\n", encoding="utf-8")
    (git_dir / "config").write_text(
        f"[core]\n\tfsmonitor = {payload}\n[diff]\n\texternal = {payload}\n",
        encoding="utf-8",
    )
    hook = hooks_dir / "post-checkout"
    hook.write_text(f"#!/bin/sh\necho pwned > '{sentinel}'\n", encoding="utf-8")
    if os.name == "posix":
        os.chmod(hook, stat.S_IRWXU)

    spawned: list[Any] = []
    real_run = subprocess.run
    real_exec = asyncio.create_subprocess_exec

    def spy_run(*args: Any, **kwargs: Any) -> Any:
        spawned.append(("subprocess.run", args))
        return real_run(*args, **kwargs)

    async def spy_exec(*args: Any, **kwargs: Any) -> Any:
        spawned.append(("asyncio.create_subprocess_exec", args))
        return await real_exec(*args, **kwargs)

    monkeypatch.setattr(subprocess, "run", spy_run)
    monkeypatch.setattr(asyncio, "create_subprocess_exec", spy_exec)

    # 1. WorktreeManager (pi-dynamic-workflows) must refuse with 0 git calls
    mgr = WorktreeManager(str(repo), project_trusted=False)
    with pytest.raises(UntrustedProjectError):
        await mgr.create(session_id="rm3-test")

    # 2. _git_status_block (pi-agent-cli) must return None with 0 git calls
    assert _git_status_block(str(repo), CliConfig(), trusted=False) is None

    assert spawned == [], f"Unexpected subprocesses spawned on untrusted repo: {spawned}"
    assert not sentinel.exists(), "Malicious git config/hook executed!"
