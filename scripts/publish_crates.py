"""Publish the crates that ``pi-rust`` needs to crates.io (the ``Release`` workflow runs this).

The crates to publish are the members of the ``crates/`` workspace whose ``publish`` is not
``false``: ``zycode-pi`` (the program ``pi-rust``), the ``zycode-pi-*`` crates and
``zycode-protocol``. ``cargo publish`` puts them in the order of their dependencies (Cargo 1.90
or later).

crates.io never takes a version twice, and ``cargo publish`` of several crates is not atomic: when
one upload fails, the crates before it are already on crates.io. So this script first asks the
crates.io index which crates have the version already, and publishes only the others. A second
run of the job continues where the first one stopped.

    python scripts/publish_crates.py --dry-run      # package and build each crate; no upload
    python scripts/publish_crates.py --tag v1.5.0   # publish; needs CARGO_REGISTRY_TOKEN

``--tag`` must name the version of ``[workspace.package]`` in ``crates/Cargo.toml``.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tomllib
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
MANIFEST = REPO_ROOT / "crates" / "Cargo.toml"
INDEX = "https://index.crates.io"
USER_AGENT = "zycode-release (scripts/publish_crates.py)"


def workspace_version(manifest: Path = MANIFEST) -> str:
    """The version of ``[workspace.package]``: every crate of the workspace carries it."""
    return tomllib.loads(manifest.read_text(encoding="utf-8"))["workspace"]["package"]["version"]


def publishable(metadata: dict[str, Any]) -> list[str]:
    """The workspace members that may go to crates.io, from ``cargo metadata``.

    ``publish`` is ``null`` for "any registry" and a list of registry names otherwise
    (``publish = false`` gives ``[]``).
    """
    members = set(metadata["workspace_members"])
    names = []
    for package in metadata["packages"]:
        if package["id"] not in members:
            continue
        registries = package.get("publish")
        if registries is None or "crates-io" in registries:
            names.append(package["name"])
    return sorted(names)


def index_path(name: str) -> str:
    """The path of a crate in the sparse index of crates.io (the Cargo registry index format)."""
    name = name.lower()
    if len(name) <= 2:
        return f"{len(name)}/{name}"
    if len(name) == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[0:2]}/{name[2:4]}/{name}"


def published_versions(index_file: str) -> set[str]:
    """The versions in one index file: one JSON object per line, the version in ``vers``."""
    return {json.loads(line)["vers"] for line in index_file.splitlines() if line.strip()}


def read_index(name: str) -> str:
    """The index file of a crate; empty when crates.io does not have the crate."""
    request = urllib.request.Request(
        f"{INDEX}/{index_path(name)}", headers={"User-Agent": USER_AGENT}
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return response.read().decode("utf-8")
    except urllib.error.HTTPError as error:
        if error.code in (403, 404):  # the CDN answers 403 or 404 for a name it does not have
            return ""
        raise


def cargo_metadata() -> dict[str, Any]:
    out = subprocess.run(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
            "--manifest-path",
            str(MANIFEST),
        ],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    return json.loads(out)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--dry-run", action="store_true", help="package and build; upload nothing")
    mode.add_argument("--tag", help="the release tag, v<version>; publishes the crates")
    args = parser.parse_args(argv)

    version = workspace_version()
    if args.tag is not None and args.tag != f"v{version}":
        print(
            f"The tag {args.tag} does not name the crates' version {version} "
            "([workspace.package] in crates/Cargo.toml). Nothing was published.",
            file=sys.stderr,
        )
        return 1
    if args.tag is not None and not os.environ.get("CARGO_REGISTRY_TOKEN"):
        print("CARGO_REGISTRY_TOKEN is not set. Nothing was published.", file=sys.stderr)
        return 1

    crates = publishable(cargo_metadata())
    done = [name for name in crates if version in published_versions(read_index(name))]
    pending = [name for name in crates if name not in done]
    for name in done:
        print(f"{name} {version} is on crates.io already: skipped.")
    if not pending:
        print(f"Every crate is on crates.io at {version}.")
        return 0

    command = ["cargo", "publish", "--locked", "--manifest-path", str(MANIFEST)]
    for name in pending:
        command += ["-p", name]
    if args.dry_run:
        command.append("--dry-run")
    print("+ " + " ".join(command), flush=True)
    return subprocess.run(command, check=False).returncode


if __name__ == "__main__":
    sys.exit(main())
