"""``docs/REMOTE-ACCESS.md`` is a page of steps that a person follows on two computers, and
``relay/README.md`` has the steps for a relay in a Cloudflare account. No test can walk them, so
these tests keep what the pages quote equal to the programs: the commands, the configuration and
the messages that the reader looks for."""

from __future__ import annotations

import ipaddress
import json
import re
import shlex
import tomllib
from pathlib import Path

import pytest

from pi_agent_cli.daemon_cli import build_daemon_parser

ROOT = Path(__file__).resolve().parents[2]
PAGE = (ROOT / "docs/REMOTE-ACCESS.md").read_text(encoding="utf-8")
RELAY_PAGE = (ROOT / "relay/README.md").read_text(encoding="utf-8")
# Where the messages of the table "If it does not work" come from.
SOURCES = (
    "crates/zycode-client/src/remote.rs",
    "crates/zycode-daemon/src/remote.rs",
    "crates/zycode-protocol/src/home.rs",
    "crates/zycode-remote/src",
    "packages/pi-agent-cli/pi_agent_cli/daemon_cli.py",
)


def _blocks(language: str) -> list[str]:
    found = re.findall(rf"^( *)```{language}\n(.*?)^ *```", PAGE, re.M | re.S)
    assert found, f"the page has no {language} block"
    return [re.sub(f"(?m)^{indent}", "", text) for indent, text in found]


def _daemon_commands() -> list[str]:
    lines = [line for block in _blocks("bash") for line in block.splitlines()]
    lines += re.findall(r"`([^`\n]+)`", PAGE)
    commands = [line.strip() for line in lines if line.strip().startswith("zycode daemon ")]
    return sorted(set(commands))


@pytest.mark.parametrize("command", _daemon_commands())
def test_the_daemon_commands_exist(command: str) -> None:
    build_daemon_parser().parse_args(shlex.split(command)[2:])


def test_zypi_attach_has_the_flags() -> None:
    commands = re.findall(r"zypi attach[^`\n]*", PAGE)
    flags = {flag for command in commands for flag in re.findall(r"--([a-z-]+)", command)}
    assert flags == {"pair", "remote", "cwd"}
    arguments = (ROOT / "tui/crates/codegen/pi-pager/src/app/cli.rs").read_text(encoding="utf-8")
    fields = re.search(r"struct AttachArgs \{(.*?)\n\}", arguments, re.S)
    assert fields, "zypi has no AttachArgs"
    for flag in sorted(flags):
        assert f"pub {flag}:" in fields[1], f"zypi attach has no --{flag}"


def test_the_configuration_is_one_that_the_daemon_takes() -> None:
    """The rules of ``listen`` in ``docs/specs/2026-12-22-phase4-remote-protocol-design.md`` §6."""
    remote = [tomllib.loads(block)["daemon"]["remote"] for block in _blocks("toml")]
    for table in remote:
        assert set(table) == {"listen"}, table
        address, port = table["listen"].rsplit(":", 1)
        assert not ipaddress.ip_address(address).is_unspecified, table
        assert 0 < int(port) < 65536, table


def _source_text() -> str:
    files: list[Path] = []
    for name in SOURCES:
        path = ROOT / name
        files += sorted(path.rglob("*.rs")) if path.is_dir() else [path]
    text = "\n".join(file.read_text(encoding="utf-8") for file in files)
    # One string of Rust can be on more than one line (`\` at the end); in Python, two strings.
    return re.sub(r'\\\n\s*|"\n\s*f?"', "", text)


def _messages() -> list[str]:
    section = PAGE.split("## If it does not work", 1)[1].split("\n## ", 1)[0]
    rows = [line for line in section.splitlines() if line.startswith("| `")]
    assert len(rows) >= 10, rows
    return [re.findall(r"`([^`]+)`", row.split(" | ")[0])[0] for row in rows]


@pytest.mark.parametrize("message", sorted(set(_messages())))
def test_the_programs_have_the_messages(message: str) -> None:
    source = _source_text()
    for part in filter(None, (part.strip() for part in message.split("…"))):
        assert part in source, f"no program says {part!r}: is the page or the message old?"


def test_the_steps_for_a_relay_name_what_exists() -> None:
    scripts = json.loads((ROOT / "relay/package.json").read_text(encoding="utf-8"))["scripts"]
    named = set(re.findall(r"npm run ([a-z:]+)", RELAY_PAGE))
    assert "deploy" in named
    assert named <= set(scripts), f"relay/package.json has no {sorted(named - set(scripts))}"
    for command in re.findall(r"zycode daemon [a-z]+", RELAY_PAGE):
        name = command.split()[2]
        arguments = [name, "phone"] if name == "revoke" else [name]
        build_daemon_parser().parse_args(arguments)
    blocks = re.findall(r"```toml\n(.*?)```", RELAY_PAGE.replace("\n   ", "\n"), re.S)
    (remote,) = [tomllib.loads(block)["daemon"]["remote"] for block in blocks]
    assert set(remote) == {"relay"}
    assert re.fullmatch(r"wss://zycode-relay\.[a-z-]+\.workers\.dev", remote["relay"])


def test_the_programs_have_the_messages_of_the_relay() -> None:
    table = RELAY_PAGE.split("### If it does not work", 1)[1].split("\n## ", 1)[0]
    messages = re.findall(r"^\| `([^`]+)`", table, re.M)
    assert len(messages) >= 3, messages
    working = "on, through the relay"  # what step 6 waits for
    assert f"`{working}`" in RELAY_PAGE
    messages.append(working)
    source = _source_text()
    for part in [part.strip() for message in messages for part in message.split("…")]:
        assert part in source, f"no program says {part!r}: is the page or the message old?"


def test_the_relay_page_names_the_last_release_without_a_relay() -> None:
    """A daemon that does not know ``relay`` turns remote access off, so the reader must know which
    versions are too old. A release can go out before the relay does: then the page is wrong."""
    history = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    _, entry, older = history.partition("- **A relay for paired devices")
    assert entry, "CHANGELOG.md has no entry for the relay"
    last = re.search(r"^## \[(\d+\.\d+\.\d+)\]", older, re.M)
    assert last, "CHANGELOG.md has no release before the relay"
    named = re.search(r"newer than\s+(\d+\.\d+\.\d+)", RELAY_PAGE)
    assert named, "relay/README.md does not say which version has the relay"
    assert named[1] == last[1], (
        f"relay/README.md says 'newer than {named[1]}', and {last[1]} has no relay too"
    )
