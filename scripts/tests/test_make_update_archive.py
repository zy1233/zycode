"""packaging/desktop/make_update_archive.py: the archives that the desktop app updates itself
from (docs/specs/2026-12-15-desktop-app-auto-update.md). They must be what `nsh-updater`
installs: one directory, the app, with its executable bits and links, and the update
configuration that `nsh package` writes."""

from __future__ import annotations

import importlib.util
import json
import os
import stat
import sys
import tarfile
import zipfile
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "packaging" / "desktop" / "make_update_archive.py"

_spec = importlib.util.spec_from_file_location("make_update_archive", SCRIPT)
assert _spec and _spec.loader
mua = importlib.util.module_from_spec(_spec)
sys.modules["make_update_archive"] = mua
_spec.loader.exec_module(mua)

APP_ID = "dev.zycode.app"


def _write(path: Path, text: str = "", mode: int | None = None) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    if mode is not None:
        path.chmod(mode)


def _nsh_resources(res: Path) -> None:
    _write(res / "app.json", json.dumps({"id": APP_ID, "version": "1.7.0"}))
    _write(res / "assets" / "nsh-updater.json", json.dumps({"id": APP_ID, "version": "1.7.0"}))


def linux_app(root: Path) -> Path:
    app = root / "zycode"
    for name in ("zycode", "zycode-daemon", "pi-rust", "zycode-agent"):
        _write(app / name, "#!/bin/sh\n", 0o755)
    _write(app / "_internal" / "lib.so", "lib")
    _nsh_resources(app / "nsh")
    return app


def macos_app(root: Path) -> Path:
    app = root / "zycode.app"
    macos = app / "Contents" / "MacOS"
    _write(macos / "zycode", "bin", 0o755)
    _write(macos / "zycode-daemon", "bin", 0o755)
    _write(macos / "pi-rust", "bin", 0o755)
    agent = app / "Contents" / "Resources" / "zycode-agent" / "zycode-agent"
    _write(agent, "bin", 0o755)
    os.symlink("../Resources/zycode-agent/zycode-agent", macos / "zycode-agent")
    fw = app / "Contents" / "Resources" / "zycode-agent" / "_internal" / "Python.framework"
    _write(fw / "Versions" / "3.12" / "Python", "py")
    os.symlink("3.12", fw / "Versions" / "Current")
    os.symlink("Versions/Current/Python", fw / "Python")
    _nsh_resources(app / "Contents" / "Resources" / "nsh")
    return app


def windows_app(root: Path) -> Path:
    app = root / "zycode"
    for name in ("zycode.exe", "zycode-daemon.exe", "pi-rust.exe", "zycode-agent.exe"):
        _write(app / name, "MZ")
    _write(app / "_internal" / "python312.dll", "dll")
    _nsh_resources(app / "nsh")
    return app


def run(app: Path, platform: str, out: Path, *extra: str) -> int:
    return mua.main(
        ["--app", str(app), "--platform", platform, "--version", "1.7.0", "--out", str(out), *extra]
    )


@pytest.mark.parametrize(
    ("platform", "name"),
    [
        ("linux-x86_64", "zycode-1.7.0-linux-x86_64.tar.gz"),
        ("macos-aarch64", "zycode-1.7.0-macos-aarch64.tar.gz"),
        ("windows-x86_64", "zycode-1.7.0-windows-x86_64.zip"),
    ],
)
def test_names_are_the_ones_nsh_update_manifest_accepts(platform, name):
    assert mua.archive_name("zycode", "1.7.0", platform) == name


@pytest.mark.skipif(os.name == "nt", reason="file modes")
def test_linux_archive_holds_one_directory_with_its_modes(tmp_path):
    app = linux_app(tmp_path / "dist")
    assert run(app, "linux-x86_64", tmp_path / "out", "--id", APP_ID) == 0
    archive = tmp_path / "out" / "zycode-1.7.0-linux-x86_64.tar.gz"
    with tarfile.open(archive) as tar:
        names = tar.getnames()
        assert {n.split("/")[0] for n in names} == {"zycode"}
        assert "zycode/nsh/assets/nsh-updater.json" in names
        for program in ("zycode", "zycode-daemon", "pi-rust", "zycode-agent"):
            info = tar.getmember(f"zycode/{program}")
            assert info.mode & stat.S_IXUSR, program
        assert all(m.uid == 0 and m.uname == "" for m in tar.getmembers())


@pytest.mark.skipif(os.name == "nt", reason="links")
def test_macos_archive_keeps_links_and_leaves_out_appledouble_files(tmp_path):
    app = macos_app(tmp_path / "dist")
    _write(app / "Contents" / "._Info.plist", "xattr")
    assert run(app, "macos-aarch64", tmp_path / "out") == 0
    archive = tmp_path / "out" / "zycode-1.7.0-macos-aarch64.tar.gz"
    with tarfile.open(archive) as tar:
        names = tar.getnames()
        assert {n.split("/")[0] for n in names} == {"zycode.app"}
        assert not [n for n in names if Path(n).name.startswith("._")]
        link = tar.getmember("zycode.app/Contents/MacOS/zycode-agent")
        assert link.issym() and link.linkname == "../Resources/zycode-agent/zycode-agent"
        current = tar.getmember(
            "zycode.app/Contents/Resources/zycode-agent/_internal/Python.framework/Versions/Current"
        )
        assert current.issym()
        assert "zycode.app/Contents/Resources/nsh/assets/nsh-updater.json" in names


def test_windows_archive_is_a_zip_of_one_directory(tmp_path):
    app = windows_app(tmp_path / "dist")
    assert run(app, "windows-x86_64", tmp_path / "out") == 0
    archive = tmp_path / "out" / "zycode-1.7.0-windows-x86_64.zip"
    with zipfile.ZipFile(archive) as zf:
        names = zf.namelist()
    assert {n.split("/")[0] for n in names} == {"zycode"}
    assert "zycode/zycode-agent.exe" in names
    assert "zycode/_internal/python312.dll" in names
    assert not [n for n in names if "\\" in n]


def test_an_app_without_its_update_configuration_is_refused(tmp_path, capsys):
    app = linux_app(tmp_path / "dist")
    (app / "nsh" / "assets" / "nsh-updater.json").unlink()
    assert run(app, "linux-x86_64", tmp_path / "out") == 1
    assert "nsh-updater.json is missing" in capsys.readouterr().err
    assert not (tmp_path / "out" / "zycode-1.7.0-linux-x86_64.tar.gz").exists()


def test_an_app_without_the_daemon_or_of_another_id_is_refused(tmp_path, capsys):
    app = windows_app(tmp_path / "dist")
    (app / "zycode-daemon.exe").unlink()
    (app / "pi-rust.exe").unlink()
    assert run(app, "windows-x86_64", tmp_path / "out", "--id", "other.app") == 1
    err = capsys.readouterr().err
    assert "zycode-daemon.exe is missing" in err
    assert "pi-rust.exe is missing" in err
    assert "expected 'other.app'" in err


def test_a_macos_app_must_be_a_bundle(tmp_path, capsys):
    app = linux_app(tmp_path / "dist")
    assert run(app, "macos-aarch64", tmp_path / "out") == 1
    assert "a macOS app is a .app bundle" in capsys.readouterr().err


@pytest.mark.skipif(os.name == "nt", reason="links")
def test_a_link_to_a_program_that_is_not_there_is_refused(tmp_path, capsys):
    """The update would install an app whose agent does not start."""
    app = macos_app(tmp_path / "dist")
    (app / "Contents" / "Resources" / "zycode-agent" / "zycode-agent").unlink()
    assert run(app, "macos-aarch64", tmp_path / "out") == 1
    assert "Contents/MacOS/zycode-agent is missing" in capsys.readouterr().err
