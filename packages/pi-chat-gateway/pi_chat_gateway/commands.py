"""The commands that the gateway handles itself. Any other ``/word`` goes to the agent as typed
(the agent has its own, such as ``/skill:<name>``)."""

from __future__ import annotations

from dataclasses import dataclass

# A platform that has its own commands (Slack) calls ours ``/zycode-new`` for ``/new``. Such
# commands share one namespace with the built-in commands of the platform and with those of
# every other app of the workspace (Slack has a ``/status`` of its own), and the app that was
# installed last wins a clash. The prefix keeps ours apart.
NATIVE_PREFIX = "zycode-"


@dataclass(frozen=True)
class CommandSpec:
    name: str
    usage: str  # what follows the name; "" when the command takes nothing
    summary: str  # one line, in English: the description of the platform's own command


COMMANDS: tuple[CommandSpec, ...] = (
    CommandSpec("pair", "<code>", "Pair this chat with the gateway (the code of zycode-chat pair)"),
    CommandSpec("new", "", "Start a new session in the current project"),
    CommandSpec("sessions", "", "List the sessions of the current project"),
    CommandSpec("resume", "[number]", "Resume a session of the list"),
    CommandSpec(
        "project", "[name | new <name> | remove <name>]", "Pick a project, or create or remove one"
    ),
    CommandSpec("projects", "", "List the projects"),
    CommandSpec("stop", "", "Stop the task that runs"),
    CommandSpec("btw", "<question> | end", "Ask a side question that the session does not keep"),
    CommandSpec("mode", "[ask | auto]", "Show or change the permission mode"),
    CommandSpec("model", "[value]", "Show or change the model"),
    CommandSpec("thinking", "[value]", "Show or change the thinking level"),
    CommandSpec("status", "", "Show the project, the session, the mode and the state"),
    CommandSpec("help", "", "List the commands"),
)

GATEWAY_COMMANDS: tuple[str, ...] = tuple(spec.name for spec in COMMANDS)

# The buttons of the help card, in order. A platform may show fewer: WeCom takes six. Each one
# is a command that needs no argument, so a tap is the whole command.
BUTTON_COMMANDS: tuple[str, ...] = ("new", "stop", "status", "sessions", "projects", "model")


@dataclass(frozen=True)
class Command:
    name: str
    arg: str


def parse_command(text: str) -> Command | None:
    stripped = text.strip()
    if not stripped.startswith("/"):
        return None
    head, _, rest = stripped[1:].partition(" ")
    name = head.strip().lower()
    if name not in GATEWAY_COMMANDS:
        return None
    return Command(name=name, arg=rest.strip())


def native_command(command: str) -> str | None:
    """The gateway command that a platform's own command stands for: ``/zycode-new`` is ``new``.

    A bare ``/new`` counts too (a workspace may register the names without the prefix).
    ``None``: not one of ours.
    """
    word = command.strip().lstrip("/").lower()
    if word.startswith(NATIVE_PREFIX):
        word = word[len(NATIVE_PREFIX) :]
    return word if word in GATEWAY_COMMANDS else None
