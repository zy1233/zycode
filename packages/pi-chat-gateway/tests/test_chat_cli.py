"""The ``zycode-chat`` command line, without a network."""

from __future__ import annotations

import stat
import sys
import tomllib
from pathlib import Path

import pytest

from pi_chat_gateway import cli
from pi_chat_gateway.config import ConfigError, find_credentials, load_config, load_credentials
from pi_chat_gateway.store import Owner, Store


def _setup_files(home: Path, project: Path) -> None:
    (home / "chat.toml").write_text(cli._template("demo", project, "feishu", "feishu"), "utf-8")
    cli._write_credentials(home, "feishu", {"app_id": "cli_x", "app_secret": "secret-1"})


def test_the_template_is_a_valid_configuration(home: Path, project: Path):
    _setup_files(home, project)
    config = load_config(home)
    assert config.start_mode == "ask" and config.project("demo").path == project.resolve()
    assert load_credentials(config)["feishu"]["app_secret"] == "secret-1"


@pytest.mark.parametrize("kind", ["slack", "wecom"])
def test_the_template_of_each_platform_is_a_valid_configuration(
    home: Path, project: Path, kind: str
):
    (home / "chat.toml").write_text(cli._template("demo", project, kind, "", kind), "utf-8")
    (platform,) = load_config(home).platforms
    assert (platform.id, platform.type, platform.domain) == (kind, kind, "")


def test_a_feishu_key_on_another_platform_is_refused(home: Path, project: Path):
    text = cli._template("demo", project, "slack", "", "slack") + 'domain = "lark"\n'
    text = text.replace('type = "slack"\n', 'type = "slack"\ndomain = "lark"\n').rsplit(
        'domain = "lark"\n', 1
    )[0]
    (home / "chat.toml").write_text(text, "utf-8")
    with pytest.raises(ConfigError, match="domain is for a feishu platform"):
        load_config(home)


@pytest.mark.skipif(sys.platform == "win32", reason="mode bits")
def test_credentials_are_merged_and_private(home: Path, project: Path):
    _setup_files(home, project)
    cli._write_credentials(
        home, "other", {"app_id": 'quote " and \\ backslash', "app_secret": "s2"}
    )
    path = home / "chat" / "credentials.toml"
    data = tomllib.loads(path.read_text("utf-8"))
    assert data["feishu"]["app_secret"] == "secret-1"
    assert data["other"]["app_id"] == 'quote " and \\ backslash'
    assert stat.S_IMODE(path.stat().st_mode) == 0o600


def test_pair_unpair_and_status(home: Path, project: Path, capsys: pytest.CaptureFixture[str]):
    _setup_files(home, project)
    with pytest.raises(SystemExit) as done:
        cli.main(["pair"])
    assert done.value.code == 0
    printed = capsys.readouterr().out
    assert "/pair " in printed
    Store(home).set_owner(Owner("feishu", "ou_owner", "tk", "oc_dm", 0.0))
    with pytest.raises(SystemExit) as done:
        cli.main(["pair"])
    assert done.value.code == 1, "a platform with an owner gets no new code"
    with pytest.raises(SystemExit):
        cli.main(["status"])
    assert "owner ou_owner" in capsys.readouterr().out
    with pytest.raises(SystemExit) as done:
        cli.main(["unpair"])
    assert done.value.code == 0 and Store(home).owner("feishu") is None


def test_a_missing_configuration_is_a_clear_error(home: Path, capsys: pytest.CaptureFixture[str]):
    with pytest.raises(SystemExit) as done:
        cli.main(["status"])
    assert done.value.code == 1
    assert "chat.toml is missing" in capsys.readouterr().err


# -- the credential manager (review of PR 158, finding 3) ----------------------------------------


def _config_only(home: Path, project: Path, store: str = "auto") -> None:
    text = cli._template("demo", project, "feishu", "feishu")
    text = text.replace('credential_store = "auto"', f'credential_store = "{store}"')
    (home / "chat.toml").write_text(text, "utf-8")


def test_setup_stores_the_credentials_in_the_credential_manager(
    home: Path, project: Path, keyring, capsys: pytest.CaptureFixture[str]
):
    _config_only(home, project)
    config = load_config(home)
    values = {"app_id": "cli_x", "app_secret": "secret-1"}
    assert cli._store_credentials(home, config, "feishu", values)
    assert not (home / "chat" / "credentials.toml").exists(), "no file the agent could read"
    assert find_credentials(config) == {"feishu": (values, "keyring")}
    (account,) = [a for (service, a) in keyring.entries if service == "zycode-chat"]
    assert account == f"feishu@{home}"
    assert "memory keyring" in capsys.readouterr().out


def test_without_a_credential_manager_the_file_is_used_and_said_to_be_readable(
    home: Path, project: Path, capsys: pytest.CaptureFixture[str]
):
    _config_only(home, project)
    config = load_config(home)
    assert cli._store_credentials(home, config, "feishu", {"app_id": "a", "app_secret": "s"})
    assert (home / "chat" / "credentials.toml").is_file()
    assert find_credentials(config)["feishu"][1] == "file"
    assert "can open this file" in capsys.readouterr().out


def test_keyring_only_refuses_a_machine_without_one(home: Path, project: Path):
    _config_only(home, project, "keyring")
    config = load_config(home)
    assert not cli._store_credentials(home, config, "feishu", {"app_id": "a", "app_secret": "s"})
    with pytest.raises(ConfigError, match="no credential manager"):
        find_credentials(config)


def test_file_only_never_touches_the_credential_manager(home: Path, project: Path, keyring):
    _config_only(home, project, "file")
    config = load_config(home)
    assert cli._store_credentials(home, config, "feishu", {"app_id": "a", "app_secret": "s"})
    assert keyring.entries == {} and find_credentials(config)["feishu"][1] == "file"


def test_the_file_moves_into_the_credential_manager(
    home: Path, project: Path, keyring, capsys: pytest.CaptureFixture[str]
):
    _setup_files(home, project)  # the file, as a gateway of before wrote it
    with pytest.raises(SystemExit):
        cli.main(["status"])
    assert "--to-keyring" in capsys.readouterr().out
    with pytest.raises(SystemExit) as done:
        cli.main(["credentials", "--to-keyring"])
    assert done.value.code == 0
    assert not (home / "chat" / "credentials.toml").exists()
    found = find_credentials(load_config(home))
    assert found["feishu"] == ({"app_id": "cli_x", "app_secret": "secret-1"}, "keyring")


def test_keyrings_fail_and_null_backends_count_as_none():
    """What a server with no desktop session gets from ``keyring`` (this CI's Linux, say)."""
    from keyring.backends import fail, null

    from pi_chat_gateway import credential_store

    assert credential_store._unusable(fail.Keyring())
    assert credential_store._unusable(null.Keyring())
