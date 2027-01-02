"""The Omarchy plugin in `packaging/omarchy`: what it shows for the file of the daemon."""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path
from typing import Any

import pytest

PLUGIN = Path(__file__).parents[3] / "packaging" / "omarchy" / "zycode.companion"
ROBOT = "\U000f06a9"
NOW = 1_000_000


def _view(text: str, now: int = NOW) -> dict[str, Any]:
    node = shutil.which("node")
    if node is None:
        pytest.skip("node is not installed")
    script = (PLUGIN / "Model.js").read_text(encoding="utf-8")
    script += f"\nconsole.log(JSON.stringify(view({json.dumps(text)}, {now})))\n"
    run = subprocess.run(
        [node, "-"], input=script, capture_output=True, encoding="utf-8", timeout=30, check=True
    )
    result: dict[str, Any] = json.loads(run.stdout)
    return result


def _status(**fields: Any) -> str:
    return json.dumps(
        {
            "version": 1,
            "updated_at_ms": NOW,
            "stale_after_ms": 90_000,
            "name": "Kuro",
            "state": {"mood": "idle", "activity": "idle"},
            "busy": 0,
            "waiting": 0,
            **fields,
        }
    )


def test_the_manifest_names_files_that_exist() -> None:
    manifest = json.loads((PLUGIN / "manifest.json").read_text(encoding="utf-8"))
    assert manifest["id"] == PLUGIN.name
    assert manifest["schemaVersion"] == 1
    for entry in manifest["entryPoints"].values():
        assert (PLUGIN / entry).is_file()
    settings = {item["key"]: item["defaultValue"] for item in manifest["barWidget"]["schema"]}
    assert settings == manifest["barWidget"]["defaults"]


@pytest.mark.parametrize("text", ["", "{", "null", '{"version": 2, "state": {}}'])
def test_no_file_or_an_unknown_one_is_offline(text: str) -> None:
    assert _view(text)["online"] is False


def test_the_file_of_a_daemon_that_was_killed_gets_old() -> None:
    assert _view(_status(), NOW + 90_000)["online"] is True
    assert _view(_status(), NOW + 90_001)["online"] is False


def test_requests_that_wait_are_counted_and_urgent() -> None:
    view = _view(
        _status(
            state={"mood": "waiting_approval", "activity": "approval", "waiting_count": 2},
            waiting=2,
            busy=3,
            label="shop",
        )
    )
    assert view["label"] == f"{ROBOT} 2"
    assert view["urgent"] is True
    assert view["tooltip"] == "Kuro: 2 requests wait for you\nshop\n3 sessions work"


def test_a_swarm_shows_its_progress() -> None:
    swarm = {"mood": "working", "activity": "swarm", "swarm_done": 2, "swarm_total": 7}
    view = _view(_status(state=swarm, busy=1))
    assert (view["label"], view["urgent"], view["quiet"]) == (f"{ROBOT} 2/7", False, False)


def test_idle_is_quiet_and_an_error_is_urgent() -> None:
    assert _view(_status())["quiet"] is True
    assert _view(_status(state={"mood": "error", "activity": "error"}))["urgent"] is True
