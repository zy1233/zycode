"""The parts of the release flow that live in more than one workflow file (docs/RELEASING.md)."""

from __future__ import annotations

import re
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
WORKFLOWS = REPO / ".github" / "workflows"

pytestmark = pytest.mark.skipif(
    not (WORKFLOWS / "release.yml").is_file(),
    reason="needs the repository checkout",
)

TUI_JOBS = {
    "build-tui": "linux-x86_64",
    "build-tui-linux-arm": "linux-aarch64",
    "build-tui-macos-arm": "macos-arm64",
    "build-tui-windows": "windows-x86_64",
}
# The steps that make the key of the rust-cache: the toolchain, and the cache step itself.
CACHE_STEPS = (
    "Install Rust toolchain (pinned by tui/rust-toolchain.toml)",
    "Keep only the pinned Rust toolchain",
    "Restore the release-dist dependencies",
)


def _read(name: str) -> str:
    return (WORKFLOWS / name).read_text(encoding="utf-8")


def _job(text: str, job: str) -> str:
    match = re.search(rf"^  {re.escape(job)}:\n(.*?)(?=^  [a-z][\w-]*:\n|\Z)", text, re.M | re.S)
    assert match, f"no job {job}"
    return match.group(1)


def _steps(job_text: str) -> dict[str, str]:
    """The steps of a job by name, without `id:` lines and comments."""
    steps: dict[str, str] = {}
    for block in re.split(r"^      - ", job_text, flags=re.M)[1:]:
        name = re.match(r"name: (.+)", block)
        if not name:
            continue
        lines = [
            line
            for line in block.splitlines()[1:]
            if line.strip() and not line.strip().startswith(("#", "id:"))
        ]
        steps[name.group(1).strip()] = "\n".join(lines)
    return steps


def test_the_release_builds_of_zypi_read_the_cache_that_main_keeps():
    """A tag reads only the caches of main: tui-release-cache.yml must save the key that
    the four build-tui jobs of release.yml restore, so the steps that make the key are equal."""
    release = _read("release.yml")
    warm = _steps(_job(_read("tui-release-cache.yml"), "warm"))
    for job, platform in TUI_JOBS.items():
        steps = _steps(_job(release, job))
        for name in CACHE_STEPS:
            assert name in steps, f"release.yml {job}: no step {name!r}"
            expected = warm[name].replace("${{ matrix.platform }}", platform)
            if name == CACHE_STEPS[-1]:
                expected = expected.replace("save-if: true", "save-if: false")
            assert steps[name] == expected, (
                f"release.yml {job}: {name!r} differs from tui-release-cache.yml"
            )
        assert "dtolnay/rust-toolchain" not in _job(release, job), (
            f"release.yml {job}: tui/rust-toolchain.toml picks the toolchain"
        )


def test_the_warm_up_runs_on_the_images_of_the_release_builds():
    release = _read("release.yml")
    warm = _job(_read("tui-release-cache.yml"), "warm")
    for job, platform in TUI_JOBS.items():
        image = re.search(r"^    runs-on: (\S+)", _job(release, job), re.M).group(1)
        assert f"{{ platform: {platform}, os: {image} }}" in warm


def test_the_release_builds_the_agent_and_the_desktop_apps_in_its_own_run():
    release = _read("release.yml")
    agent = _job(release, "agent")
    assert "uses: ./.github/workflows/agent-binaries.yml" in agent
    assert "build_only: true" in agent
    desktop = _job(release, "desktop")
    assert "uses: ./.github/workflows/desktop-app.yml" in desktop
    assert "agent_from_artifact: true" in desktop
    assert "skip_attach: true" in desktop
    # The files are attached after the release exists, by one job each.
    assert "needs: [plan, agent, github-release]" in _job(release, "attach-agent")
    assert "needs: [plan, desktop, github-release]" in _job(release, "attach-desktop")
    assert "bash packaging/agent/attach_release.sh" in _job(release, "attach-agent")
    assert "bash packaging/desktop/attach_release.sh" in _job(release, "attach-desktop")


def test_agent_binaries_does_not_start_again_after_the_release():
    """A `workflow_run` trigger would build every archive a second time after each release."""
    assert "workflow_run" not in _read("agent-binaries.yml")


def test_a_pin_of_the_extension_does_not_rebuild_the_desktop_apps():
    """The desktop apps of a pull request use the pinned agent only to package; a new pin
    changes no app code, and it starts no 30-minute desktop run."""
    text = _read("desktop-app.yml")
    triggers = text.split("\non:\n", 1)[1].split("\njobs:", 1)[0]
    assert "vscode/agent-assets.json" not in triggers


def test_only_the_signing_job_reads_the_update_key():
    """The secret key of the app updates (docs/specs/2026-12-15-desktop-app-auto-update.md, 4.2)
    goes to one job: the builds and the attach steps never see it."""
    desktop = _read("desktop-app.yml")
    assert "      NSH_UPDATER_KEY:\n        required: false" in desktop
    jobs = re.findall(r"^  ([a-z][\w-]*):\n", desktop.split("\njobs:\n", 1)[1], re.M)
    for job in jobs:
        uses_key = "secrets.NSH_UPDATER_KEY" in _job(desktop, job)
        assert uses_key == (job == "update-manifest"), f"desktop-app.yml {job}"
    release = _read("release.yml")
    assert "NSH_UPDATER_KEY: ${{ secrets.NSH_UPDATER_KEY }}" in _job(release, "desktop")
    for job in re.findall(r"^  ([a-z][\w-]*):\n", release.split("\njobs:\n", 1)[1], re.M):
        if job != "desktop":
            assert "NSH_UPDATER_KEY" not in _job(release, job), f"release.yml {job}"


def test_the_signed_update_is_checked_and_attached():
    desktop = _read("desktop-app.yml")
    sign = _job(desktop, "update-manifest")
    assert "continue-on-error: true" in sign
    assert "nsh update-manifest update-archives/*" in sign
    assert "packaging/desktop/check_update_manifest.py" in sign
    assert "--platforms linux-x86_64,macos-aarch64,windows-x86_64" in sign
    assert "name: desktop-signed-update" in sign
    spike = _job(desktop, "desktop-spike")
    assert "packaging/desktop/make_update_archive.py" in spike
    assert "name: desktop-update-${{ matrix.target }}" in spike
    assert "needs: [desktop-spike, update-manifest]" in _job(desktop, "attach")
    for text, job in ((desktop, "attach"), (_read("release.yml"), "attach-desktop")):
        steps = _steps(_job(text, job))
        take = steps.get("Take the signed update", "")
        assert "name: desktop-signed-update" in take, job
        assert "path: update-upload/" in take, job
        assert "apps/zycode-app/nsh.json" in _job(text, job), job
