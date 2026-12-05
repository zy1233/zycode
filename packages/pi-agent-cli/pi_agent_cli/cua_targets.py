"""Per-session element-token lookup for readable ``cua_*`` approval prompts and titles.

``cua-driver`` action tools address controls with opaque snapshot-bound handles such as
``s0000002c:5`` (row ``[5]`` of snapshot ``s0000002c``). This module indexes element rows from
recent ``cua_*`` observation tool results (``get_window_state``, ``get_browser_state``,
``run_steps`` observations, etc.) so permission prompts and tool titles can display the
corresponding element line (for example ``AXButton "Seven"``) without mutating tool arguments.
"""

from __future__ import annotations

import json
import re
from collections.abc import Mapping
from typing import Any

_MAX_INDEXED_TOKENS = 2048
_MAX_LABEL_CHARS = 100
_MAX_STEPS_SUMMARY_CHARS = 120
_MAX_WALK_DEPTH = 6

_ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")
_BIDI_RE = re.compile(r"[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]")
_CONTROL_WS_RE = re.compile(r"[\x00-\x1f\x7f\s]+")

_FULL_TOKEN_LINE_RE = re.compile(r"^\s*\[(?P<token>s[0-9a-fA-F]+:\d+)\]\s*(?P<desc>.+?)\s*$")
_ROW_INDEX_LINE_RE = re.compile(r"^\s*(?:[-*\u2022]\s+)?\[(?P<idx>\d+)\]\s*(?P<desc>.+?)\s*$")
_SNAPSHOT_ID_JSON_RE = re.compile(r'"snapshot_id"\s*:\s*"([^"\\]+)"')
_SNAPSHOT_ID_INT_JSON_RE = re.compile(r'"snapshot_id"\s*:\s*(\d+)')
_SNAPSHOT_ID_TEXT_RE = re.compile(r"\bsnapshot_id\s*[:=]\s*([A-Za-z0-9_-]+)")
_TREE_FIELD_RE = re.compile(r'"(?:tree_markdown|tree_diff)"\s*:\s*"')
_ELEMENT_OBJ_RE = re.compile(r"\{[^{}]*\"element_token\"\s*:\s*\"[^\"\\]+\"[^{}]*\}")


def sanitize_element_label(raw: str, *, max_chars: int = _MAX_LABEL_CHARS) -> str:
    """Make an accessibility element label single-line, BiDi-safe, and bounded."""
    text = _ANSI_RE.sub("", raw)
    text = _BIDI_RE.sub("", text)
    text = _CONTROL_WS_RE.sub(" ", text).strip()
    if len(text) <= max_chars:
        return text
    return text[: max(1, max_chars - 3)].rstrip() + "..."


def _normalize_snapshot_id(raw: Any) -> str | None:
    if isinstance(raw, str):
        cleaned = raw.strip()
        return cleaned or None
    if isinstance(raw, int) and not isinstance(raw, bool) and raw >= 0:
        return f"s{raw:08x}"
    return None


def _format_structured_element(elem: Mapping[str, Any]) -> str | None:
    role = elem.get("role")
    role_str = role.strip() if isinstance(role, str) else ""
    label_val: str | None = None
    for key in ("label", "title", "name", "description", "text"):
        candidate = elem.get(key)
        if isinstance(candidate, str) and candidate.strip():
            label_val = candidate.strip()
            break
    parts: list[str] = []
    if role_str:
        parts.append(role_str)
    if label_val:
        parts.append(f'"{label_val}"')
    if not parts:
        return None
    return sanitize_element_label(" ".join(parts))


def _unescape_truncated_json_string(fragment: str) -> str:
    """Extract and unescape a JSON string body even when truncated before its closing quote."""
    out: list[str] = []
    i = 0
    n = len(fragment)
    while i < n:
        ch = fragment[i]
        if ch == '"':
            break
        if ch == "\\" and i + 1 < n:
            nxt = fragment[i + 1]
            if nxt == "n":
                out.append("\n")
                i += 2
            elif nxt == "r":
                out.append("\r")
                i += 2
            elif nxt == "t":
                out.append("\t")
                i += 2
            elif nxt in ('"', "\\", "/"):
                out.append(nxt)
                i += 2
            elif nxt == "u" and i + 6 <= n:
                hex_part = fragment[i + 2 : i + 6]
                try:
                    out.append(chr(int(hex_part, 16)))
                    i += 6
                    continue
                except ValueError:
                    out.append(ch)
                    i += 1
            else:
                out.append(nxt)
                i += 2
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def _extract_texts(content: Any) -> list[str]:
    if isinstance(content, str):
        return [content] if content else []
    if hasattr(content, "content"):
        content = getattr(content, "content", None)
    if not isinstance(content, list):
        return []
    texts: list[str] = []
    for block in content:
        if isinstance(block, Mapping) and block.get("type") == "text":
            txt = block.get("text")
            if isinstance(txt, str) and txt:
                texts.append(txt)
        elif getattr(block, "type", None) == "text":
            txt = getattr(block, "text", None)
            if isinstance(txt, str) and txt:
                texts.append(txt)
    return texts


class CuaElementIndex:
    """Bounded per-session map from ``cua-driver`` ``element_token`` to readable element lines."""

    def __init__(self, *, max_entries: int = _MAX_INDEXED_TOKENS) -> None:
        self._max_entries = max(16, max_entries)
        self._tokens: dict[str, str] = {}

    def _put(self, token: str, label: str) -> None:
        key = token.strip()
        cleaned = sanitize_element_label(label)
        if not key or not cleaned:
            return
        if key in self._tokens:
            del self._tokens[key]
        self._tokens[key] = cleaned
        while len(self._tokens) > self._max_entries:
            self._tokens.pop(next(iter(self._tokens)))

    def _parse_tree_lines(self, tree_text: str, snapshot_id: str | None) -> int:
        added = 0
        for line in tree_text.splitlines():
            m_full = _FULL_TOKEN_LINE_RE.match(line)
            if m_full:
                self._put(m_full.group("token"), m_full.group("desc"))
                added += 1
                continue
            if snapshot_id is not None:
                m_row = _ROW_INDEX_LINE_RE.match(line)
                if m_row:
                    token = f"{snapshot_id}:{m_row.group('idx')}"
                    self._put(token, m_row.group("desc"))
                    added += 1
        return added

    def _walk_json(self, obj: Any, *, inherited_snapshot: str | None = None, depth: int = 0) -> int:
        if depth > _MAX_WALK_DEPTH:
            return 0
        added = 0
        if isinstance(obj, Mapping):
            snap = _normalize_snapshot_id(obj.get("snapshot_id")) or inherited_snapshot
            elements = obj.get("elements")
            if isinstance(elements, list):
                for elem in elements:
                    if not isinstance(elem, Mapping):
                        continue
                    raw_tok = elem.get("element_token")
                    token = raw_tok.strip() if isinstance(raw_tok, str) and raw_tok.strip() else ""
                    if not token and snap is not None:
                        idx = elem.get("element_index")
                        if isinstance(idx, int) and not isinstance(idx, bool):
                            token = f"{snap}:{idx}"
                    if not token:
                        continue
                    desc = _format_structured_element(elem)
                    if desc:
                        self._put(token, desc)
                        added += 1

            for field in ("tree_markdown", "tree_diff"):
                tree_val = obj.get(field)
                if isinstance(tree_val, str) and tree_val:
                    added += self._parse_tree_lines(tree_val, snap)

            for key, value in obj.items():
                if key in ("elements", "tree_markdown", "tree_diff"):
                    continue
                if isinstance(value, (Mapping, list)):
                    added += self._walk_json(value, inherited_snapshot=snap, depth=depth + 1)
            return added

        if isinstance(obj, list):
            for item in obj:
                if isinstance(item, (Mapping, list)):
                    added += self._walk_json(
                        item, inherited_snapshot=inherited_snapshot, depth=depth + 1
                    )
        return added

    def _parse_text_fallback(self, text: str) -> int:
        added = 0
        snap: str | None = None
        m_snap = _SNAPSHOT_ID_JSON_RE.search(text)
        if m_snap:
            snap = _normalize_snapshot_id(m_snap.group(1))
        else:
            m_snap_int = _SNAPSHOT_ID_INT_JSON_RE.search(text)
            if m_snap_int:
                snap = _normalize_snapshot_id(int(m_snap_int.group(1)))
            else:
                m_snap_txt = _SNAPSHOT_ID_TEXT_RE.search(text)
                if m_snap_txt:
                    snap = _normalize_snapshot_id(m_snap_txt.group(1))

        for match in _TREE_FIELD_RE.finditer(text):
            decoded = _unescape_truncated_json_string(text[match.end() :])
            added += self._parse_tree_lines(decoded, snap)

        for obj_match in _ELEMENT_OBJ_RE.finditer(text):
            try:
                elem = json.loads(obj_match.group(0))
            except Exception:
                continue
            if isinstance(elem, Mapping):
                raw_tok = elem.get("element_token")
                if isinstance(raw_tok, str) and raw_tok.strip():
                    desc = _format_structured_element(elem)
                    if desc:
                        self._put(raw_tok, desc)
                        added += 1

        added += self._parse_tree_lines(text, snap)
        return added

    def record_tool_result(self, tool_name: str, content: Any) -> int:
        """Index element tokens present in a ``cua_*`` tool result."""
        if not tool_name.startswith("cua_"):
            return 0
        added = 0
        for text in _extract_texts(content):
            stripped = text.strip()
            if not stripped:
                continue
            parsed_json: Any = None
            if stripped.startswith(("{", "[")):
                try:
                    parsed_json = json.loads(stripped)
                except Exception:
                    parsed_json = None
            if parsed_json is not None:
                added += self._walk_json(parsed_json)
            else:
                added += self._parse_text_fallback(text)
        return added

    def lookup(self, token: Any) -> str | None:
        if not isinstance(token, str):
            return None
        key = token.strip()
        if not key:
            return None
        return self._tokens.get(key)

    def _describe_single_mapping(self, mapping: Mapping[str, Any]) -> str | None:
        direct = self.lookup(mapping.get("element_token"))
        if direct:
            return direct
        target = mapping.get("target")
        if isinstance(target, Mapping):
            nested = self.lookup(target.get("element_token"))
            if nested:
                return nested
        src = self.lookup(mapping.get("from_element_token") or mapping.get("source_element_token"))
        dst = self.lookup(mapping.get("to_element_token") or mapping.get("target_element_token"))
        if src and dst:
            return sanitize_element_label(f"{src} -> {dst}", max_chars=_MAX_STEPS_SUMMARY_CHARS)
        if src:
            return sanitize_element_label(f"from {src}")
        if dst:
            return sanitize_element_label(f"to {dst}")
        return None

    def describe_tool_input(self, tool_name: str, args: Any) -> str | None:
        """Return a readable target description for a ``cua_*`` tool call, if resolvable."""
        if not tool_name.startswith("cua_") or not isinstance(args, Mapping):
            return None
        single = self._describe_single_mapping(args)
        if single:
            return single
        steps = args.get("steps")
        if isinstance(steps, list) and steps:
            labels: list[str] = []
            for step in steps:
                if not isinstance(step, Mapping):
                    continue
                resolved = self._describe_single_mapping(step)
                if resolved is None and isinstance(step.get("arguments"), Mapping):
                    resolved = self._describe_single_mapping(step["arguments"])
                if resolved is None and isinstance(step.get("args"), Mapping):
                    resolved = self._describe_single_mapping(step["args"])
                if resolved:
                    labels.append(resolved)
            if labels:
                shown = labels[:3]
                summary = ", ".join(shown)
                extra = len(labels) - len(shown)
                if extra > 0:
                    summary = f"{summary} (+{extra} more)"
                return sanitize_element_label(summary, max_chars=_MAX_STEPS_SUMMARY_CHARS)
        return None
