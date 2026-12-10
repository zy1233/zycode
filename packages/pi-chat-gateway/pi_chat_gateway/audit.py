"""``<home>/chat/audit.log``: one JSON line per pairing, approval and refused action.

It records who did what and when, never the text of a message. It keeps at most
``MAX_BYTES``: past that, the file becomes ``audit.log.1`` (one older file is kept) and a new one
begins (review of PR 158, item 16).
"""

from __future__ import annotations

import contextlib
import json
import os
import sys
import threading
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

AUDIT_FILE = Path("chat") / "audit.log"
MAX_BYTES = 10 * 1024 * 1024


class AuditLog:
    def __init__(self, home: Path, *, max_bytes: int = MAX_BYTES) -> None:
        self.path = home / AUDIT_FILE
        self.max_bytes = max_bytes
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self._lock = threading.Lock()

    def write(self, event: str, **fields: Any) -> None:
        record = {"at": datetime.now(UTC).isoformat(timespec="seconds"), "event": event, **fields}
        line = json.dumps(record, ensure_ascii=False, separators=(",", ":")) + "\n"
        with self._lock:
            self._rotate(len(line.encode("utf-8")))
            fd = os.open(self.path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
            with os.fdopen(fd, "a", encoding="utf-8") as handle:
                handle.write(line)
            if sys.platform != "win32":
                os.chmod(self.path, 0o600)

    def _rotate(self, adding: int) -> None:
        try:
            size = self.path.stat().st_size
        except OSError:
            return
        if size + adding <= self.max_bytes:
            return
        # Another process may hold it (Windows): then the file grows a while longer.
        with contextlib.suppress(OSError):
            os.replace(self.path, self.path.with_name(self.path.name + ".1"))
