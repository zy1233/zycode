"""Projects that the chat creates: a name goes in, a folder under ``projects_root`` comes out.

The chat never names a path (``config.py``: "the chat can only pick a project by name"). What
it may do is ask for a new folder, by name, inside the one folder that the owner set as
``projects_root`` in ``chat.toml``. This module holds the two checks that make that safe:

- the name is plain (letters, digits, ``_`` and ``-``), so it cannot reach out of the root, and
  Windows cannot refuse it as the name of a device;
- the folder, once made or found, is a direct child of the root after every link is followed,
  so a link in the root that points elsewhere is not a project.

A project that the chat made is removed by forgetting it, never by deleting its folder.
"""

from __future__ import annotations

import contextlib
import re
from dataclasses import dataclass
from pathlib import Path

NAME_PATTERN = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,39}$")
# The words that ``/project`` reads as a verb, and the names that Windows keeps for its devices.
RESERVED_NAMES = frozenset(
    {"new", "remove", "rm", "delete", "list", "add", "create"}
    | {"con", "prn", "aux", "nul"}
    | {f"com{n}" for n in range(1, 10)}
    | {f"lpt{n}" for n in range(1, 10)}
)


class FolderError(Exception):
    """The folder could not be made or used. ``key`` is the text (``texts.py``) that says why."""

    def __init__(self, key: str, detail: str = "") -> None:
        super().__init__(detail or key)
        self.key = key
        self.detail = detail


@dataclass(frozen=True)
class Made:
    path: Path  # the folder, with every link followed
    created: bool  # False: the folder was there already and is used as it is


def valid_name(name: str) -> bool:
    return NAME_PATTERN.fullmatch(name) is not None and name.lower() not in RESERVED_NAMES


def is_direct_child(root: Path, folder: Path) -> bool:
    """Whether *folder*, with every link followed, is a folder right under *root*."""
    try:
        resolved = folder.resolve()
        return resolved.is_dir() and resolved.parent == root.resolve()
    except OSError:
        return False


def make_folder(root: Path, name: str) -> Made:
    """Make ``root/name``, or take the folder of that name that is there. Raises ``FolderError``.

    No parent is made: the root exists (``config.py`` checks it at the start). A link is never
    a project: a link that sits in the root may point anywhere.
    """
    if not valid_name(name):
        raise FolderError("project_name_bad")
    target = root / name
    created = False
    try:
        if target.is_symlink() or (target.exists() and not target.is_dir()):
            raise FolderError("project_path_bad")
        if not target.exists():
            target.mkdir()
            created = True
        if not is_direct_child(root, target):
            raise FolderError("project_path_bad")  # a junction, say: it leads out of the root
        return Made(target.resolve(), created)
    except FolderError:
        _undo(target, created)
        raise
    except OSError as exc:
        _undo(target, created)
        raise FolderError("project_create_failed", str(exc)) from exc


def _undo(folder: Path, created: bool) -> None:
    """Take away a folder that this call made and did not use (it is empty)."""
    if created:
        with contextlib.suppress(OSError):
            folder.rmdir()
