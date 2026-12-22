"""packaging/agent/attach_release.sh: what it puts in the bundles, with `gh` replaced by a stub
that keeps the files of the release in a folder. The bundles are made by the real build.py."""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
AGENT = REPO / "packaging" / "agent"
SCRIPT = AGENT / "attach_release.sh"

pytestmark = pytest.mark.skipif(
    sys.platform == "win32" or shutil.which("bash") is None, reason="needs bash"
)

VERSION = "1.10.0"
# The target of a bundle, and the words for it in the names of the single programs
# (the jobs `rust-bin` and `zypi` of release.yml).
TARGETS = {
    "linux-x86_64": "linux-x86_64",
    "linux-aarch64": "linux-aarch64",
    "darwin-aarch64": "macos-arm64",
    "windows-x86_64": "windows-x86_64.exe",
}
PROGRAMS = ("zypi", "pi-rust", "zycode-daemon")

GH = """#!/bin/sh
# gh release view TAG [...] | upload TAG FILE... --clobber | download TAG -p NAME -D DIR
case "$2" in
  view) ls "$RELEASE" ;;
  upload) shift 3; for f in "$@"; do [ "$f" = --clobber ] || cp "$f" "$RELEASE/"; done ;;
  download)
    [ -f "$RELEASE/$5" ] || { echo "no assets match the file pattern" >&2; exit 1; }
    cp "$RELEASE/$5" "$7/" ;;
  *) echo "unexpected: gh $*" >&2; exit 2 ;;
esac
"""


def _release(tmp: Path, *, without: str = "") -> Path:
    """A folder with the single programs of a release; each file holds its own name."""
    release = tmp / "release"
    release.mkdir()
    for program in PROGRAMS:
        for suffix in TARGETS.values():
            name = f"{program}-{suffix}"
            if name != without:
                (release / name).write_text(name, encoding="utf-8")
    return release


def _attach(tmp: Path, release: Path, build_py: str) -> subprocess.CompletedProcess[str]:
    work = tmp / "work"
    (work / "archives").mkdir(parents=True)
    for target in TARGETS:
        stem = work / "archives" / f"zycode-agent-{target}-{VERSION}"
        if target.startswith("windows-"):
            with zipfile.ZipFile(f"{stem}.zip", "w") as zf:
                zf.writestr("zycode-agent.exe", "agent")
        else:
            program = tmp / "zycode-agent"
            program.write_text("agent", encoding="utf-8")
            with tarfile.open(f"{stem}.tar.gz", "w:gz") as tf:
                tf.add(program, "zycode-agent")
    (work / "packaging" / "agent").mkdir(parents=True)
    (work / "packaging" / "agent" / "build.py").write_text(build_py, encoding="utf-8")
    bin_dir = tmp / "bin"
    bin_dir.mkdir()
    for name, text in {"gh": GH, "python3": f'#!/bin/sh\nexec "{sys.executable}" "$@"\n'}.items():
        (bin_dir / name).write_text(text, encoding="utf-8")
        (bin_dir / name).chmod(0o755)
    env = {
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "RELEASE": str(release),
        "TAG": f"v{VERSION}",
        "VERSION": VERSION,
    }
    return subprocess.run(
        ["bash", str(SCRIPT)], cwd=work, env=env, capture_output=True, text=True, check=False
    )


def _bundles(release: Path) -> dict[str, dict[str, str]]:
    """Of each bundle on the release: its files and what they hold."""
    found: dict[str, dict[str, str]] = {}
    for target in TARGETS:
        bundle = release / f"zycode-{target}-{VERSION}"
        if target.startswith("windows-"):
            with zipfile.ZipFile(f"{bundle}.zip") as zf:
                found[target] = {n: zf.read(n).decode() for n in zf.namelist()}
        else:
            with tarfile.open(f"{bundle}.tar.gz") as tf:
                members = {m.name: tf.extractfile(m) for m in tf.getmembers() if m.isfile()}
                found[target] = {n: f.read().decode() for n, f in members.items() if f}
    return found


def _expected(programs: tuple[str, ...]) -> dict[str, dict[str, str]]:
    expected = {}
    for target, suffix in TARGETS.items():
        exe = ".exe" if target.startswith("windows-") else ""
        files = {f"{program}{exe}": f"{program}-{suffix}" for program in programs}
        expected[target] = {**files, f"zycode-agent{exe}": "agent"}
    return expected


def test_each_bundle_holds_the_programs_that_zypi_starts(tmp_path: Path) -> None:
    """`zypi` starts `pi-rust`, `zypi attach` starts `zycode-daemon`: both must be next to it."""
    release = _release(tmp_path)

    result = _attach(tmp_path, release, (AGENT / "build.py").read_text(encoding="utf-8"))

    assert result.returncode == 0, result.stdout + result.stderr
    assert _bundles(release) == _expected(("zypi", "pi-rust", "zycode-daemon"))


def test_a_release_without_the_daemon_of_a_platform_stops_the_step(tmp_path: Path) -> None:
    release = _release(tmp_path, without="zycode-daemon-macos-arm64")

    result = _attach(tmp_path, release, (AGENT / "build.py").read_text(encoding="utf-8"))

    assert result.returncode != 0
    assert not list(release.glob("zycode-darwin-*")), "a bundle without the daemon was attached"


def test_the_bundle_of_an_old_tag_has_no_daemon(tmp_path: Path) -> None:
    """The script also repairs old releases, with the build.py of their tag (1.9.0 and older)."""
    text = (AGENT / "build.py").read_text(encoding="utf-8")
    old = text.replace('"--daemon-binary",', '"--other", dest="daemon_binary",')
    release = _release(tmp_path)

    result = _attach(tmp_path, release, old)

    assert result.returncode == 0, result.stdout + result.stderr
    assert _bundles(release) == _expected(("zypi", "pi-rust"))
