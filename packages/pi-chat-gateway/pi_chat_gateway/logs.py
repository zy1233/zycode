"""The gateway's own log: ``<home>/chat/logs/gateway.log``, private, with no secret in it.

Found in a live run (2026-11-29): with ``--verbose`` the ``websockets`` client logged the
request line of the Feishu long connection, whose query carries ``access_key`` and ``ticket``,
and the file was readable by every user of the machine. So the file is created mode 600, the
libraries that log whole requests stay at INFO even with ``--verbose`` (it is for the gateway's
own messages), and every line passes a filter that removes the credential values and the
query parameters that hold a key or a ticket.
"""

from __future__ import annotations

import logging
import os
import re
import sys
from collections.abc import Iterable
from pathlib import Path

from .render.text import REDACTED, Redactor

LOG_FILE = Path("chat") / "logs" / "gateway.log"
# Libraries that log whole requests (with their query) or every frame at DEBUG.
NOISY_LOGGERS = ("websockets", "httpcore", "urllib3", "hpack", "asyncio", "aibot")
_SECRET_QUERY = re.compile(
    r"(?i)\b(access_key|ticket|app_secret|secret|tenant_access_token|access_token|token)"
    r"=([^&\s'\"]+)"
)


def scrub(text: str, redact: Redactor) -> str:
    return _SECRET_QUERY.sub(rf"\1={REDACTED}", redact(text))


class RedactingFilter(logging.Filter):
    """Rewrites a record whose message holds a credential or a secret query parameter."""

    def __init__(self, redact: Redactor) -> None:
        super().__init__()
        self._redact = redact

    def filter(self, record: logging.LogRecord) -> bool:
        try:
            message = record.getMessage()
        except Exception:  # a broken format string: leave the record to logging's own handling
            return True
        clean = scrub(message, self._redact)
        if clean != message:
            record.msg, record.args = clean, None
        return True


class ScrubbingFormatter(logging.Formatter):
    """Scrubs the whole line, the traceback included: the filter sees the message only, and the
    traceback is added after it (an exception text can hold a secret; review of PR 158, 15)."""

    def __init__(self, fmt: str, redact: Redactor) -> None:
        super().__init__(fmt)
        self._redact = redact

    def format(self, record: logging.LogRecord) -> str:
        return scrub(super().format(record), self._redact)


LOG_FORMAT = "%(asctime)s %(levelname)s %(name)s: %(message)s"


def open_private_log(path: Path) -> None:
    """Create *path* mode 600 if it is new, and make an older, looser file private."""
    path.parent.mkdir(parents=True, exist_ok=True)
    os.close(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600))
    if sys.platform != "win32":
        os.chmod(path, 0o600)


def setup_logging(home: Path, verbose: bool, secrets: Iterable[str] = ()) -> None:
    path = home / LOG_FILE
    open_private_log(path)
    handlers: list[logging.Handler] = [
        logging.StreamHandler(sys.stderr),
        logging.FileHandler(path, encoding="utf-8"),
    ]
    redact = Redactor(secrets)
    redacting = RedactingFilter(redact)
    for handler in handlers:
        handler.addFilter(redacting)
        handler.setFormatter(ScrubbingFormatter(LOG_FORMAT, redact))
    logging.basicConfig(
        level=logging.DEBUG if verbose else logging.INFO,
        handlers=handlers,
        force=True,
    )
    for name in NOISY_LOGGERS:
        logging.getLogger(name).setLevel(logging.INFO)
