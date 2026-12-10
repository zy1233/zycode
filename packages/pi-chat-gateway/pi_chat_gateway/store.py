"""The gateway's own state: ``<home>/chat/state.sqlite``.

It holds who paired as owner, the pairing codes, which chat or thread maps to which session,
the ids of the events already handled, the ids of the cards that still change (a turn that
runs, an approval that waits), so that a gateway that starts again can close the cards that a
previous process left open, and the projects that the chat made (a name and the folder that the
gateway made for it, ``projects.py``). It holds no conversation: the agent's JSONL session
files stay the only record of what was said. ``zycode-chat pair`` writes a code here while the
gateway runs, so both processes open the same file (SQLite handles that).
"""

from __future__ import annotations

import os
import sqlite3
import sys
import threading
from dataclasses import dataclass
from pathlib import Path

STATE_FILE = Path("chat") / "state.sqlite"
# How long the id of a handled event is kept. Platforms redeliver within minutes; a day is plenty.
SEEN_TTL_SECONDS = 24 * 3600.0

_SCHEMA = """
CREATE TABLE IF NOT EXISTS owners (
    platform TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    tenant TEXT NOT NULL DEFAULT '',
    dm_chat_id TEXT NOT NULL DEFAULT '',
    paired_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS pairing_codes (
    code_hash TEXT PRIMARY KEY,
    platform TEXT NOT NULL,
    expires_at REAL NOT NULL,
    used INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS pairing_failures (
    platform TEXT NOT NULL,
    at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS bindings (
    platform TEXT NOT NULL,
    chat_id TEXT NOT NULL,
    thread_key TEXT NOT NULL,
    project TEXT NOT NULL,
    session_id TEXT NOT NULL DEFAULT '',
    created_at REAL NOT NULL,
    updated_at REAL NOT NULL,
    PRIMARY KEY (platform, chat_id, thread_key)
);
CREATE TABLE IF NOT EXISTS chat_sessions (
    platform TEXT NOT NULL,
    chat_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    at REAL NOT NULL,
    PRIMARY KEY (platform, chat_id, session_id)
);
CREATE TABLE IF NOT EXISTS seen_events (
    key TEXT PRIMARY KEY,
    at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS open_cards (
    platform TEXT NOT NULL,
    message_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    opened_at REAL NOT NULL,
    PRIMARY KEY (platform, message_id)
);
CREATE TABLE IF NOT EXISTS projects (
    name TEXT PRIMARY KEY COLLATE NOCASE,
    path TEXT NOT NULL,
    created_at REAL NOT NULL
);
"""


@dataclass(frozen=True)
class Owner:
    platform: str
    user_id: str
    tenant: str
    dm_chat_id: str
    paired_at: float


@dataclass(frozen=True)
class BindingKey:
    """A direct chat (``thread_key`` empty: its current session) or one thread of a group."""

    platform: str
    chat_id: str
    thread_key: str = ""


@dataclass(frozen=True)
class Binding:
    key: BindingKey
    project: str
    session_id: str
    created_at: float
    updated_at: float


class Store:
    def __init__(self, home: Path) -> None:
        self.path = home / STATE_FILE
        self.path.parent.mkdir(parents=True, exist_ok=True)
        if not self.path.exists():
            # Create it private before SQLite opens it.
            os.close(os.open(self.path, os.O_WRONLY | os.O_CREAT, 0o600))
        if sys.platform != "win32":
            os.chmod(self.path, 0o600)
        self._lock = threading.Lock()
        self._db = sqlite3.connect(self.path, timeout=10, check_same_thread=False)
        self._db.execute("PRAGMA journal_mode=WAL")
        self._db.executescript(_SCHEMA)
        columns = {row[1] for row in self._db.execute("PRAGMA table_info(pairing_codes)")}
        if "failures" not in columns:
            # Added 2026-12-10: wrong tries are counted per code (review of PR 158, item 18).
            self._db.execute(
                "ALTER TABLE pairing_codes ADD COLUMN failures INTEGER NOT NULL DEFAULT 0"
            )
        self._db.commit()

    def close(self) -> None:
        with self._lock:
            self._db.close()

    # -- owners --------------------------------------------------------------------------------

    def owner(self, platform: str) -> Owner | None:
        with self._lock:
            row = self._db.execute(
                "SELECT platform, user_id, tenant, dm_chat_id, paired_at FROM owners "
                "WHERE platform = ?",
                (platform,),
            ).fetchone()
        return Owner(*row) if row else None

    def set_owner(self, owner: Owner) -> None:
        with self._lock, self._db:
            self._db.execute(
                "INSERT OR REPLACE INTO owners VALUES (?, ?, ?, ?, ?)",
                (owner.platform, owner.user_id, owner.tenant, owner.dm_chat_id, owner.paired_at),
            )

    def update_owner_dm(self, platform: str, dm_chat_id: str) -> None:
        with self._lock, self._db:
            self._db.execute(
                "UPDATE owners SET dm_chat_id = ? WHERE platform = ?", (dm_chat_id, platform)
            )

    def clear_owner(self, platform: str) -> bool:
        with self._lock, self._db:
            cursor = self._db.execute("DELETE FROM owners WHERE platform = ?", (platform,))
        return cursor.rowcount > 0

    # -- pairing -------------------------------------------------------------------------------

    def add_pairing_code(self, platform: str, code_hash: str, expires_at: float) -> None:
        with self._lock, self._db:
            # One open code per platform: a new one replaces the old.
            self._db.execute(
                "DELETE FROM pairing_codes WHERE platform = ? AND used = 0", (platform,)
            )
            self._db.execute(
                "INSERT INTO pairing_codes (code_hash, platform, expires_at) VALUES (?, ?, ?)",
                (code_hash, platform, expires_at),
            )

    def take_pairing_code(self, platform: str, code_hash: str, now: float) -> bool:
        """Use the code if it is open, unexpired and for this platform. One use only."""
        with self._lock, self._db:
            cursor = self._db.execute(
                "UPDATE pairing_codes SET used = 1 WHERE code_hash = ? AND platform = ? "
                "AND used = 0 AND expires_at > ?",
                (code_hash, platform, now),
            )
        return cursor.rowcount == 1

    def fail_open_code(self, platform: str, now: float, limit: int) -> bool | None:
        """Count a wrong try against the open code of *platform*. ``True``: that was try
        number *limit*, and the code is gone now. ``False``: counted. None: no open code."""
        with self._lock, self._db:
            row = self._db.execute(
                "SELECT code_hash, failures FROM pairing_codes "
                "WHERE platform = ? AND used = 0 AND expires_at > ?",
                (platform, now),
            ).fetchone()
            if row is None:
                return None
            code_hash, failures = row[0], int(row[1]) + 1
            if failures >= limit:
                self._db.execute("DELETE FROM pairing_codes WHERE code_hash = ?", (code_hash,))
                return True
            self._db.execute(
                "UPDATE pairing_codes SET failures = ? WHERE code_hash = ?", (failures, code_hash)
            )
            return False

    def record_pairing_failure(self, platform: str, now: float) -> None:
        with self._lock, self._db:
            self._db.execute("INSERT INTO pairing_failures VALUES (?, ?)", (platform, now))

    def pairing_failures_since(self, platform: str, since: float) -> int:
        with self._lock:
            (count,) = self._db.execute(
                "SELECT COUNT(*) FROM pairing_failures WHERE platform = ? AND at > ?",
                (platform, since),
            ).fetchone()
        return int(count)

    # -- bindings ------------------------------------------------------------------------------

    def binding(self, key: BindingKey) -> Binding | None:
        with self._lock:
            row = self._db.execute(
                "SELECT project, session_id, created_at, updated_at FROM bindings "
                "WHERE platform = ? AND chat_id = ? AND thread_key = ?",
                (key.platform, key.chat_id, key.thread_key),
            ).fetchone()
        if row is None:
            return None
        project, session_id, created_at, updated_at = row
        return Binding(key, project, session_id, created_at, updated_at)

    def put_binding(self, binding: Binding) -> None:
        key = binding.key
        with self._lock, self._db:
            self._db.execute(
                "INSERT OR REPLACE INTO bindings VALUES (?, ?, ?, ?, ?, ?, ?)",
                (
                    key.platform,
                    key.chat_id,
                    key.thread_key,
                    binding.project,
                    binding.session_id,
                    binding.created_at,
                    binding.updated_at,
                ),
            )
            if binding.session_id:
                # Every session a chat had, also after ``/new`` replaced it: a group's
                # ``/sessions`` lists these only (review of PR 158, item 11).
                self._db.execute(
                    "INSERT OR IGNORE INTO chat_sessions VALUES (?, ?, ?, ?)",
                    (key.platform, key.chat_id, binding.session_id, binding.updated_at),
                )

    def keys_of_session(self, session_id: str) -> list[BindingKey]:
        """The chats (and threads) that *session_id* is bound to."""
        with self._lock:
            rows = self._db.execute(
                "SELECT platform, chat_id, thread_key FROM bindings WHERE session_id = ?",
                (session_id,),
            ).fetchall()
        return [BindingKey(*row) for row in rows]

    def sessions_of_chat(self, platform: str, chat_id: str) -> set[str]:
        """The sessions that a chat had, in any of its threads (the ones bound now, and the
        ones bound before; a state file from before 2026-12-10 knows only the first)."""
        with self._lock:
            rows = self._db.execute(
                "SELECT session_id FROM bindings WHERE platform = ? AND chat_id = ? "
                "AND session_id != '' UNION SELECT session_id FROM chat_sessions "
                "WHERE platform = ? AND chat_id = ?",
                (platform, chat_id, platform, chat_id),
            ).fetchall()
        return {row[0] for row in rows}

    def forget_project_bindings(self, project: str) -> None:
        """Drop every binding of *project*: the project is gone, and so is what it held."""
        with self._lock, self._db:
            self._db.execute("DELETE FROM bindings WHERE project = ?", (project,))

    # -- projects that the chat made -----------------------------------------------------------

    def chat_projects(self) -> list[tuple[str, str]]:
        """(name, folder) of each project that the chat made, the oldest first."""
        with self._lock:
            rows = self._db.execute(
                "SELECT name, path FROM projects ORDER BY created_at, name"
            ).fetchall()
        return [(name, path) for name, path in rows]

    def add_chat_project(self, name: str, path: str, now: float) -> bool:
        """False when a project of that name is there already (names ignore case)."""
        with self._lock, self._db:
            cursor = self._db.execute(
                "INSERT OR IGNORE INTO projects VALUES (?, ?, ?)", (name, path, now)
            )
        return cursor.rowcount == 1

    def remove_chat_project(self, name: str) -> bool:
        with self._lock, self._db:
            cursor = self._db.execute("DELETE FROM projects WHERE name = ?", (name,))
        return cursor.rowcount > 0

    # -- open cards ----------------------------------------------------------------------------

    def open_card(self, platform: str, message_id: str, kind: str, now: float) -> None:
        """A card that still changes: ``kind`` is ``"turn"`` or ``"approval"``."""
        if not message_id:
            return
        with self._lock, self._db:
            self._db.execute(
                "INSERT OR REPLACE INTO open_cards VALUES (?, ?, ?, ?)",
                (platform, message_id, kind, now),
            )

    def close_card(self, platform: str, message_id: str) -> None:
        with self._lock, self._db:
            self._db.execute(
                "DELETE FROM open_cards WHERE platform = ? AND message_id = ?",
                (platform, message_id),
            )

    def open_cards(self, platform: str) -> list[tuple[str, str]]:
        """(message id, kind) of the cards of *platform* that no process closed."""
        with self._lock:
            rows = self._db.execute(
                "SELECT message_id, kind FROM open_cards WHERE platform = ? ORDER BY opened_at",
                (platform,),
            ).fetchall()
        return [(message_id, kind) for message_id, kind in rows]

    # -- handled events ------------------------------------------------------------------------

    def first_time(self, key: str, now: float) -> bool:
        """True the first time *key* is seen; a redelivered event gets False."""
        with self._lock, self._db:
            cursor = self._db.execute("INSERT OR IGNORE INTO seen_events VALUES (?, ?)", (key, now))
        return cursor.rowcount == 1

    def prune(self, now: float) -> None:
        with self._lock, self._db:
            self._db.execute("DELETE FROM seen_events WHERE at < ?", (now - SEEN_TTL_SECONDS,))
            self._db.execute("DELETE FROM pairing_codes WHERE expires_at < ?", (now - 3600,))
            self._db.execute("DELETE FROM pairing_failures WHERE at < ?", (now - 3600,))
