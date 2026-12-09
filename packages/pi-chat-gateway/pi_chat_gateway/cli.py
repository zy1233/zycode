"""``zycode-chat``: set up, pair and run the chat gateway.

zycode-chat setup     write chat.toml (first time) and the credentials, then test them
zycode-chat pair      print a one-time code; send "/pair <code>" to the bot in a direct chat
                      (Slack: "/zycode-pair <code>")
zycode-chat unpair    forget the owner of a platform
zycode-chat run       run the gateway in the foreground
zycode-chat status    the configuration, the owners and the chats that have a session
"""

from __future__ import annotations

import argparse
import asyncio
import contextlib
import getpass
import json
import logging
import signal
import sys
import tomllib
from pathlib import Path

from pi_agent_core.home import pi_home

from . import __version__, credential_store
from .config import (
    ConfigError,
    GatewayConfig,
    all_secret_values,
    config_path,
    credentials_path,
    find_credentials,
    load_config,
    load_credentials,
    write_private_file,
)
from .logs import setup_logging
from .platforms.kinds import KINDS, PlatformUnavailable, make_adapter
from .platforms.kinds import check as check_platform
from .store import Store

logger = logging.getLogger("pi_chat_gateway")


def _toml_string(value: str) -> str:
    return json.dumps(value, ensure_ascii=False)  # a JSON string is a valid TOML basic string


def _ask(prompt: str, default: str = "") -> str:
    suffix = f" [{default}]" if default else ""
    answer = input(f"{prompt}{suffix}: ").strip()
    return answer or default


def _platform_lines(kind: str, domain: str) -> str:
    """The lines of ``[[platforms]]`` after ``type``, with their comments."""
    if kind == "feishu":
        return "\n".join(
            [
                f"domain = {_toml_string(domain)}  # feishu (open.feishu.cn) | lark (larksuite)",
                '# tenant = ""          # empty: the tenant of the owner, learned at pairing',
                "cardkit = true         # streaming turn cards (cardkit:card:write); false: plain",
                "",
            ]
        )
    if kind == "slack":
        return '# tenant = "T..."       # the workspace; empty: the owner\'s, learned at pairing\n'
    return '# tenant = ""           # the bot id; empty: learned at pairing\n'


def _template(
    project_name: str, project_path: Path, platform_id: str, domain: str, kind: str = "feishu"
) -> str:
    return f"""# zycode-chat, the chat gateway. Only the gateway reads this file, never the agent.
# Design: docs/specs/2026-11-28-chat-gateway-design.md in the zycode repository.

[gateway]
start_mode = "ask"               # ask | auto | always-approve (the last two need their allow_ key)
allow_auto = false
allow_always_approve = false     # true: /mode always-approve in a direct chat; no call asks then
approval_timeout_minutes = 30    # an approval nobody answers is rejected
approvals_in_dm = true           # approvals of group sessions go to the owner's direct chat
idle_agent_minutes = 20
max_active_turns = 3
show_thinking = false
env = "login-shell"              # login-shell | inherit: the environment of the agents
language = "zh"                  # zh | en: the gateway's own words
credential_store = "auto"        # auto | keyring | file: auto is the system's credential
                                 # manager, and chat/credentials.toml where there is none
# projects_root = "/absolute/folder"   # a folder that exists; /project new <name> in a direct
                                       # chat makes <name> inside it (a name, never a path)
# agent_command = ["zycode-agent"]

[[projects]]
name = {_toml_string(project_name)}
path = {_toml_string(str(project_path))}

[[platforms]]
id = {_toml_string(platform_id)}
type = {_toml_string(kind)}
{_platform_lines(kind, domain)}
# [[channels]]                  # a group chat bound to a project
# platform = {_toml_string(platform_id)}
# chat_id = "..."              # Feishu oc_..., Slack C..., WeCom the group chatid
# project = {_toml_string(project_name)}
# users = []                    # besides the owner, who may talk to the agent there
# approvers = []                # besides the owner, who may approve its calls
"""


def cmd_setup(args: argparse.Namespace) -> int:
    home = pi_home()
    path = config_path(home)
    if path.exists():
        print(f"{path} exists; it is not changed.")
        try:
            config = load_config(home)
        except ConfigError as exc:
            print(f"error: {exc}", file=sys.stderr)
            return 1
        platform_ids = [p.id for p in config.platforms]
        platform_id = args.platform or (platform_ids[0] if len(platform_ids) == 1 else "")
        if platform_id not in platform_ids:
            print(
                f"error: pick a platform with --platform ({', '.join(platform_ids)})",
                file=sys.stderr,
            )
            return 1
    else:
        project_name = _ask("Project name", Path.cwd().name)
        project_path = Path(_ask("Project folder (absolute)", str(Path.cwd()))).expanduser()
        if not project_path.is_absolute() or not project_path.is_dir():
            print(f"error: {project_path} is not an absolute path to a folder", file=sys.stderr)
            return 1
        kind = _ask("Platform: feishu, slack or wecom", "feishu")
        if kind not in KINDS:
            print("error: the platform is feishu, slack or wecom", file=sys.stderr)
            return 1
        platform_id = args.platform or kind
        domain = ""
        if kind == "feishu":
            domain = _ask("Domain: feishu (China) or lark (international)", "feishu")
            if domain not in ("feishu", "lark"):
                print("error: the domain is feishu or lark", file=sys.stderr)
                return 1
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            _template(project_name, project_path.resolve(), platform_id, domain, kind), "utf-8"
        )
        print(f"wrote {path}")
        try:
            config = load_config(home)
        except ConfigError as exc:
            print(f"error: {exc}", file=sys.stderr)
            return 1
    platform = config.platform(platform_id)
    assert platform is not None
    kind_info = KINDS[platform.type]
    values: dict[str, str] = {}
    for field in kind_info.credentials:
        if field.secret:
            value = getpass.getpass(f"{field.prompt} (not shown): ").strip()
        else:
            value = _ask(field.prompt)
        if not value:
            print(f"error: {field.prompt} is needed", file=sys.stderr)
            return 1
        values[field.key] = value
    if not _store_credentials(home, config, platform_id, values):
        return 1
    try:
        config = load_config(home)
        credentials = load_credentials(config)
    except ConfigError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    try:
        adapter = make_adapter(config.platform(platform_id), credentials[platform_id])
    except PlatformUnavailable as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    bot = asyncio.run(check_platform(adapter))
    if bot:
        print(f"the credentials work: the bot is {bot}")
    elif platform.type == "wecom":
        # Connecting would take the bot's one long connection from a gateway that runs.
        print("the credentials are checked when `zycode-chat run` connects")
    else:
        print("warning: could not read the bot's identity; check the credentials")
    print()
    print(kind_info.steps)
    return 0


FILE_WARNING = (
    "note: the agent's own `read` tool can open this file with no question (README, rule 4)."
)


def _store_credentials(
    home: Path, config: GatewayConfig, platform_id: str, values: dict[str, str]
) -> bool:
    """Into the credential manager where there is one (and out of the file), else the file."""
    manager = credential_store.backend_name() if config.credential_store != "file" else ""
    if manager:
        try:
            credential_store.save(home, platform_id, values)
        except credential_store.CredentialStoreError as exc:
            print(f"error: {exc}", file=sys.stderr)
            return False
        _write_credentials(home, platform_id, None)
        print(
            f"stored the credentials in {manager} (service {credential_store.SERVICE}, "
            f"account {credential_store.account(home, platform_id)})"
        )
        return True
    if config.credential_store == "keyring":
        print(
            'error: credential_store = "keyring", but this machine has no credential manager',
            file=sys.stderr,
        )
        return False
    _write_credentials(home, platform_id, values)
    if config.credential_store == "auto":
        print("this machine has no credential manager that keyring can use")
    print(f"wrote {credentials_path(home)} (only you can read it)")
    print(FILE_WARNING)
    return True


def _write_credentials(home: Path, platform_id: str, values: dict[str, str] | None) -> None:
    """Set the table of *platform_id* in the file; ``None`` removes it (and an empty file)."""
    path = credentials_path(home)
    existing: dict = {}
    if path.is_file():
        existing = tomllib.loads(path.read_text(encoding="utf-8"))
    if values is None:
        if platform_id not in existing:
            return
        del existing[platform_id]
        if not any(isinstance(v, dict) for v in existing.values()):
            path.unlink()
            print(f"removed {path}")
            return
    else:
        existing[platform_id] = values
    lines = ["# zycode-chat credentials. Keep this file to yourself (mode 600).", ""]
    for table, entries in existing.items():
        if not isinstance(entries, dict):
            continue
        lines.append(f"[{table}]")
        for key, value in entries.items():
            if isinstance(value, str):
                lines.append(f"{key} = {_toml_string(value)}")
        lines.append("")
    write_private_file(path, "\n".join(lines))


def _one_platform(config: GatewayConfig, wanted: str | None) -> str | None:
    ids = [p.id for p in config.platforms]
    if wanted:
        return wanted if wanted in ids else None
    return ids[0] if len(ids) == 1 else None


def cmd_pair(args: argparse.Namespace) -> int:
    from .identity import Pairing

    config = load_config()
    platform_id = _one_platform(config, args.platform)
    if platform_id is None:
        print("error: pick a platform with --platform", file=sys.stderr)
        return 1
    store = Store(config.home)
    owner = store.owner(platform_id)
    if owner is not None:
        print(
            f"{platform_id} already has an owner ({owner.user_id}). Run `zycode-chat unpair` first."
        )
        return 1
    code = Pairing(store).create_code(platform_id)
    platform = config.platform(platform_id)
    if platform is not None and platform.type == "slack":
        # Slack reads a message that starts with "/" as one of its own commands: the command of
        # the app has a prefix. A space before the slash also makes it a plain message.
        print(
            "Send this to the app in a direct message within 10 minutes:\n\n"
            f"    /zycode-pair {code}\n\n"
            f'(or, with a space before the slash: " /pair {code}")\n'
        )
        return 0
    print(f"Send this to the bot in a direct chat within 10 minutes:\n\n    /pair {code}\n")
    return 0


def cmd_unpair(args: argparse.Namespace) -> int:
    config = load_config()
    platform_id = _one_platform(config, args.platform)
    if platform_id is None:
        print("error: pick a platform with --platform", file=sys.stderr)
        return 1
    removed = Store(config.home).clear_owner(platform_id)
    print(f"{platform_id}: owner removed" if removed else f"{platform_id}: no owner")
    return 0


def cmd_status(args: argparse.Namespace) -> int:
    config = load_config()
    store = Store(config.home)
    print(f"home: {config.home}")
    print(
        f"start mode: {config.start_mode} (auto allowed: {config.allow_auto}, "
        f"always-approve allowed: {config.allow_always_approve})"
    )
    for project in config.projects:
        print(f"project {project.name}: {project.path}")
    if config.projects_root is not None:
        print(f"projects root: {config.projects_root} (the chat makes projects here)")
        for name, path in store.chat_projects():
            print(f"project {name}: {path} (made in the chat)")
    for platform in config.platforms:
        owner = store.owner(platform.id)
        who = f"owner {owner.user_id} (tenant {owner.tenant or '?'})" if owner else "not paired"
        where = f", {platform.domain}" if platform.domain else ""
        print(f"platform {platform.id} ({platform.type}{where}): {who}")
    _print_credential_places(config)
    return 0


def _file_tables(home: Path) -> list[str]:
    """The platform tables that ``credentials.toml`` holds (none when it is not there)."""
    path = credentials_path(home)
    if not path.is_file():
        return []
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return []
    return [name for name, table in data.items() if isinstance(table, dict)]


def _leftovers(config: GatewayConfig, found: dict[str, tuple[dict[str, str], str]]) -> list[str]:
    """Tables of the file that nothing reads: their platform is in the credential manager, or
    no longer in ``chat.toml``. Secrets in a file the agent can read, for nothing (N4)."""
    used = {platform_id for platform_id, (_, where) in found.items() if where == "file"}
    return [name for name in _file_tables(config.home) if name not in used]


def _print_credential_places(config: GatewayConfig) -> None:
    try:
        found = find_credentials(config)
    except ConfigError as exc:
        print(f"credentials: {exc}")
        return
    manager = credential_store.backend_name() if config.credential_store != "file" else ""
    path = credentials_path(config.home)
    for platform_id, (_, where) in found.items():
        place = manager if where == "keyring" else str(path)
        print(f"credentials of {platform_id}: {place}")
        if where == "file":
            print(f"  {FILE_WARNING[len('note: ') :]}")
            if manager:
                print(
                    "  move them into the credential manager: zycode-chat credentials --to-keyring"
                )
    leftovers = _leftovers(config, found)
    if leftovers:
        print(
            f"{path} still holds [{'], ['.join(leftovers)}], which nothing reads; the agent's "
            "read can open it. Run `zycode-chat credentials --to-keyring`, or delete the tables."
        )


def cmd_credentials(args: argparse.Namespace) -> int:
    """Where the credentials are; ``--to-keyring`` moves those of the file."""
    config = load_config()
    if not args.to_keyring:
        _print_credential_places(config)
        return 0
    if config.credential_store == "file":
        print(
            'error: credential_store = "file" in chat.toml: the gateway would not read them in '
            'the credential manager. Set it to "auto" or "keyring" first.',
            file=sys.stderr,
        )
        return 1
    manager = credential_store.backend_name()
    if not manager:
        print("error: this machine has no credential manager that keyring can use", file=sys.stderr)
        return 1
    found = find_credentials(config)
    changed = 0
    for platform_id, (values, where) in found.items():
        if where == "file":
            credential_store.save(config.home, platform_id, values)
            if credential_store.load(config.home, platform_id) != values:
                print(
                    f"error: {platform_id}: the credential manager did not keep them",
                    file=sys.stderr,
                )
                return 1
            print(f"{platform_id}: moved to {manager}")
        elif platform_id in _file_tables(config.home):
            print(f"{platform_id}: the credential manager has them; the copy in the file goes")
        else:
            continue
        _write_credentials(config.home, platform_id, None)
        changed += 1
    orphans = [name for name in _file_tables(config.home) if name not in found]
    if orphans:
        print(
            f"{credentials_path(config.home)} still holds [{'], ['.join(orphans)}], of no "
            "platform in chat.toml: delete them if they are not needed."
        )
    elif not changed:
        print("nothing to move")
    return 0


def cmd_run(args: argparse.Namespace) -> int:
    from .gateway import Gateway

    config = load_config()
    found = find_credentials(config)
    credentials = {platform_id: values for platform_id, (values, _) in found.items()}
    setup_logging(config.home, args.verbose, all_secret_values(credentials))
    in_file = [platform_id for platform_id, (_, where) in found.items() if where == "file"]
    leftovers = _leftovers(config, found)
    if leftovers:
        logger.warning(
            "%s still holds [%s], which nothing reads, and the agent's read tool can open it. "
            "Run zycode-chat credentials --to-keyring, or delete the tables.",
            credentials_path(config.home),
            "], [".join(leftovers),
        )
    if in_file:
        hint = (
            " Move them: zycode-chat credentials --to-keyring."
            if credential_store.backend_name()
            else " This machine has no credential manager; run the agents in a sandbox."
        )
        logger.warning(
            "the credentials of %s are in %s, which the agent's read tool can open with no "
            "question.%s",
            ", ".join(in_file),
            credentials_path(config.home),
            hint,
        )
    adapters = []
    for platform in config.platforms:
        try:
            adapters.append(make_adapter(platform, credentials[platform.id]))
        except PlatformUnavailable as exc:
            print(f"error: {exc}", file=sys.stderr)
            return 1
    gateway = Gateway(config, credentials, adapters)

    async def main() -> None:
        loop = asyncio.get_running_loop()
        for sig in (signal.SIGINT, signal.SIGTERM):
            with contextlib.suppress(NotImplementedError, RuntimeError):  # Windows
                loop.add_signal_handler(sig, gateway.stop)
        await gateway.run_forever()

    logger.info("zycode-chat %s: starting", __version__)
    asyncio.run(main())
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="zycode-chat", description=__doc__.split("\n\n")[0])
    parser.add_argument("--version", action="version", version=f"zycode-chat {__version__}")
    commands = parser.add_subparsers(dest="command", required=True)
    for name, handler, help_text in (
        ("setup", cmd_setup, "write chat.toml and the credentials, and test them"),
        ("pair", cmd_pair, "print a one-time pairing code"),
        ("unpair", cmd_unpair, "forget the owner of a platform"),
        ("run", cmd_run, "run the gateway in the foreground"),
        ("status", cmd_status, "show the configuration and the owners"),
        ("credentials", cmd_credentials, "where the credentials are; move them to the keyring"),
    ):
        sub = commands.add_parser(name, help=help_text)
        sub.set_defaults(handler=handler)
        if name in ("setup", "pair", "unpair"):
            sub.add_argument("--platform", help="the id of a [[platforms]] entry")
        if name == "run":
            sub.add_argument("-v", "--verbose", action="store_true")
        if name == "credentials":
            sub.add_argument(
                "--to-keyring",
                action="store_true",
                help="move the credentials of chat/credentials.toml into the credential manager",
            )
    return parser


def main(argv: list[str] | None = None) -> None:
    args = build_parser().parse_args(argv)
    try:
        code = args.handler(args)
    except (ConfigError, credential_store.CredentialStoreError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        code = 1
    except KeyboardInterrupt:
        code = 130
    raise SystemExit(code)


if __name__ == "__main__":
    main()
