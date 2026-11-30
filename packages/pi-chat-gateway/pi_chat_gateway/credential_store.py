"""The platform credentials in the system's credential manager.

macOS Keychain, Windows Credential Manager, or the Secret Service on Linux (GNOME Keyring,
KWallet), through ``keyring``. One entry per platform: service ``zycode-chat``, the account
``<platform id>@<home>`` (two homes on one machine keep apart), and the values of that platform
as one JSON object.

Why not only the file (review of PR 158, finding 3): ``<home>/chat/credentials.toml`` is in the
agent's own home, and the agent's ``read`` declares itself harmless, so ``ask`` and ``auto`` run
it with no question. An entry of the credential manager is not a file: ``read``, ``grep`` and
``find`` cannot reach it. A ``bash`` call can (``security``, ``secret-tool``, a Python one-liner
with ``keyring``), and ``ask`` asks about every ``bash`` call. That is what this changes, and all
it changes: the boundary for a process of the same user is still a sandbox.

A machine with no credential manager (a server with no desktop session, a container) keeps the
file, as before; ``credential_store = "auto"`` (the default) says so at start.
"""

from __future__ import annotations

import json
import logging
from collections.abc import Mapping
from pathlib import Path
from typing import Any

logger = logging.getLogger(__name__)

SERVICE = "zycode-chat"
STORES = ("auto", "keyring", "file")


class CredentialStoreError(RuntimeError):
    """The credential manager is not there, or refused."""


def _keyring() -> Any:
    """The ``keyring`` module, or ``None`` when it is not installed. Tests replace this."""
    try:
        import keyring
    except ImportError:
        return None
    return keyring


def backend_name() -> str:
    """The credential manager that ``keyring`` would use, or ``""`` when there is none."""
    module = _keyring()
    if module is None:
        return ""
    try:
        backend = module.get_keyring()
    except Exception:
        logger.debug("no keyring backend", exc_info=True)
        return ""
    if _unusable(backend):
        return ""
    return getattr(backend, "name", "") or type(backend).__name__


def _unusable(backend: Any) -> bool:
    kind = f"{type(backend).__module__}.{type(backend).__name__}"
    if kind in ("keyring.backends.fail.Keyring", "keyring.backends.null.Keyring"):
        return True
    try:
        priority = float(getattr(backend, "priority", 1))
    except Exception:
        return True
    return priority <= 0


def account(home: Path, platform_id: str) -> str:
    return f"{platform_id}@{home}"


def load(home: Path, platform_id: str) -> dict[str, str] | None:
    """The stored credentials of *platform_id*, or ``None`` when there are none."""
    module = _keyring()
    if module is None or not backend_name():
        return None
    try:
        raw = module.get_password(SERVICE, account(home, platform_id))
    except Exception as exc:
        raise CredentialStoreError(f"the credential manager refused: {exc}") from exc
    if raw is None:
        return None
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise CredentialStoreError(
            f"the entry {SERVICE} / {account(home, platform_id)} is not JSON; "
            "run `zycode-chat setup` again"
        ) from exc
    if not isinstance(data, dict):
        raise CredentialStoreError(f"the entry {SERVICE} / {account(home, platform_id)} is broken")
    return {str(k): v for k, v in data.items() if isinstance(v, str)}


def save(home: Path, platform_id: str, values: Mapping[str, str]) -> None:
    module = _keyring()
    if module is None or not backend_name():
        raise CredentialStoreError("there is no credential manager on this machine")
    try:
        module.set_password(
            SERVICE, account(home, platform_id), json.dumps(dict(values), separators=(",", ":"))
        )
    except Exception as exc:
        raise CredentialStoreError(f"the credential manager refused: {exc}") from exc


def delete(home: Path, platform_id: str) -> bool:
    """Remove the entry of *platform_id*; ``False`` when there was none."""
    module = _keyring()
    if module is None or not backend_name():
        return False
    try:
        module.delete_password(SERVICE, account(home, platform_id))
    except Exception:
        return False
    return True
