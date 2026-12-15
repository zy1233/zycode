"""packaging/desktop/check_update_manifest.py: the check of a signed desktop update before CI
publishes it (docs/specs/2026-12-15-desktop-app-auto-update.md). The signature is made here the
way NSH makes it (Ed25519 over a context prefix and the manifest), with a throwaway key."""

from __future__ import annotations

import base64
import hashlib
import importlib.util
import json
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "packaging" / "desktop" / "check_update_manifest.py"

_spec = importlib.util.spec_from_file_location("check_update_manifest", SCRIPT)
assert _spec and _spec.loader
cum = importlib.util.module_from_spec(_spec)
sys.modules["check_update_manifest"] = cum
_spec.loader.exec_module(cum)

pytestmark = pytest.mark.skipif(shutil.which("openssl") is None, reason="needs openssl")

APP_ID = "dev.zycode.app"
VERSION = "1.7.0"
PLATFORMS = ["linux-x86_64", "macos-aarch64", "windows-x86_64"]
# DER prefix of an Ed25519 PKCS#8 private key; the 32-byte seed follows it.
PKCS8_PREFIX = bytes.fromhex("302e020100300506032b657004220420")


def _keypair(tmp: Path, seed: bytes) -> tuple[Path, str]:
    """A throwaway key: the private key file for openssl, and the public key as NSH writes it."""
    private = tmp / f"key-{seed[0]}.der"
    private.write_bytes(PKCS8_PREFIX + seed)
    der = subprocess.run(
        ["openssl", "pkey", "-inform", "DER", "-in", str(private), "-pubout", "-outform", "DER"],
        capture_output=True,
        check=True,
    ).stdout
    return private, base64.b64encode(der[-32:]).decode()


def _sign(tmp: Path, private: Path, manifest: bytes) -> str:
    message = tmp / "message"
    message.write_bytes(cum.CONTEXT + manifest)
    signature = subprocess.run(
        [
            "openssl",
            "pkeyutl",
            "-sign",
            "-keyform",
            "DER",
            "-inkey",
            str(private),
            "-rawin",
            "-in",
            str(message),
        ],
        capture_output=True,
        check=True,
    ).stdout
    return base64.b64encode(signature).decode()


def _release(tmp: Path, *, platforms: list[str] = PLATFORMS, version: str = VERSION):
    """A folder as `nsh update-manifest` leaves it, and the app's nsh.json."""
    private, public = _keypair(tmp, bytes(range(32)))
    folder = tmp / "update-out"
    folder.mkdir()
    listed = {}
    for platform in platforms:
        name = f"zycode-{version}-{platform}.{cum.EXTENSIONS[platform]}"
        data = f"archive of {platform}".encode()
        (folder / name).write_bytes(data)
        listed[platform] = {
            "url": name,
            "sha256": hashlib.sha256(data).hexdigest(),
            "size": len(data),
        }
    manifest = json.dumps(
        {"id": APP_ID, "version": version, "notes": "notes", "platforms": listed}, indent=2
    ).encode()
    (folder / "latest.json").write_bytes(manifest)
    (folder / "latest.json.sig").write_text(_sign(tmp, private, manifest), encoding="utf-8")
    app = {
        "name": "zycode",
        "id": APP_ID,
        "version": VERSION,
        "updater": {"url": "https://dl.zycode.dev/desktop/update/latest.json", "publicKey": public},
    }
    return folder, app


def test_a_good_release_passes(tmp_path: Path) -> None:
    folder, app = _release(tmp_path)
    assert cum.check(folder, app, VERSION, PLATFORMS, "zycode") == []


def test_main_reads_nsh_json_and_reports(tmp_path: Path, capsys: pytest.CaptureFixture) -> None:
    folder, app = _release(tmp_path)
    nsh_json = tmp_path / "nsh.json"
    nsh_json.write_text(json.dumps(app), encoding="utf-8")
    args = ["--dir", str(folder), "--nsh-json", str(nsh_json), "--version", VERSION]
    assert cum.main([*args, "--platforms", ",".join(PLATFORMS)]) == 0
    assert "signed" in capsys.readouterr().out
    assert cum.main([*args, "--platforms", "linux-x86_64"]) == 1
    assert "::error::" in capsys.readouterr().err


def test_another_key_does_not_verify(tmp_path: Path) -> None:
    folder, app = _release(tmp_path)
    _, other = _keypair(tmp_path, bytes([7] * 32))
    app["updater"]["publicKey"] = other
    problems = cum.check(folder, app, VERSION, PLATFORMS, "zycode")
    assert any("does not verify" in p for p in problems)


def test_a_changed_manifest_does_not_verify(tmp_path: Path) -> None:
    folder, app = _release(tmp_path)
    text = (folder / "latest.json").read_text(encoding="utf-8")
    (folder / "latest.json").write_text(text.replace('"notes"', '"notes" '), encoding="utf-8")
    problems = cum.check(folder, app, VERSION, PLATFORMS, "zycode")
    assert any("does not verify" in p for p in problems)


def test_a_signature_of_the_bare_manifest_does_not_verify(tmp_path: Path) -> None:
    """NSH signs the context prefix and the manifest; a signature without the prefix is not its."""
    private, public = _keypair(tmp_path, bytes(range(32)))
    manifest = b'{"id": "x"}'
    message = tmp_path / "bare"
    message.write_bytes(manifest)
    bare = subprocess.run(
        [
            "openssl",
            "pkeyutl",
            "-sign",
            "-keyform",
            "DER",
            "-inkey",
            str(private),
            "-rawin",
            "-in",
            str(message),
        ],
        capture_output=True,
        check=True,
    ).stdout
    assert not cum.verify_signature(public, manifest, base64.b64encode(bare).decode())
    assert cum.verify_signature(public, manifest, _sign(tmp_path, private, manifest))


def test_a_changed_archive_is_refused(tmp_path: Path) -> None:
    folder, app = _release(tmp_path)
    (folder / "zycode-1.7.0-linux-x86_64.tar.gz").write_bytes(b"archive of linux-x86_64!")
    problems = cum.check(folder, app, VERSION, PLATFORMS, "zycode")
    assert any("size" in p for p in problems)
    assert any("SHA-256" in p for p in problems)


def test_a_missing_platform_is_refused(tmp_path: Path) -> None:
    folder, app = _release(tmp_path, platforms=["linux-x86_64", "windows-x86_64"])
    problems = cum.check(folder, app, VERSION, PLATFORMS, "zycode")
    assert any("expected" in p for p in problems)


def test_the_version_must_be_the_release(tmp_path: Path) -> None:
    folder, app = _release(tmp_path, version="1.6.9")
    problems = cum.check(folder, app, VERSION, PLATFORMS, "zycode")
    assert any("offers version" in p for p in problems)
    app["version"] = "1.6.9"
    problems = cum.check(folder, app, "1.6.9", PLATFORMS, "zycode")
    assert problems == []


def test_an_extra_file_is_refused(tmp_path: Path) -> None:
    folder, app = _release(tmp_path)
    (folder / "zycode-1.6.0-linux-x86_64.tar.gz").write_bytes(b"old")
    (folder / "notes.zh.md").write_text("notes", encoding="utf-8")
    problems = cum.check(folder, app, VERSION, PLATFORMS, "zycode")
    assert problems == [
        f"{folder} holds zycode-1.6.0-linux-x86_64.tar.gz, which the manifest does not list."
    ]


@pytest.mark.parametrize(
    ("updater", "words"),
    [
        (None, 'no "updater"'),
        ({"url": "http://dl.zycode.dev/latest.json", "publicKey": "k"}, "HTTPS"),
        ({"url": "https://dl.zycode.dev/desktop/update/latest.json"}, "publicKey"),
    ],
)
def test_the_updater_config_is_checked(tmp_path: Path, updater: dict | None, words: str) -> None:
    folder, app = _release(tmp_path)
    if updater is None:
        del app["updater"]
    else:
        app["updater"] = updater
    problems = cum.check(folder, app, VERSION, PLATFORMS, "zycode")
    assert any(words in p for p in problems)
