"""The ``zycode-chat`` command line, without a network."""

from __future__ import annotations

import re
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


@pytest.mark.parametrize(
    ("kind", "prefixed"), [("slack", True), ("feishu", False), ("wecom", False)]
)
def test_pair_names_the_command_that_the_platform_lets_through(
    home: Path, project: Path, capsys: pytest.CaptureFixture[str], kind: str, prefixed: bool
):
    domain = "feishu" if kind == "feishu" else ""
    (home / "chat.toml").write_text(cli._template("demo", project, kind, domain, kind), "utf-8")
    with pytest.raises(SystemExit) as done:
        cli.main(["pair"])
    printed = capsys.readouterr().out
    assert done.value.code == 0
    if prefixed:
        # Slack takes a message that starts with "/" for a command of its own.
        assert re.search(r"^\s+/zycode-pair \S+-\S+$", printed, re.M)
        assert re.search(r'" /pair \S+-\S+"', printed), "or a space before the slash"
    else:
        assert re.search(r"^\s+/pair \S+-\S+$", printed, re.M) and "zycode-pair" not in printed


def test_status_names_the_projects_root_and_the_projects_made_in_the_chat(
    home: Path, project: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]
):
    root = tmp_path / "root"
    root.mkdir()
    _setup_files(home, project)
    path = home / "chat.toml"
    text = path.read_text("utf-8")
    assert "# projects_root" in text, "the template shows the setting"
    path.write_text(
        text.replace(
            '# projects_root = "/absolute/folder"', f"projects_root = {cli._toml_string(str(root))}"
        ),
        "utf-8",
    )
    assert load_config(home).projects_root == root.resolve(), "the line of the template works"
    capsys.readouterr()
    with pytest.raises(SystemExit):
        cli.main(["status"])
    assert f"projects root: {root.resolve()}" in capsys.readouterr().out
    Store(home).add_chat_project("alpha", str(root / "alpha"), 1.0)
    with pytest.raises(SystemExit):
        cli.main(["status"])
    printed = capsys.readouterr().out
    assert f"project alpha: {root / 'alpha'} (made in the chat)" in printed


def test_status_says_nothing_of_a_root_that_is_not_set(
    home: Path, project: Path, capsys: pytest.CaptureFixture[str]
):
    _setup_files(home, project)
    with pytest.raises(SystemExit):
        cli.main(["status"])
    assert "projects root" not in capsys.readouterr().out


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


def test_a_plaintext_keyring_counts_as_no_credential_manager(monkeypatch):
    """``keyrings.alt`` writes a file the agent's read opens (second review, N3)."""
    from pi_chat_gateway import credential_store

    class PlaintextKeyring:  # what keyrings.alt.file.PlaintextKeyring looks like to us
        priority = 0.5

    class Chainer:
        priority = 10
        backends = (PlaintextKeyring(),)

    Chainer.__module__, Chainer.__name__ = "keyring.backends.chainer", "ChainerBackend"
    assert credential_store._unusable(PlaintextKeyring())
    assert credential_store._unusable(Chainer())


def test_a_copy_left_in_the_file_is_named_and_cleared(
    home: Path, project: Path, keyring, capsys: pytest.CaptureFixture[str]
):
    """The manager holds the platform; the file still has an old copy and an orphan (N4)."""
    _config_only(home, project)
    config = load_config(home)
    assert cli._store_credentials(home, config, "feishu", {"app_id": "a", "app_secret": "new"})
    cli._write_credentials(home, "feishu", {"app_id": "a", "app_secret": "old"})
    cli._write_credentials(home, "ghost", {"app_id": "g", "app_secret": "g"})
    capsys.readouterr()
    with pytest.raises(SystemExit):
        cli.main(["status"])
    assert "[feishu], [ghost], which nothing reads" in capsys.readouterr().out
    with pytest.raises(SystemExit) as done:
        cli.main(["credentials", "--to-keyring"])
    assert done.value.code == 0
    assert "[ghost]" in capsys.readouterr().out
    data = tomllib.loads((home / "chat" / "credentials.toml").read_text("utf-8"))
    assert list(data) == ["ghost"], "the stale copy is gone, the orphan is named and kept"
    assert find_credentials(load_config(home))["feishu"][0]["app_secret"] == "new"


def test_moving_to_the_keyring_is_refused_when_the_setting_is_file(
    home: Path, project: Path, keyring, capsys: pytest.CaptureFixture[str]
):
    """It would strand the credentials where the gateway does not look (N8)."""
    _config_only(home, project, "file")
    cli._write_credentials(home, "feishu", {"app_id": "a", "app_secret": "s"})
    with pytest.raises(SystemExit) as done:
        cli.main(["credentials", "--to-keyring"])
    assert done.value.code == 1 and "credential_store" in capsys.readouterr().err
    assert keyring.entries == {}


def test_a_refusing_credential_manager_is_one_line_not_a_traceback(
    home: Path, project: Path, keyring, monkeypatch, capsys: pytest.CaptureFixture[str]
):
    _setup_files(home, project)

    def refuse(*args):
        raise RuntimeError("the keychain is locked")

    monkeypatch.setattr(keyring, "set_password", refuse)
    with pytest.raises(SystemExit) as done:
        cli.main(["credentials", "--to-keyring"])
    assert done.value.code == 1
    assert "the credential manager refused" in capsys.readouterr().err
