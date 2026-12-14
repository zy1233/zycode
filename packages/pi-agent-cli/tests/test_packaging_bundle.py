from __future__ import annotations

import importlib.util
import io
import os
import sys
import tarfile
import zipfile
from pathlib import Path

import pytest

BUILD_SCRIPT = Path(__file__).resolve().parents[3] / "packaging" / "agent" / "build.py"
spec = importlib.util.spec_from_file_location("zycode_agent_build", BUILD_SCRIPT)
assert spec and spec.loader
build_mod = importlib.util.module_from_spec(spec)
sys.modules["zycode_agent_build"] = build_mod
spec.loader.exec_module(build_mod)

bundle_from_agent_archive = build_mod.bundle_from_agent_archive
pack_bundle = build_mod.pack_bundle


def _read_member(archive: Path, name: str) -> bytes:
    with tarfile.open(archive, "r:gz") as tf:
        member = tf.extractfile(name)
        assert member is not None
        return member.read()


def test_pack_bundle(tmp_path: Path) -> None:
    tui_bin = tmp_path / "zypi"
    tui_bin.write_bytes(b"mock-zypi-binary")
    agent_bin = tmp_path / "zycode-agent"
    agent_bin.write_bytes(b"mock-agent-binary")
    out_dir = tmp_path / "out"

    archive = pack_bundle(tui_bin, agent_bin, out_dir, "linux-x86_64", "1.0.0")

    assert archive.name == "zycode-linux-x86_64-1.0.0.tar.gz"
    assert archive.is_file()

    with tarfile.open(archive, "r:gz") as tf:
        names = tf.getnames()
        assert set(names) == {"zypi", "zycode-agent"}
        for member in tf.getmembers():
            assert member.mode == 0o755
            assert member.uid == 0
            assert member.gid == 0
            assert member.uname == ""
            assert member.gname == ""
            content = tf.extractfile(member).read()
            if member.name == "zypi":
                assert content == b"mock-zypi-binary"
            else:
                assert content == b"mock-agent-binary"


def test_a_windows_bundle_is_a_zip_of_the_two_exe_files(tmp_path: Path) -> None:
    tui_bin = tmp_path / "zypi-windows-x86_64.exe"
    tui_bin.write_bytes(b"mock-zypi-binary")
    agent_zip = tmp_path / "zycode-agent-windows-x86_64-1.0.0.zip"
    with zipfile.ZipFile(agent_zip, "w") as zf:
        zf.writestr("zycode-agent.exe", b"agent-payload")

    bundle = bundle_from_agent_archive(
        tui_bin, agent_zip, tmp_path / "out", "windows-x86_64", "1.0.0"
    )

    assert bundle.name == "zycode-windows-x86_64-1.0.0.zip"
    with zipfile.ZipFile(bundle) as zf:
        assert set(zf.namelist()) == {"zypi.exe", "zycode-agent.exe"}
        assert zf.read("zypi.exe") == b"mock-zypi-binary"
        assert zf.read("zycode-agent.exe") == b"agent-payload"


def test_bundle_from_agent_archive(tmp_path: Path) -> None:
    # 1. Create a mock zycode-agent tar.gz archive
    agent_bin = tmp_path / "zycode-agent"
    agent_bin.write_bytes(b"agent-payload")
    agent_tar = tmp_path / "zycode-agent-linux-x86_64-1.0.0.tar.gz"
    with tarfile.open(agent_tar, "w:gz") as tf:
        info = tf.gettarinfo(str(agent_bin), arcname="zycode-agent")
        with agent_bin.open("rb") as f:
            tf.addfile(info, f)

    tui_bin = tmp_path / "zypi"
    tui_bin.write_bytes(b"tui-payload")
    out_dir = tmp_path / "out"

    bundle = bundle_from_agent_archive(tui_bin, agent_tar, out_dir, "linux-x86_64", "1.0.0")

    assert bundle.name == "zycode-linux-x86_64-1.0.0.tar.gz"
    assert bundle.is_file()

    with tarfile.open(bundle, "r:gz") as tf:
        assert set(tf.getnames()) == {"zypi", "zycode-agent"}
        assert tf.extractfile("zypi").read() == b"tui-payload"
        assert tf.extractfile("zycode-agent").read() == b"agent-payload"


def test_bundle_from_the_archive_that_pack_writes(tmp_path: Path) -> None:
    # The workflow gives the bundle step the archive that ``pack`` wrote (a .zip on Windows, a
    # .tar.gz elsewhere). The test goes through ``pack``, so a change in the layout of that
    # archive (a prefix, another name) breaks this test and not the release.
    program = tmp_path / "zycode-agent"
    program.write_bytes(b"agent-payload")
    archives = tmp_path / "archives"
    archives.mkdir()
    agent_archive = build_mod.pack(program, archives, "linux-x86_64", "1.0.0")
    assert agent_archive.name.startswith("zycode-agent-linux-x86_64-1.0.0.")

    tui_bin = tmp_path / "zypi"
    tui_bin.write_bytes(b"tui-payload")

    bundle = bundle_from_agent_archive(tui_bin, agent_archive, archives, "linux-x86_64", "1.0.0")

    assert bundle.name == "zycode-linux-x86_64-1.0.0.tar.gz"
    assert _read_member(bundle, "zypi") == b"tui-payload"
    assert _read_member(bundle, "zycode-agent") == b"agent-payload"


def test_bundle_from_a_zip_archive(tmp_path: Path) -> None:
    # The Windows agent archive is a .zip, and its program is ``zycode-agent.exe``.
    agent_zip = tmp_path / "zycode-agent-windows-x86_64-1.0.0.zip"
    with zipfile.ZipFile(agent_zip, "w") as zf:
        zf.writestr("zycode-agent.exe", b"agent-payload")
    tui_bin = tmp_path / "zypi"
    tui_bin.write_bytes(b"tui-payload")

    bundle = bundle_from_agent_archive(
        tui_bin, agent_zip, tmp_path / "out", "linux-x86_64", "1.0.0"
    )

    with tarfile.open(bundle, "r:gz") as tf:
        assert set(tf.getnames()) == {"zypi", "zycode-agent"}
    assert _read_member(bundle, "zycode-agent") == b"agent-payload"


def test_bundle_from_an_archive_without_the_program(tmp_path: Path) -> None:
    other = tmp_path / "README"
    other.write_bytes(b"not the program")
    agent_tar = tmp_path / "zycode-agent-linux-x86_64-1.0.0.tar.gz"
    with tarfile.open(agent_tar, "w:gz") as tf:
        tf.add(other, arcname="README")
    tui_bin = tmp_path / "zypi"
    tui_bin.write_bytes(b"tui-payload")

    with pytest.raises(FileNotFoundError, match="zycode-agent not found"):
        bundle_from_agent_archive(tui_bin, agent_tar, tmp_path / "out", "linux-x86_64", "1.0.0")


def test_bundle_skips_a_directory_with_the_name_of_the_program(tmp_path: Path) -> None:
    # ``extractfile`` gives None for a directory. The step must say that the program is missing,
    # and not stop with an AttributeError.
    agent_tar = tmp_path / "zycode-agent-linux-x86_64-1.0.0.tar.gz"
    with tarfile.open(agent_tar, "w:gz") as tf:
        info = tarfile.TarInfo("zycode-agent")
        info.type = tarfile.DIRTYPE
        info.mode = 0o755
        tf.addfile(info)
    tui_bin = tmp_path / "zypi"
    tui_bin.write_bytes(b"tui-payload")

    with pytest.raises(FileNotFoundError, match="zycode-agent not found"):
        bundle_from_agent_archive(tui_bin, agent_tar, tmp_path / "out", "linux-x86_64", "1.0.0")


def test_cli_makes_a_bundle_from_an_archive(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    # The command that ``.github/workflows/agent-binaries.yml`` runs for each target (job build).
    program = tmp_path / "zycode-agent"
    program.write_bytes(b"agent-payload")
    archives = tmp_path / "archives"
    archives.mkdir()
    agent_archive = build_mod.pack(program, archives, "linux-aarch64", "1.0.0")
    tui_bin = tmp_path / "zypi"
    tui_bin.write_bytes(b"tui-payload")
    monkeypatch.setattr(
        sys,
        "argv",
        [
            "build.py",
            "--bundle-from-archive",
            str(agent_archive),
            "--tui-binary",
            str(tui_bin),
            "--target",
            "linux-aarch64",
            "--version",
            "1.0.0",
            "--out",
            str(archives),
        ],
    )

    build_mod.main()

    bundle = archives / "zycode-linux-aarch64-1.0.0.tar.gz"
    assert bundle.is_file()
    assert "sha256:" in capsys.readouterr().out
    assert _read_member(bundle, "zypi") == b"tui-payload"


def test_cli_needs_the_zypi_file_for_a_bundle(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(
        sys, "argv", ["build.py", "--bundle-from-archive", str(tmp_path / "agent.tar.gz")]
    )

    with pytest.raises(SystemExit, match="--tui-binary"):
        build_mod.main()


def _make_onedir_agent(root: Path, *, exe_name: str = "zycode-agent") -> Path:
    agent_dir = root / "zycode-agent-dir"
    agent_dir.mkdir(parents=True)
    entry = agent_dir / exe_name
    entry.write_bytes(b"#!/bin/sh\necho agent\n")
    entry.chmod(0o755)
    frozen_child = (
        agent_dir / "_internal" / "pi_agent_core" / "sandbox" / "frozen-child" / "pi-sandbox-child"
    )
    frozen_child.parent.mkdir(parents=True)
    frozen_child.write_bytes(b"#!/bin/sh\necho child\n")
    frozen_child.chmod(0o755)
    lib_file = agent_dir / "_internal" / "libexample.so"
    lib_file.write_bytes(b"shared-lib-bytes")
    lib_file.chmod(0o644)
    return agent_dir


def test_pack_onedir_tar_and_bundle_preserves_internal_tree(tmp_path: Path) -> None:
    agent_dir = _make_onedir_agent(tmp_path)
    out_dir = tmp_path / "dist"
    archive = build_mod.pack(agent_dir, out_dir, "linux-x86_64", "1.2.3")
    with tarfile.open(archive, "r:gz") as tf:
        names = set(tf.getnames())
        assert "zycode-agent" in names
        assert "_internal/libexample.so" in names
        assert "_internal/pi_agent_core/sandbox/frozen-child/pi-sandbox-child" in names
        child_info = tf.getmember("_internal/pi_agent_core/sandbox/frozen-child/pi-sandbox-child")
        assert child_info.mode & 0o111

    tui = tmp_path / "zypi"
    tui.write_bytes(b"tui-bin")
    tui.chmod(0o755)

    bundle = build_mod.bundle_from_agent_archive(tui, archive, out_dir, "linux-x86_64", "1.2.3")
    with tarfile.open(bundle, "r:gz") as tf:
        names = set(tf.getnames())
        assert {"zypi", "zycode-agent", "_internal/libexample.so"} <= names
        assert "_internal/pi_agent_core/sandbox/frozen-child/pi-sandbox-child" in names

    direct_bundle = build_mod.pack_bundle(
        tui, agent_dir, tmp_path / "dist-direct", "linux-x86_64", "1.2.3"
    )
    with tarfile.open(direct_bundle, "r:gz") as tf:
        names = set(tf.getnames())
        assert {"zypi", "zycode-agent", "_internal/libexample.so"} <= names


def test_pack_onedir_windows_zip_preserves_internal_tree(tmp_path: Path) -> None:
    agent_dir = _make_onedir_agent(tmp_path, exe_name="zycode-agent.exe")
    out_dir = tmp_path / "dist-win"
    archive = build_mod.pack(agent_dir, out_dir, "windows-x86_64", "1.2.3")
    with zipfile.ZipFile(archive, "r") as zf:
        names = set(zf.namelist())
        assert "zycode-agent.exe" in names
        assert "_internal/libexample.so" in names
        assert "_internal/pi_agent_core/sandbox/frozen-child/pi-sandbox-child" in names


def test_bundle_from_agent_archive_rejects_unsafe_paths(tmp_path: Path) -> None:
    tui = tmp_path / "zypi"
    tui.write_bytes(b"tui-bin")
    tui.chmod(0o755)

    bad_archive = tmp_path / "bad.tar.gz"
    with tarfile.open(bad_archive, "w:gz") as tf:
        info = tarfile.TarInfo("../escape")
        info.size = 3
        tf.addfile(info, io.BytesIO(b"bad"))

    with pytest.raises(ValueError, match="Unsafe archive entry path"):
        build_mod.bundle_from_agent_archive(
            tui, bad_archive, tmp_path / "out", "linux-x86_64", "1.2.3"
        )


def test_iter_bundle_files_symlinks(tmp_path: Path) -> None:
    bundle = tmp_path / "bundle"
    (bundle / "_internal" / "Versions" / "3.12").mkdir(parents=True)
    framework_lib = bundle / "_internal" / "Versions" / "3.12" / "Python.dylib"
    framework_lib.write_bytes(b"dylib")
    (bundle / "zycode-agent").write_bytes(b"agent")
    os.symlink(
        bundle / "_internal" / "Versions" / "3.12",
        bundle / "_internal" / "Versions" / "Current",
    )

    items = build_mod._iter_bundle_files(bundle)
    rels = {rel for _, rel, _ in items}
    assert {
        "zycode-agent",
        "_internal/Versions/3.12/Python.dylib",
        "_internal/Versions/Current/Python.dylib",
    } <= rels

    outside = tmp_path / "outside-secret"
    outside.write_text("secret", encoding="utf-8")
    os.symlink(outside, bundle / "_internal" / "leak")
    with pytest.raises(ValueError, match="outside bundle directory"):
        build_mod._iter_bundle_files(bundle)


def test_a_bundle_carries_pi_rust_when_given(tmp_path: Path) -> None:
    # `pi-rust` is the default engine of an interactive `zypi`; `zycode-agent` stays for `-p`,
    # `--setup` and `ZYCODE_ENGINE=python`.
    agent_dir = _make_onedir_agent(tmp_path)
    archive = build_mod.pack(agent_dir, tmp_path / "dist", "linux-x86_64", "1.2.3")
    tui = tmp_path / "zypi"
    tui.write_bytes(b"tui-bin")
    rust = tmp_path / "pi-rust-linux-x86_64"
    rust.write_bytes(b"rust-agent")

    bundle = build_mod.bundle_from_agent_archive(
        tui, archive, tmp_path / "out", "linux-x86_64", "1.2.3", rust
    )

    with tarfile.open(bundle, "r:gz") as tf:
        names = set(tf.getnames())
        assert {"zypi", "zycode-agent", "pi-rust", "_internal/libexample.so"} <= names
        assert tf.getmember("pi-rust").mode == 0o755
    assert _read_member(bundle, "pi-rust") == b"rust-agent"


def test_a_windows_bundle_carries_pi_rust_exe(tmp_path: Path) -> None:
    agent_zip = tmp_path / "zycode-agent-windows-x86_64-1.0.0.zip"
    with zipfile.ZipFile(agent_zip, "w") as zf:
        zf.writestr("zycode-agent.exe", b"agent-payload")
    tui = tmp_path / "zypi-windows-x86_64.exe"
    tui.write_bytes(b"tui-bin")
    rust = tmp_path / "pi-rust-windows-x86_64.exe"
    rust.write_bytes(b"rust-agent")

    bundle = bundle_from_agent_archive(
        tui, agent_zip, tmp_path / "out", "windows-x86_64", "1.0.0", rust
    )

    with zipfile.ZipFile(bundle) as zf:
        assert set(zf.namelist()) == {"zypi.exe", "zycode-agent.exe", "pi-rust.exe"}
        assert zf.read("pi-rust.exe") == b"rust-agent"


def test_a_missing_pi_rust_program_stops_the_bundle(tmp_path: Path) -> None:
    tui = tmp_path / "zypi"
    tui.write_bytes(b"tui-bin")
    agent = tmp_path / "zycode-agent"
    agent.write_bytes(b"agent")

    with pytest.raises(FileNotFoundError, match="pi-rust program not found"):
        pack_bundle(tui, agent, tmp_path / "out", "linux-x86_64", "1.0.0", tmp_path / "nope")


def test_cli_puts_pi_rust_in_the_bundle(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    # The command that `packaging/agent/attach_release.sh` runs for a release after 1.5.0.
    program = tmp_path / "zycode-agent"
    program.write_bytes(b"agent-payload")
    archives = tmp_path / "archives"
    archives.mkdir()
    agent_archive = build_mod.pack(program, archives, "darwin-aarch64", "1.0.0")
    tui_bin = tmp_path / "zypi"
    tui_bin.write_bytes(b"tui-payload")
    rust = tmp_path / "pi-rust-macos-arm64"
    rust.write_bytes(b"rust-agent")
    monkeypatch.setattr(
        sys,
        "argv",
        [
            "build.py",
            "--bundle-from-archive",
            str(agent_archive),
            "--tui-binary",
            str(tui_bin),
            "--rust-agent-binary",
            str(rust),
            "--target",
            "darwin-aarch64",
            "--version",
            "1.0.0",
            "--out",
            str(archives),
        ],
    )

    build_mod.main()

    bundle = archives / "zycode-darwin-aarch64-1.0.0.tar.gz"
    assert _read_member(bundle, "pi-rust") == b"rust-agent"
    assert _read_member(bundle, "zycode-agent") == b"agent-payload"
