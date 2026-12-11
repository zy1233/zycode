"""App attribution for OpenRouter: the request headers that name zycode.

OpenRouter puts a request under an app by the request headers
(https://openrouter.ai/docs/app-attribution). Without ``HTTP-Referer`` the request shows as an
unknown app in the user's activity log. The first request with the headers makes the app page.
No sign-up is needed.

The headers go only to OpenRouter (``attribution_headers`` gives none for another host), so
another provider never gets them. The crate ``zycode-llm`` of pi-rust has the same values
(``crates/zycode-llm/src/openrouter.rs``).
"""

from __future__ import annotations

import os
from collections.abc import Iterable
from urllib.parse import urlsplit

# The app's URL is its identity on OpenRouter; the title is the name in the logs and rankings.
# The categories are two of OpenRouter's coding categories (at most two per request). The
# visibility header is not sent, so the app is public.
APP_URL = "https://zycode.dev"
APP_TITLE = "zycode"
APP_CATEGORIES = "cli-agent,ide-extension"

ATTRIBUTION_HEADERS: dict[str, str] = {
    "HTTP-Referer": APP_URL,
    "X-OpenRouter-Title": APP_TITLE,
    "X-OpenRouter-Categories": APP_CATEGORIES,
}

# Where each chat class reads its endpoint when the model entry has no ``base_url``, in order.
# ``ChatOpenAI``: ``OPENAI_API_BASE`` (LangChain), then ``OPENAI_BASE_URL`` (the SDK).
# ``ChatDeepSeek``: ``DEEPSEEK_API_BASE``. ``ChatAnthropic``: ``ANTHROPIC_API_URL``, then
# ``ANTHROPIC_BASE_URL``.
_ENDPOINT_ENV: dict[str, tuple[str, ...]] = {
    "openai": ("OPENAI_API_BASE", "OPENAI_BASE_URL"),
    "deepseek": ("DEEPSEEK_API_BASE",),
    "anthropic": ("ANTHROPIC_API_URL", "ANTHROPIC_BASE_URL"),
}


def is_openrouter(url: str | None) -> bool:
    """True when *url* is on OpenRouter's host (``openrouter.ai`` or a subdomain of it)."""
    text = (url or "").strip()
    if not text:
        return False
    if "://" not in text:
        text = "https://" + text
    try:
        host = (urlsplit(text).hostname or "").rstrip(".").lower()
    except ValueError:
        return False
    return host == "openrouter.ai" or host.endswith(".openrouter.ai")


def endpoint_of(provider: str, base_url: str | None) -> str | None:
    """The endpoint that the chat class of *provider* sends to: *base_url*, else its variable."""
    if base_url and base_url.strip():
        return base_url
    for name in _ENDPOINT_ENV.get(provider.lower(), ()):
        value = os.environ.get(name, "").strip()
        if value:
            return value
    return None


def attribution_headers(url: str | None) -> dict[str, str]:
    """The attribution headers for a request to *url*: all of them on OpenRouter, else none."""
    return dict(ATTRIBUTION_HEADERS) if is_openrouter(url) else {}


def missing_headers(have: Iterable[str], url: str | None) -> dict[str, str]:
    """``attribution_headers(url)`` without a header that *have* already names (any case).

    A header that the caller set itself is kept as it is.
    """
    taken = {name.lower() for name in have}
    return {k: v for k, v in attribution_headers(url).items() if k.lower() not in taken}
