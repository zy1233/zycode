"""The crates.io release of ``pi-rust`` (``scripts/publish_crates.py``, ``release.yml``).

``cargo install zycode-pi`` must find every crate that ``pi-rust`` needs on crates.io, and
``cargo binstall zycode-pi`` must find the files that the Release workflow uploads. These tests
read the manifests and the workflow; they run no ``cargo`` and send no request.
"""

from __future__ import annotations

import importlib.util
import re
import tomllib
from pathlib import Path
from typing import Any

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "publish_crates.py"
CRATES = REPO_ROOT / "crates"
RELEASE = REPO_ROOT / ".github" / "workflows" / "release.yml"

pytestmark = pytest.mark.skipif(
    not (CRATES / "Cargo.toml").is_file(), reason="needs the monorepo checkout"
)

# The crates on crates.io. `pi-rust` is the name of another crate there, so the program comes in
# `zycode-pi`, and every other crate has the prefix `zycode-pi-` (decided by the user on
# 2026-12-10).
PUBLISHED = {
    "zycode-acp": "zycode-pi",
    "zycode-codemode": "zycode-pi-codemode",
    "zycode-core": "zycode-pi-core",
    "zycode-harness": "zycode-pi-harness",
    "zycode-llm": "zycode-pi-llm",
    "zycode-mcp": "zycode-pi-mcp",
    "zycode-safety": "zycode-pi-safety",
    "zycode-tools": "zycode-pi-tools",
    "zycode-web": "zycode-pi-web",
    "zycode-protocol": "zycode-pi-protocol",
    "zycode-session": "zycode-pi-session",
}


def _script():
    spec = importlib.util.spec_from_file_location("publish_crates", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _toml(path: Path) -> dict[str, Any]:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def _workspace() -> dict[str, Any]:
    return _toml(CRATES / "Cargo.toml")["workspace"]


def _members() -> dict[str, dict[str, Any]]:
    """Folder name -> manifest, for each member of the crates/ workspace."""
    return {member: _toml(CRATES / member / "Cargo.toml") for member in _workspace()["members"]}


def _is_published(manifest: dict[str, Any]) -> bool:
    return manifest["package"].get("publish", True) is not False


# --- scripts/publish_crates.py ---


@pytest.mark.parametrize(
    ("name", "path"),
    [
        ("a", "1/a"),
        ("ab", "2/ab"),
        ("abc", "3/a/abc"),
        ("serde", "se/rd/serde"),
        ("zycode-pi", "zy/co/zycode-pi"),
        ("Zycode-PI-Core", "zy/co/zycode-pi-core"),
    ],
)
def test_index_path_follows_the_registry_layout(name: str, path: str):
    assert _script().index_path(name) == path


def test_published_versions_reads_each_line_of_an_index_file():
    text = '{"name":"x","vers":"1.4.0","deps":[]}\n{"name":"x","vers":"1.5.0","deps":[]}\n\n'
    assert _script().published_versions(text) == {"1.4.0", "1.5.0"}
    assert _script().published_versions("") == set()


def test_publishable_keeps_the_members_that_may_go_to_crates_io():
    metadata = {
        "workspace_members": ["a 1", "b 1", "c 1", "d 1"],
        "packages": [
            {"id": "a 1", "name": "a", "publish": None},
            {"id": "b 1", "name": "b", "publish": []},
            {"id": "c 1", "name": "c", "publish": ["crates-io"]},
            {"id": "d 1", "name": "d", "publish": ["other"]},
            {"id": "e 1", "name": "e", "publish": None},  # a dependency, not a member
        ],
    }
    assert _script().publishable(metadata) == ["a", "c"]


def test_a_tag_that_does_not_name_the_version_publishes_nothing(capsys):
    version = _workspace()["package"]["version"]
    assert _script().main(["--tag", "v0.0.0-not-this"]) == 1
    assert f"does not name the crates' version {version}" in capsys.readouterr().err


def test_publishing_needs_a_token(monkeypatch, capsys):
    monkeypatch.delenv("CARGO_REGISTRY_TOKEN", raising=False)
    version = _workspace()["package"]["version"]
    assert _script().main(["--tag", f"v{version}"]) == 1
    assert "CARGO_REGISTRY_TOKEN is not set" in capsys.readouterr().err


# --- the manifests ---


def test_the_published_crates_are_the_ones_pi_rust_needs():
    published = {
        folder: manifest["package"]["name"]
        for folder, manifest in _members().items()
        if _is_published(manifest)
    }
    assert published == PUBLISHED


def test_a_published_crate_depends_only_on_published_crates():
    # crates.io resolves each dependency from crates.io: a path dependency on a crate that is not
    # published (or a dev-dependency, which `cargo publish` drops) would not build there.
    internal = {key for key, spec in _workspace()["dependencies"].items() if "path" in str(spec)}
    members = _members()
    for folder, manifest in members.items():
        if not _is_published(manifest):
            continue
        tables = [manifest.get("dependencies", {}), manifest.get("build-dependencies", {})]
        for target in manifest.get("target", {}).values():
            tables += [target.get("dependencies", {}), target.get("build-dependencies", {})]
        for table in tables:
            for key in table:
                if key in internal:
                    assert _is_published(members[key]), f"{folder} needs {key}, not published"


def test_each_workspace_dependency_names_the_package_of_its_folder():
    for key, spec in _workspace()["dependencies"].items():
        if not isinstance(spec, dict) or "path" not in spec:
            continue
        package = _toml(CRATES / spec["path"] / "Cargo.toml")["package"]["name"]
        assert spec.get("package", key) == package, key


@pytest.mark.parametrize("folder", sorted(PUBLISHED))
def test_a_published_crate_has_what_crates_io_shows(folder: str):
    package = _toml(CRATES / folder / "Cargo.toml")["package"]
    for key in ("description", "license", "repository", "rust-version"):
        assert key in package, f"{folder}: no `{key}`"
    # The MIT licence asks that its text goes with each copy.
    copy = CRATES / folder / "LICENSE"
    assert copy.is_file(), f"{folder}: no LICENSE"
    assert copy.read_text(encoding="utf-8") == (REPO_ROOT / "LICENSE").read_text(encoding="utf-8")


def test_each_renamed_crate_keeps_its_library_name():
    # The code says `zycode_core`, `zycode_acp` and so on; the package names changed, the library
    # names did not.
    for folder, name in PUBLISHED.items():
        manifest = _toml(CRATES / folder / "Cargo.toml")
        if name != folder:
            assert manifest["lib"]["name"] == folder.replace("-", "_"), folder


def test_zycode_pi_holds_the_program_pi_rust():
    manifest = _toml(CRATES / "zycode-acp" / "Cargo.toml")
    assert manifest["package"]["name"] == "zycode-pi"
    assert [b["name"] for b in manifest["bin"]] == ["pi-rust"]


# --- cargo-binstall and the Release workflow ---


def _release_files() -> set[str]:
    """The `pi-rust` files that the `build-rust` job of release.yml uploads."""
    text = RELEASE.read_text(encoding="utf-8")
    job = text[text.index("  build-rust:\n") : text.index("\n  package-crates:\n")]
    rows = re.findall(r'\{ os: [^,]+, target: ([^,]+), exe: "([^"]*)" \}', job)
    assert rows, "no matrix rows in build-rust"
    assert "for prog in zycode-daemon pi-rust" in job
    assert 'out="rust-bin/$prog-$TARGET$EXE"' in job
    return {f"pi-rust-{target}{exe}" for target, exe in rows}


def test_binstall_downloads_the_files_of_the_github_release():
    binstall = _toml(CRATES / "zycode-acp" / "Cargo.toml")["package"]["metadata"]["binstall"]
    assert binstall["pkg-fmt"] == "bin"
    assert "quick-install" in binstall["disabled-strategies"]
    prefix = "{ repo }/releases/download/v{ version }/"
    urls = {target: o["pkg-url"] for target, o in binstall["overrides"].items()}
    assert all(url.startswith(prefix) for url in urls.values()), urls
    assert {url[len(prefix) :] for url in urls.values()} == _release_files()
    # Each Rust target gets the file built for it.
    expected = {
        "x86_64-unknown-linux-gnu": "pi-rust-linux-x86_64",
        "aarch64-unknown-linux-gnu": "pi-rust-linux-aarch64",
        "aarch64-apple-darwin": "pi-rust-macos-arm64",
        "x86_64-apple-darwin": "pi-rust-macos-x86_64",
        "x86_64-pc-windows-msvc": "pi-rust-windows-x86_64.exe",
    }
    assert {t: u[len(prefix) :] for t, u in urls.items()} == expected


def _job(name: str) -> str:
    text = RELEASE.read_text(encoding="utf-8")
    start = text.index(f"\n  {name}:\n")
    following = re.search(r"\n  [a-z][a-z0-9-]*:\n", text[start + 1 :])
    return text[start : start + 1 + following.start()] if following else text[start:]


def test_crates_are_published_only_for_a_tag_and_after_the_github_release():
    job = _job("publish-crates")
    assert "if: github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')" in job
    assert "needs: [package-crates, github-release]" in job
    # The owner's decision of 2026-12-10: publish with the API token of the environment
    # `crates-io`, and no Trusted Publishing (a new crate needs no set-up on crates.io).
    assert "environment: crates-io" in job
    assert "CARGO_REGISTRY_TOKEN: ${{ secrets.CARGO_REGISTRY_TOKEN }}" in job
    assert "id-token" not in job
    assert "crates-io-auth-action" not in job
    assert 'python3 scripts/publish_crates.py --tag "$GITHUB_REF_NAME"' in job


def test_every_run_of_the_release_packages_the_crates_and_uploads_nothing():
    job = _job("package-crates")
    assert "if:" not in job
    assert "python3 scripts/publish_crates.py --dry-run" in job
