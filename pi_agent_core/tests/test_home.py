"""Where zycode / pi-python keeps its user-level files (audit P7-13 + RM-7)."""

from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
from pathlib import Path

import pytest

from pi_agent_core.home import (
    HOME_ENV,
    LEGACY_DIR_NAME,
    MIGRATION_MARKER,
    ZYCODE_DIR_NAME,
    ZYCODE_HOME_ENV,
    dual_home_notice_text,
    migrate_home,
    pi_home,
    resolve_home,
)


@pytest.fixture()
def user_home(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    home = tmp_path / "user"
    home.mkdir()
    for env_name in (ZYCODE_HOME_ENV, HOME_ENV, "GROK_HOME"):
        monkeypatch.delenv(env_name, raising=False)
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("USERPROFILE", str(home))
    monkeypatch.setattr(Path, "home", classmethod(lambda cls: home))
    return home


def test_fresh_install_defaults_to_dot_zycode(user_home: Path):
    res = resolve_home()
    assert res.read_path == user_home / ZYCODE_DIR_NAME
    assert res.write_path == user_home / ZYCODE_DIR_NAME
    assert res.source == "default_zycode"
    assert res.dual_home_notice is False
    assert pi_home() == user_home / ZYCODE_DIR_NAME


def test_sticky_fallback_to_dot_pi_python_when_only_legacy_exists(user_home: Path):
    legacy = user_home / LEGACY_DIR_NAME
    legacy.mkdir()
    res = resolve_home()
    assert res.read_path == legacy
    assert res.write_path == legacy
    assert res.source == "legacy_pi_python"
    assert res.dual_home_notice is False
    assert pi_home() == legacy
    # Resolving must not create ~/.zycode behind the user's back.
    assert not (user_home / ZYCODE_DIR_NAME).exists()


def test_both_dirs_use_dot_zycode_and_flag_dual_home_notice(user_home: Path):
    (user_home / ZYCODE_DIR_NAME).mkdir()
    (user_home / LEGACY_DIR_NAME).mkdir()
    res = resolve_home()
    assert res.read_path == user_home / ZYCODE_DIR_NAME
    assert res.write_path == user_home / ZYCODE_DIR_NAME
    assert res.dual_home_notice is True
    notice = dual_home_notice_text(res)
    assert notice is not None
    assert "migrate-home" in notice


def test_zycode_home_beats_pi_home_and_ignores_grok_home(
    user_home: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    monkeypatch.setenv("GROK_HOME", str(tmp_path / "grok"))
    assert pi_home() == user_home / ZYCODE_DIR_NAME

    monkeypatch.setenv(HOME_ENV, str(tmp_path / "from-pi"))
    assert pi_home() == tmp_path / "from-pi"

    monkeypatch.setenv(ZYCODE_HOME_ENV, str(tmp_path / "from-zycode"))
    assert pi_home() == tmp_path / "from-zycode"


def test_an_explicit_override_beats_the_environment(
    user_home: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    monkeypatch.setenv(ZYCODE_HOME_ENV, str(tmp_path / "from-zycode"))
    monkeypatch.setenv(HOME_ENV, str(tmp_path / "from-pi"))

    assert pi_home(tmp_path / "explicit") == tmp_path / "explicit"
    assert pi_home(str(tmp_path / "as-text")) == tmp_path / "as-text"


def test_a_tilde_is_expanded_for_posix_and_windows_separators(
    user_home: Path, monkeypatch: pytest.MonkeyPatch
):
    monkeypatch.setenv(HOME_ENV, "~/state")
    assert pi_home() == user_home / "state"
    assert pi_home("~/other") == user_home / "other"

    monkeypatch.setenv(ZYCODE_HOME_ENV, r"~\win-state")
    assert pi_home() == user_home / "win-state"


def test_empty_or_whitespace_environment_values_are_ignored(
    user_home: Path, monkeypatch: pytest.MonkeyPatch
):
    monkeypatch.setenv(ZYCODE_HOME_ENV, "   ")
    monkeypatch.setenv(HOME_ENV, "")

    assert pi_home() == user_home / ZYCODE_DIR_NAME


def test_migrate_home_copies_atomically_preserves_legacy_and_suppresses_notice(user_home: Path):
    legacy = user_home / LEGACY_DIR_NAME
    (legacy / "sessions").mkdir(parents=True)
    (legacy / "agent.toml").write_text("[model]\nprovider = 'openai'\n", encoding="utf-8")
    env_file = legacy / "local.env"
    env_file.write_text("OPENAI_API_KEY=secret\n", encoding="utf-8")
    if os.name == "posix":
        os.chmod(env_file, 0o600)
    (legacy / "sessions" / "s1.jsonl").write_text(
        '{"type":"session","version":3}\n', encoding="utf-8"
    )

    # Pre-existing file in ~/.zycode must not be overwritten unless force=True.
    zycode_dir = user_home / ZYCODE_DIR_NAME
    zycode_dir.mkdir()
    (zycode_dir / "agent.toml").write_text("# newer config\n", encoding="utf-8")
    assert resolve_home().dual_home_notice is True

    # Dry run does not write anything.
    dry = migrate_home(user_home=user_home, dry_run=True)
    assert dry.dry_run is True
    assert "local.env" in dry.copied
    assert "sessions/s1.jsonl" in dry.copied
    assert dry.skipped_existing == ("agent.toml",)
    assert not (zycode_dir / "local.env").exists()
    assert not (zycode_dir / MIGRATION_MARKER).exists()

    # Real run merges missing files, preserves existing, leaves legacy untouched, writes marker.
    res = migrate_home(user_home=user_home)
    assert res.dry_run is False
    assert set(res.copied) == {"local.env", "sessions/s1.jsonl"}
    assert res.skipped_existing == ("agent.toml",)
    assert res.overwritten == ()
    assert (zycode_dir / "agent.toml").read_text(encoding="utf-8") == "# newer config\n"
    assert (zycode_dir / "local.env").read_text(encoding="utf-8") == "OPENAI_API_KEY=secret\n"
    if os.name == "posix":
        assert stat.S_IMODE((zycode_dir / "local.env").stat().st_mode) == 0o600
    assert (legacy / "local.env").exists()  # backup untouched

    marker = json.loads((zycode_dir / MIGRATION_MARKER).read_text(encoding="utf-8"))
    assert marker["version"] == 1
    assert marker["copied"] == 2
    assert marker["skipped_existing"] == 1

    # Notice is now suppressed because migration marker exists.
    assert resolve_home().dual_home_notice is False

    # Force mode overwrites existing target file.
    forced = migrate_home(user_home=user_home, force=True)
    assert "agent.toml" in forced.overwritten
    assert "provider = 'openai'" in (zycode_dir / "agent.toml").read_text(encoding="utf-8")


def test_migrate_home_skips_daemon_dir_and_special_files(tmp_path: Path) -> None:
    import socket

    user_home = tmp_path / "u"
    legacy = user_home / LEGACY_DIR_NAME
    (legacy / "daemon").mkdir(parents=True)
    (legacy / "agent.toml").write_text("permission = 'ask'\n", encoding="utf-8")
    (legacy / "daemon" / "daemon.json").write_text('{"pid": 1}\n', encoding="utf-8")
    (legacy / "daemon" / "daemon.token").write_text("secret\n", encoding="utf-8")
    (legacy / "daemon" / "daemon.lock").write_text("", encoding="utf-8")

    sock = None
    try:
        if hasattr(socket, "AF_UNIX") and os.name == "posix":
            sock_path = legacy / "daemon" / "daemon.sock"
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.bind(str(sock_path))
            os.mkfifo(legacy / "ephemeral.fifo")

        res = migrate_home(user_home=user_home)
        target = user_home / ZYCODE_DIR_NAME
        assert res.copied == ("agent.toml",)
        assert (target / "agent.toml").read_text(encoding="utf-8") == "permission = 'ask'\n"
        assert (target / MIGRATION_MARKER).is_file()
        assert not (target / "daemon").exists()
        assert not (target / "ephemeral.fifo").exists()
    finally:
        if sock is not None:
            sock.close()


def test_migrate_home_fresh_failure_leaves_no_partial_target(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import pi_agent_core.home as home_mod

    user_home = tmp_path / "u"
    legacy = user_home / LEGACY_DIR_NAME
    legacy.mkdir(parents=True)
    (legacy / "a.txt").write_text("first\n", encoding="utf-8")
    (legacy / "b.txt").write_text("second\n", encoding="utf-8")

    real_copy = home_mod._atomic_copy_file
    calls = 0

    def flaky_copy(src: Path, dest: Path) -> None:
        nonlocal calls
        calls += 1
        if calls == 2:
            raise OSError("simulated disk full")
        real_copy(src, dest)

    monkeypatch.setattr(home_mod, "_atomic_copy_file", flaky_copy)

    with pytest.raises(OSError, match="simulated disk full"):
        migrate_home(user_home=user_home)

    target = user_home / ZYCODE_DIR_NAME
    assert not target.exists(), "fresh migration failure must not leave partial ~/.zycode"
    leftovers = [p.name for p in user_home.iterdir() if ".migrating-" in p.name]
    assert leftovers == [], f"staging directory leaked: {leftovers}"


def test_a_test_starts_without_pi_home():
    """The probe of the test below; on its own it only says the variables are not exported."""
    assert HOME_ENV not in os.environ
    assert ZYCODE_HOME_ENV not in os.environ
    assert "GROK_HOME" not in os.environ


def test_a_pi_home_exported_by_the_shell_does_not_reach_the_tests():
    """``conftest.py`` clears them. Tests that point ``Path.home()`` at a temporary directory
    (extension trust, notices) failed on a machine that exports it, such as a WSL shell that
    shares the Windows home."""
    proc = subprocess.run(
        [
            sys.executable,
            "-m",
            "pytest",
            f"{Path(__file__).resolve()}::test_a_test_starts_without_pi_home",
            "-q",
            "-p",
            "no:cacheprovider",
        ],
        env={
            **os.environ,
            ZYCODE_HOME_ENV: "/somewhere/zycode",
            HOME_ENV: "/somewhere/the/shell/exported",
            "GROK_HOME": "/somewhere/grok",
        },
        cwd=Path(__file__).resolve().parents[2],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=120,
    )

    assert proc.returncode == 0, proc.stdout + proc.stderr


def test_resolve_home_and_migrate_home_skip_path_home_when_explicit(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Containers without HOME / passwd must still work with explicit PI_HOME / ZYCODE_HOME."""

    def _boom() -> Path:
        raise RuntimeError("Could not determine home directory")

    monkeypatch.setattr(Path, "home", staticmethod(_boom))

    res_env = resolve_home(env={"PI_HOME": "/data/pi"})
    assert res_env.read_path == Path("/data/pi")
    assert res_env.source == "PI_HOME"

    res_ov = resolve_home(override="/data/custom")
    assert res_ov.read_path == Path("/data/custom")
    assert res_ov.source == "override"

    src = tmp_path / "src"
    dst = tmp_path / "dst"
    src.mkdir()
    (src / "agent.toml").write_text("permission = 'ask'\n", encoding="utf-8")
    mig = migrate_home(source=src, target=dst)
    assert mig.copied == ("agent.toml",)
    assert (dst / "agent.toml").read_text(encoding="utf-8") == "permission = 'ask'\n"


def test_migrate_home_preserves_directory_symlinks(tmp_path: Path) -> None:
    if os.name != "posix":
        pytest.skip("directory symlink test requires POSIX")

    user_home = tmp_path / "u"
    legacy = user_home / LEGACY_DIR_NAME
    legacy.mkdir(parents=True)
    ext_real = tmp_path / "dotfiles" / "pi-ext"
    ext_real.mkdir(parents=True)
    (ext_real / "plugin.py").write_text("# plugin\n", encoding="utf-8")
    os.symlink(ext_real, legacy / "extensions")

    res = migrate_home(user_home=user_home)
    target = user_home / ZYCODE_DIR_NAME
    assert "extensions" in res.copied
    assert (target / "extensions").is_symlink()
    assert Path(os.readlink(target / "extensions")) == ext_real
    assert (target / "extensions" / "plugin.py").read_text(encoding="utf-8") == "# plugin\n"

    # Re-running without force skips the existing directory symlink cleanly.
    res2 = migrate_home(user_home=user_home)
    assert "extensions" in res2.skipped_existing

    # Even with force=True, a source symlink must NEVER delete an existing real directory tree.
    user_home2 = tmp_path / "u2"
    legacy2 = user_home2 / LEGACY_DIR_NAME
    legacy2.mkdir(parents=True)
    os.symlink(ext_real, legacy2 / "extensions")
    target2 = user_home2 / ZYCODE_DIR_NAME
    (target2 / "extensions").mkdir(parents=True)
    (target2 / "extensions" / "only_in_zycode.py").write_text("# keep me\n", encoding="utf-8")

    res3 = migrate_home(user_home=user_home2, force=True)
    assert "extensions" in res3.skipped_existing
    assert "extensions" not in res3.overwritten
    assert (target2 / "extensions").is_dir()
    assert not (target2 / "extensions").is_symlink()
    assert (target2 / "extensions" / "only_in_zycode.py").read_text(encoding="utf-8") == (
        "# keep me\n"
    )


def test_migrate_home_respects_session_lock_and_trims_partial_jsonl(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import pi_agent_core.home as home_mod

    monkeypatch.setattr(home_mod, "_SESSION_LOCK_WAIT_SECONDS", 0.05)

    user_home = tmp_path / "u"
    legacy = user_home / LEGACY_DIR_NAME
    sessions = legacy / "sessions"
    locks = sessions / ".locks"
    locks.mkdir(parents=True)
    session_file = sessions / "s1.jsonl"
    session_file.write_text(
        '{"type":"session","id":"s1"}\n{"type":"message","partial":',
        encoding="utf-8",
    )
    lock_file = locks / "s1.jsonl.lock"
    lock_file.write_text('{"pid":99999}\n', encoding="utf-8")

    # Simulate another process holding the OS lock on s1.jsonl.lock during migration.
    fd = os.open(lock_file, os.O_RDWR)
    try:
        assert home_mod._try_os_lock(fd) is True
        res = migrate_home(user_home=user_home)
    finally:
        home_mod._os_unlock(fd)
        os.close(fd)

    target = user_home / ZYCODE_DIR_NAME
    assert "sessions/s1.jsonl" in res.copied
    assert not (target / "sessions" / ".locks").exists()
    # The half-written trailing JSON line must never corrupt the migrated session file.
    assert (target / "sessions" / "s1.jsonl").read_text(encoding="utf-8") == (
        '{"type":"session","id":"s1"}\n'
    )
