"""Where zycode / pi-python keeps its user-level files: config, extensions, sessions, workflows.

One resolver for every component (RM-7 single source of truth, shared with Rust `pi-home`
and TypeScript `vscode/src/core/first-run.ts` via `tests/conformance/home-dir-vectors.json`):

1. Explicit ``override`` argument (if given), with leading ``~`` expanded.
2. ``$ZYCODE_HOME`` (trimmed; non-empty wins), with leading ``~`` expanded.
3. ``$PI_HOME`` (trimmed; non-empty wins), with leading ``~`` expanded.
   (``$GROK_HOME`` is ignored.)
4. When no env override is active:
   - Rule A: if ``~/.zycode`` exists -> read & write ``~/.zycode``
     (emit a one-time dual-home notice if ``~/.pi-python`` also exists and
     ``~/.zycode/.migrated-from-pi-python`` is absent).
   - Rule B: else if ``~/.pi-python`` exists -> sticky read & write ``~/.pi-python``
     (never silently create ``~/.zycode`` behind the user's back).
   - Rule C: else (fresh install) -> read & write ``~/.zycode``.
"""

from __future__ import annotations

import contextlib
import errno
import json
import os
import re
import shutil
import stat
import sys
import tempfile
import time
from collections.abc import Iterator, Mapping
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path
from typing import Literal

ZYCODE_HOME_ENV = "ZYCODE_HOME"
HOME_ENV = "PI_HOME"
ZYCODE_DIR_NAME = ".zycode"
LEGACY_DIR_NAME = ".pi-python"
MIGRATION_MARKER = ".migrated-from-pi-python"
_SKIPPED_MIGRATE_ROOT_DIRS = frozenset({"daemon"})
_SESSION_LOCK_DIR = ".locks"
_SESSION_LOCK_WAIT_SECONDS = 0.5
_SESSION_LOCK_POLL_SECONDS = 0.025
_WINDOWS_LOCK_OFFSET = 1 << 30

HomeSource = Literal[
    "override",
    "ZYCODE_HOME",
    "PI_HOME",
    "default_zycode",
    "legacy_pi_python",
]

_SEP_RE = re.compile(r"[/\\]+")


@dataclass(frozen=True)
class HomeResolution:
    """Resolved user home directory and its metadata.

    ``read_path`` and ``write_path`` are always equal (sticky read+write rule).
    """

    read_path: Path
    write_path: Path
    source: HomeSource
    dual_home_notice: bool = False
    legacy_path: Path | None = None

    @property
    def path(self) -> Path:
        return self.read_path


@dataclass(frozen=True)
class HomeMigrationResult:
    """Summary of an explicit ``~/.pi-python`` -> ``~/.zycode`` migration."""

    source: Path
    target: Path
    copied: tuple[str, ...]
    overwritten: tuple[str, ...]
    skipped_existing: tuple[str, ...]
    marker_path: Path
    dry_run: bool


def _resolve_base_home(user_home: Path | None) -> Path:
    return Path(user_home) if user_home is not None else Path.home()


def _expand_tilde(raw: str, user_home: Path | None) -> Path:
    if raw == "~":
        return _resolve_base_home(user_home)
    if raw.startswith(("~/", "~\\")):
        base = _resolve_base_home(user_home)
        rest = raw[2:]
        parts = [part for part in _SEP_RE.split(rest) if part]
        return base.joinpath(*parts) if parts else base
    if raw.startswith("~"):
        return Path(raw).expanduser()
    return Path(raw)


def resolve_home(
    override: Path | str | None = None,
    *,
    env: Mapping[str, str] | None = None,
    user_home: Path | None = None,
) -> HomeResolution:
    """Resolve the zycode/pi-python home directory according to RM-7 §2.4.1."""
    if override is not None:
        raw_override = str(override).strip()
        resolved = _expand_tilde(raw_override, user_home)
        return HomeResolution(
            read_path=resolved,
            write_path=resolved,
            source="override",
            dual_home_notice=False,
        )

    environ = os.environ if env is None else env

    for env_name in (ZYCODE_HOME_ENV, HOME_ENV):
        raw = environ.get(env_name)
        if raw is not None:
            trimmed = raw.strip()
            if trimmed:
                resolved = _expand_tilde(trimmed, user_home)
                source: HomeSource = "ZYCODE_HOME" if env_name == ZYCODE_HOME_ENV else "PI_HOME"
                return HomeResolution(
                    read_path=resolved,
                    write_path=resolved,
                    source=source,
                    dual_home_notice=False,
                )

    base_home = _resolve_base_home(user_home)
    zycode_dir = base_home / ZYCODE_DIR_NAME
    legacy_dir = base_home / LEGACY_DIR_NAME
    zycode_exists = zycode_dir.exists()
    legacy_exists = legacy_dir.exists()

    if zycode_exists:
        migrated = (zycode_dir / MIGRATION_MARKER).exists()
        notice = legacy_exists and not migrated
        return HomeResolution(
            read_path=zycode_dir,
            write_path=zycode_dir,
            source="default_zycode",
            dual_home_notice=notice,
            legacy_path=legacy_dir if legacy_exists else None,
        )

    if legacy_exists:
        return HomeResolution(
            read_path=legacy_dir,
            write_path=legacy_dir,
            source="legacy_pi_python",
            dual_home_notice=False,
            legacy_path=legacy_dir,
        )

    return HomeResolution(
        read_path=zycode_dir,
        write_path=zycode_dir,
        source="default_zycode",
        dual_home_notice=False,
    )


def pi_home(override: Path | str | None = None) -> Path:
    """The zycode / pi-python home directory itself.

    Precedence: ``override`` > ``$ZYCODE_HOME`` > ``$PI_HOME`` > ``~/.zycode``
    (with sticky fallback to ``~/.pi-python`` when ``~/.zycode`` does not exist
    and ``~/.pi-python`` does).
    """
    return resolve_home(override).read_path


def dual_home_notice_text(resolution: HomeResolution) -> str | None:
    """One-time startup notice when both ``~/.zycode`` and ``~/.pi-python`` exist."""
    if not resolution.dual_home_notice:
        return None
    legacy = resolution.legacy_path or (resolution.read_path.parent / LEGACY_DIR_NAME)
    return (
        f"Using {resolution.read_path} as your zycode home, while legacy data still exists "
        f"in {legacy}. Run `zycode migrate-home` (or `pi-agent-cli migrate-home`) to merge "
        f"your old config/sessions into {resolution.read_path}, or set ZYCODE_HOME / PI_HOME "
        "explicitly."
    )


def _atomic_write_bytes(dest: Path, data: bytes, mode: int | None = None) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=".migrate-", dir=dest.parent)
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
        if mode is not None and os.name == "posix":
            os.chmod(tmp_path, mode)
        os.replace(tmp_path, dest)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise


def _atomic_copy_file(src: Path, dest: Path) -> None:
    src_stat = src.stat()
    dest.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=".migrate-", dir=dest.parent)
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "wb") as out_handle, src.open("rb") as in_handle:
            while True:
                chunk = in_handle.read(65536)
                if not chunk:
                    break
                out_handle.write(chunk)
            out_handle.flush()
        if os.name == "posix":
            os.chmod(tmp_path, stat.S_IMODE(src_stat.st_mode))
        os.replace(tmp_path, dest)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise


def _try_os_lock(fd: int) -> bool:
    if sys.platform == "win32":
        import msvcrt

        try:
            os.lseek(fd, _WINDOWS_LOCK_OFFSET, os.SEEK_SET)
            msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
            return True
        except OSError as exc:
            if exc.errno in (errno.EACCES, errno.EAGAIN, errno.EDEADLK):
                return False
            raise
    else:
        import fcntl

        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
        except OSError as exc:
            if exc.errno in (errno.EACCES, errno.EAGAIN):
                return False
            raise


def _os_unlock(fd: int) -> None:
    try:
        if sys.platform == "win32":
            import msvcrt

            os.lseek(fd, _WINDOWS_LOCK_OFFSET, os.SEEK_SET)
            msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)
        else:
            import fcntl

            fcntl.flock(fd, fcntl.LOCK_UN)
    except OSError:
        pass


@contextlib.contextmanager
def _try_hold_session_lock(
    session_file: Path, *, wait: float = _SESSION_LOCK_WAIT_SECONDS
) -> Iterator[bool]:
    """Acquire the existing Invariant 10 session lock (``<dir>/.locks/<name>.lock``) if present.

    Does not create new files under ``source`` so the legacy home stays untouched as backup.
    Yields ``True`` when the lock was held or no lock file exists; yields ``False`` if another
    process still holds the lock after ``wait`` seconds.
    """
    lock_file = session_file.parent / _SESSION_LOCK_DIR / f"{session_file.name}.lock"
    if not lock_file.exists():
        yield True
        return

    fd: int | None = None
    locked = False
    try:
        flags = os.O_RDWR if sys.platform == "win32" else os.O_RDONLY
        try:
            fd = os.open(lock_file, flags)
        except OSError:
            yield False
            return

        deadline = time.monotonic() + max(0.0, wait)
        while True:
            try:
                if _try_os_lock(fd):
                    locked = True
                    break
            except OSError:
                break
            if time.monotonic() >= deadline:
                break
            time.sleep(_SESSION_LOCK_POLL_SECONDS)

        yield locked
    finally:
        if fd is not None:
            if locked:
                _os_unlock(fd)
            with contextlib.suppress(OSError):
                os.close(fd)


def _trim_to_complete_jsonl_lines(data: bytes) -> bytes:
    """Keep only complete newline-terminated JSONL lines so a live partial write never corrupts."""
    if not data or data.endswith(b"\n"):
        return data
    last_nl = data.rfind(b"\n")
    if last_nl >= 0:
        return data[: last_nl + 1]
    # Single line without trailing newline: only keep if it is valid complete JSON.
    try:
        json.loads(data.decode("utf-8"))
        return data + b"\n"
    except (UnicodeDecodeError, ValueError):
        return b""


def _atomic_copy_session_jsonl(src: Path, dest: Path) -> None:
    """Copy a session JSONL file while respecting Invariant 10's OS lock and line boundaries."""
    src_stat = src.stat()
    mode = stat.S_IMODE(src_stat.st_mode) if os.name == "posix" else None
    with _try_hold_session_lock(src) as locked:
        raw = src.read_bytes()
    # Defense-in-depth: even if another process held a long turn lock past our wait window,
    # only complete newline-terminated lines are written to the migrated destination.
    if locked and (not raw or raw.endswith(b"\n")):
        safe_bytes = raw
    else:
        safe_bytes = _trim_to_complete_jsonl_lines(raw)
    _atomic_write_bytes(dest, safe_bytes, mode=mode)


def _is_session_jsonl(rel_dir: Path, filename: str) -> bool:
    return bool(rel_dir.parts) and rel_dir.parts[0] == "sessions" and filename.endswith(".jsonl")


def _atomic_replace_symlink(src_link: Path, dest_link: Path, *, target_is_dir: bool) -> None:
    link_target = os.readlink(src_link)
    dest_link.parent.mkdir(parents=True, exist_ok=True)
    tmp_link = dest_link.parent / f".migrate-link-{os.getpid()}-{dest_link.name}"
    tmp_link.unlink(missing_ok=True)
    try:
        os.symlink(link_target, tmp_link, target_is_directory=target_is_dir)
        os.replace(tmp_link, dest_link)
    except BaseException:
        tmp_link.unlink(missing_ok=True)
        raise


def migrate_home(
    *,
    user_home: Path | None = None,
    source: Path | None = None,
    target: Path | None = None,
    force: bool = False,
    dry_run: bool = False,
) -> HomeMigrationResult:
    """Explicitly copy/merge legacy ``~/.pi-python`` into ``~/.zycode``.

    - Never deletes or modifies ``source`` (kept intact as backup).
    - Existing files in ``target`` are skipped unless ``force=True``.
    - Existing real directories in ``target`` are never deleted or replaced by a file/symlink.
    - Preserves both file symlinks and directory symlinks.
    - Respects Invariant 10 session locks and complete JSONL line boundaries under ``sessions/``.
    - Writes ``.migrated-from-pi-python`` marker atomically inside ``target`` when not ``dry_run``.
    """
    src_root = (
        _expand_tilde(str(source), user_home)
        if source is not None
        else _resolve_base_home(user_home) / LEGACY_DIR_NAME
    )
    dst_root = (
        _expand_tilde(str(target), user_home)
        if target is not None
        else _resolve_base_home(user_home) / ZYCODE_DIR_NAME
    )

    if not src_root.exists() or not src_root.is_dir():
        raise FileNotFoundError(f"Legacy home directory does not exist: {src_root}")
    if src_root.resolve() == dst_root.resolve():
        raise ValueError(f"Source and target home directories are identical: {src_root}")

    copied: list[str] = []
    overwritten: list[str] = []
    skipped_existing: list[str] = []

    creating_fresh = not dry_run and not dst_root.exists()
    staging_root: Path | None = None
    if creating_fresh:
        dst_root.parent.mkdir(parents=True, exist_ok=True)
        staging_root = Path(
            tempfile.mkdtemp(prefix=f".{dst_root.name}.migrating-", dir=dst_root.parent)
        )
        if os.name == "posix":
            os.chmod(staging_root, stat.S_IMODE(src_root.stat().st_mode))
        write_root = staging_root
    else:
        if not dry_run:
            dst_root.mkdir(parents=True, exist_ok=True)
        write_root = dst_root

    try:
        for dirpath, dirnames, filenames in os.walk(src_root, followlinks=False):
            current = Path(dirpath)
            rel_dir = current.relative_to(src_root)
            if rel_dir == Path("."):
                dirnames[:] = [d for d in dirnames if d not in _SKIPPED_MIGRATE_ROOT_DIRS]
            elif rel_dir.parts and rel_dir.parts[0] == "sessions":
                dirnames[:] = [d for d in dirnames if d != _SESSION_LOCK_DIR]

            # `os.walk(..., followlinks=False)` places symlinks pointing to directories into
            # `dirnames`. Pull them out so they are recreated as symlinks (matching Rust).
            dir_symlinks: list[str] = []
            real_dirs: list[str] = []
            for d in dirnames:
                if (current / d).is_symlink():
                    dir_symlinks.append(d)
                else:
                    real_dirs.append(d)
            real_dirs.sort()
            dirnames[:] = real_dirs

            entries = sorted([*filenames, *dir_symlinks])
            dir_symlink_set = set(dir_symlinks)

            if not dry_run and rel_dir != Path("."):
                (write_root / rel_dir).mkdir(parents=True, exist_ok=True)

            for filename in entries:
                if rel_dir == Path(".") and filename == MIGRATION_MARKER:
                    continue
                src_file = current / filename
                try:
                    entry_mode = os.lstat(src_file).st_mode
                except OSError:
                    continue
                is_symlink = stat.S_ISLNK(entry_mode)
                if not is_symlink and not stat.S_ISREG(entry_mode):
                    # Skip sockets (e.g. daemon.sock), FIFOs, and device nodes.
                    continue

                rel_path = (rel_dir / filename).as_posix() if rel_dir != Path(".") else filename
                dst_check = dst_root / rel_dir / filename
                dst_file = write_root / rel_dir / filename
                dst_is_real_dir = (
                    not creating_fresh and dst_check.is_dir() and not dst_check.is_symlink()
                )
                if dst_is_real_dir:
                    # Never delete an existing real directory tree even under --force.
                    skipped_existing.append(rel_path)
                    continue

                already_exists = not creating_fresh and (
                    dst_check.exists() or dst_check.is_symlink()
                )

                if already_exists and not force:
                    skipped_existing.append(rel_path)
                    continue

                if not dry_run:
                    if is_symlink:
                        _atomic_replace_symlink(
                            src_file,
                            dst_file,
                            target_is_dir=filename in dir_symlink_set,
                        )
                    elif _is_session_jsonl(rel_dir, filename):
                        _atomic_copy_session_jsonl(src_file, dst_file)
                    else:
                        _atomic_copy_file(src_file, dst_file)

                if already_exists:
                    overwritten.append(rel_path)
                else:
                    copied.append(rel_path)

        marker_path = dst_root / MIGRATION_MARKER
        if not dry_run:
            payload = {
                "version": 1,
                "migrated_at": datetime.now(UTC).isoformat(),
                "source": str(src_root),
                "copied": len(copied),
                "overwritten": len(overwritten),
                "skipped_existing": len(skipped_existing),
            }
            _atomic_write_bytes(
                write_root / MIGRATION_MARKER,
                (json.dumps(payload, indent=2, sort_keys=True) + "\n").encode("utf-8"),
                mode=0o600,
            )
            if staging_root is not None:
                os.rename(staging_root, dst_root)
                staging_root = None
    except BaseException:
        if staging_root is not None:
            shutil.rmtree(staging_root, ignore_errors=True)
        raise

    return HomeMigrationResult(
        source=src_root,
        target=dst_root,
        copied=tuple(copied),
        overwritten=tuple(overwritten),
        skipped_existing=tuple(skipped_existing),
        marker_path=marker_path,
        dry_run=dry_run,
    )
