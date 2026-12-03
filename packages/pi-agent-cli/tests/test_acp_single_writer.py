"""One writer at a time for a chat, over the wire (register item X11; audit item RM-12).

Real agent processes over ACP stdio, with the mock LLM. The "other process" is the test process
itself where it holds the session file or appends to it as another writer would, and a second
agent process where two agents take turns on one chat. The storage side is covered in
``packages/pi-agent-harness/tests/test_session_single_writer.py``. Set
``PI_ACP_CONTRACT_COMMAND`` to run the same checks against another agent (``pi-rust``), as in
``test_acp_stdio_contract.py``.
"""

from __future__ import annotations

import asyncio
import os
import shlex
import subprocess
import sys
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

import pytest
from acp import PROTOCOL_VERSION, RequestError, spawn_agent_process, text_block
from acp.client.connection import ClientSideConnection
from acp.schema import DeniedOutcome, Implementation, RequestPermissionResponse

from pi_agent_harness.session import JsonlSessionStorage, Session, file_lock
from pi_agent_harness.types import MessageEntry

pytestmark = pytest.mark.asyncio

WIRE_TIMEOUT = 60.0


class Client:
    def __init__(self) -> None:
        self.updates: list[Any] = []

    async def session_update(self, session_id: str, update: Any, **kwargs: Any) -> None:
        self.updates.append(update)

    async def request_permission(self, **kwargs: Any) -> RequestPermissionResponse:
        return RequestPermissionResponse(outcome=DeniedOutcome(outcome="cancelled"))

    def synced(self) -> list[tuple[str, str]]:
        """(kind, text) of the updates that replay what another process wrote."""
        out = []
        for update in self.updates:
            meta = getattr(update, "field_meta", None) or {}
            if meta.get("pi/synced") is True:
                assert meta.get("isReplay") is True, "a synced update is history (X5)"
                text = getattr(getattr(update, "content", None), "text", "")
                out.append((update.session_update, text))
        return out


def _agent_command() -> list[str]:
    override = os.environ.get("PI_ACP_CONTRACT_COMMAND")
    if not override:
        return [sys.executable, "-m", "pi_agent_cli"]
    return shlex.split(override, posix=(os.name != "nt"))


@asynccontextmanager
async def agent(
    home: Path, name: str = "test-client", command: list[str] | None = None
) -> AsyncIterator[tuple[Any, Client]]:
    client = Client()
    async with spawn_agent_process(
        client,
        *(command or _agent_command()),
        env={**os.environ, "PI_HOME": str(home), "PI_USE_MOCK": "1"},
        cwd=home,
        transport_kwargs={"stderr": subprocess.DEVNULL, "shutdown_timeout": 10.0},
    ) as (conn, _process):
        await wire(
            conn.initialize(
                protocol_version=PROTOCOL_VERSION,
                client_info=Implementation(name=name, version="1.0"),
            )
        )
        yield conn, client


async def wire(awaitable: Any) -> Any:
    return await asyncio.wait_for(awaitable, WIRE_TIMEOUT)


async def prompt(conn: ClientSideConnection, session_id: str, text: str) -> Any:
    return await wire(conn.prompt(session_id=session_id, prompt=[text_block(text)]))


def session_file(home: Path) -> Path:
    (path,) = (home / "sessions").glob("*.jsonl")
    return path


async def user_texts_on_the_path(path: Path) -> list[str]:
    reader = await JsonlSessionStorage.open_path(path)
    chain = await reader.get_path_to_root(await reader.get_leaf_id())
    texts = []
    for entry in chain:
        if isinstance(entry, MessageEntry) and entry.message.get("role") == "user":
            content = entry.message["content"]
            texts.append(content if isinstance(content, str) else content[0]["text"])
    return texts


@asynccontextmanager
async def held_here(path: Path) -> AsyncIterator[None]:
    """The test process holds the chat, as another zycode process in a turn would."""
    file_lock.set_holder(client="other-window 9.9")
    try:
        async with file_lock.hold(path, wait=0):
            yield
    finally:
        file_lock.set_holder()


async def test_a_prompt_while_another_process_writes_the_chat_is_refused_and_says_who(
    tmp_path: Path,
):
    async with agent(tmp_path) as (conn, _client):
        session = await wire(conn.new_session(cwd=str(tmp_path), mcp_servers=[]))
        await prompt(conn, session.session_id, "first")
        path = session_file(tmp_path)
        async with held_here(path):
            with pytest.raises(RequestError) as refused:
                await prompt(conn, session.session_id, "second")
        await prompt(conn, session.session_id, "third")  # free again: the turn runs
    assert refused.value.code == -32602
    assert refused.value.data["reason"] == "session_in_use"
    assert refused.value.data["holder"]["client"] == "other-window 9.9"
    assert refused.value.data["holder"]["pid"] == os.getpid()
    assert "in use in another zycode process" in str(refused.value)
    assert await user_texts_on_the_path(path) == ["first", "third"]


async def test_what_another_process_wrote_is_replayed_before_the_next_turn(tmp_path: Path):
    async with agent(tmp_path) as (conn, client):
        session = await wire(conn.new_session(cwd=str(tmp_path), mcp_servers=[]))
        await prompt(conn, session.session_id, "first")
        path = session_file(tmp_path)
        elsewhere = Session(await JsonlSessionStorage.open_path(path))
        await elsewhere.append_message(
            {"role": "user", "content": "from the editor", "timestamp": 0}
        )
        client.updates.clear()
        await prompt(conn, session.session_id, "second")
    assert client.synced() == [("user_message_chunk", "from the editor")]
    first_live = next(
        i
        for i, update in enumerate(client.updates)
        if not (getattr(update, "field_meta", None) or {}).get("isReplay")
    )
    assert all(
        (getattr(update, "field_meta", None) or {}).get("pi/synced")
        for update in client.updates[:first_live]
    ), "the history comes before the turn's own updates"
    assert await user_texts_on_the_path(path) == ["first", "from the editor", "second"]


async def test_two_agents_on_one_chat_take_turns_without_forking(tmp_path: Path):
    # The audit's reproduction (§8.4), with two real agents: before, the second writer's
    # message hung off the same parent as the first one's, and a reload lost one of them.
    async with agent(tmp_path, "editor") as (editor, editor_client):
        session = await wire(editor.new_session(cwd=str(tmp_path), mcp_servers=[]))
        sid = session.session_id
        await prompt(editor, sid, "from the editor")
        async with agent(tmp_path, "chat") as (chat, chat_client):
            await wire(chat.load_session(cwd=str(tmp_path), session_id=sid, mcp_servers=[]))
            await prompt(chat, sid, "from the chat")
            editor_client.updates.clear()
            await prompt(editor, sid, "the editor again")
            await prompt(chat, sid, "the chat again")
    assert editor_client.synced()[0] == ("user_message_chunk", "from the chat")
    assert ("user_message_chunk", "the editor again") in chat_client.synced()
    assert await user_texts_on_the_path(session_file(tmp_path)) == [
        "from the editor",
        "from the chat",
        "the editor again",
        "the chat again",
    ]


@pytest.mark.skipif(
    not os.environ.get("PI_ACP_CONTRACT_COMMAND"),
    reason="needs a second agent (PI_ACP_CONTRACT_COMMAND)",
)
async def test_the_other_agent_and_pi_python_on_one_chat_take_turns(tmp_path: Path):
    # The two implementations share the lock and the file: each takes in what the other wrote.
    python = [sys.executable, "-m", "pi_agent_cli"]
    async with agent(tmp_path, "other") as (other, other_client):
        session = await wire(other.new_session(cwd=str(tmp_path), mcp_servers=[]))
        sid = session.session_id
        await prompt(other, sid, "from the other agent")
        async with agent(tmp_path, "python", command=python) as (py, py_client):
            await wire(py.load_session(cwd=str(tmp_path), session_id=sid, mcp_servers=[]))
            await prompt(py, sid, "from pi-python")
            other_client.updates.clear()
            await prompt(other, sid, "the other agent again")
            path = session_file(tmp_path)
            async with held_here(path):
                with pytest.raises(RequestError) as refused:
                    await prompt(other, sid, "refused")
            await prompt(py, sid, "pi-python again")
    assert refused.value.data["reason"] == "session_in_use"
    assert other_client.synced()[0] == ("user_message_chunk", "from pi-python")
    assert ("user_message_chunk", "the other agent again") in py_client.synced()
    assert await user_texts_on_the_path(session_file(tmp_path)) == [
        "from the other agent",
        "from pi-python",
        "the other agent again",
        "pi-python again",
    ]


async def test_deleting_a_chat_that_another_process_writes_is_refused(tmp_path: Path):
    async with agent(tmp_path) as (conn, _client):
        session = await wire(conn.new_session(cwd=str(tmp_path), mcp_servers=[]))
        await prompt(conn, session.session_id, "first")
        path = session_file(tmp_path)
        async with held_here(path):
            with pytest.raises(RequestError) as refused:
                await wire(conn.ext_method("pi/session/delete", {"sessionId": session.session_id}))
            assert path.exists()
        assert refused.value.data["reason"] == "session_in_use"
        await wire(conn.ext_method("pi/session/delete", {"sessionId": session.session_id}))
    assert not path.exists()
    assert not file_lock.lock_path(path).exists()
