"""Intelligent UI (``iui`` blocks, ACP extension X18).

Mirrors ``crates/zycode-protocol/src/intelligent_ui.rs`` using copies of
``iui-catalog-v1.json`` and ``iui-prompt-v1.txt`` under ``pi_agent_cli/data/``.
"""

from __future__ import annotations

import json
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from functools import lru_cache
from importlib.resources import files
from typing import Any

ACP_INTELLIGENT_UI_CAPABILITY = "intelligentUi"
IUI_VERSION = 1

_ASK_USER_QUESTION_CLAUSE = "To ask the user, use `ask_user_question` or plain text."
_PLAIN_TEXT_ONLY_CLAUSE = "To ask the user, use plain text."


@dataclass(frozen=True)
class IntelligentUiClientCap:
    version: int
    components: tuple[str, ...]


@dataclass(frozen=True)
class _CatalogPromptSpec:
    version: int
    base: tuple[str, ...]
    optional_prompts: tuple[tuple[str, str], ...]


@lru_cache(maxsize=1)
def _load_catalog_spec() -> _CatalogPromptSpec:
    raw_text = (files("pi_agent_cli") / "data" / "iui-catalog-v1.json").read_text(encoding="utf-8")
    raw = json.loads(raw_text)
    optional: list[tuple[str, str]] = []
    for name, entry in raw["components"].items():
        prompt = entry.get("prompt")
        if isinstance(prompt, str):
            optional.append((name, prompt))
    return _CatalogPromptSpec(
        version=int(raw["version"]),
        base=tuple(raw["base"]),
        optional_prompts=tuple(optional),
    )


@lru_cache(maxsize=1)
def _load_prompt_template() -> str:
    return (files("pi_agent_cli") / "data" / "iui-prompt-v1.txt").read_text(encoding="utf-8")


def agent_cap_value() -> dict[str, int]:
    """Value for ``agentCapabilities._meta["pi/capabilities"]["intelligentUi"]``."""
    return {"version": IUI_VERSION}


def parse_client_cap(capabilities: Any | None) -> IntelligentUiClientCap | None:
    """Parse ``clientCapabilities._meta["pi/capabilities"]["intelligentUi"]``.

    Returns ``None`` if absent, not a mapping (including ``True``), unknown version,
    or missing any ``base`` component from ``iui-catalog-v1.json``.
    """
    if capabilities is None:
        return None
    meta = getattr(capabilities, "field_meta", None) or {}
    if not isinstance(meta, Mapping):
        return None
    pi_caps = meta.get("pi/capabilities")
    if not isinstance(pi_caps, Mapping):
        return None
    cap = pi_caps.get(ACP_INTELLIGENT_UI_CAPABILITY)
    if not isinstance(cap, Mapping):
        return None
    version = cap.get("version")
    if not isinstance(version, int) or isinstance(version, bool):
        return None
    spec = _load_catalog_spec()
    if version != spec.version:
        return None
    raw_components = cap.get("components")
    if not isinstance(raw_components, list) or not all(isinstance(c, str) for c in raw_components):
        return None
    supported = set(raw_components)
    if not all(base in supported for base in spec.base):
        return None
    return IntelligentUiClientCap(version=version, components=tuple(raw_components))


def render_prompt(
    client_components: Sequence[str],
    *,
    has_ask_user_question: bool,
) -> str | None:
    """Render the Intelligent UI system prompt from ``iui-prompt-v1.txt`` and
    ``iui-catalog-v1.json``. Matches ``render_intelligent_ui_prompt`` in Rust."""
    spec = _load_catalog_spec()
    supported = set(client_components)
    if not all(base in supported for base in spec.base):
        return None

    snippets = [
        snippet
        for name, snippet in spec.optional_prompts
        if (
            ("Table" in supported and "Tr" in supported) if name == "Table" else (name in supported)
        )
    ]

    prompt = _load_prompt_template().rstrip("\n")
    if not snippets:
        prompt = prompt.replace("\n- Other elements: {{components}}.", "")
    else:
        prompt = prompt.replace("{{components}}", ", ".join(snippets))
    if not has_ask_user_question:
        prompt = prompt.replace(_ASK_USER_QUESTION_CLAUSE, _PLAIN_TEXT_ONLY_CLAUSE)
    return prompt
