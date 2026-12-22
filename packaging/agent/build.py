"""Build the frozen agent for the platform this runs on, and pack it.

    python packaging/agent/build.py [--out DIR]

Needs the repository's packages and PyInstaller in the Python that runs it (see
``docs/specs/2026-10-31-agent-binaries.md``). PyInstaller does not cross-compile, so one run
makes one target. Two programs are frozen:

1. ``pi-sandbox-child``: ``child.py`` of the workflow sandbox, alone, as a one-folder program.
   It has the standard library and nothing else, and it is one process on every platform
   (a one-file program is two on Windows, which the sandbox's Windows job refuses).
2. ``zycode-agent``: the agent as one folder (PyInstaller ``--onedir``): the program
   ``zycode-agent`` and its folder ``_internal/``. The folder of 1 is in ``_internal/``, where the
   frozen sandbox looks for it (``pi_agent_core/sandbox/frozen-child``).

The result is ``zycode-agent-<os>-<arch>-<version>.tar.gz`` (``.zip`` on Windows) with the
program and ``_internal/`` at the top level of the archive: the form the ACP registry wants
(``cmd: ./zycode-agent``). The program does not start without its ``_internal/`` folder.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tomllib
import zipfile
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
CHILD_SCRIPT = ROOT / "pi_agent_core/sandbox/child.py"
PROGRAM = "zycode-agent"
# The Rust agent that a bundle carries next to ``zypi`` (``--rust-agent-binary``).
RUST_PROGRAM = "pi-rust"
# The daemon that ``zypi attach`` starts (``--daemon-binary``).
DAEMON_PROGRAM = "zycode-daemon"
# The name of the program inside an agent archive (``pack`` writes the second one on Windows).
PROGRAM_FILES = (PROGRAM, PROGRAM + ".exe")
_EXECUTABLE_NAMES = frozenset((*PROGRAM_FILES, "pi-sandbox-child", "pi-sandbox-child.exe"))


def target_name() -> str:
    """``<os>-<arch>`` in the words of the ACP registry (``darwin-aarch64``, ...)."""
    system = {"Linux": "linux", "Darwin": "darwin", "Windows": "windows"}[platform.system()]
    machine = platform.machine().lower()
    arch = {"x86_64": "x86_64", "amd64": "x86_64", "arm64": "aarch64", "aarch64": "aarch64"}[
        machine
    ]
    return f"{system}-{arch}"


def agent_version() -> str:
    text = (ROOT / "packages/pi-agent-cli/pyproject.toml").read_text(encoding="utf-8")
    return tomllib.loads(text)["project"]["version"]


def _pyinstaller(*args: str, env: dict[str, str] | None = None) -> None:
    command = [sys.executable, "-m", "PyInstaller", "--noconfirm", "--clean", *args]
    print("+", " ".join(command), flush=True)
    subprocess.run(command, check=True, cwd=ROOT, env={**os.environ, **(env or {})})


def _file_mode(path: Path) -> int:
    if (
        path.name in _EXECUTABLE_NAMES
        or path.suffix in (".so", ".dylib")
        or ".so." in path.name
        or os.access(path, os.X_OK)
    ):
        return 0o755
    return 0o644


def _iter_bundle_files(root: Path) -> list[tuple[Path, str, int]]:
    """Collect ``(source_path, archive_relpath, mode)`` for a file or ``--onedir`` directory.

    Symlinks inside a PyInstaller ``--onedir`` directory are dereferenced when their target stays
    within *root*; symlinks escaping *root* are rejected.
    """
    if root.is_file():
        return [(root, root.name, _file_mode(root))]
    if not root.is_dir():
        raise FileNotFoundError(f"Missing agent path: {root}")
    root_resolved = root.resolve()
    items: list[tuple[Path, str, int]] = []

    def walk(current_dir: Path, rel_prefix: PurePosixPath, ancestors: frozenset[Path]) -> None:
        resolved_dir = current_dir.resolve()
        if not resolved_dir.is_relative_to(root_resolved):
            raise ValueError(f"Refusing symlink outside bundle directory: {current_dir}")
        if resolved_dir in ancestors:
            return
        next_ancestors = ancestors | {resolved_dir}
        for child in sorted(current_dir.iterdir(), key=lambda p: p.name):
            rel = rel_prefix / child.name
            if child.is_symlink():
                target = child.resolve()
                if not target.is_relative_to(root_resolved):
                    raise ValueError(f"Refusing symlink outside bundle directory: {child}")
                if target.is_dir():
                    walk(target, rel, next_ancestors)
                elif target.is_file():
                    items.append((target, rel.as_posix(), _file_mode(target)))
            elif child.is_dir():
                walk(child, rel, next_ancestors)
            elif child.is_file():
                items.append((child, rel.as_posix(), _file_mode(child)))

    walk(root, PurePosixPath("."), frozenset())
    return items


def _safe_archive_relpath(raw_name: str) -> str:
    cleaned = raw_name.replace("\\", "/")
    while cleaned.startswith("./"):
        cleaned = cleaned[2:]
    if not cleaned or cleaned.startswith("/"):
        raise ValueError(f"Unsafe archive entry path: {raw_name!r}")
    parts = PurePosixPath(cleaned).parts
    if not parts or any(part in ("", ".", "..") for part in parts):
        raise ValueError(f"Unsafe archive entry path: {raw_name!r}")
    return PurePosixPath(*parts).as_posix()


def _write_tar_member(tf: tarfile.TarFile, src: Path, arcname: str, mode: int) -> None:
    info = tf.gettarinfo(str(src), arcname=arcname)
    info.mode = mode
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    with src.open("rb") as handle:
        tf.addfile(info, handle)


def _write_zip_member(zf: zipfile.ZipFile, src: Path, arcname: str, mode: int) -> None:
    info = zipfile.ZipInfo(arcname)
    info.compress_type = zipfile.ZIP_DEFLATED
    info.external_attr = (mode & 0xFFFF) << 16
    zf.writestr(info, src.read_bytes())


def freeze(work: Path) -> Path:
    """Freeze the child, then the agent as ``--onedir``. Returns the agent bundle directory."""
    child_dist = work / "child-dist"
    # `--strip` on Linux for the same reason as `strip=` in the agent's spec (audit RM-16).
    strip = ["--strip"] if sys.platform.startswith("linux") else []
    _pyinstaller(
        "--onedir",
        "--name",
        "pi-sandbox-child",
        "--noupx",
        *strip,
        "--python-option",
        "X utf8",
        "--distpath",
        str(child_dist),
        "--workpath",
        str(work / "child-build"),
        "--specpath",
        str(work),
        str(CHILD_SCRIPT),
    )
    agent_dist = work / "agent-dist"
    _pyinstaller(
        "--distpath",
        str(agent_dist),
        "--workpath",
        str(work / "agent-build"),
        str(HERE / "zycode-agent.spec"),
        env={"ZYCODE_CHILD_DIR": str(child_dist / "pi-sandbox-child")},
    )
    suffix = ".exe" if os.name == "nt" else ""
    bundle_dir = agent_dist / PROGRAM
    program = bundle_dir / (PROGRAM + suffix)
    if not program.is_file():
        raise SystemExit(f"PyInstaller did not make {program}")
    return bundle_dir


def pack(bundle_or_program: Path, out: Path, target: str, version: str) -> Path:
    out.mkdir(parents=True, exist_ok=True)
    stem = f"{PROGRAM}-{target}-{version}"
    items = _iter_bundle_files(bundle_or_program)
    if target.startswith("windows-"):
        archive = out / f"{stem}.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as zf:
            for src, arcname, mode in items:
                _write_zip_member(zf, src, arcname, mode)
    else:
        archive = out / f"{stem}.tar.gz"
        with tarfile.open(archive, "w:gz") as tf:
            for src, arcname, mode in items:
                _write_tar_member(tf, src, arcname, mode)
    return archive


def pack_bundle(
    tui_program: Path,
    agent_path: Path,
    out: Path,
    target: str,
    version: str,
    rust_agent_program: Path | None = None,
    daemon_program: Path | None = None,
) -> Path:
    """Pack ``zypi``, the Python agent and, when given, ``pi-rust`` and ``zycode-daemon``.

    ``pi-rust`` is the engine of an interactive ``zypi`` session from the release after 1.5.0;
    ``zycode-agent`` stays in the bundle for ``zypi -p``, ``zypi --setup`` and
    ``ZYCODE_ENGINE=python``. ``zypi attach`` starts ``zycode-daemon`` (in the bundle from the
    release after 1.9.0). ``zypi`` looks for each of them next to itself under these names
    (tui/.../acp/spawn.rs, tui/.../backend/daemon.rs).
    """
    out.mkdir(parents=True, exist_ok=True)
    is_windows = target.startswith("windows-")
    tui_arc = "zypi.exe" if is_windows else "zypi"
    if agent_path.is_dir():
        agent_items = _iter_bundle_files(agent_path)
    else:
        agent_arc = "zycode-agent.exe" if is_windows else "zycode-agent"
        agent_items = [(agent_path, agent_arc, 0o755)]
    for name, program in ((RUST_PROGRAM, rust_agent_program), (DAEMON_PROGRAM, daemon_program)):
        if program is None:
            continue
        if not program.is_file():
            raise FileNotFoundError(f"{name} program not found: {program}")
        arc = name + (".exe" if is_windows else "")
        if any(arcname == arc for _, arcname, _ in agent_items):
            raise ValueError(f"The agent archive already holds {arc}")
        agent_items = [*agent_items, (program, arc, 0o755)]

    if is_windows:
        # A Windows bundle is a .zip of `zypi.exe`, `zycode-agent.exe`, `_internal/` (when
        # present), `pi-rust.exe` and `zycode-daemon.exe` (when given), and Explorer opens a zip.
        archive = out / f"zycode-{target}-{version}.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as zf:
            _write_zip_member(zf, tui_program, tui_arc, 0o755)
            for src, arcname, mode in agent_items:
                _write_zip_member(zf, src, arcname, mode)
        return archive
    archive = out / f"zycode-{target}-{version}.tar.gz"
    with tarfile.open(archive, "w:gz") as tf:
        _write_tar_member(tf, tui_program, tui_arc, 0o755)
        for src, arcname, mode in agent_items:
            _write_tar_member(tf, src, arcname, mode)
    return archive


def bundle_from_agent_archive(
    tui_program: Path,
    agent_archive: Path,
    out: Path,
    target: str,
    version: str,
    rust_agent_program: Path | None = None,
    daemon_program: Path | None = None,
) -> Path:
    import tempfile

    with tempfile.TemporaryDirectory() as tmpdir:
        agent_dir = Path(tmpdir) / "agent"
        agent_dir.mkdir()
        extracted_program: Path | None = None
        if tarfile.is_tarfile(agent_archive):
            with tarfile.open(agent_archive, "r:*") as tf:
                for member in tf.getmembers():
                    # Only a regular file is extracted. A directory (including one named
                    # ``zycode-agent``) has no content (`extractfile` gives None): skip it.
                    if member.isdir():
                        continue
                    if not member.isfile():
                        raise ValueError(f"Unsupported non-regular tar entry: {member.name!r}")
                    rel = _safe_archive_relpath(member.name)
                    dest = agent_dir / rel
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    src = tf.extractfile(member)
                    if src is None:
                        continue
                    with src, dest.open("wb") as dst:
                        shutil.copyfileobj(src, dst)
                    os.chmod(dest, member.mode or _file_mode(dest))
                    if rel in PROGRAM_FILES:
                        extracted_program = dest
        elif zipfile.is_zipfile(agent_archive):
            with zipfile.ZipFile(agent_archive, "r") as zf:
                for info in zf.infolist():
                    if info.is_dir():
                        continue
                    rel = _safe_archive_relpath(info.filename)
                    dest = agent_dir / rel
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    with zf.open(info, "r") as src, dest.open("wb") as dst:
                        shutil.copyfileobj(src, dst)
                    unix_mode = (info.external_attr >> 16) & 0o777
                    os.chmod(dest, unix_mode or _file_mode(dest))
                    if rel in PROGRAM_FILES:
                        extracted_program = dest
        if not extracted_program or not extracted_program.is_file():
            raise FileNotFoundError(f"zycode-agent not found in archive {agent_archive}")
        has_extra_files = (agent_dir / "_internal").is_dir() or any(
            p.name not in PROGRAM_FILES for p in agent_dir.iterdir()
        )
        agent_input = agent_dir if has_extra_files else extracted_program
        return pack_bundle(
            tui_program, agent_input, out, target, version, rust_agent_program, daemon_program
        )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", type=Path, default=ROOT / "dist" / "agent")
    parser.add_argument("--work", type=Path, default=ROOT / "build" / "agent")
    parser.add_argument(
        "--bundle-from-archive",
        type=Path,
        default=None,
        help="Pack combined bundle from an existing agent archive",
    )
    parser.add_argument(
        "--tui-binary",
        type=Path,
        default=None,
        help="Path to zypi binary for combined bundle",
    )
    parser.add_argument(
        "--rust-agent-binary",
        type=Path,
        default=None,
        help="Path to the pi-rust program for the combined bundle (the default zypi engine)",
    )
    parser.add_argument(
        "--daemon-binary",
        type=Path,
        default=None,
        help="Path to the zycode-daemon program for the combined bundle (zypi attach starts it)",
    )
    parser.add_argument("--target", type=str, default=None, help="Target name (e.g. linux-x86_64)")
    parser.add_argument("--version", type=str, default=None, help="Version string (e.g. 1.0.0)")
    args = parser.parse_args()

    if args.bundle_from_archive is not None:
        if args.tui_binary is None:
            raise SystemExit("--tui-binary is required when using --bundle-from-archive")
        target = args.target or target_name()
        version = args.version or agent_version()
        archive = bundle_from_agent_archive(
            args.tui_binary,
            args.bundle_from_archive,
            args.out,
            target,
            version,
            args.rust_agent_binary,
            args.daemon_binary,
        )
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        print(f"target:  {target}")
        print(f"bundle:  {archive} ({archive.stat().st_size / 1e6:.1f} MB)")
        print(f"sha256:  {digest}")
        return

    target, version = target_name(), agent_version()
    shutil.rmtree(args.work, ignore_errors=True)
    args.out.mkdir(parents=True, exist_ok=True)
    bundle_dir = freeze(args.work)
    archive = pack(bundle_dir, args.out, target, version)
    # Copy the --onedir layout beside the archive: the smoke test runs it, and the archive ships.
    suffix = ".exe" if os.name == "nt" else ""
    program_name = PROGRAM + suffix
    shutil.rmtree(args.out / "_internal", ignore_errors=True)
    (args.out / program_name).unlink(missing_ok=True)
    shutil.copytree(bundle_dir, args.out, dirs_exist_ok=True)
    program = args.out / program_name
    total_bytes = sum(src.stat().st_size for src, _, _ in _iter_bundle_files(bundle_dir))
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    print(f"target:  {target}")
    print(f"program: {program} (bundle {total_bytes / 1e6:.1f} MB)")
    print(f"archive: {archive} ({archive.stat().st_size / 1e6:.1f} MB)")
    print(f"sha256:  {digest}")


if __name__ == "__main__":
    main()
