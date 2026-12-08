"""The WeCom adapter with the real SDK, against a fake WeCom server on this machine.

``test_chat_wecom.py`` uses a fake SDK client. This file runs the real one (``aibot``) over a
real socket to a server that speaks the frames of the long connection (``aibot_subscribe``, its
answer, ``aibot_msg_callback``, the acknowledgement of each reply), and it ends the connection in
the ways that a real one ends. SDK 1.0.2 does not recover from two of them by itself (checked on
Windows, 2026-12-03, with the fake server): after a normal close (code 1001) it stays down and
says nothing, and after an abrupt end its receive loop stops with an exception at the first
failed reconnect, because nothing listens to its ``error`` event. These tests are the proof that
the adapter does recover.

What they cannot show: how the real platform behaves. Its refusal of a wrong Secret (the error
text, and the socket that stays open) was probed once against ``wss://openws.work.weixin.qq.com``
with a fake Secret; the rest is the docs and the SDK source.
"""

from __future__ import annotations

import asyncio
import json
import logging
import os
import ssl

import pytest

pytest.importorskip("aibot")
pytest.importorskip("websockets.asyncio.server")  # websockets 13 or later

import aibot.ws
import websockets
from websockets.asyncio.server import serve

from pi_chat_gateway.config import PlatformConfig
from pi_chat_gateway.platforms import wecom
from pi_chat_gateway.platforms.base import Chat
from pi_chat_gateway.platforms.wecom import WeComAdapter
from pi_chat_gateway.render.cards import Card

BOT_ID, SECRET = "aibFAKEBOT", "FAKE-SECRET"
REFUSED = 853000  # the code of the platform for "invalid bot_id or secret"


class FakeWeCom:
    """A smart-bot server: it answers the sign-in, acknowledges every other frame, and keeps the
    frames that the adapter sent. A test ends a connection in the way that it wants to test."""

    def __init__(self) -> None:
        self.port = 0
        self.accept = True  # False: the sign-in is refused, and the socket stays open
        self.connections: list = []
        self.sign_ins: list[float] = []  # the time of each sign-in
        self.received: list[dict] = []  # the frames of the adapter, not the sign-in or a ping
        self._server = None
        self._n = 0

    @property
    def url(self) -> str:
        return f"ws://127.0.0.1:{self.port}"

    async def start(self) -> None:
        # The first start takes any free port; a restart takes the same one back.
        self._server = await serve(self._handler, "127.0.0.1", self.port)
        self.port = self._server.sockets[0].getsockname()[1]

    async def stop(self) -> None:
        """No more connections, and no more listening (a network that is gone)."""
        server, self._server = self._server, None
        if server is not None:
            server.close()
            await server.wait_closed()
        self.connections.clear()

    async def _handler(self, ws) -> None:
        self.connections.append(ws)
        try:
            async for raw in ws:
                frame = json.loads(raw)
                req_id = (frame.get("headers") or {}).get("req_id", "")
                answer = {"headers": {"req_id": req_id}, "errcode": 0, "errmsg": "ok"}
                if frame.get("cmd") == "aibot_subscribe":
                    self.sign_ins.append(asyncio.get_running_loop().time())
                    if not self.accept:
                        answer["errcode"] = REFUSED
                        answer["errmsg"] = "invalid bot_id or secret"
                elif frame.get("cmd") != "ping":
                    self.received.append(frame)
                await ws.send(json.dumps(answer))
        except websockets.exceptions.ConnectionClosed:
            pass
        finally:
            if ws in self.connections:
                self.connections.remove(ws)

    def abort(self) -> None:
        """The network drops the connection: no close frame, as a cable that is pulled."""
        for ws in list(self.connections):
            ws.transport.abort()

    async def close_normally(self) -> None:
        """The server closes with code 1001 and stays up."""
        for ws in list(self.connections):
            await ws.close(code=1001)

    async def push(self, frame: dict) -> None:
        for ws in list(self.connections):
            await ws.send(json.dumps(frame))

    async def say(self, text: str, user: str = "zhangsan") -> str:
        self._n += 1
        req_id = f"REQ-{self._n}"
        await self.push(
            {
                "cmd": "aibot_msg_callback",
                "headers": {"req_id": req_id},
                "body": {
                    "msgid": f"m{self._n}",
                    "aibotid": BOT_ID,
                    "chattype": "single",
                    "from": {"userid": user},
                    "msgtype": "text",
                    "text": {"content": text},
                },
            }
        )
        return req_id

    async def take_over(self) -> None:
        """Another connection of the bot signs in: the platform tells this one, then closes it."""
        await self.push(
            {
                "cmd": "aibot_event_callback",
                "headers": {"req_id": "EV-1"},
                "body": {
                    "msgid": "e1",
                    "aibotid": BOT_ID,
                    "msgtype": "event",
                    "event": {"eventtype": "disconnected_event"},
                },
            }
        )
        await self.close_normally()


class Sink:
    def __init__(self) -> None:
        self.messages: list = []

    async def on_message(self, message) -> None:
        self.messages.append(message)

    async def on_action(self, action):  # pragma: no cover - no card is tapped here
        raise AssertionError(action)


@pytest.fixture(autouse=True)
def _local_server_and_short_waits(monkeypatch):
    monkeypatch.setattr(aibot.ws, "_SSL_CONTEXT", None)  # the fake server is ws://, not wss://
    for name, value in (
        ("RECONNECT_FIRST", 0.05),
        ("RECONNECT_MAX", 0.2),
        ("REFUSED_WAIT", 0.4),
        ("WATCH_SECONDS", 0.05),
        ("SIGN_IN_SECONDS", 5.0),
        ("START_SECONDS", 10.0),
    ):
        monkeypatch.setattr(wecom, name, value)


@pytest.fixture
async def server():
    fake = FakeWeCom()
    await fake.start()
    yield fake
    await fake.stop()


@pytest.fixture
async def start(server):
    """Start an adapter (the real SDK) on the fake server; the adapters are stopped at the end,
    before the server."""
    started: list[WeComAdapter] = []

    async def make() -> tuple[WeComAdapter, Sink]:
        adapter = WeComAdapter(
            PlatformConfig(id="w", type="wecom"),
            {"bot_id": BOT_ID, "secret": SECRET},
            ws_url=server.url,
        )
        started.append(adapter)
        sink = Sink()
        await adapter.start(sink)
        return adapter, sink

    yield make
    for adapter in started:
        await adapter.stop()


async def until(condition, what: str, seconds: float = 10.0) -> None:
    loop = asyncio.get_running_loop()
    end = loop.time() + seconds
    while not condition():
        assert loop.time() < end, f"timed out: {what}"
        await asyncio.sleep(0.02)


async def settle(seconds: float = 0.5) -> None:
    """Time for the adapter to do what it would do, when it would do anything."""
    await asyncio.sleep(seconds)


async def test_the_adapter_signs_in_and_talks_to_the_server(start, server):
    adapter, sink = await start()
    assert adapter.connected and len(server.sign_ins) == 1
    req_id = await server.say("hello")
    await until(lambda: sink.messages, "the message")
    assert sink.messages[0].text == "hello"
    await adapter.send_card(Chat("w", "zhangsan", True), Card(title="t", blocks=("b",)))
    reply = server.received[-1]
    assert reply["cmd"] == "aibot_respond_msg" and reply["headers"]["req_id"] == req_id
    assert reply["body"]["msgtype"] == "markdown"


async def test_a_frame_that_cannot_be_handled_does_not_drop_the_connection(start, server, caplog):
    """``pyee`` hands the exception of an async handler back to the SDK's client as an ``error``
    event: if the adapter took each ``error`` event for the end of the connection, one odd frame
    would end a good connection."""
    adapter, sink = await start()
    odd = {
        "cmd": "aibot_msg_callback",
        "headers": {"req_id": "ODD"},
        "body": {
            "msgid": "odd",
            "aibotid": BOT_ID,
            "chattype": "single",
            "from": "not an object",
            "msgtype": "text",
            "text": {"content": "?"},
        },
    }
    with caplog.at_level(logging.ERROR, logger=wecom.logger.name):
        await server.push(odd)
        await settle()
    assert adapter.connected and len(server.sign_ins) == 1, "the connection stayed"
    assert any("handling a frame failed" in record.getMessage() for record in caplog.records)
    await server.say("after the odd frame")
    await until(lambda: sink.messages, "a message after the odd frame")
    assert sink.messages[0].text == "after the odd frame"


async def test_a_normal_close_is_followed_by_a_new_connection(start, server):
    adapter, sink = await start()
    await server.close_normally()  # code 1001: the SDK alone stays down, and says nothing
    await until(lambda: len(server.sign_ins) == 2 and adapter.connected, "the second sign-in")
    await server.say("after the close")
    await until(lambda: sink.messages, "a message on the new connection")
    assert sink.messages[0].text == "after the close"
    assert len(server.connections) == 1, "the old socket is closed, not kept"


async def test_an_abrupt_end_and_an_outage_are_followed_by_a_new_connection(start, server, caplog):
    adapter, sink = await start()
    with caplog.at_level(logging.WARNING, logger=wecom.logger.name):
        server.abort()
        await server.stop()  # the network is gone: the attempts fail until it is back
        await until(lambda: not adapter.connected, "the loss")
        await settle()  # several attempts, all of them refused by the closed port
        assert not adapter.connected
        await server.start()  # the same port
        await until(lambda: adapter.connected and len(server.sign_ins) == 2, "the new connection")
    assert any("connecting again" in record.getMessage() for record in caplog.records)
    await server.say("after the outage")
    await until(lambda: sink.messages, "a message on the new connection")
    assert sink.messages[0].text == "after the outage"


async def test_a_refused_secret_is_logged_with_a_hint_and_tried_again_later(start, server, caplog):
    server.accept = False
    with caplog.at_level(logging.INFO, logger=wecom.logger.name):
        adapter, _ = await start()  # ``start`` returns: the first attempt ended
        assert not adapter.connected and len(server.sign_ins) == 1
        server.accept = True  # the operator put the right value in
        await until(lambda: adapter.connected, "the sign-in after the refusal")
    ours = [r for r in caplog.records if r.name == wecom.logger.name and r.levelno >= logging.ERROR]
    assert len(ours) == 1 and "zycode-chat setup" in ours[0].getMessage()
    assert str(REFUSED) in ours[0].getMessage()
    gap = server.sign_ins[1] - server.sign_ins[0]
    assert gap >= wecom.REFUSED_WAIT - 0.1, "a wrong Secret is not tried again at once"


async def test_a_takeover_is_not_fought(start, server, caplog):
    adapter, sink = await start()
    with caplog.at_level(logging.ERROR, logger=wecom.logger.name):
        await server.take_over()
        await settle()
    assert not adapter.connected and len(server.sign_ins) == 1, "no second sign-in"
    assert any("took over" in record.getMessage() for record in caplog.records)
    assert sink.messages == []


async def test_stop_closes_the_socket_and_the_adapter_stays_down(start, server):
    adapter, _ = await start()
    await adapter.stop()
    await until(lambda: not server.connections, "the closed socket")
    await settle()
    assert len(server.sign_ins) == 1 and not adapter.connected


async def test_the_adapter_waits_for_a_server_that_is_not_there_yet(start, server):
    """The platform cannot be reached when the gateway starts: ``start`` returns, the adapter
    goes on, and it connects when the server is there."""
    await server.stop()
    adapter, _ = await start()
    assert not adapter.connected
    await server.start()
    await until(lambda: adapter.connected, "the connection, once the server is there")
    assert len(server.sign_ins) == 1


class ResettingProxy:
    """An HTTP proxy that says yes to ``CONNECT`` and resets the connection when the client
    starts TLS: what a proxy does when the firewall of the machine blocks its way to the target.
    On the real platform (Windows, 2026-12-08, the system proxy) each attempt then failed with a
    ``ConnectionResetError`` that had no text, and ``websockets`` 15.0.1 logged an asyncio ERROR
    with a traceback besides: it calls ``connection_lost`` before ``connection_made``."""

    def __init__(self) -> None:
        self.port = 0
        self.connects: list[str] = []
        self._server: asyncio.Server | None = None
        self._open: set[asyncio.StreamWriter] = set()

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    async def start(self) -> None:
        self._server = await asyncio.start_server(self._handle, "127.0.0.1", 0)
        self.port = self._server.sockets[0].getsockname()[1]

    async def stop(self) -> None:
        """Close the listener and every connection that is still open. ``websockets`` 15.0.1
        does not close its connection to a proxy when the attempt is cancelled while it waits for
        the answer to ``CONNECT`` (the gateway stops then): ``wait_closed`` would wait for it for
        ever."""
        server, self._server = self._server, None
        if server is not None:
            server.close()
            for writer in list(self._open):
                writer.transport.abort()
            await asyncio.wait_for(server.wait_closed(), 5)

    async def _handle(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self._open.add(writer)
        try:
            request = await reader.readuntil(b"\r\n\r\n")
            self.connects.append(request.split(b"\r\n", 1)[0].decode())
            writer.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
            await writer.drain()
            await reader.read(1)  # the first byte of the TLS hello: the client is in ``start_tls``
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        finally:
            self._open.discard(writer)
            writer.transport.abort()


@pytest.mark.skipif(
    int(websockets.__version__.split(".")[0]) < 15,
    reason="websockets takes the proxy of the system by default from version 15",
)
async def test_a_proxy_that_resets_the_connection_fails_the_attempt_and_logs_no_traceback(
    monkeypatch, caplog
):
    """The attempts go on, each one is a WARNING of the adapter, and the log has no ERROR of
    asyncio (a callback that raised) for the connection that ended before it was made."""
    proxy = ResettingProxy()
    await proxy.start()
    for name in list(os.environ):  # a proxy of the machine (and its NO_PROXY) must not count
        if name.lower().endswith("_proxy"):
            monkeypatch.delenv(name)
    monkeypatch.setenv("https_proxy", proxy.url)  # ``websockets`` takes the proxy of the system
    monkeypatch.setattr(aibot.ws, "_SSL_CONTEXT", ssl.create_default_context())  # wss:// needs it
    adapter = WeComAdapter(
        PlatformConfig(id="w", type="wecom"),
        {"bot_id": BOT_ID, "secret": SECRET},
        ws_url="wss://wecom.example.invalid:443",
    )
    try:
        with caplog.at_level(logging.DEBUG):
            await adapter.start(Sink())
            await until(lambda: len(proxy.connects) >= 3, "three attempts through the proxy")
            # Read the log before ``stop``: it can cancel an attempt, and ``websockets`` then
            # logs an error of its own (the answer of the proxy comes to a cancelled future).
            seen = list(caplog.records)
            assert not adapter.connected
    finally:
        await adapter.stop()
        await proxy.stop()
    assert proxy.connects[0].startswith("CONNECT wecom.example.invalid:443 ")
    warnings = [r.getMessage() for r in seen if r.name == wecom.logger.name]
    assert any("connection is down" in m and "connecting again" in m for m in warnings)
    errors = [r.getMessage() for r in seen if r.name == "asyncio" and r.levelno >= logging.ERROR]
    assert errors == []
