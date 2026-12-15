#!/usr/bin/env python3
"""Check a signed desktop update before it is published.

`nsh update-manifest` writes ``latest.json`` and ``latest.json.sig`` for the archives that
``make_update_archive.py`` made (docs/specs/2026-12-15-desktop-app-auto-update.md). This script
checks that folder the way the installed app will read it:

1. ``nsh.json`` has an ``"updater"`` with an HTTPS ``url`` that ends in ``/latest.json`` and a
   ``publicKey``.
2. The signature verifies with that public key. NSH signs ``b"nsh-updater-manifest\\0"`` followed
   by the manifest's bytes with Ed25519; the check runs ``openssl pkeyutl``.
3. The manifest's ``id`` and ``version`` are the app's, and the version is the release's.
4. The platforms are the expected ones. Each archive is a plain file name next to the manifest
   (so it resolves next to ``latest.json`` on the server), has its release name, and its size and
   SHA-256 are those of the file in the folder.
5. The folder holds nothing else (``notes.<tag>.md`` files are allowed).

Usage::

    python3 check_update_manifest.py --dir update-out --nsh-json apps/zycode-app/nsh.json \
        --version 1.7.0 --platforms linux-x86_64,macos-aarch64,windows-x86_64

Stdlib and ``openssl`` only. Exit 1 with ``::error::`` lines when something is wrong.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

MANIFEST = "latest.json"
SIGNATURE = "latest.json.sig"
CONTEXT = b"nsh-updater-manifest\0"
# DER prefix of an Ed25519 SubjectPublicKeyInfo; the raw 32-byte key follows it.
ED25519_SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")
EXTENSIONS = {
    "linux-x86_64": "tar.gz",
    "macos-aarch64": "tar.gz",
    "windows-x86_64": "zip",
}


def verify_signature(public_key_b64: str, manifest: bytes, signature_text: str) -> bool:
    """True when `signature_text` (base64) is the Ed25519 signature NSH makes for `manifest`."""
    try:
        key = base64.b64decode(public_key_b64.strip(), validate=True)
        signature = base64.b64decode(signature_text.strip(), validate=True)
    except ValueError:
        return False
    if len(key) != 32 or len(signature) != 64:
        return False
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        (folder / "key.der").write_bytes(ED25519_SPKI_PREFIX + key)
        (folder / "message").write_bytes(CONTEXT + manifest)
        (folder / "signature").write_bytes(signature)
        result = subprocess.run(
            [
                "openssl",
                "pkeyutl",
                "-verify",
                "-pubin",
                "-keyform",
                "DER",
                "-inkey",
                str(folder / "key.der"),
                "-rawin",
                "-in",
                str(folder / "message"),
                "-sigfile",
                str(folder / "signature"),
            ],
            capture_output=True,
            text=True,
            check=False,
        )
    return result.returncode == 0


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def check(folder: Path, app: dict, version: str, platforms: list[str], name: str) -> list[str]:
    """What is wrong with the signed update in `folder`; empty when nothing."""
    problems: list[str] = []
    updater = app.get("updater")
    if not isinstance(updater, dict):
        return ['nsh.json has no "updater": the app does not look for updates.']
    url = updater.get("url")
    public_key = updater.get("publicKey")
    if (
        not isinstance(url, str)
        or not url.startswith("https://")
        or not url.endswith("/latest.json")
    ):
        problems.append(f'nsh.json "updater.url" must be an HTTPS URL of latest.json, not {url!r}.')
    if not isinstance(public_key, str) or not public_key.strip():
        problems.append('nsh.json "updater.publicKey" is missing.')
        return problems
    if app.get("version") != version:
        problems.append(f"nsh.json has version {app.get('version')!r}, the release is {version!r}.")

    manifest_path = folder / MANIFEST
    signature_path = folder / SIGNATURE
    if not manifest_path.is_file() or not signature_path.is_file():
        problems.append(f"{folder} must hold {MANIFEST} and {SIGNATURE}.")
        return problems
    manifest_bytes = manifest_path.read_bytes()
    if not verify_signature(public_key, manifest_bytes, signature_path.read_text(encoding="utf-8")):
        problems.append(f"{SIGNATURE} does not verify with the publicKey of nsh.json.")
    try:
        manifest = json.loads(manifest_bytes)
    except ValueError as error:
        problems.append(f"{MANIFEST} is not JSON: {error}.")
        return problems

    if manifest.get("id") != app.get("id"):
        problems.append(f"{MANIFEST} has id {manifest.get('id')!r}, the app is {app.get('id')!r}.")
    if manifest.get("version") != version:
        problems.append(f"{MANIFEST} offers version {manifest.get('version')!r}, not {version!r}.")

    listed = manifest.get("platforms")
    if not isinstance(listed, dict):
        problems.append(f"{MANIFEST} has no platforms.")
        listed = {}
    if sorted(listed) != sorted(platforms):
        problems.append(f"{MANIFEST} lists {sorted(listed)}, expected {sorted(platforms)}.")

    expected_files = {MANIFEST, SIGNATURE}
    for platform, asset in sorted(listed.items()):
        if platform not in EXTENSIONS or not isinstance(asset, dict):
            problems.append(f"{MANIFEST}: unknown platform {platform!r}.")
            continue
        wanted = f"{name}-{version}-{platform}.{EXTENSIONS[platform]}"
        asset_url = asset.get("url")
        if asset_url != wanted:
            problems.append(
                f"{platform}: the archive must be {wanted!r} next to {MANIFEST}, not {asset_url!r}."
            )
            continue
        expected_files.add(wanted)
        archive = folder / wanted
        if not archive.is_file():
            problems.append(f"{platform}: {wanted} is not in {folder}.")
            continue
        if asset.get("size") != archive.stat().st_size:
            problems.append(f"{platform}: size {asset.get('size')} is not that of {wanted}.")
        if asset.get("sha256") != sha256_of(archive):
            problems.append(f"{platform}: the SHA-256 is not that of {wanted}.")

    for path in sorted(folder.iterdir()):
        is_notes = path.name.startswith("notes.") and path.name.endswith(".md")
        if path.name not in expected_files and not is_notes:
            problems.append(f"{folder} holds {path.name}, which the manifest does not list.")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--dir", required=True, type=Path, help="latest.json, its .sig, archives")
    parser.add_argument("--nsh-json", required=True, type=Path, help="the app's nsh.json")
    parser.add_argument("--version", required=True, help="the version of the release")
    parser.add_argument(
        "--platforms",
        required=True,
        help="comma-separated platforms the manifest must list, such as linux-x86_64",
    )
    parser.add_argument("--name", default="zycode", help="the archives' name (nsh.json name)")
    args = parser.parse_args(argv)

    app = json.loads(args.nsh_json.read_text(encoding="utf-8"))
    platforms = [p for p in args.platforms.split(",") if p]
    problems = check(args.dir, app, args.version, platforms, args.name)
    for problem in problems:
        print(f"::error::{problem}", file=sys.stderr)
    if problems:
        return 1
    print(f"{args.dir / MANIFEST}: version {args.version}, {', '.join(sorted(platforms))}; signed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
