"""Package version lookup for CLI ``--version`` and ACP ``agentInfo`` (stdlib-only)."""

from __future__ import annotations

import importlib.metadata

# The package this agent ships in. Its version is the version of the release.
DISTRIBUTION = "pi-agent-cli-lc"
AGENT_NAME = "pi-agent-cli"
AGENT_TITLE = "pi-python ACP agent"


def installed_version() -> str:
    """The version of the installed package, for ACP ``agentInfo.version``.

    Without package metadata (a checkout that was never installed) the answer is
    ``0.0.0+unknown``, which is still a valid version.
    """
    try:
        return importlib.metadata.version(DISTRIBUTION)
    except importlib.metadata.PackageNotFoundError:
        return "0.0.0+unknown"
