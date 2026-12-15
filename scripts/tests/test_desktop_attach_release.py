"""packaging/desktop/attach_release.sh: what it uploads, and in which order, with `gh` and `aws`
replaced by stubs that log their arguments. The signed update must reach R2 archives first and
`latest.json` last (docs/specs/2026-12-15-desktop-app-auto-update.md, section 4.1)."""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "packaging" / "desktop" / "attach_release.sh"

pytestmark = pytest.mark.skipif(
    sys.platform == "win32" or shutil.which("bash") is None, reason="needs bash"
)

VERSION = "1.7.0"
APPS = [
    f"zycode-desktop-macos-arm64-{VERSION}.tar.gz",
    f"zycode-desktop-windows-x86_64-{VERSION}-setup.exe",
    f"zycode-desktop-linux-x86_64-{VERSION}.tar.gz",
]
UPDATE = [
    f"zycode-{VERSION}-linux-x86_64.tar.gz",
    f"zycode-{VERSION}-macos-aarch64.tar.gz",
    f"zycode-{VERSION}-windows-x86_64.zip",
    "latest.json",
    "latest.json.sig",
]
R2 = {
    "R2_ACCOUNT_ID": "account",
    "R2_BUCKET": "bucket",
    "AWS_ACCESS_KEY_ID": "id",
    "AWS_SECRET_ACCESS_KEY": "secret",
}


def _run(
    tmp: Path, *, update: bool, r2: bool, updater_config: bool = True, files: list[str] = UPDATE
):
    work = tmp / "work"
    (work / "release-upload").mkdir(parents=True)
    for name in APPS:
        (work / "release-upload" / name).write_text(name, encoding="utf-8")
    if update:
        (work / "update-upload").mkdir()
        for name in files:
            (work / "update-upload" / name).write_text(name, encoding="utf-8")
    (work / "apps" / "zycode-app").mkdir(parents=True)
    config = '{"updater": {}}' if updater_config else "{}"
    (work / "apps" / "zycode-app" / "nsh.json").write_text(config, encoding="utf-8")
    bin_dir = tmp / "bin"
    bin_dir.mkdir()
    log = tmp / "calls.log"
    for tool in ("gh", "aws"):
        stub = bin_dir / tool
        stub.write_text(f'#!/bin/sh\necho "{tool} $*" >> "{log}"\n', encoding="utf-8")
        stub.chmod(0o755)
    env = {
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "TAG": f"v{VERSION}",
        "VERSION": VERSION,
        "GITHUB_REPOSITORY": "owner/repo",
        **(R2 if r2 else {}),
    }
    result = subprocess.run(
        ["bash", str(SCRIPT)], cwd=work, env=env, capture_output=True, text=True, check=False
    )
    calls = log.read_text(encoding="utf-8").splitlines() if log.exists() else []
    return result, calls


def _r2_keys(calls: list[str]) -> list[str]:
    return [c.split("s3://bucket/", 1)[1].split()[0] for c in calls if c.startswith("aws s3 cp")]


def test_without_an_update_only_the_apps_are_uploaded(tmp_path: Path) -> None:
    result, calls = _run(tmp_path, update=False, r2=True)
    assert result.returncode == 0, result.stderr
    assert "::warning::The app looks for updates" in result.stdout
    assert len([c for c in calls if c.startswith("gh release upload")]) == 1
    assert _r2_keys(calls) == [
        "zycode-desktop-macos-arm64.tar.gz",
        "zycode-desktop-windows-x86_64-setup.exe",
        "zycode-desktop-linux-x86_64.tar.gz",
    ]


def test_no_warning_when_the_app_does_not_look_for_updates(tmp_path: Path) -> None:
    result, _ = _run(tmp_path, update=False, r2=False, updater_config=False)
    assert result.returncode == 0, result.stderr
    assert "warning" not in result.stdout


def test_the_update_goes_to_the_release_and_to_r2_with_latest_json_last(tmp_path: Path) -> None:
    result, calls = _run(tmp_path, update=True, r2=True)
    assert result.returncode == 0, result.stderr
    uploads = [c for c in calls if c.startswith("gh release upload")]
    assert len(uploads) == 2
    for name in UPDATE:
        assert f"update-upload/{name}" in uploads[1]
    keys = _r2_keys(calls)
    update_keys = [k for k in keys if k.startswith("desktop/update/")]
    assert update_keys[-2:] == ["desktop/update/latest.json.sig", "desktop/update/latest.json"]
    assert sorted(update_keys[:-2]) == sorted(f"desktop/update/{n}" for n in UPDATE[:3])
    for call in calls:
        if "desktop/update/latest.json" in call:
            assert "--cache-control no-cache" in call
        elif "desktop/update/" in call:
            assert "immutable" in call


def test_without_r2_the_update_still_goes_to_the_release(tmp_path: Path) -> None:
    result, calls = _run(tmp_path, update=True, r2=False)
    assert result.returncode == 0, result.stderr
    assert len([c for c in calls if c.startswith("gh release upload")]) == 2
    assert _r2_keys(calls) == []


def test_a_manifest_without_its_signature_is_refused(tmp_path: Path) -> None:
    result, calls = _run(tmp_path, update=True, r2=True, files=UPDATE[:-1])
    assert result.returncode == 1
    assert "no latest.json.sig" in result.stderr
    assert len([c for c in calls if c.startswith("gh release upload")]) == 1
    assert _r2_keys(calls) == []
