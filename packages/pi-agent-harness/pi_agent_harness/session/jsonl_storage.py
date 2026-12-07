"""pi-v3-compatible append-only JSONL session storage.

A session file on the local disk has one writer at a time across processes (``file_lock``). The
storage knows how much of the file it has taken in (``_FileState.consumed``). It reads only whole
lines, so a line that another process is still writing waits for the next read. It appends only
to a file it has read to the end, so that its entry continues the newest leaf: a file that grew
under it is a ``changed_elsewhere`` error, and ``sync`` (under ``hold``) takes the new lines in
first. ``Session.writing`` does both for every write of the harness.
"""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
from collections.abc import AsyncIterator
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Protocol

from ..text_lines import read_head_lines
from ..types import (
    JsonlSessionMetadata,
    LabelEntry,
    LeafEntry,
    SessionError,
    SessionTreeEntry,
    SessionTreeEntryAdapter,
    SessionTreeEntryBase,
)
from . import file_lock
from .file_lock import WRITE_WAIT_SECONDS
from .memory_storage import _generate_entry_id, _leaf_id_after_entry, _update_label_cache
from .session import iso_now


class JsonlStorageFs(Protocol):
    async def read_text_file(self, path: str) -> str: ...

    async def read_text_lines(self, path: str, max_lines: int | None = None) -> list[str]: ...

    async def write_file(self, path: str, content: str | bytes) -> None: ...

    async def append_file(self, path: str, content: str | bytes) -> None: ...


class _PathJsonlStorageFs:
    # Paths are files on this machine: the storage locks them and reads their bytes itself.
    local_paths = True

    async def read_text_file(self, path: str) -> str:
        return await asyncio.to_thread(Path(path).read_text, encoding="utf-8")

    async def read_text_lines(self, path: str, max_lines: int | None = None) -> list[str]:
        return await asyncio.to_thread(read_head_lines, path, max_lines)

    async def write_file(self, path: str, content: str | bytes) -> None:
        def write() -> None:
            p = Path(path)
            p.parent.mkdir(parents=True, exist_ok=True)
            if isinstance(content, bytes):
                p.write_bytes(content)
            else:
                # newline="\n": the file has LF line ends on every system. Text mode alone
                # writes CRLF on Windows, and the pi v3 JSONL format is LF.
                p.write_text(content, encoding="utf-8", newline="\n")

        await asyncio.to_thread(write)

    async def append_file(self, path: str, content: str | bytes) -> None:
        def append() -> None:
            p = Path(path)
            p.parent.mkdir(parents=True, exist_ok=True)
            mode = "ab" if isinstance(content, bytes) else "a"
            # newline="\n": see write_file. An appended line has an LF end on Windows too.
            kwargs = {} if isinstance(content, bytes) else {"encoding": "utf-8", "newline": "\n"}
            with p.open(mode, **kwargs) as f:
                f.write(content)

        await asyncio.to_thread(append)


def _json_dumps(value: dict[str, Any]) -> str:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


@dataclass
class _FileState:
    """How much of a local session file this storage has taken in (read or written)."""

    consumed: int  # bytes
    newline_due: bool = False  # the taken-in bytes end inside a line: write "\n" first


def _is_local(fs: Any, file_path: str) -> bool:
    """Whether *file_path* is a file on this machine that the storage may lock and read itself.

    A relative path counts too (``PI_HOME=.pi``): the lock works on its absolute form."""
    return getattr(fs, "local_paths", False) is True


def _split_lines(text: str) -> list[str]:
    """The lines of a session file. Only "\\n" ends one (a "\\r" before it goes too).

    Not ``str.splitlines``: it also splits at U+2028, U+2029, "\\x85" and others, which
    ``json.dumps(ensure_ascii=False)`` writes as they are inside a string, so a message that holds
    one made its session file unreadable.
    """
    return [line.removesuffix("\r") for line in text.split("\n")]


def _whole_lines(data: bytes) -> tuple[list[str], int, bool]:
    """The lines of *data* that are whole, how many bytes they take, and whether the last one
    has no newline.

    A last line without its newline counts when it is a whole JSON object (a file that another
    program wrote without the final newline); otherwise it may still be growing, and waits.
    """
    end = data.rfind(b"\n") + 1
    lines = _split_lines(data[:end].decode("utf-8"))[:-1] if end else []
    tail = data[end:]
    if tail.strip():
        with contextlib.suppress(ValueError):
            if isinstance(json.loads(tail.decode("utf-8")), dict):
                return [*lines, tail.decode("utf-8")], len(data), True
    return lines, end, False


def _read_from(path: Path, offset: int) -> tuple[bytes, int] | None:
    """The bytes of *path* from *offset* on, and its size; ``None`` when it is shorter."""
    with path.open("rb") as f:
        size = os.fstat(f.fileno()).st_size
        if size < offset:
            return None
        f.seek(offset)
        return f.read(), size


def _invalid_session(file_path: str, message: str, cause: Exception | None = None) -> SessionError:
    return SessionError(
        "invalid_session", f"Invalid JSONL session file {file_path}: {message}", cause
    )


def _invalid_entry(
    file_path: str,
    line_number: int,
    message: str,
    cause: Exception | None = None,
) -> SessionError:
    return SessionError(
        "invalid_entry",
        f"Invalid JSONL session file {file_path}: line {line_number} {message}",
        cause,
    )


def _is_record(value: Any) -> bool:
    return isinstance(value, dict)


def _parse_header_line(line: str, file_path: str) -> dict[str, Any]:
    try:
        parsed = json.loads(line)
    except Exception as e:
        raise _invalid_session(file_path, "first line is not a valid session header", e) from e
    if not _is_record(parsed) or parsed.get("type") != "session":
        raise _invalid_session(file_path, "first line is not a valid session header")
    if parsed.get("version") != 3:
        raise _invalid_session(file_path, "unsupported session version")
    if not isinstance(parsed.get("id"), str) or not parsed["id"]:
        raise _invalid_session(file_path, "session header is missing id")
    if not isinstance(parsed.get("timestamp"), str) or not parsed["timestamp"]:
        raise _invalid_session(file_path, "session header is missing timestamp")
    if not isinstance(parsed.get("cwd"), str) or not parsed["cwd"]:
        raise _invalid_session(file_path, "session header is missing cwd")
    if parsed.get("parentSession") is not None and not isinstance(parsed["parentSession"], str):
        raise _invalid_session(file_path, "session header parentSession must be a string")
    return parsed


def _header_to_metadata(header: dict[str, Any], path: str) -> JsonlSessionMetadata:
    return JsonlSessionMetadata(
        id=header["id"],
        createdAt=header["timestamp"],
        cwd=header["cwd"],
        path=path,
        parentSessionPath=header.get("parentSession"),
    )


def new_session_header(
    *,
    cwd: str,
    session_id: str,
    parent_session_path: str | None = None,
    timestamp: str | None = None,
) -> dict[str, Any]:
    """The first line of a session file."""
    header: dict[str, Any] = {
        "type": "session",
        "version": 3,
        "id": session_id,
        "timestamp": timestamp if timestamp is not None else iso_now(),
        "cwd": cwd,
    }
    if parent_session_path is not None:
        header["parentSession"] = parent_session_path
    return header


def _format_approx_image_size(data: Any) -> str:
    if not isinstance(data, str) or not data:
        return ""
    stripped = data.strip()
    approx_bytes = (len(stripped.rstrip("=")) * 3) // 4
    if approx_bytes <= 0:
        return ""
    if approx_bytes >= 1024 * 1024:
        return f"~{approx_bytes / (1024 * 1024):.2f} MB"
    if approx_bytes >= 1024:
        return f"~{max(1, round(approx_bytes / 1024))} KB"
    return f"~{approx_bytes} B"


def _is_computer_use_tool_result(message: dict[str, Any]) -> bool:
    if message.get("role") != "toolResult":
        return False
    details = message.get("details")
    if isinstance(details, dict) and isinstance(details.get("computer_use"), dict):
        return True
    tool_name = message.get("toolName")
    return isinstance(tool_name, str) and tool_name.startswith("cua_")


def _computer_use_screenshot_placeholder(block: dict[str, Any]) -> str:
    mime = (
        str(block.get("mimeType") or block.get("mime_type") or "image/png").strip() or "image/png"
    )
    size = _format_approx_image_size(block.get("data"))
    meta = f"{mime}, {size}" if size else mime
    return (
        f"[Computer-use screenshot omitted from session history ({meta}); "
        "capture a fresh snapshot if needed.]"
    )


def _strip_computer_use_images_for_storage(data: dict[str, Any]) -> dict[str, Any]:
    """Replace base64 computer-use screenshots with compact text placeholders for JSONL storage.

    Returns a shallow copy without mutating in-memory session entries so the active turn loop
    can still pass recent screenshots to the model (bounded by ``max_screenshots_in_context``).
    User-attached images and non-computer-use tool results (such as ``read``) are untouched.
    """
    if data.get("type") != "message":
        return data
    message = data.get("message")
    if not isinstance(message, dict) or not _is_computer_use_tool_result(message):
        return data
    content = message.get("content")
    if not isinstance(content, list):
        return data
    if not any(isinstance(b, dict) and b.get("type") == "image" for b in content):
        return data
    new_content: list[Any] = []
    for block in content:
        if isinstance(block, dict) and block.get("type") == "image":
            new_content.append(
                {
                    "type": "text",
                    "text": _computer_use_screenshot_placeholder(block),
                }
            )
        else:
            new_content.append(block)
    new_message = dict(message)
    new_message["content"] = new_content
    copied = dict(data)
    copied["message"] = new_message
    return copied


def _entry_to_json(entry: SessionTreeEntry) -> str:
    data = _strip_computer_use_images_for_storage(entry.model_dump(exclude_none=True))
    # pi v3 entries always carry parentId, even for root entries where it is
    # null. Do not let exclude_none remove it.
    data["parentId"] = entry.parentId
    if isinstance(entry, LeafEntry):
        data["targetId"] = entry.targetId
    # Match pi's byte layout: JSON.stringify of pi's entry literals emits keys
    # in declaration order (type, id, parentId, timestamp, ...), while the
    # exclude_none workaround above appends parentId/targetId at the end for
    # null values. Rebuild in field order, unknown extra fields last.
    ordered = {name: data.pop(name) for name in type(entry).model_fields if name in data}
    ordered.update(data)
    return _json_dumps(ordered)


class JsonlSessionStorage:
    def __init__(
        self,
        fs: JsonlStorageFs,
        file_path: str,
        header: dict[str, Any],
        entries: list[SessionTreeEntry],
        leaf_id: str | None,
    ) -> None:
        self._fs = fs
        self._file_path = file_path
        self._metadata = _header_to_metadata(header, file_path)
        self._entries = entries
        self._by_id = {entry.id: entry for entry in entries}
        self._labels_by_id: dict[str, str] = {}
        for entry in entries:
            _update_label_cache(self._labels_by_id, entry)
        self._current_leaf_id = leaf_id
        # Set for a file on this machine: what of it this storage has taken in.
        self._state: _FileState | None = None
        self._lines_read = 1 + len(entries)  # for the line number in an error of ``sync``

    @staticmethod
    def parse_header_line(line: str, file_path: str) -> dict[str, Any]:
        return _parse_header_line(line, file_path)

    @staticmethod
    def parse_entry_line(line: str, file_path: str, line_number: int) -> SessionTreeEntry:
        try:
            parsed = json.loads(line)
        except Exception as e:
            raise _invalid_entry(file_path, line_number, "is not valid JSON", e) from e
        if not _is_record(parsed):
            raise _invalid_entry(file_path, line_number, "is not a valid session entry")
        if not isinstance(parsed.get("type"), str):
            raise _invalid_entry(file_path, line_number, "is missing entry type")
        if not isinstance(parsed.get("id"), str) or not parsed["id"]:
            raise _invalid_entry(file_path, line_number, "is missing entry id")
        if parsed.get("parentId") is not None and not isinstance(parsed["parentId"], str):
            raise _invalid_entry(file_path, line_number, "has invalid parentId")
        if not isinstance(parsed.get("timestamp"), str) or not parsed["timestamp"]:
            raise _invalid_entry(file_path, line_number, "is missing timestamp")
        if (
            parsed["type"] == "leaf"
            and parsed.get("targetId") is not None
            and not isinstance(parsed["targetId"], str)
        ):
            raise _invalid_entry(file_path, line_number, "has invalid targetId")
        try:
            return SessionTreeEntryAdapter.validate_python(parsed)
        except Exception:
            # pi only validates the base fields above and accepts any entry type,
            # so files written by newer pi versions (or other implementations)
            # must stay readable. Keep the raw fields on a base entry; replay
            # ignores it and extra="allow" preserves it on write-back.
            return SessionTreeEntryBase.model_validate(parsed)

    @classmethod
    async def open(
        cls,
        fs: JsonlStorageFs,
        file_path: str,
    ) -> JsonlSessionStorage:
        state: _FileState | None = None
        if _is_local(fs, file_path):
            # The bytes, so that what was taken in is exact; a line still being written waits.
            raw = await asyncio.to_thread(Path(file_path).read_bytes)
            texts, used, open_end = _whole_lines(raw)
            state = _FileState(consumed=used, newline_due=open_end)
        else:
            texts = _split_lines(await fs.read_text_file(file_path))
        lines = [line for line in texts if line.strip()]
        if not lines:
            raise _invalid_session(file_path, "missing session header")
        header = _parse_header_line(lines[0], file_path)
        entries: list[SessionTreeEntry] = []
        leaf_id: str | None = None
        for index, line in enumerate(lines[1:], start=2):
            entry = cls.parse_entry_line(line, file_path, index)
            entries.append(entry)
            leaf_id = _leaf_id_after_entry(entry)
        storage = cls(fs, file_path, header, entries, leaf_id)
        storage._state = state
        return storage

    @classmethod
    async def open_path(cls, file_path: str | Path) -> JsonlSessionStorage:
        return await cls.open(_PathJsonlStorageFs(), str(file_path))

    @classmethod
    async def create(
        cls,
        fs: JsonlStorageFs,
        file_path: str,
        *,
        cwd: str,
        session_id: str,
        parent_session_path: str | None = None,
    ) -> JsonlSessionStorage:
        header = new_session_header(
            cwd=cwd, session_id=session_id, parent_session_path=parent_session_path
        )
        await fs.write_file(file_path, f"{_json_dumps(header)}\n")
        storage = cls(fs, file_path, header, [], None)
        if _is_local(fs, file_path):
            storage._state = _FileState(consumed=os.stat(file_path).st_size)
        return storage

    @classmethod
    async def create_path(
        cls,
        file_path: str | Path,
        *,
        cwd: str,
        session_id: str,
        parent_session_path: str | None = None,
    ) -> JsonlSessionStorage:
        return await cls.create(
            _PathJsonlStorageFs(),
            str(file_path),
            cwd=cwd,
            session_id=session_id,
            parent_session_path=parent_session_path,
        )

    async def get_metadata(self) -> JsonlSessionMetadata:
        return self._metadata

    async def get_leaf_id(self) -> str | None:
        if self._current_leaf_id is not None and self._current_leaf_id not in self._by_id:
            raise SessionError("invalid_session", f"Entry {self._current_leaf_id} not found")
        return self._current_leaf_id

    async def set_leaf_id(self, leaf_id: str | None) -> None:
        if leaf_id is not None and leaf_id not in self._by_id:
            raise SessionError("not_found", f"Entry {leaf_id} not found")
        entry = LeafEntry(
            id=_generate_entry_id(self._by_id),
            parentId=self._current_leaf_id,
            timestamp=iso_now(),
            targetId=leaf_id,
        )
        await self.append_entry(entry)
        self._current_leaf_id = leaf_id

    async def create_entry_id(self) -> str:
        return _generate_entry_id(self._by_id)

    async def append_entry(self, entry: SessionTreeEntry) -> None:
        if entry.id in self._by_id:
            raise SessionError("invalid_entry", f"Duplicate entry id {entry.id}")
        line = f"{_entry_to_json(entry)}\n"
        state = self._state
        if state is None:
            await self._fs.append_file(self._file_path, line)
        else:
            async with self.hold():
                self._ensure_current(state)
                if state.newline_due:
                    line = "\n" + line
                await self._fs.append_file(self._file_path, line)
                state.consumed = os.stat(self._file_path).st_size
                state.newline_due = False
        self._record(entry)

    # -- one writer at a time --------------------------------------------------------------------

    def hold(
        self, *, wait: float = WRITE_WAIT_SECONDS
    ) -> contextlib.AbstractAsyncContextManager[None]:
        """Hold the file for writing (``file_lock.hold``), waiting up to *wait* seconds.

        Nothing to hold for a file that is not on this machine, or not written yet.
        """
        if self._state is None:
            return contextlib.nullcontext()
        return file_lock.hold(self._file_path, wait=wait)

    async def sync(self) -> list[SessionTreeEntry]:
        """Take in the whole lines that another process appended since this storage last read or
        wrote the file; their entries back, in file order. Call it holding the file (``hold``),
        so no writer of this version is in the middle of a line."""
        state = self._state
        if state is None:
            return []
        read = await asyncio.to_thread(_read_from, Path(self._file_path), state.consumed)
        if read is None:
            return await self._reload()
        data, _ = read
        if not data:
            return []
        texts, used, open_end = _whole_lines(data)
        new: list[SessionTreeEntry] = []
        for text in texts:
            self._lines_read += 1
            if not text.strip():
                continue
            entry = self.parse_entry_line(text, self._file_path, self._lines_read)
            if entry.id in self._by_id:
                continue
            self._record(entry)
            new.append(entry)
        if used:
            state.consumed += used
            state.newline_due = open_end
        return new

    async def _reload(self) -> list[SessionTreeEntry]:
        """The file is shorter than what was taken in: it was replaced. Read all of it again."""
        fresh = await JsonlSessionStorage.open(self._fs, self._file_path)
        known = set(self._by_id)
        self._entries, self._by_id = fresh._entries, fresh._by_id
        self._labels_by_id, self._current_leaf_id = fresh._labels_by_id, fresh._current_leaf_id
        self._state, self._lines_read = fresh._state, fresh._lines_read
        return [entry for entry in self._entries if entry.id not in known]

    def _ensure_current(self, state: _FileState) -> None:
        """Refuse to append to a file that changed since it was taken in: it would fork."""
        try:
            size = os.stat(self._file_path).st_size
        except FileNotFoundError:
            raise SessionError(
                "not_found", f"Session file {self._file_path} is gone (deleted meanwhile?)"
            ) from None
        if size == state.consumed:
            return
        if size > state.consumed:
            read = _read_from(Path(self._file_path), state.consumed)
            rest = read[0] if read is not None else b""
            if rest and b"\n" not in rest:
                raise SessionError(
                    "invalid_session",
                    f"Session file {self._file_path} ends with an unfinished line ({len(rest)} "
                    "bytes: a write that was cut off). Nothing is appended to it until that "
                    "line is removed.",
                )
        raise SessionError(
            "changed_elsewhere",
            f"Session file {self._file_path} changed after this process read it (another "
            "process wrote to it); it has to be read again before anything is appended",
        )

    def _record(self, entry: SessionTreeEntry) -> None:
        """Take the entry into the in-memory state (the file is the caller's business)."""
        self._entries.append(entry)
        self._by_id[entry.id] = entry
        if isinstance(entry, LabelEntry):
            _update_label_cache(self._labels_by_id, entry)
        self._current_leaf_id = _leaf_id_after_entry(entry)

    async def get_entry(self, id: str) -> SessionTreeEntry | None:
        return self._by_id.get(id)

    async def find_entries(self, type_: str) -> list[SessionTreeEntry]:
        return [entry for entry in self._entries if entry.type == type_]

    async def get_label(self, id: str) -> str | None:
        return self._labels_by_id.get(id)

    async def get_path_to_root(self, leaf_id: str | None) -> list[SessionTreeEntry]:
        if leaf_id is None:
            return []
        path: list[SessionTreeEntry] = []
        current = self._by_id.get(leaf_id)
        if current is None:
            raise SessionError("not_found", f"Entry {leaf_id} not found")
        while current is not None:
            path.insert(0, current)
            if current.parentId is None:
                break
            parent = self._by_id.get(current.parentId)
            if parent is None:
                raise SessionError("invalid_session", f"Entry {current.parentId} not found")
            current = parent
        return path

    async def get_entries(self) -> list[SessionTreeEntry]:
        return list(self._entries)


class DeferredJsonlSessionStorage(JsonlSessionStorage):
    """A session whose file is written with its first message, not when the session is made.

    A session that nobody wrote to leaves nothing on disk: no file to list, to resume or to
    carry an id. Until the first ``message`` entry arrives, ``append_entry`` holds every entry
    (a model change, a label, a leaf move, a custom entry) in memory. The first ``message``
    entry writes the header, the held entries and itself in one go. After that, each entry is
    appended as in ``JsonlSessionStorage``.

    The write comes before the entry is recorded. If it fails, the entry is not in the session,
    and the next message tries the whole write again.
    """

    def __init__(self, fs: JsonlStorageFs, file_path: str, header: dict[str, Any]) -> None:
        super().__init__(fs, file_path, header, [], None)
        self._header = header
        self._written = False
        # One writer at a time: two first messages must not both write the whole file, and the
        # entries must reach the file in the order they were recorded.
        self._lock = asyncio.Lock()
        # The holds (``hold``) that began before the file existed; the first write takes the
        # file's lock for each of them, to their end.
        self._waiting_holds: list[tuple[contextlib.AsyncExitStack, float]] = []

    def hold(
        self, *, wait: float = WRITE_WAIT_SECONDS
    ) -> contextlib.AbstractAsyncContextManager[None]:
        """As ``JsonlSessionStorage.hold``, and before the first message too.

        No file, nothing to lock yet, and a blank session leaves nothing on disk (no lock file
        either). The first message that is written takes the lock, and the hold keeps it to its
        end: the first turn of a new chat holds the file like every later one (review of PR 158,
        finding 7)."""
        if self._state is not None or not _is_local(self._fs, self._file_path):
            return super().hold(wait=wait)
        return self._hold_from_first_write(wait)

    @contextlib.asynccontextmanager
    async def _hold_from_first_write(self, wait: float) -> AsyncIterator[None]:
        async with contextlib.AsyncExitStack() as stack:
            waiting = (stack, wait)
            self._waiting_holds.append(waiting)
            try:
                yield
            finally:
                self._waiting_holds.remove(waiting)

    @property
    def written(self) -> bool:
        """Whether the file exists, that is, whether a message has been recorded."""
        return self._written

    async def append_entry(self, entry: SessionTreeEntry) -> None:
        async with self._lock:
            if self._written:
                await super().append_entry(entry)
                return
            if entry.id in self._by_id:
                raise SessionError("invalid_entry", f"Duplicate entry id {entry.id}")
            if entry.type == "message":
                await self._write_file_with(entry)
            self._record(entry)

    async def _write_file_with(self, first_message: SessionTreeEntry) -> None:
        if self._waiting_holds and _is_local(self._fs, self._file_path):
            for stack, wait in self._waiting_holds:
                await stack.enter_async_context(file_lock.hold(self._file_path, wait=wait))
        lines = [
            _json_dumps(self._header),
            *(_entry_to_json(held) for held in self._entries),
            _entry_to_json(first_message),
        ]
        await self._fs.write_file(self._file_path, "\n".join(lines) + "\n")
        self._written = True
        if _is_local(self._fs, self._file_path):
            # From now on the file is shared like any other: one writer at a time.
            self._state = _FileState(consumed=os.stat(self._file_path).st_size)


async def load_jsonl_session_metadata(
    fs: JsonlStorageFs,
    file_path: str,
) -> JsonlSessionMetadata:
    lines = await fs.read_text_lines(file_path, max_lines=1)
    line = lines[0] if lines else ""
    if line.strip():
        return _header_to_metadata(_parse_header_line(line, file_path), file_path)
    raise _invalid_session(file_path, "missing session header")
