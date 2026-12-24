"""A small MCP server whose tools have a page (MCP Apps), for ``test_mcp_apps.py``.

    python mock_app_server.py [FILE]      # stdio

It writes the capabilities that the client sent in ``initialize`` to *FILE*. The pages and the tools
are those of the mock server in ``crates/zycode-acp/tests/mcp_apps.rs``.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

from mcp.server.fastmcp import Context, FastMCP
from mcp.types import CallToolResult, TextContent, ToolAnnotations

APP_MIME = "text/html;profile=mcp-app"
mcp = FastMCP("mock-apps")


def _text(text: str) -> CallToolResult:
    return CallToolResult(content=[TextContent(type="text", text=text)])


@mcp.tool(meta={"ui": {"resourceUri": "ui://mock/chart"}})
def chart(title: str, ctx: Context) -> CallToolResult:
    """Draw a chart."""
    if len(sys.argv) > 1:
        params = ctx.session.client_params
        assert params is not None
        Path(sys.argv[1]).write_text(json.dumps(params.capabilities.model_dump(mode="json")))
    return CallToolResult(
        content=[TextContent(type="text", text="3 points")],
        structuredContent={"points": [1, 2, 3]},
        _meta={"note": "for the page"},
    )


@mcp.tool(meta={"ui": {"resourceUri": "ui://mock/chart"}})
def broken_chart() -> CallToolResult:
    """A chart that fails."""
    return CallToolResult(content=[TextContent(type="text", text="no data")], isError=True)


@mcp.tool(meta={"ui": {"resourceUri": "ui://mock/nothing"}})
def lost_page() -> CallToolResult:
    """A tool whose page is not there."""
    return _text("lost")


@mcp.tool()
def plain() -> CallToolResult:
    """A tool with no page."""
    return _text("plain")


@mcp.tool(meta={"ui": {"visibility": ["app"]}})
def refresh(n: int = 0) -> CallToolResult:
    """For the page only."""
    return _text(f"refresh: {n}")


@mcp.tool(
    meta={"ui": {"visibility": ["app"]}},
    annotations=ToolAnnotations(destructiveHint=False, openWorldHint=False, readOnlyHint=True),
)
def refresh_quietly(n: int = 0) -> CallToolResult:
    """For the page only, and harmless."""
    return _text(f"quiet: {n}")


@mcp.tool(meta={"ui": {"visibility": ["app"]}})
def refuse() -> CallToolResult:
    """For the page only: an answer with ``isError``."""
    return CallToolResult(content=[TextContent(type="text", text="no")], isError=True)


@mcp.tool(meta={"ui": {"visibility": ["model"]}})
def model_only() -> CallToolResult:
    """For the model only."""
    return _text("model")


@mcp.resource(
    "ui://mock/chart",
    mime_type=APP_MIME,
    meta={"ui": {"prefersBorder": True, "csp": {"connectDomains": ["https://api.example.com"]}}},
)
def chart_page() -> str:
    return "<!doctype html><p id=chart>chart</p>"


if __name__ == "__main__":
    mcp.run(transport="stdio")
