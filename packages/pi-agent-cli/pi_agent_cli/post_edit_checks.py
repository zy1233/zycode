"""Post-edit checks (Zycode rule U1): commands that run after an ``edit`` or ``write``.

The user lists commands in ``[post_edit_checks]`` of ``agent.toml``, each with a file glob:

    [post_edit_checks]
    enabled = true
    [[post_edit_checks.commands]]
    files = "*.py"
    command = "ruff check {file}"

After a successful ``edit`` or ``write`` of a file that a glob matches, the command runs in the
session's working directory, with ``{file}`` replaced by the file's path (relative to that
folder, quoted for the shell). A command that fails adds its output to the tool result, so
the model sees it at once; a command that passes adds nothing. The checks are off by default.

A command runs in the project folder, and tools such as linters read the project's own
configuration (and some run its code), so the checks run only in a trusted project
(Invariant 9). They run with the ``bash`` tool's shell, one at a time, each with a time
limit (``timeout_seconds``, 60 by default); the output that is added is cut to
``max_output_bytes``. ``pi-rust`` has the same checks (``crates/zycode-acp/src/post_edit.rs``).
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from pi_agent_core.coding_tools.bash import BashParams, create_bash_tool
from pi_agent_core.coding_tools.path_utils import compile_glob, resolve_to_cwd

__all__ = [
    "DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES",
    "DEFAULT_POST_EDIT_TIMEOUT_SECONDS",
    "PostEditCheck",
    "PostEditChecksConfig",
    "checks_for_file",
    "cut_output",
    "make_post_edit_hook",
    "quote_for_shell",
    "run_post_edit_checks",
]

DEFAULT_POST_EDIT_TIMEOUT_SECONDS = 60.0
MIN_POST_EDIT_TIMEOUT_SECONDS = 1.0
MAX_POST_EDIT_TIMEOUT_SECONDS = 600.0
DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES = 4096
MIN_POST_EDIT_MAX_OUTPUT_BYTES = 256
MAX_POST_EDIT_MAX_OUTPUT_BYTES = 65536

#: The tools after which the checks run.
EDIT_TOOLS = frozenset({"edit", "write"})


@dataclass(frozen=True)
class PostEditCheck:
    """One entry of ``[[post_edit_checks.commands]]``."""

    files: str
    command: str


@dataclass(frozen=True)
class PostEditChecksConfig:
    """The ``[post_edit_checks]`` table of ``agent.toml``. Off by default."""

    enabled: bool = False
    commands: tuple[PostEditCheck, ...] = ()
    timeout_seconds: float = DEFAULT_POST_EDIT_TIMEOUT_SECONDS
    max_output_bytes: int = DEFAULT_POST_EDIT_MAX_OUTPUT_BYTES
    notes: tuple[str, ...] = ()

    @property
    def active(self) -> bool:
        return self.enabled and bool(self.commands)


def _relative_slash(path: str, cwd: str) -> str | None:
    """*path* relative to *cwd* with ``/``, or ``None`` when it is outside *cwd*."""
    try:
        relative = Path(path).resolve().relative_to(Path(cwd).resolve())
    except (OSError, ValueError):
        return None
    return relative.as_posix()


def checks_for_file(commands: tuple[PostEditCheck, ...], relative: str) -> list[PostEditCheck]:
    """The checks whose ``files`` glob matches *relative* (a ``/`` path), in their order.

    The glob works as in the ``find`` tool: without ``/`` it matches the base name, with
    ``/`` the relative path at any depth (a leading ``/`` anchors it at the project folder).
    """
    name = relative.rsplit("/", 1)[-1]
    found = []
    for check in commands:
        regex, by_path = compile_glob(check.files)
        if regex.fullmatch(relative if by_path else name):
            found.append(check)
    return found


def quote_for_shell(text: str) -> str:
    """*text* as one word for ``bash`` (the shell of the ``bash`` tool, Git Bash on Windows)."""
    return "'" + text.replace("'", "'\\''") + "'"


def cut_output(text: str, limit: int) -> str:
    """The start of *text*, at most *limit* UTF-8 bytes, cut at a line end when one is near,
    with a line that says how much was left out. The last line (the status of the command,
    such as ``Command exited with code 1``) is always kept."""
    text = text.rstrip("\n")
    body, _, status = text.rpartition("\n")
    if not body:
        body, status = text, ""
    encoded = body.encode("utf-8")
    if len(encoded) > limit:
        head = encoded[:limit]
        cut_at = head.rfind(b"\n")
        if cut_at >= limit // 2:
            head = head[:cut_at]
        # A character that the cut split is left out whole.
        text_head = head.decode("utf-8", errors="ignore")
        left_out = len(encoded) - len(text_head.encode("utf-8"))
        body = f"{text_head}\n[... {left_out} more bytes of output]"
    return f"{body}\n{status}" if status else body


async def run_post_edit_checks(
    config: PostEditChecksConfig,
    cwd: str,
    path: str,
    *,
    shell_path: str | None = None,
    session_env: Callable[[], dict[str, str]] | None = None,
) -> str | None:
    """Run the checks for *path* (as the ``edit`` or ``write`` tool got it). The text to add
    to the tool result, or ``None`` when no check matched or all passed.

    *session_env*: the variables that the session adds to its ``bash`` calls (the PDD Kit
    environment), so a check finds the same programs as the model's commands."""
    relative = _relative_slash(resolve_to_cwd(path, cwd), cwd)
    if relative is None:
        return None
    checks = checks_for_file(config.commands, relative)
    if not checks:
        return None
    # The PI_* variables of the session are left out either way (``_bash_subprocess_env``).
    bash = create_bash_tool(
        cwd,
        shell_path=shell_path,
        expose_session_environment=session_env is not None,
        prepare_env=session_env,
    )
    failures: list[str] = []
    for index, check in enumerate(checks):
        command = check.command.replace("{file}", quote_for_shell(relative))
        params = BashParams(command=command, timeout=config.timeout_seconds)
        try:
            await bash.execute(f"post-edit-check-{index}", params)
        except Exception as error:  # the bash tool raises on a non-zero exit and a timeout
            output = cut_output(str(error), config.max_output_bytes)
            failures.append(f"Post-edit check failed: {command}\n{output}")
    if not failures:
        return None
    return "\n\n".join(failures)


def make_post_edit_hook(
    config: PostEditChecksConfig,
    cwd: str,
    trusted: Callable[[], bool],
    session_env: Callable[[], dict[str, str]] | None = None,
) -> Callable[[Any], Any]:
    """A ``tool_result`` hook of the harness that runs the checks after ``edit`` and ``write``
    and adds the failures to the result as one more text block."""

    async def on_tool_result(event: Any) -> dict[str, Any] | None:
        if event.toolName not in EDIT_TOOLS or event.isError:
            return None
        path = (event.input or {}).get("path")
        if not isinstance(path, str) or not path:
            return None
        if not trusted():
            return None
        text = await run_post_edit_checks(config, cwd, path, session_env=session_env)
        if text is None:
            return None
        content = list(event.content or [])
        content.append({"type": "text", "text": f"\n\n{text}"})
        return {"content": content}

    return on_tool_result
