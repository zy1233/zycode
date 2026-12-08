"""One writer at a time for a session file (``session.file_lock``; audit item RM-12).

The audit reproduced (§8.4) that two storages that append to one session file fork its tree
without a word: each takes the parent of its entry from its own memory. Here a write first takes
in what the other wrote; a raw append to a file that changed under it is refused; and another
process that holds the file makes a write wait, then refuses it. Where the lock is the point,
the other process is a real one (a child Python). Two storages of the test process stand in for
two processes elsewhere: that is what the size check sees.
"""

from __future__ import annotations

import contextlib
import json
import os
import signal
import subprocess
import sys
import textwrap
import time
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path

import pytest

from pi_agent_core.tests.mock_stream import mock_text_stream
from pi_agent_core.types import Model
from pi_agent_harness import AgentHarness, AgentHarnessError, JsonlSessionRepo, Session
from pi_agent_harness.session import JsonlSessionStorage, file_lock
from pi_agent_harness.session.file_lock import SessionBusyError
from pi_agent_harness.session.session import iso_now
from pi_agent_harness.types import MessageEntry, SessionError


def _user(text: str) -> dict:
    return {"role": "user", "content": text, "timestamp": 0}


async def _new_session(path: Path) -> Session:
    storage = await JsonlSessionStorage.create_path(path, cwd=str(path.parent), session_id="s1")
    return Session(storage)


async def _opened(path: Path) -> Session:
    return Session(await JsonlSessionStorage.open_path(path))


async def _user_texts_on_the_path(path: Path) -> list[str]:
    """The user messages from the root to the leaf, as a fresh reader of the file sees them."""
    reader = await JsonlSessionStorage.open_path(path)
    chain = await reader.get_path_to_root(await reader.get_leaf_id())
    texts = []
    for entry in chain:
        if isinstance(entry, MessageEntry) and entry.message.get("role") == "user":
            content = entry.message["content"]
            texts.append(content if isinstance(content, str) else content[0]["text"])
    return texts


# -- two writers, one file ----------------------------------------------------------------------


async def test_two_writers_continue_each_other_instead_of_forking(tmp_path: Path):
    path = tmp_path / "s.jsonl"
    await (await _new_session(path)).append_message(_user("first message"))
    editor = await _opened(path)  # an editor's own agent, say
    chat = await _opened(path)  # the chat gateway's agent
    from_editor = await editor.append_message(_user("from the editor"))
    from_chat = await chat.append_message(_user("from the chat"))
    assert (await chat.get_entry(from_chat)).parentId == from_editor, "it took that one in first"
    assert await _user_texts_on_the_path(path) == [
        "first message",
        "from the editor",
        "from the chat",
    ]


async def test_a_raw_append_to_a_file_that_changed_is_refused(tmp_path: Path):
    path = tmp_path / "s.jsonl"
    await (await _new_session(path)).append_message(_user("one"))
    a = await JsonlSessionStorage.open_path(path)
    b = await JsonlSessionStorage.open_path(path)
    await Session(a).append_message(_user("from A"))
    stale = MessageEntry(
        id=await b.create_entry_id(),
        parentId=await b.get_leaf_id(),  # B's leaf is behind the file
        timestamp=iso_now(),
        message=_user("from B"),
    )
    with pytest.raises(SessionError) as refused:
        await b.append_entry(stale)
    assert refused.value.code == "changed_elsewhere"
    assert await _user_texts_on_the_path(path) == ["one", "from A"], "nothing was written"
    taken = await b.sync()  # what Session.writing does before a write
    assert [entry.message["content"] for entry in taken] == ["from A"]


async def test_sync_takes_in_the_entries_another_writer_appended(tmp_path: Path):
    path = tmp_path / "s.jsonl"
    await (await _new_session(path)).append_message(_user("one"))
    reader = await JsonlSessionStorage.open_path(path)
    writer = await _opened(path)
    written = await writer.append_message(_user("two"))
    taken = await reader.sync()
    assert [entry.id for entry in taken] == [written]
    assert await reader.get_leaf_id() == written
    assert await reader.sync() == [], "nothing new the second time"


async def test_a_line_that_is_still_being_written_waits_for_the_next_read(tmp_path: Path):
    path = tmp_path / "s.jsonl"
    session = await _new_session(path)
    first = await session.append_message(_user("one"))
    line = json.dumps(
        {
            "type": "message",
            "id": "a1b2c3d4",
            "parentId": first,
            "timestamp": iso_now(),
            "message": _user("two"),
        }
    )
    with path.open("a", encoding="utf-8") as f:
        f.write(line[:20])  # a writer elsewhere, in the middle of its line
    reader = await JsonlSessionStorage.open_path(path)  # an open never fails on such a line
    assert await reader.get_leaf_id() == first
    assert await reader.sync() == []
    with path.open("a", encoding="utf-8") as f:
        f.write(line[20:] + "\n")
    assert [entry.id for entry in await reader.sync()] == ["a1b2c3d4"]


async def test_an_unfinished_line_that_nobody_writes_stops_appends(tmp_path: Path):
    # A writer that was killed in the middle of a line: appending after it would make one bad
    # line of two. Nothing is appended; the error says why.
    path = tmp_path / "s.jsonl"
    session = await _new_session(path)
    await session.append_message(_user("one"))
    with path.open("a", encoding="utf-8") as f:
        f.write('{"type":"message","id":"cut')
    with pytest.raises(SessionError, match="unfinished line"):
        await session.append_message(_user("two"))


async def test_a_message_with_a_line_separator_keeps_its_file_readable(tmp_path: Path):
    # ``str.splitlines`` also splits at U+2028, which JSON writes as it is inside a string.
    text = "one" + chr(0x2028) + "two" + chr(0x2029) + "three\x85four"
    path = tmp_path / "s.jsonl"
    await (await _new_session(path)).append_message(_user(text))
    assert await _user_texts_on_the_path(path) == [text]


# -- another process ----------------------------------------------------------------------------

_HOLDER = textwrap.dedent(
    """
    import asyncio, os, sys
    from pi_agent_harness.session import file_lock

    async def main():
        file_lock.set_holder(client="other-client 1.0")
        async with file_lock.hold(sys.argv[1], wait=5):
            print("held", os.getpid(), flush=True)
            sys.stdin.readline()

    asyncio.run(main())
    """
)

_TRY = textwrap.dedent(
    """
    import asyncio, sys
    from pi_agent_harness.session import file_lock
    from pi_agent_harness.session.file_lock import SessionBusyError

    async def main():
        try:
            async with file_lock.hold(sys.argv[1], wait=0):
                print("got")
        except SessionBusyError:
            print("busy")

    asyncio.run(main())
    """
)


@dataclass
class _Holder:
    """The other process that holds the file.

    ``pid`` is the pid that the process reports itself, and that the lock file records. It is not
    always ``process.pid``: on Windows the ``python.exe`` of a venv can be a launcher that starts
    the real interpreter as its child. Then ``Popen.pid`` is the pid of the launcher, and
    ``Popen.kill()`` leaves the real holder alive.
    """

    process: subprocess.Popen[str]
    pid: int

    def kill(self) -> None:
        """Kill the holder at once, so that no clean-up runs. Then wait for its launcher."""
        os.kill(self.pid, getattr(signal, "SIGKILL", signal.SIGTERM))  # Windows: TerminateProcess
        self.process.wait(30)


@contextlib.contextmanager
def _held_by_another_process(path: Path) -> Iterator[_Holder]:
    child = subprocess.Popen(
        [sys.executable, "-c", _HOLDER, str(path)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )
    try:
        assert child.stdout is not None
        word, _, pid = child.stdout.readline().strip().partition(" ")
        assert word == "held"
        yield _Holder(child, int(pid))
    finally:
        if child.stdin is not None:
            child.stdin.close()  # EOF on its stdin ends the holder, if it still lives
        child.wait(30)


def _another_process_tries(path: Path) -> str:
    done = subprocess.run(
        [sys.executable, "-c", _TRY, str(path)], capture_output=True, text=True, timeout=60
    )
    return done.stdout.strip()


async def test_another_process_that_holds_the_file_makes_a_write_wait_then_refuses_it(
    tmp_path: Path,
):
    path = tmp_path / "s.jsonl"
    session = await _new_session(path)
    await session.append_message(_user("one"))
    with _held_by_another_process(path) as other:
        started = time.monotonic()
        with pytest.raises(SessionBusyError) as busy:
            async with session.writing(wait=0.3):
                pass
        assert time.monotonic() - started >= 0.3
        assert busy.value.code == "busy_elsewhere"
        assert busy.value.holder is not None
        assert busy.value.holder["pid"] == other.pid
        assert busy.value.holder["client"] == "other-client 1.0"
        assert f"pid {other.pid}" in str(busy.value)
    await session.append_message(_user("two"))  # the other process is gone: free again
    assert await _user_texts_on_the_path(path) == ["one", "two"]


async def test_the_lock_of_a_killed_process_is_free_at_once(tmp_path: Path):
    path = tmp_path / "s.jsonl"
    session = await _new_session(path)
    with _held_by_another_process(path) as other:
        other.kill()  # no clean-up runs: the operating system lets go of the lock
        async with session.writing(wait=0):
            pass


async def test_the_lock_is_re_entrant_inside_a_process_and_held_against_others(tmp_path: Path):
    path = tmp_path / "s.jsonl"
    await _new_session(path)
    async with file_lock.hold(path, wait=0):
        async with file_lock.hold(path, wait=0):
            assert _another_process_tries(path) == "busy"
        assert _another_process_tries(path) == "busy", "the outer hold still holds"
    assert _another_process_tries(path) == "got"


async def test_the_lock_files_are_out_of_the_sessions_folder_and_go_with_the_session(
    tmp_path: Path,
):
    repo = JsonlSessionRepo(tmp_path)
    session = await repo.create({"cwd": str(tmp_path)})
    await session.append_message(_user("one"))
    metadata = await session.get_metadata()
    lock = file_lock.lock_path(metadata.path)
    assert lock.parent == tmp_path / ".locks" and lock.exists()
    assert [m.id for m in await repo.list()] == [metadata.id], "the lock is not a session"
    await repo.delete(metadata)
    assert not Path(metadata.path).exists() and not lock.exists()


async def test_the_first_turn_of_a_new_chat_holds_the_file_to_its_end(tmp_path: Path):
    """A deferred session has no file before its first message; the hold that began before it
    takes the lock with that first write, not only for the write (review of PR 158, finding 7).
    """
    repo = JsonlSessionRepo(tmp_path)
    session = await repo.create({"cwd": str(tmp_path), "deferred": True})
    path = Path((await session.get_metadata()).path)
    async with session.writing():
        assert not path.exists() and not file_lock.lock_path(path).exists(), "nothing on disk yet"
        await session.append_message(_user("first"))
        assert _another_process_tries(path) == "busy", "the turn holds the file"
        await session.append_message(_user("second"))
        assert _another_process_tries(path) == "busy"
    assert _another_process_tries(path) == "got"
    assert await _user_texts_on_the_path(path) == ["first", "second"]


async def test_a_blank_new_chat_leaves_no_lock_file(tmp_path: Path):
    repo = JsonlSessionRepo(tmp_path)
    session = await repo.create({"cwd": str(tmp_path), "deferred": True})
    async with session.writing():
        pass
    assert not (tmp_path / ".locks").exists()


async def test_a_relative_sessions_folder_is_locked_too(tmp_path: Path, monkeypatch):
    """``PI_HOME=.pi`` gives relative paths: the lock must not turn off (finding 20)."""
    monkeypatch.chdir(tmp_path)
    path = Path("s.jsonl")
    session = await _new_session(path)
    await session.append_message(_user("one"))
    async with session.writing():
        assert _another_process_tries(tmp_path / "s.jsonl") == "busy"


# -- a turn -------------------------------------------------------------------------------------


def _harness(session: Session) -> AgentHarness:
    return AgentHarness(
        session=session, model=Model(provider="mock", model_id="m1"), stream_fn=mock_text_stream
    )


async def test_a_turn_takes_in_what_another_process_wrote_and_says_so_first(tmp_path: Path):
    path = tmp_path / "s.jsonl"
    harness = _harness(await _new_session(path))
    await harness.prompt("hello")
    await (await _opened(path)).append_message(_user("written elsewhere"))
    events: list = []
    harness.subscribe(lambda event, signal=None: events.append(event))
    await harness.prompt("and here")
    synced = [event for event in events if event.type == "session_sync"]
    assert len(synced) == 1 and synced[0].entries == 1
    assert [message.content for message in synced[0].messages] == ["written elsewhere"]
    first_start = next(i for i, event in enumerate(events) if event.type == "message_start")
    assert events.index(synced[0]) < first_start, "said before the turn writes anything"
    assert await _user_texts_on_the_path(path) == ["hello", "written elsewhere", "and here"]


async def test_a_turn_while_another_process_writes_is_refused_and_the_harness_stays_usable(
    tmp_path: Path,
):
    path = tmp_path / "s.jsonl"
    harness = _harness(await _new_session(path))
    with _held_by_another_process(path):
        with pytest.raises(AgentHarnessError) as busy:
            await harness.prompt("hello")
        assert busy.value.code == "busy_elsewhere"
        assert harness.phase == "idle"
    await harness.prompt("hello")
    assert await _user_texts_on_the_path(path) == ["hello"]
