#!/usr/bin/env python3
"""Pack an installed-layout desktop app as the archive that `nsh-updater` installs.

The app updates itself from these archives (docs/specs/2026-12-15-desktop-app-auto-update.md):
`nsh update-manifest` lists them in a signed `latest.json`. Each holds one directory, the app,
with `zycode-daemon`, `pi-rust` and `zycode-agent` beside the app's executable, as the
installers have them:

- Linux: ``zycode-<version>-linux-x86_64.tar.gz`` holding ``zycode/``;
- macOS: ``zycode-<version>-macos-aarch64.tar.gz`` holding ``zycode.app/`` (links kept, no
  AppleDouble files);
- Windows: ``zycode-<version>-windows-x86_64.zip`` holding ``zycode/``.

The name is the one `nsh update-manifest` accepts: ``<name>-<version>-<os>-<arch>.<ext>``.

Usage::

    python3 make_update_archive.py --app DIST/zycode --platform linux-x86_64 \
        --version 1.7.0 --out update-upload

Stdlib only; runs on the three CI runners.
"""

from __future__ import annotations

import argparse
import json
import os
import stat
import sys
import tarfile
import zipfile
from pathlib import Path

PLATFORMS = {
    "linux-x86_64": "tar.gz",
    "macos-aarch64": "tar.gz",
    "windows-x86_64": "zip",
}


def resources_dir(app: Path, platform: str) -> Path:
    """The package's ``nsh`` directory, as `nsh-updater` finds it."""
    if platform.startswith("macos-"):
        return app / "Contents" / "Resources" / "nsh"
    return app / "nsh"


def companions(app: Path, platform: str) -> list[Path]:
    """The programs that must be in the app: the app's own, the daemon and the two engines."""
    if platform.startswith("macos-"):
        macos = app / "Contents" / "MacOS"
        return [macos / name for name in ("zycode-daemon", "pi-rust", "zycode-agent")]
    exe = ".exe" if platform.startswith("windows-") else ""
    programs = ("zycode", "zycode-daemon", "pi-rust", "zycode-agent")
    return [app / f"{name}{exe}" for name in programs]


def check_layout(app: Path, platform: str, app_id: str | None) -> list[str]:
    """What is wrong with the app at `app`, as `nsh-updater` would refuse it; empty when nothing."""
    problems: list[str] = []
    if not app.is_dir():
        return [f"{app} is not a directory"]
    if platform.startswith("macos-") and app.suffix != ".app":
        problems.append(f"{app.name}: a macOS app is a .app bundle")
    res = resources_dir(app, platform)
    config = res / "assets" / "nsh-updater.json"
    if not config.is_file():
        problems.append(
            f'{config.relative_to(app.parent)} is missing: nsh.json needs "updater" when '
            "`nsh package` runs, or the installed app cannot find its update source"
        )
    app_json = res / "app.json"
    if not app_json.is_file():
        problems.append(f"{app_json.relative_to(app.parent)} is missing")
    elif app_id is not None:
        try:
            found = json.loads(app_json.read_text(encoding="utf-8")).get("id")
        except (OSError, ValueError) as err:
            problems.append(f"{app_json.name}: {err}")
        else:
            if found != app_id:
                problems.append(f"{app_json.name}: id {found!r}, expected {app_id!r}")
    for program in companions(app, platform):
        # `is_file` follows a link (macOS: Contents/MacOS/zycode-agent points into Resources), so a
        # link to nothing is a program that is missing.
        if not program.is_file():
            problems.append(f"{program.relative_to(app.parent)} is missing")
    return problems


def _walk(root: Path) -> list[Path]:
    """`root` and everything under it, sorted, links not followed."""
    out = [root]
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        dirnames.sort()
        base = Path(dirpath)
        # A link to a directory is listed in dirnames; os.walk does not descend into it.
        for name in sorted(dirnames + filenames):
            out.append(base / name)
    return sorted(set(out))


def _tar_filter(info: tarfile.TarInfo) -> tarfile.TarInfo:
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    return info


def write_tar_gz(app: Path, archive: Path) -> None:
    with tarfile.open(archive, "w:gz", format=tarfile.PAX_FORMAT) as tar:
        for path in _walk(app):
            arcname = path.relative_to(app.parent).as_posix()
            if Path(arcname).name.startswith("._"):
                continue
            info = tar.gettarinfo(str(path), arcname)
            info = _tar_filter(info)
            if info.isfile():
                with path.open("rb") as handle:
                    tar.addfile(info, handle)
            else:
                tar.addfile(info)


def write_zip(app: Path, archive: Path) -> None:
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for path in _walk(app):
            arcname = path.relative_to(app.parent).as_posix()
            if path.is_symlink():
                raise SystemExit(f"{arcname}: a zip for Windows cannot hold a link")
            if path.is_dir():
                info = zipfile.ZipInfo(arcname + "/")
                info.external_attr = (stat.S_IFDIR | 0o755) << 16
                zf.writestr(info, b"")
            else:
                zf.write(path, arcname)


def archive_name(name: str, version: str, platform: str) -> str:
    return f"{name}-{version}-{platform}.{PLATFORMS[platform]}"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--app", required=True, type=Path, help="the app directory or .app")
    parser.add_argument("--platform", required=True, choices=sorted(PLATFORMS))
    parser.add_argument("--version", required=True, help="the app's version (nsh.json)")
    parser.add_argument("--out", required=True, type=Path, help="the directory for the archive")
    parser.add_argument("--name", default="zycode", help="the release name (default: zycode)")
    parser.add_argument("--id", dest="app_id", default=None, help="the app id app.json must have")
    args = parser.parse_args(argv)

    app = args.app.resolve()
    problems = check_layout(app, args.platform, args.app_id)
    if problems:
        for problem in problems:
            print(f"::error::{problem}", file=sys.stderr)
        return 1
    args.out.mkdir(parents=True, exist_ok=True)
    archive = args.out / archive_name(args.name, args.version, args.platform)
    if PLATFORMS[args.platform] == "zip":
        write_zip(app, archive)
    else:
        write_tar_gz(app, archive)
    print(archive)
    return 0


if __name__ == "__main__":
    sys.exit(main())
