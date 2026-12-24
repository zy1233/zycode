"""Project AgentEvent onto standard ACP session/update payloads."""

from __future__ import annotations

import json
import re
from collections.abc import Iterator
from typing import Any

from acp.helpers import (
    image_block,
    start_tool_call,
    text_block,
    tool_content,
    tool_diff_content,
    tool_terminal_ref,
    update_agent_message_text,
    update_agent_thought_text,
    update_tool_call,
)
from acp.schema import (
    AgentMessageChunk,
    AgentThoughtChunk,
    ToolCallProgress,
    ToolCallStart,
    UserMessageChunk,
)

from pi_agent_core.types import AgentEvent
from pi_agent_harness.skills import skill_invocation_command

_KIND: dict[str, str] = {
    "read": "read",
    "edit": "edit",
    "write": "edit",
    "bash": "execute",
    "grep": "search",
    "find": "search",
    "ls": "search",
    "codemode": "execute",
    "tool_search": "search",
    "enter_plan": "switch_mode",
    "submit_plan": "switch_mode",
}

_CUA_READ_TOOLS: frozenset[str] = frozenset(
    {
        "cua_list_apps",
        "cua_list_windows",
        "cua_get_window_state",
        "cua_get_desktop_state",
        "cua_get_screen_size",
        "cua_get_cursor_position",
        "cua_verify_state",
        "cua_zoom",
        "cua_parse_visual_regions",
        "cua_get_browser_state",
        "cua_page",
        "cua_get_guide",
        "cua_health_report",
        "cua_check_permissions",
        "cua_check_for_update",
        "cua_get_session",
        "cua_list_sessions",
        "cua_get_agent_cursor_state",
        "cua_get_recording_state",
        "cua_get_config",
        "cua_debug_window_info",
    }
)

_terminal_stream_offsets: dict[str, int] = {}
_tool_call_args: dict[str, Any] = {}
_last_tool_progress: dict[str, str] = {}
_MAX_TRACKED_TOOL_CALL_ARGS = 512


#: ``_meta`` key of a ``tool_call`` (and of a permission request's ``toolCall``) that holds the
#: tool's own name, such as ``bash`` (ACP extension X12). ACP has no tool-name field, and the
#: ``title`` is for people.
TOOL_NAME_META = "pi/toolName"

#: ``_meta`` key of a ``tool_call_update`` that holds the card of a sub-agent tool (``task``,
#: ``swarm``): the ``details["progress"]`` of its partial or final result (ACP extension X14).
PROGRESS_META = "pi/progress"
BLOCKS_META = "pi/blocks"
#: ``_meta`` key of a ``tool_call_update`` carrying live sub-agent events (ACP extension X16).
SUBAGENT_EVENTS_META = "pi/subagentEvents"
#: ``_meta`` key of a permission request's ``toolCall`` carrying runtime attribution (X16).
ORIGIN_META = "pi/origin"
#: ``_meta`` key of a finished ``tool_call_update``: the call has a page (MCP Apps, X17).
MCP_APP_META = "pi/mcpApp"


def _progress_meta(result: Any) -> dict[str, Any] | None:
    """X14, X15 and X16: ``{"pi/progress": card, "pi/blocks": [...], "pi/subagentEvents": [...]}``
    from the result's details, each only when present (and non-empty for ``subagentEvents``);
    ``None`` when none are."""
    details = getattr(result, "details", None)
    if details is None and isinstance(result, dict):
        details = result.get("details")
    if not isinstance(details, dict):
        return None
    meta: dict[str, Any] = {}
    card = details.get("progress")
    if isinstance(card, dict):
        meta[PROGRESS_META] = card
    blocks = details.get("blocks")
    if isinstance(blocks, list):
        meta[BLOCKS_META] = blocks
    subagent_events = details.get("subagentEvents")
    if isinstance(subagent_events, list) and subagent_events:
        meta[SUBAGENT_EVENTS_META] = subagent_events
    return meta or None


def _cua_tool_title(name: str, args: dict[str, Any]) -> str:
    target = args.get("target")
    pid = target.get("pid") if isinstance(target, dict) else args.get("pid")
    window_id = target.get("window_id") if isinstance(target, dict) else args.get("window_id")

    if name == "cua_launch_app":
        app_name = args.get("app") or args.get("name") or args.get("bundle_id")
        if app_name:
            return f"cua_launch_app {app_name}"
    elif name == "cua_run_steps":
        steps = args.get("steps")
        if isinstance(steps, list):
            unit = "step" if len(steps) == 1 else "steps"
            return f"cua_run_steps ({len(steps)} {unit})"
    elif name == "cua_get_guide":
        topic = args.get("topic")
        if topic:
            return f"cua_get_guide {topic}"
    elif name == "cua_verify_state":
        preds = args.get("predicates")
        if isinstance(preds, list):
            unit = "predicate" if len(preds) == 1 else "predicates"
            if pid is not None:
                return f"cua_verify_state (pid={pid}, {len(preds)} {unit})"
            return f"cua_verify_state ({len(preds)} {unit})"

    if isinstance(target, dict) and target.get("kind") == "desktop":
        display_id = target.get("display_id") or "primary"
        return f"{name} (desktop={display_id})"
    if pid is not None and window_id is not None:
        return f"{name} (pid={pid}, window={window_id})"
    if pid is not None:
        return f"{name} (pid={pid})"
    return name


_SWARM_TITLE_CHARS = 80


def tool_title(name: str, args: Any = None) -> str:
    """Derive a human-readable title for a tool call (displayed in ACP clients like Zed)."""
    if isinstance(args, dict):
        if name == "bash":
            cmd = args.get("command")
            if cmd:
                return str(cmd)
        elif name in {"write", "edit", "read"}:
            path = args.get("path")
            if path:
                return f"{name} {path}"
        elif name in {"grep", "find"}:
            pattern = args.get("pattern")
            path = args.get("path")
            if pattern and path:
                return f"{name} {pattern} {path}"
            if pattern:
                return f"{name} {pattern}"
        elif name == "ls":
            path = args.get("path", ".")
            return f"ls {path}"
        elif name == "codemode":
            code = args.get("code")
            if isinstance(code, str) and code.strip():
                line_count = len(code.strip().splitlines())
                unit = "line" if line_count == 1 else "lines"
                return f"codemode ({line_count} {unit})"
            return "codemode"
        elif name == "enter_plan":
            # Why the model plans first, for the user.
            reason = args.get("reason")
            if isinstance(reason, str) and reason.strip():
                return f"Plan mode: {reason}"
        elif name == "submit_plan":
            return "Plan"
        elif name == "task":
            description = args.get("description")
            if isinstance(description, str) and description.strip():
                return f"task {description.strip()}"
            return "task"
        elif name == "swarm":
            # The start of the goal: its first line, on one line, at most 80 characters.
            goal = args.get("goal")
            if isinstance(goal, str) and goal.strip():
                first = " ".join(goal.strip().splitlines()[0].split())
                if len(first) > _SWARM_TITLE_CHARS:
                    first = first[: _SWARM_TITLE_CHARS - 3] + "..."
                return f"swarm {first}"
            return "swarm"
        elif name == "tool_search":
            query = args.get("query")
            if query:
                return f"tool_search {query}"
            return "tool_search"
        elif name.startswith("cua_"):
            return _cua_tool_title(name, args)
    return name


def _extract_exit_code(result: Any, is_error: bool) -> int:
    if not is_error:
        return 0
    details = getattr(result, "details", None)
    if isinstance(details, dict) and "exit_code" in details:
        try:
            return int(details["exit_code"])
        except (ValueError, TypeError):
            pass
    text = _text_from_result(result)
    m = re.search(r"Command exited with code (\d+)", text)
    if m:
        try:
            return int(m.group(1))
        except (ValueError, TypeError):
            pass
    return 1


SessionUpdate = (
    AgentMessageChunk | AgentThoughtChunk | ToolCallStart | ToolCallProgress | UserMessageChunk
)


def tool_kind(name: str) -> str:
    if name in _KIND:
        return _KIND[name]
    if name in _CUA_READ_TOOLS:
        return "read"
    if name.startswith("cua_"):
        return "execute"
    return "other"


def project_event(
    event: AgentEvent,
    cwd: str | None = None,
    cua_target_resolver: Any = None,
) -> Iterator[SessionUpdate]:
    etype = getattr(event, "type", None)
    if etype == "notice":
        # A line an extension sent to the user (``ExtensionAPI.notify``), no part of a turn.
        text = getattr(event, "text", None)
        if isinstance(text, str) and text.strip():
            yield update_agent_message_text(text)
        return

    if etype == "message_end":
        message = getattr(event, "message", None)
        stop = getattr(message, "stopReason", None)
        err = getattr(message, "errorMessage", None)
        if stop == "error" and err:
            yield update_agent_message_text(f"Error: {err}")
        return

    if etype == "message_update":
        ame = getattr(event, "assistant_message_event", None)
        ame_type = getattr(ame, "type", None)
        if ame_type == "text_delta":
            delta = getattr(ame, "delta", "") or ""
            if delta:
                yield update_agent_message_text(delta)
        elif ame_type == "thinking_delta":
            delta = getattr(ame, "delta", "") or ""
            if delta:
                yield update_agent_thought_text(delta)
        return

    if etype == "tool_execution_start":
        _last_tool_progress.pop(event.tool_call_id, None)
        name = event.tool_name
        title = tool_title(name, event.args)
        if name.startswith("cua_") and callable(cua_target_resolver):
            resolved = cua_target_resolver(name, event.args)
            if isinstance(resolved, str) and resolved:
                title = f"{name} — {resolved}"
        field_meta: dict[str, Any] | None = None
        content: list[Any] | None = None
        if name in {"edit", "write"} and isinstance(event.args, dict):
            if event.tool_call_id not in _tool_call_args:
                while len(_tool_call_args) >= _MAX_TRACKED_TOOL_CALL_ARGS:
                    _tool_call_args.pop(next(iter(_tool_call_args)))
            _tool_call_args[event.tool_call_id] = event.args
        elif name == "bash":
            _terminal_stream_offsets[event.tool_call_id] = 0
            term_info: dict[str, Any] = {"terminal_id": event.tool_call_id}
            if cwd:
                term_info["cwd"] = str(cwd)
            field_meta = {"terminal_info": term_info}
            content = [tool_terminal_ref(event.tool_call_id)]

        start = start_tool_call(
            event.tool_call_id,
            title,
            kind=tool_kind(name),  # type: ignore[arg-type]
            status="pending",
            raw_input=event.args,
            content=content,
        )
        # X12: the tool's own name; ACP's tool_call has no field for it.
        start.field_meta = {**(field_meta or {}), TOOL_NAME_META: name}
        yield start
        return

    if etype == "tool_execution_update":
        name = getattr(event, "tool_name", "")
        field_meta: dict[str, Any] | None = None
        content: list[Any] | None = None
        if name == "bash":
            text = _text_from_result(event.partial_result)
            offset = _terminal_stream_offsets.get(event.tool_call_id, 0)
            delta = text[offset:]
            if delta:
                _terminal_stream_offsets[event.tool_call_id] = len(text)
                field_meta = {
                    "terminal_output": {
                        "terminal_id": event.tool_call_id,
                        "data": delta,
                    }
                }
            content = [tool_terminal_ref(event.tool_call_id)]
            if text:
                content.append(tool_content(text_block(text)))
        else:
            content = _partial_content(event.partial_result)
            field_meta = _progress_meta(event.partial_result)
            if field_meta and PROGRESS_META in field_meta:
                encoded = json.dumps(field_meta[PROGRESS_META], sort_keys=True, ensure_ascii=False)
                if _last_tool_progress.get(event.tool_call_id) == encoded:
                    field_meta = {k: v for k, v in field_meta.items() if k != PROGRESS_META} or None
                else:
                    if event.tool_call_id not in _last_tool_progress:
                        while len(_last_tool_progress) >= _MAX_TRACKED_TOOL_CALL_ARGS:
                            _last_tool_progress.pop(next(iter(_last_tool_progress)))
                    _last_tool_progress[event.tool_call_id] = encoded

        prog = update_tool_call(
            event.tool_call_id,
            status="in_progress",
            content=content,
        )
        if field_meta:
            prog.field_meta = field_meta
        yield prog
        return

    if etype == "tool_execution_end":
        _last_tool_progress.pop(event.tool_call_id, None)
        name = event.tool_name
        status = "failed" if event.is_error else "completed"
        args = getattr(event, "args", None) or _tool_call_args.pop(event.tool_call_id, None)
        field_meta: dict[str, Any] | None = None
        if name == "bash":
            text = _text_from_result(event.result)
            offset = _terminal_stream_offsets.pop(event.tool_call_id, 0)
            delta = text[offset:]
            exit_code = _extract_exit_code(event.result, event.is_error)
            term_meta: dict[str, Any] = {
                "terminal_exit": {
                    "terminal_id": event.tool_call_id,
                    "exit_code": exit_code,
                }
            }
            if delta:
                term_meta["terminal_output"] = {
                    "terminal_id": event.tool_call_id,
                    "data": delta,
                }
            field_meta = term_meta
            content_list: list[Any] = [tool_terminal_ref(event.tool_call_id)]
            if text:
                content_list.append(tool_content(text_block(text)))
        else:
            content_list = _result_content(name, args, event.result, event.is_error)
            field_meta = _progress_meta(event.result)
            # X17: the call has a page. Only here, in the live update: a chat that is opened again
            # has no page to open.
            details = getattr(event.result, "event_details", None)
            page = details.get("mcpApp") if isinstance(details, dict) else None
            if page is not None and not event.is_error:
                field_meta = {**(field_meta or {}), MCP_APP_META: page}

        prog = update_tool_call(
            event.tool_call_id,
            status=status,
            content=content_list,
            raw_output=_raw_output(event.result, tool_name=name),
        )
        if field_meta:
            prog.field_meta = field_meta
        yield prog
        return


def _format_approx_image_size(data: Any) -> str:
    if not isinstance(data, str) or not data:
        return ""
    stripped = data.strip()
    approx_bytes = (len(stripped.rstrip("=")) * 3) // 4
    if approx_bytes <= 0:
        return ""
    if approx_bytes >= 1024 * 1024:
        return f"~{approx_bytes / (1024 * 1024):.2f} MB"
    if approx_bytes >= 1024:
        return f"~{max(1, round(approx_bytes / 1024))} KB"
    return f"~{approx_bytes} B"


def _acp_image_placeholder(block: Any, *, computer_use: bool) -> str:
    if isinstance(block, dict):
        mime = str(block.get("mimeType") or block.get("mime_type") or "image/png").strip()
        data = block.get("data")
    else:
        mime = str(
            getattr(block, "mimeType", None) or getattr(block, "mime_type", None) or "image/png"
        ).strip()
        data = getattr(block, "data", None)
    mime = mime or "image/png"
    size = _format_approx_image_size(data)
    meta = f"{mime}, {size}" if size else mime
    prefix = "Computer-use screenshot" if computer_use else "Image"
    return f"[{prefix} omitted from ACP update ({meta})]"


def _is_computer_use_result(tool_name: str, details: Any) -> bool:
    if tool_name.startswith("cua_"):
        return True
    return isinstance(details, dict) and isinstance(details.get("computer_use"), dict)


def _text_from_result(result: Any) -> str:
    if result is None:
        return ""
    content = getattr(result, "content", None)
    if isinstance(content, list):
        parts: list[str] = []
        for block in content:
            if isinstance(block, dict) and block.get("type") == "text":
                parts.append(str(block.get("text") or ""))
            elif getattr(block, "type", None) == "text":
                parts.append(str(getattr(block, "text", "") or ""))
        return "".join(parts)
    return str(result)


def _partial_content(partial: Any) -> list[Any] | None:
    text = _text_from_result(partial)
    if not text:
        return None
    return [tool_content(text_block(text))]


# The largest file text, in UTF-8 bytes, that a ``write`` result carries in its diff.
_MAX_WRITE_DIFF_BYTES = 256 * 1024


def _result_content(
    tool_name: str, args: Any, result: Any, is_error: bool = False
) -> list[Any] | None:
    details = getattr(result, "details", None) if result is not None else None
    path = None
    if isinstance(args, dict):
        path = args.get("path")
    if path is None and isinstance(details, dict):
        path = details.get("path")
    if is_error and tool_name in {"edit", "write"}:
        # A failed edit or write changed nothing that a diff could show: its message only.
        text = _text_from_result(result)
        return [tool_content(text_block(text))] if text else None
    if tool_name == "write" and path and isinstance(args, dict):
        # The new text of the file is the tool's input; the text it replaced is not known here
        # (``oldText`` absent, as for a new file).
        content = args.get("content")
        if isinstance(content, str):
            if len(content.encode("utf-8")) <= _MAX_WRITE_DIFF_BYTES:
                return [tool_diff_content(str(path), content)]
            # Too large to carry: the tool's message as text, not as the file's text.
            text = _text_from_result(result)
            return [tool_content(text_block(text))] if text else None
    if tool_name in {"edit", "write"} and path:
        event_details = getattr(result, "event_details", None)
        for source in (event_details, details):
            if not isinstance(source, dict):
                continue
            old_text = source.get("old_text", source.get("oldText"))
            new_text = source.get("new_text", source.get("newText"))
            if isinstance(new_text, str) and (old_text is None or isinstance(old_text, str)):
                return [tool_diff_content(str(path), new_text, old_text)]
        if isinstance(details, dict):
            patch = details.get("diff") or details.get("patch")
            if patch:
                return [tool_diff_content(str(path), str(patch))]
        text = _text_from_result(result)
        if text:
            return [tool_diff_content(str(path), text)]
    text = _text_from_result(result)
    if text:
        return [tool_content(text_block(text))]
    raw_content = getattr(result, "content", None) if result is not None else None
    if isinstance(raw_content, list):
        is_cua = _is_computer_use_result(tool_name, details)
        placeholders = [
            _acp_image_placeholder(block, computer_use=is_cua)
            for block in raw_content
            if (isinstance(block, dict) and block.get("type") == "image")
            or getattr(block, "type", None) == "image"
        ]
        if placeholders:
            return [tool_content(text_block("\n".join(placeholders)))]
    return None


def _raw_output(result: Any, *, tool_name: str = "") -> Any:
    if result is None:
        return None
    if hasattr(result, "model_dump"):
        dumped: Any = result.model_dump(exclude_none=True)
    elif isinstance(result, dict):
        dumped = dict(result)
    else:
        return result
    if not isinstance(dumped, dict):
        return dumped
    content = dumped.get("content")
    if not isinstance(content, list):
        return dumped
    if not any(isinstance(b, dict) and b.get("type") == "image" for b in content):
        return dumped
    is_cua = _is_computer_use_result(tool_name, dumped.get("details"))
    new_content: list[Any] = []
    for block in content:
        if isinstance(block, dict) and block.get("type") == "image":
            new_content.append(
                {
                    "type": "text",
                    "text": _acp_image_placeholder(block, computer_use=is_cua),
                }
            )
        else:
            new_content.append(block)
    copied = dict(dumped)
    copied["content"] = new_content
    return copied


def _user_message_text(message: Any) -> str:
    content = getattr(message, "content", None)
    if content is None and isinstance(message, dict):
        content = message.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts: list[str] = []
        for item in content:
            if isinstance(item, dict) and item.get("type") == "text":
                parts.append(str(item.get("text", "")))
            elif getattr(item, "type", None) == "text":
                parts.append(str(getattr(item, "text", "")))
        return "".join(parts)
    return ""


def project_steered_user_message(
    message: Any, steer_id: str | None = None
) -> UserMessageChunk | None:
    """Project a live steered ``UserMessage`` onto a ``UserMessageChunk`` with steer metadata."""
    text = _user_message_text(message)
    if not text:
        return None
    meta: dict[str, Any] = {"pi/steered": True}
    if steer_id:
        meta["pi/steerId"] = steer_id
    return UserMessageChunk(
        content=text_block(skill_invocation_command(text) or text),
        session_update="user_message_chunk",
        field_meta=meta,
    )


def project_message_replay(message: Any) -> Iterator[SessionUpdate]:
    """Project a stored historical message onto ACP session_update events with replay meta."""
    role = getattr(message, "role", None)
    if role is None and isinstance(message, dict):
        role = message.get("role")

    replay_meta: dict[str, Any] = {"isReplay": True}

    if role == "user":
        user_meta: dict[str, Any] = dict(replay_meta)
        steered = getattr(message, "steered", None)
        if steered is None and isinstance(message, dict):
            steered = message.get("steered")
        if steered is True:
            user_meta["pi/steered"] = True
            steer_id = getattr(message, "steerId", None)
            if steer_id is None and isinstance(message, dict):
                steer_id = message.get("steerId")
            if isinstance(steer_id, str) and steer_id:
                user_meta["pi/steerId"] = steer_id

        text = _user_message_text(message)
        if text:
            # A prompt that ran a skill is stored with the text of the skill. The replay
            # shows the line that the user typed, as the client showed it the first time.
            chunk = UserMessageChunk(
                content=text_block(skill_invocation_command(text) or text),
                session_update="user_message_chunk",
                field_meta=user_meta,
            )
            yield chunk

        content = getattr(message, "content", None)
        if content is None and isinstance(message, dict):
            content = message.get("content")
        if isinstance(content, list):
            for block in content:
                btype = (
                    block.get("type") if isinstance(block, dict) else getattr(block, "type", None)
                )
                if btype != "image":
                    continue
                data = block.get("data") if isinstance(block, dict) else getattr(block, "data", "")
                mime = (
                    block.get("mimeType")
                    if isinstance(block, dict)
                    else getattr(block, "mimeType", None)
                ) or "image/png"
                if isinstance(data, str) and data:
                    yield UserMessageChunk(
                        content=image_block(data, str(mime)),
                        session_update="user_message_chunk",
                        field_meta=user_meta,
                    )
        return

    if role == "assistant":
        content = getattr(message, "content", None)
        if content is None and isinstance(message, dict):
            content = message.get("content")
        if not isinstance(content, list):
            return

        for block in content:
            btype = block.get("type") if isinstance(block, dict) else getattr(block, "type", None)
            if btype == "thinking":
                t = (
                    block.get("thinking")
                    if isinstance(block, dict)
                    else getattr(block, "thinking", None)
                )
                if t:
                    chunk = update_agent_thought_text(str(t))
                    chunk.field_meta = replay_meta
                    yield chunk
            elif btype == "text":
                txt = block.get("text") if isinstance(block, dict) else getattr(block, "text", None)
                if txt:
                    chunk = update_agent_message_text(str(txt))
                    chunk.field_meta = replay_meta
                    yield chunk
            elif btype == "toolCall":
                tc_id = block.get("id") if isinstance(block, dict) else getattr(block, "id", None)
                tc_name = (
                    block.get("name") if isinstance(block, dict) else getattr(block, "name", None)
                )
                tc_args = (
                    block.get("arguments")
                    if isinstance(block, dict)
                    else getattr(block, "arguments", None)
                )
                if tc_id and tc_name:
                    tc_title = tool_title(str(tc_name), tc_args)
                    content = None
                    replay_tool_meta = {**replay_meta, TOOL_NAME_META: str(tc_name)}
                    if str(tc_name) == "bash":
                        replay_tool_meta["terminal_info"] = {"terminal_id": str(tc_id)}
                        content = [tool_terminal_ref(str(tc_id))]
                    tc = start_tool_call(
                        str(tc_id),
                        tc_title,
                        kind=tool_kind(str(tc_name)),  # type: ignore[arg-type]
                        status="completed",
                        raw_input=tc_args,
                        content=content,
                    )
                    tc.field_meta = replay_tool_meta
                    yield tc
        return

    if role == "toolResult":
        tc_id = getattr(message, "toolCallId", None)
        if tc_id is None and isinstance(message, dict):
            tc_id = message.get("toolCallId")
        tc_name = getattr(message, "toolName", None)
        if tc_name is None and isinstance(message, dict):
            tc_name = message.get("toolName")
        is_err = getattr(message, "isError", False)
        if is_err is False and isinstance(message, dict):
            is_err = message.get("isError", False)
        details = getattr(message, "details", None)
        if details is None and isinstance(message, dict):
            details = message.get("details")

        if tc_id:
            txt = _text_from_result(message)
            content_list = None
            replay_result_meta = dict(replay_meta)
            if str(tc_name) == "bash":
                exit_code = _extract_exit_code(message, is_err)
                if txt:
                    replay_result_meta["terminal_output"] = {
                        "terminal_id": str(tc_id),
                        "data": txt,
                    }
                replay_result_meta["terminal_exit"] = {
                    "terminal_id": str(tc_id),
                    "exit_code": exit_code,
                }
                content_list = [tool_terminal_ref(str(tc_id))]
                if txt:
                    content_list.append(tool_content(text_block(txt)))
            elif tc_name and tc_name in {"edit", "write"}:
                content_list = _result_content(tc_name, details, message, bool(is_err))
            if not content_list and txt:
                content_list = [tool_content(text_block(txt))]
            # X14 and X15: the last card and the result blocks are in the stored details, so a
            # session that is opened again shows them as the live call did.
            replay_result_meta.update(_progress_meta({"details": details}) or {})
            status = "failed" if is_err else "completed"
            update = update_tool_call(
                str(tc_id),
                status=status,
                content=content_list,
                raw_output=txt or None,
            )
            update.field_meta = replay_result_meta
            yield update
        return
