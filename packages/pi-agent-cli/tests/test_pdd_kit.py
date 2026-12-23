"""The PDD Kit environment bridge (``[pdd_kit]``); pi-rust has the same one."""

from __future__ import annotations

import asyncio
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import pytest

from pi_agent_cli.config import CliConfig, load_config
from pi_agent_cli.extension_trust import ProjectTrust
from pi_agent_cli.factory import create_session_harness
from pi_agent_cli.pdd_kit import (
    AST_GREP_TOOL,
    PLDB_URL,
    PddKitBridge,
    PddKitConfig,
    PddKitUnavailable,
    PddStatus,
    SessionEnv,
    load,
    make_reload_hook,
    mcp_servers,
    parse_env_lines,
    prompt_block,
    reload_line,
    serves_ast_grep,
    verus_status,
    wants_reload,
)
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.extensions import ClientMcpServer
from pi_agent_core.messages import AssistantMessage, Usage
from pi_agent_core.tests.mock_stream import mock_text_stream
from pi_agent_core.types import DoneEvent, StartEvent
from pi_agent_harness import JsonlSessionRepo

PROJECT = Path("/work/project")
RUST_SOURCE = Path(__file__).resolve().parents[3] / "crates" / "zycode-acp" / "src" / "pdd_kit.rs"
RUST_CONFIG = Path(__file__).resolve().parents[3] / "crates" / "zycode-acp" / "src" / "config.rs"

# The bridge is off on Windows (``load`` refuses), and ``tool env --shell sh`` prints Unix paths,
# which are not absolute there.
unix_only = pytest.mark.skipif(sys.platform == "win32", reason="the bridge is off on Windows")

#: The output of ``pdd-kit tool env --shell sh`` on the owner's Mac (2026-12-22, PDD Kit
#: 0.0.14), with the home folder renamed. The same text is in the tests of pi-rust.
REAL = (
    "export PATH='/Users/me/.pdd-kit/tools/verus/0.2026.11.29.f823b28/.verus/verus-arm64-macos'"
    ":'/Users/me/.pdd-kit/app/packages/core/bin':\"$PATH\"\n"
    "export VERUS_Z3_PATH='/Users/me/.pdd-kit/tools/verus/0.2026.11.29.f823b28/.verus/"
    "verus-arm64-macos/z3'\n"
)


# --- configuration -----------------------------------------------------------------------


def test_the_bridge_is_off_by_default(tmp_path: Path):
    config = load_config(tmp_path)

    assert config.pdd_kit == PddKitConfig()
    assert config.pdd_kit.enabled is False
    assert config.pdd_kit.command == "~/.local/bin/pdd-kit"
    assert config.pdd_kit.timeout_seconds == 30.0


def test_the_table_is_read_with_notes(tmp_path: Path):
    (tmp_path / "agent.toml").write_text(
        '[pdd_kit]\nenabled = true\ncommand = "/opt/pdd/bin/pdd-kit"\ntimeout_seconds = 5\n',
        encoding="utf-8",
    )
    good = load_config(tmp_path)
    assert good.pdd_kit == PddKitConfig(
        enabled=True, command="/opt/pdd/bin/pdd-kit", timeout_seconds=5.0
    )
    assert good.pdd_kit.notes == ()

    (tmp_path / "agent.toml").write_text(
        '[pdd_kit]\nenabled = "yes"\ncommand = "pdd-kit"\ntimeout_seconds = 500\nshell = "zsh"\n',
        encoding="utf-8",
    )
    bad = load_config(tmp_path)
    assert bad.pdd_kit == PddKitConfig()
    assert bad.pdd_kit.notes == (
        'The key "shell" in [pdd_kit] is not known, and it is ignored.',
        "enabled in [pdd_kit] must be true or false. The PDD Kit bridge is off.",
        "command in [pdd_kit] must be an absolute path or a path that starts with ~/. "
        "The agent uses ~/.local/bin/pdd-kit.",
        "timeout_seconds in [pdd_kit] must be a number from 1 to 120. The agent uses 30 seconds.",
    )
    # The notes reach the user with the other notes of the configuration.
    for note in bad.pdd_kit.notes:
        assert note in bad.auto.notes


def test_the_mcp_server_is_on_and_pldb_off_unless_set(tmp_path: Path):
    assert (PddKitConfig().mcp, PddKitConfig().pldb) == (True, False)
    (tmp_path / "agent.toml").write_text(
        "[pdd_kit]\nenabled = true\nmcp = false\npldb = true\n", encoding="utf-8"
    )
    config = load_config(tmp_path).pdd_kit
    assert (config.mcp, config.pldb, config.notes) == (False, True, ())

    (tmp_path / "agent.toml").write_text(
        '[pdd_kit]\nenabled = true\nmcp = 1\npldb = "no"\n', encoding="utf-8"
    )
    config = load_config(tmp_path).pdd_kit
    assert (config.mcp, config.pldb) == (True, False)
    assert config.notes == (
        "mcp in [pdd_kit] must be true or false. The agent starts the PDD Kit MCP server.",
        "pldb in [pdd_kit] must be true or false. The paper search (pldb) is off.",
    )


# --- the MCP servers -----------------------------------------------------------------------


@unix_only
def test_the_agent_toml_of_the_pdd_kit_page_reads_with_no_note(tmp_path: Path):
    """``docs/PDD-KIT.md`` gives one ``agent.toml``; pi-rust's ``multi_agent.rs`` reads it too."""
    page = (Path(__file__).resolve().parents[3] / "docs" / "PDD-KIT.md").read_text(encoding="utf-8")
    toml = page.split("```toml\n")[1].split("\n```")[0]
    (tmp_path / "agent.toml").write_text(toml, encoding="utf-8")
    config = load_config(tmp_path, environ={})
    assert config.auto.notes == ()
    assert len(config.skills_dirs) == 3
    assert len(config.disabled_skills) == 14
    assert config.pdd_kit.enabled and config.pdd_kit.mcp and not config.pdd_kit.pldb
    assert config.auto.bash_timeout_seconds == 1200.0


def test_the_session_gets_pdd_kit_mcp_and_pldb_when_asked(tmp_path: Path):
    program = tmp_path / "pdd-kit"
    program.write_text("", encoding="utf-8")
    on = PddKitConfig(enabled=True, command=str(program))

    [added] = mcp_servers(on, [])
    assert (added.name, added.transport, added.command, added.args) == (
        "pdd-kit",
        "stdio",
        str(program),
        ("mcp",),
    )
    assert serves_ast_grep([added])

    with_pldb = PddKitConfig(enabled=True, command=str(program), pldb=True)
    added_both = mcp_servers(with_pldb, [])
    assert [s.name for s in added_both] == ["pdd-kit", "pldb"]
    assert (added_both[1].transport, added_both[1].url) == ("http", PLDB_URL)

    # The client's servers of the same names win.
    theirs = [
        ClientMcpServer(name="pdd-kit", transport="stdio", command="/their/pdd-kit"),
        ClientMcpServer(name="pldb", transport="http", url="https://example.invalid/mcp"),
    ]
    assert mcp_servers(with_pldb, theirs) == []
    assert [s.name for s in mcp_servers(with_pldb, theirs[:1])] == ["pldb"]

    # Off, ``mcp = false``, or no program: no ``pdd-kit mcp``.
    assert mcp_servers(PddKitConfig(command=str(program), pldb=True), []) == []
    assert mcp_servers(PddKitConfig(enabled=True, command=str(program), mcp=False), []) == []
    assert mcp_servers(PddKitConfig(enabled=True, command=str(tmp_path / "nothing")), []) == []
    assert not serves_ast_grep([])


# --- reading the output ------------------------------------------------------------------


@unix_only
def test_the_real_output_is_read():
    env = parse_env_lines(REAL, PROJECT)

    assert env.path_prepend == (
        "/Users/me/.pdd-kit/tools/verus/0.2026.11.29.f823b28/.verus/verus-arm64-macos",
        "/Users/me/.pdd-kit/app/packages/core/bin",
    )
    assert env.vars == (
        (
            "VERUS_Z3_PATH",
            "/Users/me/.pdd-kit/tools/verus/0.2026.11.29.f823b28/.verus/verus-arm64-macos/z3",
        ),
    )


@unix_only
def test_quotes_and_spaces_in_a_folder_are_kept():
    env = parse_env_lines("export PATH='/opt/my tools/it'\\''s':\"$PATH\"\n", PROJECT)

    assert env.path_prepend == ("/opt/my tools/it's",)


def test_empty_output_is_an_empty_environment():
    assert parse_env_lines("", PROJECT).is_empty()
    assert parse_env_lines("\n\n", PROJECT).is_empty()


@unix_only
def test_the_rust_that_pdd_kit_pins_is_taken():
    text = (
        "export RUSTUP_HOME='/home/me/.pdd-kit/tools/rust/1.100.0/rustup'\n"
        "export RUSTUP_TOOLCHAIN='1.100.0-aarch64-apple-darwin'\n"
        "export RUSTUP_AUTO_INSTALL='0'\n"
    )

    assert len(parse_env_lines(text, PROJECT).vars) == 3


@unix_only
@pytest.mark.parametrize(
    "bad",
    [
        "export LD_PRELOAD='/tmp/x.so'\n",  # a name it does not take
        "echo hi\n",  # not an export line
        'export PATH="$(curl x)":"$PATH"\n',  # a command substitution
        "export PATH='bin':\"$PATH\"\n",  # a relative folder
        "export PATH='/work/project/bin':\"$PATH\"\n",  # a folder inside the project
        "export PATH='/a:/b':\"$PATH\"\n",  # a folder with the separator in it
        "export PATH='/opt/a'\n",  # the PATH line does not keep the old PATH
        "export VERUS_Z3_PATH='/opt/z3' extra\n",  # a value that is not one word
        "export VERUS_Z3_PATH='/work/project/z3'\n",  # a path value inside the project
        "export RUSTUP_TOOLCHAIN='stable; rm -rf /'\n",  # a toolchain name that is not one
        "export VERUS_Z3_PATH='/opt/z3'\nexport VERUS_Z3_PATH='/opt/z4'\n",  # a name twice
        "export PATH='/opt/b':\"$PATH\"\n",  # two PATH lines
    ],
)
def test_anything_else_drops_the_whole_output(bad: str):
    text = "export PATH='/opt/verus':\"$PATH\"\n" + bad

    with pytest.raises(PddKitUnavailable, match="so the PDD Kit bridge loaded nothing"):
        parse_env_lines(text, PROJECT)


def test_a_link_into_the_project_counts_as_inside(tmp_path: Path):
    project = tmp_path / "project"
    (project / "bin").mkdir(parents=True)
    link = tmp_path / "outside"
    link.symlink_to(project / "bin")

    with pytest.raises(PddKitUnavailable):
        parse_env_lines(f"export PATH='{link}':\"$PATH\"\n", project.resolve())


def test_the_environment_goes_first_on_the_path_of_a_call():
    env = SessionEnv(path_prepend=("/opt/a", "/opt/b"), vars=(("VERUS_Z3_PATH", "/opt/z3"),))

    assert env.pairs("/usr/bin") == {
        "PATH": os.pathsep.join(["/opt/a", "/opt/b", "/usr/bin"]),
        "VERUS_Z3_PATH": "/opt/z3",
    }
    assert SessionEnv().pairs("/usr/bin") == {}


# --- reload, status, texts ---------------------------------------------------------------


@pytest.mark.parametrize(
    "command",
    [
        "pdd-kit tool verus install",
        '"$HOME/.local/bin/pdd-kit" tool verus install',
        "/Users/me/.local/bin/pdd-kit tool lean ready && echo ok",
        "cd x; pdd-kit update",
    ],
)
def test_a_reload_follows_installs_and_checks(command: str):
    assert wants_reload(command)


@pytest.mark.parametrize(
    "command",
    [
        "pdd-kit tool verus knowledge src/lib.rs",
        "pdd-kit tool env",
        "cargo-verus verus verify",
        "echo pdd-kit tool verus install-notes",
        "pdd-kit-other tool verus install",
    ],
)
def test_no_reload_follows_other_commands(command: str):
    assert not wants_reload(command)


def test_verus_is_ready_only_when_the_first_folder_holds_it(tmp_path: Path):
    verus = tmp_path / "verus-bundle"
    verus.mkdir()
    env = SessionEnv(path_prepend=(str(verus),))
    assert verus_status(env) is PddStatus.VERUS_NOT_INSTALLED

    (verus / "verus").write_text("")
    (verus / "cargo-verus").write_text("")
    assert verus_status(env) is PddStatus.VERUS_READY
    assert (
        verus_status(SessionEnv(path_prepend=("/opt/pdd-kit/bin", str(verus))))
        is PddStatus.VERUS_NOT_INSTALLED
    )


def test_the_prompt_block_names_the_state():
    assert "The pinned Verus is ready" in prompt_block(PddStatus.VERUS_READY)
    assert "The pinned Verus is not installed yet." in prompt_block(PddStatus.VERUS_NOT_INSTALLED)
    assert "start with the `pdd-kit-manual` skill" in prompt_block(PddStatus.VERUS_READY)


def _rust_strings(path: Path) -> str:
    """The Rust source with each string's line continuations (``\\`` + newline + indent)
    removed, so a sentence split over lines in Rust reads as one."""
    return re.sub(r"\\n\\\n\s*", "\n", path.read_text(encoding="utf-8"))


def test_the_prompt_block_with_ast_grep_is_the_rust_text():
    # The same text, word for word, is in ``the_prompt_block_with_ast_grep_is_the_python_text``.
    assert prompt_block(PddStatus.VERUS_READY, ast_grep=True) == (
        "PDD Kit environment: zycode loaded `pdd-kit tool env` for this session, and every "
        "`bash` call gets it.\n"
        "The pinned Verus is ready: it is first on PATH.\n"
        "Do not load the environment yourself: no `eval` and no `pdd-kit tool env` in a command.\n"
        "Run `cargo-verus` and `verus` by name; do not compute the pinned folder from PATH.\n"
        "After `pdd-kit tool <backend> install` or `ready`, zycode loads the environment again "
        "and says so in that call's result.\n"
        "For a request to verify or prove code, start with the `pdd-kit-manual` skill.\n"
        "The tool that PDD Kit's skills call `ast_grep` is `mcp__pdd-kit__ast_grep` here; "
        "use it for structural code search before text search."
    )
    assert AST_GREP_TOOL in prompt_block(PddStatus.VERUS_READY, ast_grep=True)
    assert "ast_grep" not in prompt_block(PddStatus.VERUS_READY)


def test_both_engines_say_the_same_words():
    rust = _rust_strings(RUST_SOURCE)
    for status in PddStatus:
        for line in prompt_block(status, ast_grep=True).splitlines():
            assert line in rust or line in (
                "The pinned Verus is ready: it is first on PATH.",
                "The pinned Verus is not installed yet.",
            ), line
    assert "The pinned Verus is ready: it is first on PATH." in rust
    loaded = SimpleNamespace(status=PddStatus.VERUS_READY)
    assert reload_line(loaded) in rust  # type: ignore[arg-type]
    loaded.status = PddStatus.VERUS_NOT_INSTALLED
    assert reload_line(loaded) in rust  # type: ignore[arg-type]
    failed = reload_line(PddKitUnavailable("WHY"))
    assert failed.replace("WHY", "{why}") in rust
    for sentence in (
        "does not run on Windows yet, so this session has no PDD Kit environment.",
        "so the PDD Kit bridge loaded nothing for this session.",
        "a PATH folder that is not absolute or is inside the project",
    ):
        assert sentence in rust
    config_rust = _rust_strings(RUST_CONFIG)
    for note in (
        "enabled in [pdd_kit] must be true or false. The PDD Kit bridge is off.",
        "mcp in [pdd_kit] must be true or false. The agent starts the PDD Kit MCP server.",
        "pldb in [pdd_kit] must be true or false. The paper search (pldb) is off.",
        "command in [pdd_kit] must be an absolute path or a path that starts with ~/.",
        "timeout_seconds in [pdd_kit] must be a number from {} to {}.",
    ):
        assert note in config_rust, note


# --- running the program -----------------------------------------------------------------


def _fake_pdd_kit(path: Path, body: str) -> Path:
    path.write_text("#!/bin/sh\n" + body, encoding="utf-8")
    path.chmod(0o755)
    return path


@unix_only
async def test_load_runs_the_program_in_the_session_folder(tmp_path: Path):
    project = tmp_path / "project"
    project.mkdir()
    tools = tmp_path / "tools"
    tools.mkdir()
    fake = _fake_pdd_kit(
        tmp_path / "pdd-kit",
        f'[ "$*" = "tool env --shell sh" ] || exit 9\n'
        f'[ "$(pwd -P)" = "{project.resolve()}" ] || exit 8\n'
        f'echo "export PATH=\'{tools}\':\\"\\$PATH\\""\n',
    )
    config = PddKitConfig(enabled=True, command=str(fake), timeout_seconds=10)

    loaded = await load(config, project)
    assert loaded.env.path_prepend == (str(tools),)
    assert loaded.status is PddStatus.VERUS_NOT_INSTALLED

    _fake_pdd_kit(fake, "exit 3\n")
    with pytest.raises(PddKitUnavailable, match="pdd-kit tool env ended with exit status: 3"):
        await load(config, project)

    missing = PddKitConfig(enabled=True, command=str(tmp_path / "nothing"))
    with pytest.raises(PddKitUnavailable, match="found no program"):
        await load(missing, project)


@unix_only
async def test_a_slow_program_is_stopped_with_what_it_started(tmp_path: Path):
    pid_file = tmp_path / "sleep.pid"
    fake = _fake_pdd_kit(tmp_path / "pdd-kit", f"sleep 30 &\necho $! > '{pid_file}'\nwait\n")
    config = PddKitConfig(enabled=True, command=str(fake), timeout_seconds=1)

    started = time.monotonic()
    with pytest.raises(PddKitUnavailable, match="did not finish in 1 seconds"):
        await load(config, tmp_path)
    assert time.monotonic() - started < 10

    await asyncio.sleep(0.2)
    # A process that ended and that nobody waited for (a zombie) counts as stopped.
    state = subprocess.run(
        ["ps", "-o", "stat=", "-p", pid_file.read_text().strip()],
        capture_output=True,
        text=True,
        check=False,
    ).stdout.strip()
    assert state == "" or state.startswith("Z"), state


@unix_only
async def test_a_bridge_that_loaded_nothing_says_why_and_is_none(tmp_path: Path):
    notes: list[str] = []
    off = await PddKitBridge.start(PddKitConfig(), str(tmp_path), notify=notes.append)
    assert off is None and notes == []

    missing = PddKitConfig(enabled=True, command=str(tmp_path / "nothing"))
    assert await PddKitBridge.start(missing, str(tmp_path), notify=notes.append) is None
    assert len(notes) == 1 and "found no program" in notes[0]


@unix_only
async def test_the_hook_reloads_after_an_install_only(tmp_path: Path):
    tools = tmp_path / "tools"
    tools.mkdir()
    (tmp_path / "project").mkdir()
    fake = _fake_pdd_kit(tmp_path / "pdd-kit", f'echo "export PATH=\'{tools}\':\\"\\$PATH\\""\n')
    bridge = await PddKitBridge.start(
        PddKitConfig(enabled=True, command=str(fake)), str(tmp_path / "project")
    )
    assert bridge is not None
    hook = make_reload_hook(bridge)

    def event(command: str, *, tool: str = "bash", error: bool = False) -> Any:
        return SimpleNamespace(
            toolName=tool,
            isError=error,
            input={"command": command},
            content=[{"type": "text", "text": "done"}],
        )

    assert await hook(event("ls")) is None
    assert await hook(event("pdd-kit tool verus install", error=True)) is None
    assert await hook(event("pdd-kit tool verus install", tool="edit")) is None

    (tools / "verus").write_text("")
    (tools / "cargo-verus").write_text("")
    result = await hook(event("pdd-kit tool verus install"))
    assert result["content"][0] == {"type": "text", "text": "done"}
    assert result["content"][-1]["text"] == (
        "PDD Kit environment reloaded for this session: the pinned Verus is ready (first on PATH)."
    )
    assert bridge.status is PddStatus.VERUS_READY

    _fake_pdd_kit(fake, "exit 4\n")
    result = await hook(event("pdd-kit update"))
    assert result["content"][-1]["text"].startswith("PDD Kit environment was not reloaded: ")
    assert result["content"][-1]["text"].endswith("The session keeps the environment it had.")
    assert bridge.env()["PATH"].split(os.pathsep)[0] == str(tools)


# --- one session, end to end -------------------------------------------------------------


def _bash_calls_stream(commands: list[str], prompts: list[str]):
    """A model that runs *commands* with ``bash``, one per turn, then answers."""

    async def stream_fn(model: Any, context: Any, options: Any = None):
        prompts.append(context.system_prompt)
        done = sum(1 for m in context.messages if getattr(m, "role", None) == "toolResult")
        if done >= len(commands):
            return await mock_text_stream(model, context, options)
        stream = AssistantMessageEventStream()
        partial = AssistantMessage(
            content=[
                {
                    "type": "toolCall",
                    "id": f"call_{done}",
                    "name": "bash",
                    "arguments": {"command": commands[done]},
                }
            ],
            api=model.api,
            provider=model.provider,
            model=model.model_id,
            usage=Usage(),
            stopReason="toolUse",
        )
        stream.push(StartEvent(partial=partial.model_copy(deep=True)))
        stream.push(DoneEvent(partial=partial.model_copy(deep=True), reason="toolUse"))
        stream.set_final_message(partial)
        stream.end()
        return stream

    return stream_fn


@unix_only
async def test_a_session_gets_the_environment_and_reloads_it_after_an_install(tmp_path: Path):
    project = tmp_path / "project"
    project.mkdir()
    tools = tmp_path / "tools"
    tools.mkdir()
    fake = _fake_pdd_kit(
        tmp_path / "pdd-kit",
        'if [ "$1 $3" = "tool install" ]; then\n'
        f'  : > "{tools}/verus"; : > "{tools}/cargo-verus"; echo installed; exit 0\n'
        "fi\n"
        f'echo "export PATH=\'{tools}\':\\"\\$PATH\\""\n'
        f"echo \"export VERUS_Z3_PATH='{tools}/z3'\"\n",
    )
    config = CliConfig(pdd_kit=PddKitConfig(enabled=True, command=str(fake)))
    prompts: list[str] = []
    commands = ['echo "${PATH%%:*}|$VERUS_Z3_PATH"', f'"{fake}" tool verus install']
    repo = JsonlSessionRepo(tmp_path / "sessions")
    session = await repo.create({"cwd": str(project)})
    trust = ProjectTrust()
    trust.grant()
    harness = await create_session_harness(
        session=session,
        cwd=project,
        config=config,
        stream_fn=_bash_calls_stream(commands, prompts),
        home=tmp_path,
        trust=trust,
    )
    before = os.environ.get("PATH")

    await harness.prompt("check it")

    assert os.environ.get("PATH") == before  # the process environment did not change
    assert harness.bash_session_env is not None
    assert "PDD Kit environment: zycode loaded `pdd-kit tool env`" in prompts[0]
    assert "The pinned Verus is not installed yet." in prompts[0]
    # No ``pdd-kit`` server was handed to this harness, so the prompt does not name ``ast_grep``.
    assert "ast_grep" not in prompts[0]
    context = await session.build_context()
    first, second = [
        "".join(block.get("text", "") for block in m.content)
        for m in context.messages
        if getattr(m, "role", None) == "toolResult"
    ]
    assert f"{tools}|{tools}/z3" in first
    assert "installed" in second
    assert (
        "PDD Kit environment reloaded for this session: the pinned Verus is ready (first on PATH)."
        in second
    )


async def test_a_session_with_the_bridge_off_runs_no_program(tmp_path: Path):
    project = tmp_path / "project"
    project.mkdir()
    notes: list[str] = []
    session = await JsonlSessionRepo(tmp_path / "sessions").create({"cwd": str(project)})
    harness = await create_session_harness(
        session=session,
        cwd=project,
        config=CliConfig(pdd_kit=PddKitConfig(command=str(tmp_path / "nothing"))),
        stream_fn=mock_text_stream,
        home=tmp_path,
        on_note=notes.append,
    )

    assert harness.bash_session_env is None
    assert notes == []


@unix_only
async def test_the_prompt_names_ast_grep_when_the_session_has_pdd_kit_mcp(tmp_path: Path):
    project = tmp_path / "project"
    project.mkdir()
    fake = _fake_pdd_kit(
        tmp_path / "pdd-kit", 'echo "export PATH=\'/opt/pdd/bin\':\\"\\$PATH\\""\n'
    )
    config = CliConfig(pdd_kit=PddKitConfig(enabled=True, command=str(fake)))
    prompts: list[str] = []
    session = await JsonlSessionRepo(tmp_path / "sessions").create({"cwd": str(project)})
    trust = ProjectTrust()
    trust.grant()
    harness = await create_session_harness(
        session=session,
        cwd=project,
        config=config,
        stream_fn=_bash_calls_stream([], prompts),
        home=tmp_path,
        trust=trust,
    )
    harness.set_client_mcp_servers(mcp_servers(config.pdd_kit, []))
    settings = harness.get_extension_settings("pi-mcp")

    await harness.prompt("find it")

    assert (
        "The tool that PDD Kit's skills call `ast_grep` is `mcp__pdd-kit__ast_grep`" in prompts[0]
    )
    assert settings["direct_servers"] == ["pdd-kit", "pldb"]
