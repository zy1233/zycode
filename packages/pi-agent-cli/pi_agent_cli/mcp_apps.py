"""MCP Apps: the page of a tool call, served to the user (register item X17).

An MCP tool can come with an interactive page (the MCP extension ``io.modelcontextprotocol/ui``,
version 2026-01-26). The ``pi-mcp`` extension connects the servers: it puts each finished call of
a tool with a page in the ``AppStore`` of the session. A client that shows pages asks for one with
``pi/session/mcp_app_open``, and this module serves it. ``pi-rust`` does the same
(``crates/zycode-acp/src/mcp_apps.rs``, ``crates/zycode-mcp/src/apps.rs``); the two files of the
host page in ``data/`` are copies of the ones there, and a test compares them.

Each open app has two listeners on ``127.0.0.1``, on ports that the system picks::

    http://127.0.0.1:P1/<key>/      the host page (ours): frames the app and speaks the protocol
    http://127.0.0.1:P1/<key>/rpc   what the host page asks the engine: tools/call, resources/read
    http://127.0.0.1:P2/<key>/      the app's page (from the MCP server), another origin

What keeps an app in its box:

- The app's page has the ``Content-Security-Policy`` of what its server declared, as a header, so
  its HTML cannot loosen it (``AppCsp.header``).
- The host page has ``frame-src <origin of the app>``. The browser checks it for each navigation
  of the frame, so an app that sends its own frame to another address goes nowhere.
- The two origins differ, so the app cannot read the host page or its key. The frame is in a
  sandbox with no popups and no navigation of the top page.
- Each request needs the key in its path (256 random bits, one for each listener) and the right
  ``Host``, so another page of the browser, or a name that points at 127.0.0.1, gets nothing.
  ``rpc`` also wants the ``Origin`` of the host page.
- A tool call of an app goes through the permission check of the session (``CallTool``).
"""

from __future__ import annotations

import asyncio
import base64
import binascii
import contextlib
import json
import re
import secrets
from collections import OrderedDict
from collections.abc import Awaitable, Callable, Mapping
from dataclasses import dataclass
from importlib.resources import files
from typing import Any, Protocol

from pi_agent_cli._version import installed_version

APPS_CAPABILITY = "mcpApps"
"""In ``_meta["pi/capabilities"]`` of ``initialize``: the client shows pages; the agent has them."""
OPEN_METHOD = "pi/session/mcp_app_open"
CLOSE_METHOD = "pi/session/mcp_app_close"

APPS_PROTOCOL_VERSION = "2026-01-26"
MIME_TYPE = "text/html;profile=mcp-app"
MAX_PAGE_BYTES = 2 * 1024 * 1024
"""The largest page that is shown."""
MAX_RESULT_BYTES = 4 * 1024 * 1024
"""The largest ``tools/call`` result (as JSON) that is kept for a page."""
MAX_CALLS = 32
"""How many calls of a session keep what their page needs; an older one can no longer open."""
MAX_OPEN = 16
"""How many apps of one session can be open at a time. The oldest one ends for a new one."""

_MAX_HEAD_BYTES = 16 * 1024
_MAX_BODY_BYTES = 4 * 1024 * 1024
_REQUEST_TIMEOUT = 10.0
"""How long a request may take to arrive."""
_MAX_CALLS_AT_A_TIME = 8
"""The calls of one app that can run (or wait for the user) at a time."""

# An app gets no device of the user, whatever it declares.
_PERMISSIONS_POLICY = (
    "camera=(), microphone=(), geolocation=(), display-capture=(), clipboard-read=(), "
    "clipboard-write=(), usb=(), serial=(), hid=(), midi=(), payment=(), "
    "publickey-credentials-get=()"
)
# What frames the host page in a chat view of VS Code: the web view, and the window around it.
_VSCODE_ANCESTORS = "vscode-webview: vscode-file:"


class PageError(Exception):
    """A page that cannot be shown. The text is a sentence for the user."""


# -- the calls that have a page ---------------------------------------------------------------


class AppConnection(Protocol):
    """The MCP server of an app (``pi_mcp.apps.AppConnection``)."""

    @property
    def server(self) -> str: ...

    def tool(self, name: str) -> Any | None:
        """``description``, ``input_schema``, ``annotations`` and ``ui.app`` of a tool."""
        ...

    def public_name(self, tool: str) -> str: ...

    async def call_tool(self, tool: str, arguments: dict[str, Any]) -> dict[str, Any]: ...

    async def read_resource(self, uri: str) -> dict[str, Any]: ...


@dataclass(frozen=True)
class AppCall:
    """A finished call of a tool that has a page: what the page gets when it opens."""

    connection: AppConnection
    tool: str
    """The name of the tool on its server."""
    resource_uri: str
    arguments: dict[str, Any]
    result: dict[str, Any]
    """The raw ``tools/call`` result."""


class AppStore:
    """The calls of a session whose page can be opened, newest last. They are in memory only: a
    session that is opened again shows the text of the results."""

    def __init__(self) -> None:
        self._calls: OrderedDict[str, AppCall] = OrderedDict()

    def put(
        self,
        tool_call_id: str,
        *,
        connection: AppConnection,
        tool: str,
        resource_uri: str,
        arguments: dict[str, Any],
        result: dict[str, Any],
    ) -> bool:
        """Keep a call. ``False``: its result is too large for a page."""
        text = json.dumps(result, ensure_ascii=False, separators=(",", ":"))
        if len(text.encode("utf-8", "replace")) > MAX_RESULT_BYTES:
            return False
        self._calls.pop(tool_call_id, None)
        self._calls[tool_call_id] = AppCall(connection, tool, resource_uri, arguments, result)
        while len(self._calls) > MAX_CALLS:
            self._calls.popitem(last=False)
        return True

    def get(self, tool_call_id: str) -> AppCall | None:
        return self._calls.get(tool_call_id)


# -- the page of the MCP server ---------------------------------------------------------------

_LABEL = re.compile(r"[A-Za-z0-9_-]+")
_PORT = re.compile(r"\*|[0-9]{1,5}")
_PATH = re.compile(r"[A-Za-z0-9._~/%@+-]*")


def _is_host_source(source: Any, schemes: tuple[str, ...]) -> bool:
    """``scheme://host[:port][/path]`` of a CSP, with ``*.`` at the start of the host allowed.

    The text goes into a header, so any other character (a space, ``;``, ``,``, a quote) refuses
    the source; a bare ``*`` or a scheme alone would allow every host, and is refused too.
    """
    if not isinstance(source, str):
        return False
    scheme, found, rest = source.partition("://")
    if not found or scheme not in schemes:
        return False
    authority, _, path = rest.partition("/")
    host, colon, port = authority.rpartition(":")
    if not colon:
        host = authority
    host = host.removeprefix("*.")
    return (
        all(_LABEL.fullmatch(label) for label in host.split("."))
        and (not colon or _PORT.fullmatch(port) is not None)
        and _PATH.fullmatch(path) is not None
    )


@dataclass(frozen=True)
class AppCsp:
    """The hosts that a page declares in ``_meta.ui.csp``. A page that declares none loads
    nothing from the network."""

    connect: tuple[str, ...] = ()
    resource: tuple[str, ...] = ()
    frame: tuple[str, ...] = ()
    base_uri: tuple[str, ...] = ()

    @classmethod
    def from_meta(cls, csp: Any) -> AppCsp:
        def sources(key: str, *schemes: str) -> tuple[str, ...]:
            listed = csp.get(key) if isinstance(csp, Mapping) else None
            if not isinstance(listed, list):
                return ()
            return tuple(source for source in listed if _is_host_source(source, schemes))

        return cls(
            connect=sources("connectDomains", "https", "http", "wss", "ws"),
            resource=sources("resourceDomains", "https", "http"),
            frame=sources("frameDomains", "https", "http"),
            base_uri=sources("baseUriDomains", "https", "http"),
        )

    def header(self, ancestors: str) -> str:
        """The ``Content-Security-Policy`` header of the page. *ancestors* are the pages that
        may frame it."""

        def with_resources(*own: str) -> str:
            return " ".join([*own, *self.resource])

        none = ("'none'",)
        return "; ".join(
            [
                "default-src 'none'",
                "script-src " + with_resources("'self'", "'unsafe-inline'"),
                "style-src " + with_resources("'self'", "'unsafe-inline'"),
                "img-src " + with_resources("'self'", "data:", "blob:"),
                "font-src " + with_resources("'self'", "data:"),
                "media-src " + with_resources("'self'", "data:", "blob:"),
                "connect-src " + " ".join(self.connect or none),
                "frame-src " + " ".join(self.frame or none),
                "base-uri " + " ".join(self.base_uri or ("'self'",)),
                "worker-src blob:",
                "object-src 'none'",
                "form-action 'none'",
                "webrtc 'block'",
                "frame-ancestors " + ancestors,
            ]
        )


def _is_app_mime(mime: str) -> bool:
    """``text/html;profile=mcp-app``, whatever the spaces, the case and other parameters are."""
    kind, *parameters = (part.strip().lower() for part in mime.split(";"))
    return kind == "text/html" and any(
        parameter in ("profile=mcp-app", 'profile="mcp-app"') for parameter in parameters
    )


@dataclass(frozen=True)
class AppResource:
    """A page, from the answer of ``resources/read``."""

    html: str
    csp: AppCsp
    prefers_border: bool | None
    """The page asks for a border around it (``None``: it does not say)."""

    @classmethod
    def from_read(cls, result: Mapping[str, Any]) -> AppResource:
        """Read the first item of ``contents``."""
        contents = result.get("contents")
        item = contents[0] if isinstance(contents, list) and contents else None
        if not isinstance(item, Mapping):
            raise PageError("The server gave no page.")
        mime = item.get("mimeType")
        mime = mime if isinstance(mime, str) else ""
        if not _is_app_mime(mime):
            raise PageError(f"The page has the MIME type {json.dumps(mime)}, not {MIME_TYPE}.")
        text, blob = item.get("text"), item.get("blob")
        if isinstance(text, str):
            html = text
        elif isinstance(blob, str):
            try:
                html = base64.b64decode(blob, validate=True).decode("utf-8")
            except binascii.Error:
                raise PageError("The page is not valid base64.") from None
            except UnicodeDecodeError:
                raise PageError("The page is not UTF-8 text.") from None
        else:
            raise PageError("The server gave a page with no content.")
        size = len(html.encode("utf-8", "replace"))
        if size > MAX_PAGE_BYTES:
            raise PageError(f"The page has {size} bytes; the limit is {MAX_PAGE_BYTES}.")
        meta = item.get("_meta")
        ui = meta.get("ui") if isinstance(meta, Mapping) else None
        ui = ui if isinstance(ui, Mapping) else {}
        border = ui.get("prefersBorder")
        return cls(
            html=html,
            csp=AppCsp.from_meta(ui.get("csp")),
            prefers_border=border if isinstance(border, bool) else None,
        )


# -- the open apps of a session ---------------------------------------------------------------

CallTool = Callable[[AppCall, str, dict[str, Any]], Awaitable[dict[str, Any]]]
"""Call a tool of the server of an app, after the permission check: the raw result. Any exception
is an answer to the page, and its text says why not."""


@dataclass(frozen=True)
class Look:
    """How the client shows the page (``pi/session/mcp_app_open``)."""

    theme: str | None = None
    """``light`` or ``dark``."""
    locale: str | None = None
    """A BCP 47 language tag."""
    browser: bool = False
    """The page opens in the user's own browser. The app then gets a host name of its own
    (``app-<random>.localhost``, which browsers send to this computer): cookies do not know
    ports, so on ``127.0.0.1`` it would see those of the user's other local pages."""
    vscode: bool = False
    """The page opens in a frame of a VS Code web view, which may frame it then. The page talks
    to that view with ``postMessage``."""

    @classmethod
    def from_params(cls, params: Mapping[str, Any]) -> Look:
        theme, locale = params.get("theme"), params.get("locale")
        vscode = params.get("embed") == "vscode"
        return cls(
            theme=theme if theme in ("light", "dark") else None,
            locale=locale
            if isinstance(locale, str) and re.fullmatch(r"[A-Za-z0-9-]{1,35}", locale)
            else None,
            browser=params.get("browser") is True and not vscode,
            vscode=vscode,
        )


@dataclass(frozen=True)
class OpenedApp:
    id: str
    url: str
    app_url: str
    """The page inside. A client that shows the pages of another computer forwards its port too."""
    prefers_border: bool | None


class AppServers:
    """The open apps of one session."""

    def __init__(self) -> None:
        self._open: OrderedDict[str, list[_Listener]] = OrderedDict()

    async def open(
        self,
        tool_call_id: str,
        call: AppCall,
        page: AppResource,
        look: Look,
        call_tool: CallTool,
    ) -> OpenedApp:
        """Serve the page of *call*. ``OSError``: no port could be opened."""
        app_id = secrets.token_hex(32)
        host_page, app_page = _Listener(), _Listener()
        try:
            await host_page.bind()
            await app_page.bind()
        except OSError:
            host_page.close()
            app_page.close()
            raise
        host_name = f"127.0.0.1:{host_page.port}"
        app_name = (
            f"app-{app_id[:16]}.localhost:{app_page.port}"
            if look.browser
            else f"127.0.0.1:{app_page.port}"
        )
        host_key, app_key = secrets.token_hex(32), secrets.token_hex(32)
        host_origin, app_origin = f"http://{host_name}", f"http://{app_name}"
        app_url = f"{app_origin}/{app_key}/"
        ancestors = f"{host_origin} {_VSCODE_ANCESTORS}" if look.vscode else host_origin
        app_page.answer = _AppPage(
            name=app_name,
            path=f"/{app_key}/",
            csp=page.csp.header(ancestors),
            html=page.html,
        ).answer
        host_page.answer = _HostPage(
            name=host_name,
            key=host_key,
            app_origin=app_origin,
            ancestors=_VSCODE_ANCESTORS if look.vscode else "'none'",
            config=_host_config(tool_call_id, call, look, host_key, app_origin, app_url),
            call=call,
            call_tool=call_tool,
        ).answer
        self._open[app_id] = [host_page, app_page]
        while len(self._open) > MAX_OPEN:
            self.close(next(iter(self._open)))
        return OpenedApp(app_id, f"{host_origin}/{host_key}/", app_url, page.prefers_border)

    def close(self, app_id: str) -> bool:
        """End one app. ``False``: it was not open."""
        listeners = self._open.pop(app_id, None)
        for listener in listeners or ():
            listener.close()
        return listeners is not None

    def close_all(self) -> None:
        """End every app (the session is over, or bound again)."""
        for app_id in list(self._open):
            self.close(app_id)


def _host_config(
    tool_call_id: str, call: AppCall, look: Look, host_key: str, app_origin: str, app_url: str
) -> dict[str, Any]:
    """What the script of the host page knows (``data/mcp_apps.js``)."""
    info = call.connection.tool(call.tool)
    tool: dict[str, Any] = {
        "name": call.tool,
        "inputSchema": info.input_schema if info is not None else {"type": "object"},
    }
    if info is not None and info.description:
        tool["description"] = info.description
    context: dict[str, Any] = {
        "displayMode": "inline",
        "availableDisplayModes": ["inline"],
        "platform": "desktop",
        "userAgent": "zycode",
        "toolInfo": {"id": tool_call_id, "tool": tool},
    }
    if look.theme is not None:
        context["theme"] = look.theme
    if look.locale is not None:
        context["locale"] = look.locale
    return {
        "key": host_key,
        "rpcPath": f"/{host_key}/rpc",
        "appOrigin": app_origin,
        "appUrl": app_url,
        "embedded": look.vscode,
        "protocolVersion": APPS_PROTOCOL_VERSION,
        "hostInfo": {"name": "zycode", "version": installed_version()},
        "hostContext": context,
        "arguments": call.arguments,
        "result": call.result,
    }


# -- the two pages ----------------------------------------------------------------------------


@dataclass(frozen=True)
class _Request:
    method: str
    path: str
    headers: dict[str, str]
    body: bytes

    def is_for(self, name: str) -> bool:
        """The request names this server (``Host``), so no other name points at it."""
        return self.headers.get("host", "").lower() == name


@dataclass(frozen=True)
class _Response:
    status: str
    headers: tuple[tuple[str, str], ...]
    body: bytes

    @classmethod
    def plain(cls, status: str) -> _Response:
        text = status.partition(" ")[2].capitalize()
        return cls(status, (("content-type", "text/plain; charset=utf-8"),), text.encode())


_NOT_FOUND = _Response.plain("404 Not Found")


@dataclass(frozen=True)
class _AppPage:
    """The page of the MCP server."""

    name: str
    path: str
    csp: str
    html: str

    async def answer(self, request: _Request) -> _Response:
        if (
            not request.is_for(self.name)
            or request.method != "GET"
            or not secrets.compare_digest(request.path.encode(), self.path.encode())
        ):
            return _NOT_FOUND
        return _Response(
            "200 OK",
            (
                ("content-type", "text/html; charset=utf-8"),
                ("content-security-policy", self.csp),
                ("permissions-policy", _PERMISSIONS_POLICY),
                ("x-dns-prefetch-control", "off"),
            ),
            self.html.encode("utf-8", "replace"),
        )


class _RpcError(Exception):
    def __init__(self, code: int, text: str) -> None:
        super().__init__(text)
        self.code = code


class _HostPage:
    """The page that frames it."""

    def __init__(
        self,
        *,
        name: str,
        key: str,
        app_origin: str,
        ancestors: str,
        config: dict[str, Any],
        call: AppCall,
        call_tool: CallTool,
    ) -> None:
        self._name = name
        self._path = f"/{key}/"
        self._rpc_path = f"/{key}/rpc"
        self._app_origin = app_origin
        self._ancestors = ancestors
        self._config = config
        self._call = call
        self._call_tool = call_tool
        self._running = 0

    async def answer(self, request: _Request) -> _Response:
        if not request.is_for(self._name):
            return _NOT_FOUND
        path = request.path.encode()
        if request.method == "GET" and secrets.compare_digest(path, self._path.encode()):
            return self._page()
        if request.method == "POST" and secrets.compare_digest(path, self._rpc_path.encode()):
            if request.headers.get("origin") != f"http://{self._name}":
                return _Response.plain("403 Forbidden")
            try:
                message = json.loads(request.body)
            except (ValueError, RecursionError):
                return _Response.plain("400 Bad Request")
            try:
                answer = {"result": await self._rpc(message if isinstance(message, dict) else {})}
            except _RpcError as error:
                answer = {"error": {"code": error.code, "message": str(error)}}
            except Exception as error:
                answer = {"error": {"code": -32000, "message": str(error)}}
            return _Response(
                "200 OK", (("content-type", "application/json"),), json.dumps(answer).encode()
            )
        return _NOT_FOUND

    def _page(self) -> _Response:
        nonce = secrets.token_hex(32)
        data = files("pi_agent_cli") / "data"
        # In a ``script`` element, ``<`` could end it.
        config = json.dumps(self._config).replace("<", "\\u003c")
        body = (
            (data / "mcp_apps.html")
            .read_text(encoding="utf-8")
            .replace("{{NONCE}}", nonce)
            .replace("{{SCRIPT}}", (data / "mcp_apps.js").read_text(encoding="utf-8"))
            .replace("{{CONFIG}}", config)
        )
        csp = (
            f"default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; "
            f"connect-src 'self'; frame-src {self._app_origin}; base-uri 'none'; "
            f"form-action 'none'; object-src 'none'; frame-ancestors {self._ancestors}"
        )
        return _Response(
            "200 OK",
            (
                ("content-type", "text/html; charset=utf-8"),
                ("content-security-policy", csp),
                ("permissions-policy", _PERMISSIONS_POLICY),
            ),
            body.encode("utf-8"),
        )

    async def _rpc(self, message: dict[str, Any]) -> dict[str, Any]:
        params = message.get("params")
        params = params if isinstance(params, dict) else {}

        def text(key: str) -> str:
            value = params.get(key)
            if not isinstance(value, str):
                raise _RpcError(-32602, f"{key} is required")
            return value

        if self._running >= _MAX_CALLS_AT_A_TIME:
            raise _RpcError(-32000, "Too many calls at a time")
        self._running += 1
        try:
            match message.get("method"):
                case "tools/call":
                    tool = text("name")
                    arguments = params.get("arguments")
                    if arguments is None:
                        arguments = {}
                    if not isinstance(arguments, dict):
                        raise _RpcError(-32602, "arguments must be an object")
                    return await self._call_tool(self._call, tool, arguments)
                case "resources/read":
                    return await self._call.connection.read_resource(text("uri"))
                case _:
                    raise _RpcError(-32601, "Method not found")
        finally:
            self._running -= 1


# -- HTTP -------------------------------------------------------------------------------------


class _BadRequest(Exception):
    """A request that is not taken; the text is the status."""


class _Listener:
    """One listener on ``127.0.0.1``: one request on each connection, until ``close``."""

    def __init__(self) -> None:
        self.answer: Callable[[_Request], Awaitable[_Response]] | None = None
        self.port = 0
        self._server: asyncio.Server | None = None
        self._connections: set[asyncio.Task[None]] = set()

    async def bind(self) -> None:
        self._server = await asyncio.start_server(
            self._accept, "127.0.0.1", 0, limit=_MAX_HEAD_BYTES
        )
        self.port = self._server.sockets[0].getsockname()[1]

    def close(self) -> None:
        if self._server is not None:
            self._server.close()
        for connection in list(self._connections):
            connection.cancel()

    def _accept(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        task = asyncio.get_running_loop().create_task(self._connection(reader, writer))
        self._connections.add(task)
        task.add_done_callback(self._connections.discard)

    async def _connection(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            try:
                async with asyncio.timeout(_REQUEST_TIMEOUT):
                    request = await _read_request(reader)
            except _BadRequest as bad:
                response = _Response.plain(str(bad))
            else:
                if self.answer is None:
                    return
                response = await self.answer(request)
            head = [
                f"HTTP/1.1 {response.status}",
                f"content-length: {len(response.body)}",
                "connection: close",
                "cache-control: no-store",
                "x-content-type-options: nosniff",
                "referrer-policy: no-referrer",
                *(f"{name}: {value}" for name, value in response.headers),
            ]
            writer.write("\r\n".join([*head, "", ""]).encode("utf-8") + response.body)
            await writer.drain()
        except (OSError, EOFError, TimeoutError):
            pass  # nothing came, not in time, or the browser left
        finally:
            writer.close()
            with contextlib.suppress(OSError):
                await writer.wait_closed()


async def _read_request(reader: asyncio.StreamReader) -> _Request:
    """``asyncio.IncompleteReadError`` (an ``EOFError``): the connection ended."""
    try:
        head = (await reader.readuntil(b"\r\n\r\n"))[:-4].decode("utf-8")
    except asyncio.LimitOverrunError:
        raise _BadRequest("431 Request Header Fields Too Large") from None
    except UnicodeDecodeError:
        raise _BadRequest("400 Bad Request") from None
    first, *lines = head.split("\r\n")
    words = first.split(" ")
    if len(words) < 2:
        raise _BadRequest("400 Bad Request")
    headers: dict[str, str] = {}
    for line in lines:
        name, colon, value = line.partition(":")
        name = name.lower()
        # Two ``Host`` lines, say: which one counts is unclear, so neither does.
        if not colon or (name in headers and name in ("host", "origin", "content-length")):
            raise _BadRequest("400 Bad Request")
        headers[name] = value.strip()
    if "transfer-encoding" in headers:
        raise _BadRequest("411 Length Required")
    length_text = headers.get("content-length", "0")
    if not re.fullmatch(r"[0-9]{1,18}", length_text):
        raise _BadRequest("400 Bad Request")
    length = int(length_text)
    if length > _MAX_BODY_BYTES:
        raise _BadRequest("413 Content Too Large")
    return _Request(
        method=words[0],
        path=re.split(r"[?#]", words[1], maxsplit=1)[0],
        headers=headers,
        body=await reader.readexactly(length),
    )
