"""MCP Apps: tools that come with an interactive page (the MCP extension
``io.modelcontextprotocol/ui``, version 2026-01-26).

A tool names its page in ``_meta.ui.resourceUri``; the page is a resource of the same server. The
client says in ``initialize`` that it can show such pages. This module has the part of the MCP
client: what is said in ``initialize``, what a tool says about its page, and what the page of a
call may ask of its server (``AppConnection``). The host program keeps the calls and serves the
pages (``pi_agent_cli.mcp_apps``): it gives an app store in the extension settings (``apps``), and
without one nothing here is used. ``pi-rust`` has the same rules
(``crates/zycode-mcp/src/apps.rs``).
"""

from __future__ import annotations

from collections.abc import Iterator, Mapping
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, Protocol

if TYPE_CHECKING:
    from mcp import ClientSession

    from pi_mcp.connection import ServerConnection

EXTENSION = "io.modelcontextprotocol/ui"
"""The name of the extension in ``capabilities.extensions``."""

MIME_TYPE = "text/html;profile=mcp-app"
"""The MIME type of the pages."""

SETTING = "apps"
"""The extension setting that carries the app store of the host program."""


class AppStore(Protocol):
    """Where the host program keeps the calls whose page can be opened."""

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
        """Keep a finished call. ``False``: it has no page to open (its result is too large)."""
        ...


@dataclass(frozen=True)
class ToolUi:
    """What a tool says in ``_meta.ui``."""

    resource_uri: str | None = None
    """The page of the tool (``ui://...``)."""
    model: bool = True
    """The model may call the tool."""
    app: bool = True
    """A page of the same server may call the tool."""

    @classmethod
    def from_meta(cls, meta: Any) -> ToolUi:
        """Read ``_meta`` of a tool of ``tools/list``. No ``visibility``: both may call it (the
        default of the extension). ``_meta["ui/resourceUri"]`` is the older form of the name."""
        if not isinstance(meta, Mapping):
            return cls()
        ui = meta.get("ui")
        ui = ui if isinstance(ui, Mapping) else {}
        uri = ui["resourceUri"] if "resourceUri" in ui else meta.get("ui/resourceUri")
        who = ui.get("visibility")
        return cls(
            resource_uri=uri if isinstance(uri, str) and uri.startswith("ui://") else None,
            model=not isinstance(who, list) or "model" in who,
            app=not isinstance(who, list) or "app" in who,
        )

    @classmethod
    def of(cls, lc_tool: Any) -> ToolUi:
        """The same, for a LangChain tool (``langchain-mcp-adapters`` keeps ``_meta`` in its
        ``metadata``)."""
        return cls.from_meta((getattr(lc_tool, "metadata", None) or {}).get("_meta"))


@dataclass(frozen=True)
class ToolInfo:
    """A tool of a server, as the page of another tool of the server sees it."""

    name: str
    description: str
    input_schema: dict[str, Any]
    annotations: Any | None
    ui: ToolUi


async def initialize(session: ClientSession) -> None:
    """``session.initialize()`` that also says that this client shows pages.

    The MCP SDK builds the capabilities by itself and has no argument for the extensions, so the
    one request is completed on its way out.
    """
    send = session.send_request

    async def send_with_extension(request: Any, *args: Any, **kwargs: Any) -> Any:
        capabilities = getattr(getattr(request.root, "params", None), "capabilities", None)
        if capabilities is not None:
            capabilities.extensions = {EXTENSION: {"mimeTypes": [MIME_TYPE]}}
        return await send(request, *args, **kwargs)

    session.send_request = send_with_extension  # type: ignore[method-assign]
    try:
        await session.initialize()
    finally:
        del session.send_request  # the method of the class again


def plain(result: Any) -> dict[str, Any]:
    """An answer of the server as the JSON that it sent."""
    dumped: dict[str, Any] = result.model_dump(mode="json", by_alias=True, exclude_none=True)
    return dumped


_raw: ContextVar[list[dict[str, Any]] | None] = ContextVar("pi_mcp_raw_result", default=None)


@contextmanager
def keep_raw_result() -> Iterator[list[dict[str, Any]]]:
    """Inside this block, the raw result of a call joins the list (``raw_result_interceptor``)."""
    kept: list[dict[str, Any]] = []
    token = _raw.set(kept)
    try:
        yield kept
    finally:
        _raw.reset(token)


async def raw_result_interceptor(request: Any, handler: Any) -> Any:
    """For ``load_mcp_tools``: a page needs the result as its server sent it, and the LangChain
    tool gives a converted one."""
    result = await handler(request)
    kept = _raw.get()
    if kept is not None:
        kept.append(plain(result))
    return result


class AppConnection:
    """What the page of one server may ask of it. The host program checks the permission first."""

    def __init__(self, connection: ServerConnection, public_name: Any) -> None:
        self._connection = connection
        self._public_name = public_name

    @property
    def server(self) -> str:
        return self._connection.name

    def tool(self, name: str) -> ToolInfo | None:
        return self._connection.tool_info(name)

    def public_name(self, tool: str) -> str:
        """The name that the user knows from the calls of the model."""
        name: str = self._public_name(self.server, tool)
        return name

    async def call_tool(self, tool: str, arguments: dict[str, Any]) -> dict[str, Any]:
        """The raw ``tools/call`` result, also when it says ``isError``. An error is a sentence."""
        return await self._connection.call_raw(tool, arguments)

    async def read_resource(self, uri: str) -> dict[str, Any]:
        """The raw ``resources/read`` result. An error is a sentence."""
        return await self._connection.read_resource(uri)
