"""Sub-agent definitions for the ``task`` tool.

A definition is a Markdown file with frontmatter: ``name``, ``description``, ``tools`` (a list
of tool names), ``tier`` or ``model``, then the system prompt as the body. There are three
sources (spec ``docs/specs/2026-12-18-multi-agent-design.md``, section 5.3):

- Built-in: ``general`` (all coding tools) and ``explore`` (only ``read``, ``grep``, ``find``,
  ``ls``).
- The user's own: ``<pi home>/agents/*.md``. They always load.
- The project's: ``<cwd>/.pi-python/agents/*.md``. They load only for a project that the user
  trusts (rule R4): a repository must not give its own instructions to a sub-agent of a user
  who did not vouch for it.

On the same name, the project replaces the user, and the user replaces a built-in (as for
saved workflows). The ``tools`` list can only remove tools: a name that the sub-agent does not
have is ignored. Whatever a file holds is somebody else's text, so a field of the wrong type is
dropped and noted, and a file that cannot be read does not stop the others.
"""

from __future__ import annotations

import logging
import re
from dataclasses import dataclass, field
from pathlib import Path
from typing import Literal

from pi_agent_core.home import pi_home as resolve_pi_home

logger = logging.getLogger(__name__)

NAME_RE = re.compile(r"[a-z0-9][a-z0-9-]{0,63}")
MAX_DEFINITION_BYTES = 64 * 1024
TIERS = ("small", "medium", "big")

AgentSource = Literal["builtin", "user", "project"]


@dataclass(frozen=True)
class AgentDefinition:
    name: str
    description: str
    source: AgentSource
    # ``None``: all the coding tools of a sub-agent.
    tools: tuple[str, ...] | None = None
    tier: str | None = None
    model: str | None = None
    # ``None``: the default system prompt of the sub-agent's harness.
    system_prompt: str | None = None
    path: Path | None = None
    notes: tuple[str, ...] = field(default=())


_EXPLORE_PROMPT = (
    "You are a sub-agent that explores a code base for another agent. You can only read: use "
    "`read`, `grep`, `find` and `ls`. You cannot change files or run commands. Find what the "
    "task asks for, then answer with the facts and the file paths and line numbers that show "
    "them. Keep the answer short: the other agent reads all of it."
)

BUILTIN_AGENTS: dict[str, AgentDefinition] = {
    "general": AgentDefinition(
        name="general",
        description="All the coding tools. For a job that can read, write and run commands.",
        source="builtin",
    ),
    "explore": AgentDefinition(
        name="explore",
        description="Only read, grep, find and ls. For a job that finds and reads code.",
        source="builtin",
        tools=("read", "grep", "find", "ls"),
        system_prompt=_EXPLORE_PROMPT,
    ),
}


def parse_definition(text: str, *, source: AgentSource, path: Path | None) -> AgentDefinition:
    """One definition from the text of its file. Raises ``ValueError`` if it has no valid name."""
    from pi_agent_harness.frontmatter import parse_frontmatter

    try:
        meta, body = parse_frontmatter(text)
    except Exception as exc:  # yaml errors
        raise ValueError(f"the frontmatter cannot be read ({type(exc).__name__})") from exc
    notes: list[str] = []
    name = meta.get("name")
    if name is None and path is not None:
        name = path.stem
    if not isinstance(name, str) or not NAME_RE.fullmatch(name):
        raise ValueError("the name must match [a-z0-9][a-z0-9-]{0,63}")

    description = meta.get("description")
    if not isinstance(description, str):
        if description is not None:
            notes.append("description is not a string, and it is ignored")
        description = ""

    tools: tuple[str, ...] | None = None
    raw_tools = meta.get("tools")
    if raw_tools is not None:
        if isinstance(raw_tools, str):
            raw_tools = [part.strip() for part in raw_tools.split(",") if part.strip()]
        if isinstance(raw_tools, list) and all(isinstance(t, str) for t in raw_tools):
            tools = tuple(raw_tools)
        else:
            notes.append("tools is not a list of names, and the sub-agent gets no tools")
            tools = ()

    tier = meta.get("tier")
    if tier is not None and tier not in TIERS:
        notes.append("tier is not small, medium or big, and it is ignored")
        tier = None
    model = meta.get("model")
    if model is not None and not (isinstance(model, str) and model.strip()):
        notes.append("model is not a string, and it is ignored")
        model = None

    prompt = body.strip() or None
    return AgentDefinition(
        name=name,
        description=description.strip(),
        source=source,
        tools=tools,
        tier=tier,
        model=model.strip() if isinstance(model, str) else None,
        system_prompt=prompt,
        path=path,
        notes=tuple(notes),
    )


def _scan_dir(directory: Path, source: AgentSource) -> list[AgentDefinition]:
    if not directory.is_dir():
        return []
    found: list[AgentDefinition] = []
    for path in sorted(directory.glob("*.md")):
        try:
            if path.stat().st_size > MAX_DEFINITION_BYTES:
                logger.warning("Sub-agent definition %s is larger than 64 KB: ignored", path)
                continue
            definition = parse_definition(
                path.read_text(encoding="utf-8"), source=source, path=path
            )
        except (OSError, UnicodeDecodeError, ValueError) as exc:
            logger.warning("Sub-agent definition %s is ignored: %s", path, exc)
            continue
        for note in definition.notes:
            logger.warning("Sub-agent definition %s: %s", path, note)
        found.append(definition)
    return found


def load_agent_definitions(
    cwd: str,
    *,
    pi_home: Path | str | None = None,
    include_project: bool = False,
) -> dict[str, AgentDefinition]:
    """Built-in, then the user's, then (only with *include_project*) the project's definitions.

    A later source replaces an earlier one of the same name. The caller tells whether the user
    trusts the project; with no answer it must pass ``False``.
    """
    result = dict(BUILTIN_AGENTS)
    for definition in _scan_dir(resolve_pi_home(pi_home) / "agents", "user"):
        result[definition.name] = definition
    if include_project:
        for definition in _scan_dir(Path(cwd) / ".pi-python" / "agents", "project"):
            result[definition.name] = definition
    return result
