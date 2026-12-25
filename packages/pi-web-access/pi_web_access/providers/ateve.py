"""Ateve web search provider."""

from __future__ import annotations

from urllib.parse import urlsplit

import httpx

from pi_web_access.providers.brave import SearchResult

_MAX_QUERY_LENGTH = 2000
_MAX_RESULTS_CAP = 100


class AteveProvider:
    def __init__(self, api_key: str) -> None:
        self.api_key = api_key.strip()

    async def search(self, query: str, max_results: int = 5) -> list[SearchResult]:
        normalized_query = (query or "").strip()[:_MAX_QUERY_LENGTH]
        if not normalized_query:
            return []
        limit = max(1, min(int(max_results), _MAX_RESULTS_CAP))
        async with httpx.AsyncClient(timeout=30) as client:
            response = await client.post(
                "https://api.ateve.ai/v1/search",
                headers={
                    "Authorization": f"Bearer {self.api_key}",
                    "User-Agent": "ateve-zycode/0.1.0",
                },
                json={"query": normalized_query, "max_results": limit},
            )
            response.raise_for_status()
            payload = response.json()

        hits = payload.get("results") if isinstance(payload, dict) else None
        if not isinstance(hits, list) or payload.get("error"):
            raise ValueError("Invalid Ateve search response")
        results = []
        for hit in hits:
            if not isinstance(hit, dict) or not _safe_url(hit.get("url")):
                continue
            if self.api_key in hit["url"]:
                continue
            results.append(
                SearchResult(
                    title=str(hit.get("title") or hit["url"]).replace(self.api_key, "[redacted]"),
                    url=hit["url"],
                    snippet=str(hit.get("snippet") or "").replace(self.api_key, "[redacted]"),
                )
            )
            if len(results) >= limit:
                break
        return results


def _safe_url(value: object) -> bool:
    if not isinstance(value, str) or any(c.isspace() or ord(c) < 32 or c == "\\" for c in value):
        return False
    try:
        parsed = urlsplit(value)
        return (
            parsed.scheme in ("http", "https")
            and bool(parsed.hostname)
            and parsed.username is None
            and parsed.port != 0
        )
    except ValueError:
        return False
