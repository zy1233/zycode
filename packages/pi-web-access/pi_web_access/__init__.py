"""pi-web-access — Web search and URL fetching extension for pi-python.

Provides two tools:
  - ``web_search`` — Search the web via Brave, Tavily, SearXNG, or Ateve
  - ``fetch_url`` — Fetch and extract text from a URL

Install: ``pip install pi-web-access-py``

Configuration (environment variables):
  - ``BRAVE_API_KEY``  — Brave Search API key
  - ``TAVILY_API_KEY`` — Tavily Search API key
  - ``SEARXNG_URL``    — SearXNG instance URL
  - ``ATEVE_API_KEY``  — Ateve Search API key

A session that opens with none of them has no ``web_search`` tool: it could only say that no
provider is set up, and each request would carry its definition. ``/web_search`` says it then.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pi_agent_core.extensions import ExtensionAPI


def activate(pi: ExtensionAPI) -> None:
    """Extension entry point — called by the ExtensionLoader."""
    from pi_web_access.fetch_url import create_fetch_url_tool
    from pi_web_access.web_search import (
        NO_PROVIDER,
        create_web_search_tool,
        search_configured,
    )

    # Looked at once: the tools of a session do not change by themselves (a stable prefix for
    # the provider's prompt cache).
    search = search_configured()
    if search:
        pi.register_tool(create_web_search_tool())
    pi.register_tool(create_fetch_url_tool(web_search=search))

    # Passthrough: advertised for autocomplete but forwarded to LLM as a
    # regular prompt so the model invokes the web_search / fetch_url tool.
    _noop = lambda args: None  # noqa: E731
    pi.register_command(
        "web_search",
        description="Search the web for real-time information",
        handler=_noop if search else (lambda args: pi.send_message(NO_PROVIDER)),
        passthrough=search,
    )
    pi.register_command(
        "fetch_url",
        description="Fetch and read the contents of a URL",
        handler=_noop,
        passthrough=True,
    )
