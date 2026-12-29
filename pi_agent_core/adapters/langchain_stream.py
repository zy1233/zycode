"""LangChain stream adapter — StreamFn replacement for pi-ai streamSimple."""

from __future__ import annotations

import asyncio
import contextlib
import inspect
import json
import logging
import os
import random
import time
from typing import Any
from urllib.parse import urlsplit

from pi_agent_core.adapters.deepseek_replay import details_gate, replaying_chat_deepseek
from pi_agent_core.adapters.deepseek_replay import is_deepseek_api as _is_deepseek_api
from pi_agent_core.adapters.langchain_convert import agent_tool_to_lc_schema, convert_to_langchain
from pi_agent_core.adapters.openai_native import (
    NativeRequest,
    ThinkingOf,
    native_request,
    openai_messages,
)
from pi_agent_core.adapters.openai_native import preload as preload_native
from pi_agent_core.adapters.openai_reasoning import (
    GOOGLE_THOUGHT_FLAG,
    ThoughtTagSplitter,
    reasoning_chat_openai,
)
from pi_agent_core.adapters.openrouter import endpoint_of, missing_headers
from pi_agent_core.adapters.reasoning_details import (
    REASONING_DETAILS,
    Collector,
    Gate,
    details_by_default,
    from_chunk,
    is_refusal,
    service_address,
)
from pi_agent_core.adapters.sdk_passthrough import pass_lists_through
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.frozen import is_frozen
from pi_agent_core.messages import (
    AssistantMessage,
    ThinkingContent,
    ToolCallContent,
    Usage,
)
from pi_agent_core.transform import transform_messages
from pi_agent_core.types import (
    DoneEvent,
    ErrorEvent,
    LlmContext,
    Model,
    StartEvent,
    StreamOptions,
    TextDeltaEvent,
    TextEndEvent,
    TextStartEvent,
    ThinkingDeltaEvent,
    ThinkingEndEvent,
    ThinkingFormat,
    ThinkingLevel,
    ThinkingStartEvent,
    ToolCallDeltaEvent,
    ToolCallEndEvent,
    ToolCallStartEvent,
)

logger = logging.getLogger("pi_agent_core.langchain_stream")

# Each table must name every ThinkingLevel (a test checks it). A level that a table lacks sends no
# parameter, and the model then thinks at the default of the provider, or not at all.
_ANTHROPIC_BUDGET: dict[ThinkingLevel, int | None] = {
    "off": None,
    "minimal": 1024,
    "low": 4096,
    "medium": 10000,
    "high": 20000,
    "xhigh": 40000,
    # A budget has no step above xhigh, so max is the budget of xhigh.
    "max": 40000,
}

_OPENAI_EFFORT: dict[ThinkingLevel, str | None] = {
    "off": None,
    "minimal": "low",
    "low": "low",
    "medium": "medium",
    "high": "high",
    "xhigh": "high",
    # Sent as it is. A model that does not take it (an older OpenAI model, for example) answers
    # with an error, and nothing is lowered here: the user asked for max.
    "max": "max",
}

# DeepSeek's own mapping for pi ("reasoningEffortMap" in
# https://api-docs.deepseek.com/quick_start/agent_integrations/pi_mono): every level below
# xhigh is "high", xhigh is "max". The level max is "max" too.
_DEEPSEEK_EFFORT: dict[ThinkingLevel, str | None] = {
    "off": None,
    "minimal": "high",
    "low": "high",
    "medium": "high",
    "high": "high",
    "xhigh": "max",
    "max": "max",
}

# Google's OpenAI-compatible docs list minimal/low/medium/high (lowercase) for Gemini 3+.
# Google defines no xhigh or max level, so both map to "high".
_GEMINI_THINKING_LEVEL: dict[ThinkingLevel, str | None] = {
    "off": None,
    "minimal": "minimal",
    "low": "low",
    "medium": "medium",
    "high": "high",
    "xhigh": "high",
    "max": "high",
}

# LangChain ends a stream when no chunk comes for 120 seconds (``stream_chunk_timeout``). A model
# that thinks at a high level can be silent for longer: the gateway sends no chunk while the model
# thinks, and the answer was going well. So these levels get more time. A level that is not in
# the table keeps the limit of LangChain. ``Model.stream_chunk_timeout`` and the variable
# ``LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S`` replace the table (``_stream_chunk_timeout``). The
# values are a decision of the owner (2026-12-10): docs/specs/2026-12-10-stream-chunk-timeout.md.
_STREAM_CHUNK_TIMEOUT_BY_LEVEL: dict[ThinkingLevel, float] = {
    "high": 900.0,
    "xhigh": 1800.0,
    "max": 7200.0,
}

# The variable that sets the limit of LangChain for all chat models of the process. It is read by
# LangChain when the chat model is made.
_STREAM_CHUNK_TIMEOUT_ENV = "LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S"

_GOOGLE_OPENAI_HOSTS = (
    "generativelanguage.googleapis.com",
    "aiplatform.googleapis.com",
)

# Anthropic requires max_tokens to exceed the thinking budget; reserve room for
# the visible answer on top of the budget.
_THINKING_OUTPUT_HEADROOM = 8192

# Transient failures worth retrying: timeouts, rate limits, server errors,
# Anthropic overloaded (529).
_RETRYABLE_STATUS = {408, 429, 500, 502, 503, 504, 529}

# Connection-level exceptions (openai/anthropic SDK and httpx) matched by name
# so the optional provider packages are not imported here. The names of the base
# classes count too: langchain-openai raises its own subclasses of the SDK's
# errors (``OpenAIConnectionError``, ``OpenAITimeoutError``).
_RETRYABLE_EXC_NAMES = frozenset(
    {
        "APIConnectionError",
        "APITimeoutError",
        "ConnectError",
        "ConnectTimeout",
        "ReadTimeout",
        "ReadError",
        "RemoteProtocolError",
        "TimeoutException",
    }
)


def _tool_call_slot(chunk: Any, calls: dict[int, dict], open_call: int | None) -> int:
    """The tool call of ``calls`` that a streamed tool-call chunk belongs to.

    That is the ``index`` of the chunk. Some OpenAI-format servers send no index (LangChain
    then gives ``None``). For them this does what pi's ``openai-completions`` does: a chunk
    with an id that is not the id of the open call starts a new call, and each other chunk
    continues the open call.
    """
    index = chunk.get("index")
    if isinstance(index, int):
        return index
    call_id = chunk.get("id")
    if open_call is not None and (not call_id or calls[open_call]["id"] == call_id):
        return open_call
    return max(calls) + 1 if calls else 0


class _Aborted(Exception):
    """Internal marker: the stream was aborted via options.signal."""


def _is_retryable_error(error: BaseException) -> bool:
    status = getattr(error, "status_code", None)
    if isinstance(status, int):
        return status in _RETRYABLE_STATUS
    return any(cls.__name__ in _RETRYABLE_EXC_NAMES for cls in type(error).__mro__)


def _retry_after_seconds(error: BaseException) -> float | None:
    """Read a numeric Retry-After header off an SDK error, if present."""
    headers = getattr(getattr(error, "response", None), "headers", None)
    if headers is None or not hasattr(headers, "get"):
        return None
    value = headers.get("retry-after")
    if value is None:
        return None
    try:
        return max(float(value), 0.0)
    except (TypeError, ValueError):
        return None


def _retry_delay(error: BaseException, attempt: int, base: float, cap: float) -> float:
    """Server-provided Retry-After wins; otherwise exponential backoff with jitter."""
    retry_after = _retry_after_seconds(error)
    if retry_after is not None:
        return min(retry_after, cap)
    delay = min(base * (2**attempt), cap)
    return min(delay + random.uniform(0, delay * 0.25), cap)


def _apply_reasoning_params(
    kwargs: dict[str, Any],
    model: Model,
    level: ThinkingLevel | None,
) -> dict[str, Any]:
    """Inject provider reasoning params as top-level constructor arguments.

    Both gates must be open: `model.reasoning` declares the capability (models
    without it reject these params at the API), and `level` is the per-request
    switch. This also keeps request params consistent with transform_messages,
    which strips thinking history for models with reasoning=False.

    The one exception is DeepSeek's own API, which thinks unless told not to: there the
    absence of a parameter means "think", so not thinking is an explicit request too
    (`_apply_deepseek_thinking`).
    """
    provider = model.provider.lower()
    if provider == "deepseek" and _is_deepseek_api(model.base_url):
        return _apply_deepseek_thinking(kwargs, _deepseek_thinking_level(model, level))

    if not level or level == "off" or not model.reasoning:
        return kwargs

    if provider == "anthropic":
        budget = _ANTHROPIC_BUDGET.get(level)
        if budget is not None:
            kwargs = {**kwargs, "thinking": {"type": "enabled", "budget_tokens": budget}}
            kwargs.setdefault("max_tokens", budget + _THINKING_OUTPUT_HEADROOM)
    elif provider == "openai":
        if _openai_thinking_format(model) == "gemini":
            return _apply_gemini_openai_thinking(kwargs, level)
        effort = _OPENAI_EFFORT.get(level)
        if effort is not None:
            kwargs = {**kwargs, "reasoning_effort": effort}
    return kwargs


def _is_google_openai_api(base_url: str | None) -> bool:
    """True for Google's own OpenAI-compatible endpoints (Gemini Developer API / Vertex AI)."""
    url = (base_url or "").strip()
    if not url:
        return False
    host = (urlsplit(url if "://" in url else f"//{url}").hostname or "").lower()
    if any(host == domain or host.endswith(f".{domain}") for domain in _GOOGLE_OPENAI_HOSTS):
        return True
    return host.endswith("-aiplatform.googleapis.com")


def _is_gemini_2_5_model(model_id: str) -> bool:
    """True for Gemini 2.5 model ids (e.g. 'gemini-2.5-pro', 'models/gemini-2.5-flash')."""
    leaf = model_id.strip().lower().rsplit("/", 1)[-1]
    return leaf.startswith("gemini-2.5") or leaf.startswith("gemini-2-5")


def _openai_thinking_format(model: Model) -> ThinkingFormat:
    """Wire format of thinking requests for ``provider == "openai"``."""
    if model.thinking_format is not None:
        return model.thinking_format
    if _is_google_openai_api(model.base_url) and not _is_gemini_2_5_model(model.model_id):
        return "gemini"
    return "openai"


def _apply_gemini_openai_thinking(kwargs: dict[str, Any], level: ThinkingLevel) -> dict[str, Any]:
    """Inject Gemini's ``thinking_config`` via nested ``extra_body`` (without ``reasoning_effort``).

    Google's OpenAI-compatible layer expects an outer ``"extra_body"`` key in the JSON body;
    the OpenAI SDK flattens its ``extra_body`` argument into the request root, so one nesting
    produces ``{"extra_body": {"google": {"thinking_config": ...}}}`` on the wire. Sending
    ``reasoning_effort`` alongside ``thinking_config`` causes a 400 error.
    """
    gemini_level = _GEMINI_THINKING_LEVEL.get(level)
    if gemini_level is None:
        return kwargs
    outer_extra = dict(kwargs.get("extra_body") or {})
    inner_extra = dict(outer_extra.get("extra_body") or {})
    google = dict(inner_extra.get("google") or {})
    thinking_config = dict(google.get("thinking_config") or {})
    thinking_config["include_thoughts"] = True
    thinking_config["thinking_level"] = gemini_level
    google["thinking_config"] = thinking_config
    inner_extra["google"] = google
    outer_extra["extra_body"] = inner_extra
    return {**kwargs, "extra_body": outer_extra}


def _deepseek_thinking_level(model: Model, level: ThinkingLevel | None) -> ThinkingLevel | None:
    """The level DeepSeek's own API is asked to think at, or None when it is told not to.

    Both gates must be open, as for every provider: the model has to be able to reason
    (`model.reasoning`) and the request has to ask for it (`level` is not "off").
    """
    return level if level != "off" and model.reasoning else None


def _apply_deepseek_thinking(kwargs: dict[str, Any], level: ThinkingLevel | None) -> dict[str, Any]:
    """Switch DeepSeek's thinking mode on (with an effort) or off; *level* None means off.

    Its API takes `thinking: {"type": "enabled" | "disabled"}` (default: enabled) and
    `reasoning_effort`. Neither is a standard OpenAI parameter, so the first goes through
    `extra_body`.

    With thinking on, a request that carries tools must send `reasoning_content` back on the
    earlier assistant messages, or the API answers 400. ChatDeepSeek (checked with 1.1.0 and
    1.1.1) does not; `resolve_chat_model` builds one that does (`deepseek_replay`).
    """
    extra_body = dict(kwargs.get("extra_body") or {})
    if level is None:
        extra_body["thinking"] = {"type": "disabled"}
        return {**kwargs, "extra_body": extra_body}
    extra_body["thinking"] = {"type": "enabled"}
    kwargs = {**kwargs, "extra_body": extra_body}
    effort = _DEEPSEEK_EFFORT.get(level)
    if effort is not None:
        kwargs["reasoning_effort"] = effort
    return kwargs


# Endpoints that refused ``reasoning_content`` on a request, as ``(base_url, model_id)``. A refused
# request is made again without the thinking (see ``consume`` in ``langchain_stream``). When that
# worked, the pair is kept here, so the later requests of this process leave the thinking out from
# the start: the refusal costs one request, not one for each turn.
_REPLAY_REFUSED: set[tuple[str, str]] = set()


def _replay_key(model: Model) -> tuple[str, str]:
    return (model.base_url or "").strip().rstrip("/").lower(), model.model_id


def _replay_is_required(model: Model) -> bool:
    """DeepSeek's own API answers 400 to a request with tools that has no thinking in it."""
    return model.provider.lower() == "deepseek" and _is_deepseek_api(model.base_url)


def _replays_reasoning(model: Model, level: ThinkingLevel | None) -> bool:
    """Whether the request of *model* carries the thinking of the earlier assistant messages.

    Both gates of thinking must be open (`model.reasoning` and a `level` other than "off"): a
    request that does not ask for thinking sends none back, as it sends no other parameter of
    it. Then DeepSeek's own API always gets it, and any other endpoint gets it only when the
    model entry asks (`Model.replay_reasoning = True`) and the endpoint has not refused it before
    (`_REPLAY_REFUSED`). Only `openai` and `deepseek` have a chat class that can send it.
    """
    if model.provider.lower() not in ("openai", "deepseek"):
        return False
    if not level or level == "off" or not model.reasoning:
        return False
    if _replay_is_required(model):
        return True
    return model.replay_reasoning is True and _replay_key(model) not in _REPLAY_REFUSED


def _keeps_details(model: Model, level: ThinkingLevel | None) -> bool:
    """Whether the answer keeps its ``reasoning_details``, and the request of *model* carries those
    of the earlier messages: with the thinking (`_replays_reasoning`), and for OpenRouter also when
    the model entry says nothing (`details_by_default`)."""
    if details_gate(model) is None or not level or level == "off" or not model.reasoning:
        return False
    return details_by_default(model) or _replays_reasoning(model, level)


def _is_replay_refusal(error: BaseException) -> bool:
    """Whether an endpoint refused ``reasoning_content`` on a message of the request.

    A server of the OpenAI format that checks the fields of a message answers 400 (OpenAI:
    ``Unknown parameter: 'messages[1].reasoning_content'``) or 422 (pydantic: ``Extra inputs are
    not permitted``) and names the field. An error that does not name it is another error: a
    request that grew too large with the thinking in it, for example, must not make the agent
    drop the thinking for good.
    """
    status = getattr(error, "status_code", None)
    return status in (400, 422) and "reasoning_content" in str(error).lower()


def _status_of(error: BaseException) -> Any:
    """The HTTP status of *error*, or the ``code`` of an error that came inside the stream.

    A server can start its answer (HTTP 200) before it knows that the provider behind it refuses
    the request.
    """
    status = getattr(error, "status_code", None)
    body = getattr(error, "body", None)
    return body.get("code") if status is None and isinstance(body, dict) else status


def _carries_details(messages: list[Any], gate: Gate | None) -> bool:
    """Whether the request of *messages* brings ``reasoning_details``."""
    return gate is not None and any(
        isinstance(m, AssistantMessage) and gate.details(m) is not None for m in messages
    )


def _get_attr(obj: Any, key: str, default: Any = None) -> Any:
    if obj is None:
        return default
    if isinstance(obj, dict):
        return obj.get(key, default)
    return getattr(obj, key, default)


def _normalize_response_schema(schema: dict[str, Any] | type | None) -> dict[str, Any] | None:
    """Accept a JSON schema dict or a pydantic BaseModel subclass."""
    if schema is None:
        return None
    if isinstance(schema, dict):
        return schema
    if isinstance(schema, type) and hasattr(schema, "model_json_schema"):
        return schema.model_json_schema()
    raise TypeError(
        "response_schema must be a JSON schema dict or a pydantic BaseModel subclass, "
        f"got {type(schema).__name__}"
    )


def _schema_instruction(schema: dict[str, Any]) -> str:
    return (
        "You must answer with a single JSON object that conforms to this JSON Schema "
        "(no markdown fences, no explanations, JSON only):\n"
        + json.dumps(schema, ensure_ascii=False)
    )


def _parse_structured_output(text: str, schema: dict[str, Any] | type | None) -> Any:
    """Best-effort parse of the final text into JSON (audit #7).

    Strips markdown fences if present. When the schema is a pydantic model,
    validates and normalizes through it (filling defaults); validation failure
    keeps the raw parsed JSON rather than discarding data. Returns None when
    the text is not JSON at all.
    """
    stripped = text.strip()
    if stripped.startswith("```"):
        first_newline = stripped.find("\n")
        if first_newline != -1:
            stripped = stripped[first_newline + 1 :]
        stripped = stripped.removesuffix("```").strip()
    try:
        parsed = json.loads(stripped)
    except json.JSONDecodeError:
        logger.warning("response_schema set but final text is not valid JSON: %.200r", text)
        return None
    if isinstance(schema, type) and hasattr(schema, "model_validate"):
        try:
            return schema.model_validate(parsed).model_dump()
        except Exception as e:
            logger.warning("structured output failed schema validation: %s", e)
    return parsed


def _merge_usage_meta(acc: dict[str, Any], meta: Any) -> None:
    """Accumulate a chunk's usage_metadata into `acc` (per-field max).

    Real streams report usage in three shapes:
    - single final report (OpenAI with stream_options.include_usage),
    - complementary splits (Anthropic: input on message_start, output on the
      final message_delta — each field non-zero exactly once),
    - cumulative snapshots on every chunk (SiliconFlow/vLLM-style
      OpenAI-compatible gateways: output_tokens=1,2,3,...).

    Per-field max is correct for all three; summing (LangChain's `add_usage`)
    inflates the cumulative-snapshot shape by orders of magnitude (verified
    against SiliconFlow: a ~100-token reply summed to ~18k output tokens).
    """
    for key in ("input_tokens", "output_tokens", "total_tokens"):
        acc[key] = max(acc.get(key, 0), int(_get_attr(meta, key) or 0))
    for details_key in ("input_token_details", "output_token_details"):
        details = _get_attr(meta, details_key)
        if not details:
            continue
        if not isinstance(details, dict):
            details = getattr(details, "__dict__", {})
        acc_details: dict[str, int] = acc.setdefault(details_key, {})
        for k, v in details.items():
            if isinstance(v, int):
                acc_details[k] = max(acc_details.get(k, 0), v)


def _usage_from_meta(meta: dict[str, Any]) -> Usage:
    """Build Usage from accumulated LangChain-standardized usage metadata.

    Cache and reasoning tokens live in input_token_details/output_token_details
    for every provider (LangChain normalizes them there — including Anthropic's
    cache_read_input_tokens/cache_creation_input_tokens).

    totalTokens is input+output when that exceeds the reported total: with
    complementary splits no single chunk carries the full total, so the max of
    reported totals can undercount.
    """
    input_details = meta.get("input_token_details") or {}
    output_details = meta.get("output_token_details") or {}
    input_tokens = int(meta.get("input_tokens") or 0)
    output_tokens = int(meta.get("output_tokens") or 0)
    cache_read = int(input_details.get("cache_read") or 0)
    cache_rate = (cache_read / input_tokens * 100.0) if input_tokens > 0 else 0.0
    logger.debug(
        "LLM usage: input=%d cached=%d (%.1f%%) output=%d",
        input_tokens,
        cache_read,
        cache_rate,
        output_tokens,
    )
    return Usage(
        input=input_tokens,
        output=output_tokens,
        cacheRead=cache_read,
        cacheWrite=int(input_details.get("cache_creation") or 0),
        totalTokens=max(int(meta.get("total_tokens") or 0), input_tokens + output_tokens),
        reasoningTokens=int(output_details.get("reasoning") or 0),
    )


def _apply_cost(usage: Usage, model: Model, options: StreamOptions) -> Usage:
    if not options.cost_calculator:
        return usage
    cost = options.cost_calculator(usage, model)
    return usage.model_copy(update={"cost": cost})


def _extract_thinking_delta(content: Any) -> str:
    if not content:
        return ""
    if isinstance(content, str):
        return ""
    if isinstance(content, list):
        parts: list[str] = []
        for block in content:
            if isinstance(block, dict) and block.get("type") == "thinking":
                text = block.get("thinking") or ""
                if text:
                    parts.append(text)
        return "".join(parts)
    return ""


def _extract_reasoning_content_delta(chunk: Any) -> str:
    """Thinking from additional_kwargs.reasoning_content.

    DeepSeek-style OpenAI-compatible providers (DeepSeek, SiliconFlow, many
    vLLM gateways) stream thinking as `delta.reasoning_content` instead of
    content blocks. langchain-deepseek preserves it in additional_kwargs;
    plain ChatOpenAI drops it, so provider="openai" uses a subclass that
    keeps it too (`openai_reasoning`).
    """
    ak = getattr(chunk, "additional_kwargs", None) or {}
    value = ak.get("reasoning_content")
    return value if isinstance(value, str) else ""


def _extract_thinking_signature(content: Any) -> str:
    """Collect thinking-block signatures (Anthropic sends one signature_delta)."""
    if not isinstance(content, list):
        return ""
    parts: list[str] = []
    for block in content:
        if isinstance(block, dict) and block.get("type") == "thinking":
            sig = block.get("signature") or ""
            if sig:
                parts.append(sig)
    return "".join(parts)


def _extract_text_delta(content: Any) -> str:
    """Extract text from a chunk's content.

    Providers stream either a plain string (e.g. ChatOpenAI chat completions) or a
    list of content blocks (e.g. ChatAnthropic whenever tools/thinking are enabled,
    OpenAI responses API). Both shapes must be handled or assistant text is lost.
    """
    if not content:
        return ""
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts: list[str] = []
        for block in content:
            if isinstance(block, dict) and block.get("type") == "text":
                text = block.get("text") or ""
                if text:
                    parts.append(text)
        return "".join(parts)
    return ""


def _provider_missing(provider: str, package: str | None) -> ImportError:
    """The error for a provider whose LangChain package cannot be imported.

    A frozen build holds only the providers that were put into it. Installing a package does
    not help there, so the text names what does: the OpenAI-format provider with a ``base_url``
    (most gateways and many vendors serve that format), or the Python package.
    """
    if is_frozen() and provider == "openai":
        return ImportError(
            "The OpenAI-format provider is missing from this build. Install it again."
        )
    if is_frozen():
        python_package = (
            f"pi-agent-cli-lc with the extra pi-agent-core-lc[{provider}]"
            if package is not None
            else f"pi-agent-cli-lc with the LangChain package of '{provider}'"
        )
        return ImportError(
            f"The '{provider}' provider is not part of this build. This build has only the "
            'OpenAI-format provider: set provider = "openai" and base_url = "<the OpenAI-format '
            'endpoint>" in the [model] table of agent.toml (--setup writes that table), or run '
            f"the Python package ({python_package}) to use '{provider}' itself."
        )
    if package is None:
        return ImportError(
            f"Provider '{provider}' needs init_chat_model from the 'langchain' package: "
            "pip install langchain"
        )
    return ImportError(f"Install {package}: pip install 'pi-agent-core[{provider}]'")


def _snapshot(partial: AssistantMessage) -> AssistantMessage:
    """The partial message of one streamed event: a shallow copy.

    ``_produce`` never changes a content block, a list or the usage of ``partial`` in place. For
    each delta it puts a new list of new blocks in ``partial.content``. So a shallow copy does not
    change when later deltas come, and it costs much less than a deep copy, which walks the whole
    content again for each token. (pi-ai sends the live object; the copy keeps each event's
    snapshot as it was.) The done and error events and the ``on_response`` hook keep deep copies.
    """
    return partial.model_copy()


def _stream_chunk_timeout(model: Model, level: ThinkingLevel | None) -> float | None:
    """The seconds to give to ``stream_chunk_timeout`` of the chat model, or ``None`` for none.

    ``None`` means: leave the limit to LangChain, which reads the variable
    ``LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S`` or else uses 120 seconds. The sources, in order:

    1. ``Model.stream_chunk_timeout`` (the model entry of agent.toml). ``0`` means no limit.
    2. The variable, when it has a value. The user set it for this process, so it is not changed.
    3. A longer limit for a high thinking level (``_STREAM_CHUNK_TIMEOUT_BY_LEVEL``). It needs
       both gates, as the thinking parameters do (``_apply_reasoning_params``): the model can
       reason (``model.reasoning``) and the request asks for a level.
    """
    if model.stream_chunk_timeout is not None:
        return model.stream_chunk_timeout
    if os.environ.get(_STREAM_CHUNK_TIMEOUT_ENV, "").strip():
        return None
    if not level or not model.reasoning:
        return None
    return _STREAM_CHUNK_TIMEOUT_BY_LEVEL.get(level)


def _with_stream_chunk_timeout(
    kwargs: dict[str, Any], chat_cls: Any, model: Model, level: ThinkingLevel | None
) -> None:
    """Put ``stream_chunk_timeout`` into *kwargs* when ``_stream_chunk_timeout`` gives a value."""
    seconds = _stream_chunk_timeout(model, level)
    # A version of langchain-openai that has no such field would take the argument as a field of
    # the request (``model_kwargs``), and the endpoint would then refuse the request.
    if seconds is not None and "stream_chunk_timeout" in chat_cls.model_fields:
        kwargs["stream_chunk_timeout"] = seconds


def _with_openrouter_attribution(
    kwargs: dict[str, Any], provider: str, base_url: str | None
) -> None:
    """Add zycode's app headers (``openrouter.attribution_headers``) for a request to OpenRouter.

    Only for the chat classes whose endpoint is known here (``openai``, ``deepseek``,
    ``anthropic``); each takes ``default_headers``, and the SDK client sends them with each
    request, on the LangChain path and on the ``openai_native`` path. A header already in
    ``default_headers`` is kept.
    """
    if provider not in ("openai", "deepseek", "anthropic"):
        return
    have = dict(kwargs.get("default_headers") or {})
    extra = missing_headers(have, endpoint_of(provider, base_url))
    if extra:
        kwargs["default_headers"] = {**have, **extra}


def resolve_chat_model(
    model: Model,
    api_key: str | None = None,
    reasoning: ThinkingLevel | None = None,
    *,
    temperature: float | None = None,
    max_tokens: int | None = None,
) -> Any:
    """Resolve LangChain chat model from pi Model config."""
    kwargs: dict[str, Any] = {"model": model.model_id}
    if api_key:
        kwargs["api_key"] = api_key
    if model.base_url:
        kwargs["base_url"] = model.base_url
    kwargs = _apply_reasoning_params(kwargs, model, reasoning)
    if temperature is not None:
        kwargs["temperature"] = temperature
    if max_tokens is not None:
        kwargs["max_tokens"] = max_tokens

    provider = model.provider.lower()
    _with_openrouter_attribution(kwargs, provider, model.base_url)
    if provider == "openai":
        try:
            # A ChatOpenAI that also keeps the ``reasoning_content`` of a gateway.
            chat_cls = reasoning_chat_openai()
        except ImportError as e:
            raise _provider_missing("openai", "langchain-openai") from e
        # Chat Completions does not stream usage stats unless asked to.
        kwargs.setdefault("stream_usage", True)
        # The thinking goes back to the gateway only if the model entry asks for it.
        kwargs["replay_reasoning"] = _replays_reasoning(model, reasoning)
        kwargs["keep_details"] = _keeps_details(model, reasoning)
        _with_stream_chunk_timeout(kwargs, chat_cls, model, reasoning)
        return pass_lists_through(chat_cls(**kwargs))
    if provider == "anthropic":
        try:
            from langchain_anthropic import ChatAnthropic
        except ImportError as e:
            raise _provider_missing("anthropic", "langchain-anthropic") from e
        return ChatAnthropic(**kwargs)
    if provider == "deepseek":
        # Also the right provider for DeepSeek-style OpenAI-compatible gateways
        # (SiliconFlow, vLLM, ...): it preserves the reasoning_content thinking
        # stream in additional_kwargs, and it can send the thinking back (the
        # "openai" provider keeps the stream too, and sends the thinking back only when
        # the model entry asks, ``Model.replay_reasoning``).
        try:
            chat_cls = replaying_chat_deepseek()
        except ImportError as e:
            raise _provider_missing("deepseek", "langchain-deepseek") from e
        kwargs.setdefault("stream_usage", True)
        # Its own API wants the thinking back on the earlier assistant messages whenever it
        # was asked to think (and gets nothing it did not ask for); a gateway is left alone
        # unless the model entry asks for it.
        kwargs["replay_reasoning"] = _replays_reasoning(model, reasoning)
        kwargs["keep_details"] = _keeps_details(model, reasoning)
        _with_stream_chunk_timeout(kwargs, chat_cls, model, reasoning)
        return pass_lists_through(chat_cls(**kwargs))

    try:
        from langchain.chat_models import init_chat_model
    except ImportError as e:
        raise _provider_missing(provider, None) from e

    # init_chat_model takes the model id positionally; drop it from kwargs to
    # avoid "got multiple values for argument 'model'".
    init_kwargs = {k: v for k, v in kwargs.items() if k != "model"}
    return init_chat_model(model.model_id, model_provider=provider, **init_kwargs)


def preload_chat_model(provider: str) -> None:
    """Import the chat model class that ``resolve_chat_model`` takes for ``provider``.

    For the warm standby agent of zycode-daemon (``pi_agent_cli.factory.start_stream_preload``),
    which imports it while it waits for a session. A package that is not installed raises
    ``ImportError`` here, as it does in ``resolve_chat_model``.
    """
    provider = provider.lower()
    if provider == "openai":
        reasoning_chat_openai()
        preload_native()
    elif provider == "anthropic":
        import langchain_anthropic  # noqa: F401
    elif provider == "deepseek":
        replaying_chat_deepseek()
        preload_native()
    else:
        from langchain.chat_models import init_chat_model  # noqa: F401


def _empty_assistant(model: Model) -> AssistantMessage:
    return AssistantMessage(
        content=[],
        api=model.api,
        provider=model.provider,
        model=model.model_id,
        usage=Usage(),
        stopReason="stop",
        timestamp=int(time.time() * 1000),
    )


async def langchain_stream(
    model: Model,
    context: LlmContext,
    options: StreamOptions | None = None,
) -> AssistantMessageEventStream:
    options = options or StreamOptions()
    stream = AssistantMessageEventStream()

    async def _produce() -> None:
        partial = _empty_assistant(model)
        signal = options.signal
        usage_meta_acc: dict[str, Any] = {}
        try:
            chat = resolve_chat_model(
                model,
                options.api_key,
                options.reasoning,
                temperature=options.temperature,
                max_tokens=options.max_tokens,
            )
            # ``chat`` may be bound to tools or a response format below: this is the chat model
            # itself, whose settings the request reads each time.
            base_chat = chat
            transformed = transform_messages(context.messages, model)

            # Structured output (#7): schema instructions go into the system
            # prompt for every provider; OpenAI-style providers additionally
            # get native response_format enforcement below.
            response_schema = _normalize_response_schema(options.response_schema)
            system_prompt = context.system_prompt
            if response_schema is not None:
                instruction = _schema_instruction(response_schema)
                system_prompt = (
                    f"{system_prompt}\n\n{instruction}" if system_prompt else instruction
                )

            tools = context.tools or []
            schemas: list[dict] = []
            if tools:
                for t in tools:
                    schema = agent_tool_to_lc_schema(t)
                    if schema:
                        schemas.append(
                            {
                                "type": "function",
                                "function": {
                                    "name": t.name,
                                    "description": t.description,
                                    "parameters": schema,
                                },
                            }
                        )
                if schemas:
                    chat = chat.bind_tools(schemas)

            if (
                response_schema is not None
                and not schemas
                and model.provider.lower() in ("openai", "deepseek")
            ):
                # No strict:true — OpenAI's strict mode rejects many valid
                # pydantic schemas (e.g. missing additionalProperties:false);
                # the prompt instruction plus parse-time validation cover it.
                # Skipped when tools are bound: langchain-openai then streams
                # through the SDK's beta parse helper, which rejects
                # non-strict tools ("... is not strict"); prompt injection
                # still applies.
                chat = chat.bind(
                    response_format={
                        "type": "json_schema",
                        "json_schema": {"name": "response", "schema": response_schema},
                    }
                )
                native: NativeRequest | None = None
            else:
                # ``openai`` and ``deepseek`` without LangChain messages (``openai_native``),
                # when that gives the same request. ``bind_tools`` put the tools in the kwargs
                # of the binding.
                native = native_request(
                    base_chat, model, getattr(chat, "kwargs", None) if chat is not base_chat else {}
                )

            lc_messages: Any = None
            wire_messages: list[dict[str, Any]] = []
            thinking_of: ThinkingOf = {}
            if native is None:
                lc_messages = convert_to_langchain(transformed, system_prompt, model)
            else:
                wire_messages, thinking_of = openai_messages(transformed, system_prompt, model)

            if signal is not None and getattr(signal, "aborted", False):
                raise _Aborted()

            if options.on_payload:
                given_messages = lc_messages if native is None else wire_messages
                hook_result = options.on_payload(
                    {
                        "provider": model.provider,
                        "model": model.model_id,
                        "system_prompt": system_prompt,
                        "messages": given_messages,
                        "tools": schemas,
                        "reasoning": options.reasoning,
                        "response_schema": response_schema,
                    }
                )
                if inspect.isawaitable(hook_result):
                    hook_result = await hook_result
                if isinstance(hook_result, dict):
                    payload = hook_result.get("payload", hook_result)
                    if isinstance(payload, dict):
                        replaced = payload.get("messages", given_messages)
                        if replaced is not given_messages:
                            if native is None:
                                lc_messages = replaced
                            elif isinstance(replaced, list) and all(
                                isinstance(entry, dict) for entry in replaced
                            ):
                                wire_messages = replaced
                            else:
                                # LangChain messages from a hook: the request goes through
                                # LangChain, which can send them.
                                native = None
                                lc_messages = replaced
                        elif payload.get("system_prompt", system_prompt) != system_prompt:
                            # A new system prompt with the given messages (or none): the
                            # messages are made again with it. A new list of messages holds
                            # its own system prompt, so it wins over a returned system_prompt.
                            system_prompt = payload["system_prompt"]
                            if native is None:
                                lc_messages = convert_to_langchain(
                                    transformed, system_prompt, model
                                )
                            else:
                                wire_messages, thinking_of = openai_messages(
                                    transformed, system_prompt, model
                                )

            text_index = 0
            tool_calls_acc: dict[int, dict] = {}
            # The tool call that the last tool-call chunk went to (``_tool_call_slot``).
            open_tool_call: int | None = None
            full_text = ""
            full_thinking = ""
            thinking_signature = ""
            text_started = False
            thinking_started = False
            thinking_ended = False
            if model.provider.lower() == "openai":
                allow_tag_split = (
                    _openai_thinking_format(model) == "gemini"
                    and model.reasoning
                    and bool(options.reasoning)
                    and options.reasoning != "off"
                )
                thought_splitter: ThoughtTagSplitter | None = ThoughtTagSplitter(
                    parse_tags=allow_tag_split
                )
            else:
                thought_splitter = None

            # The ``reasoning_details`` of this answer, when the later requests send them back.
            details_gate_of_request = (
                details_gate(model) if getattr(base_chat, "keep_details", False) is True else None
            )
            kept_details = Collector()

            stream.push(StartEvent(partial=_snapshot(partial)))
            stream.set_final_message(partial)

            def current_blocks() -> list:
                blocks: list = []
                if full_thinking:
                    tb: ThinkingContent = {"type": "thinking", "thinking": full_thinking}
                    if thinking_signature:
                        tb["signature"] = thinking_signature
                    blocks.append(tb)
                if full_text:
                    blocks.append({"type": "text", "text": full_text})
                return blocks

            def end_thinking_if_open() -> None:
                nonlocal thinking_ended
                if thinking_started and not thinking_ended:
                    thinking_ended = True
                    stream.push(
                        ThinkingEndEvent(
                            partial=_snapshot(partial),
                            content=full_thinking,
                            content_index=0,
                        )
                    )

            def emit_thinking(thinking_delta: str) -> None:
                nonlocal full_thinking, thinking_started
                if not thinking_delta:
                    return
                if not thinking_started:
                    thinking_started = True
                    stream.push(ThinkingStartEvent(partial=_snapshot(partial), content_index=0))
                full_thinking += thinking_delta
                partial.content = current_blocks()
                stream.push(
                    ThinkingDeltaEvent(
                        partial=_snapshot(partial),
                        delta=thinking_delta,
                        content_index=0,
                    )
                )
                stream.set_final_message(partial)

            def emit_text(text_delta: str) -> None:
                nonlocal full_text, text_started
                if not text_delta:
                    return
                if not text_started:
                    # Thinking streams ahead of text; close it before text opens.
                    end_thinking_if_open()
                    text_started = True
                    stream.push(
                        TextStartEvent(
                            partial=_snapshot(partial),
                            content_index=text_index,
                        )
                    )
                full_text += text_delta
                partial.content = current_blocks()
                stream.push(
                    TextDeltaEvent(
                        partial=_snapshot(partial),
                        delta=text_delta,
                        content_index=text_index,
                    )
                )
                stream.set_final_message(partial)

            def flush_thought_splitter() -> None:
                if thought_splitter is None:
                    return
                rem_thinking, rem_text = thought_splitter.flush()
                emit_thinking(rem_thinking)
                emit_text(rem_text)

            def handle_chunk(chunk: Any) -> None:
                nonlocal thinking_signature, open_tool_call

                meta = _get_attr(chunk, "usage_metadata")
                if meta:
                    _merge_usage_meta(usage_meta_acc, meta)

                thinking_delta = _extract_thinking_delta(
                    chunk.content
                ) or _extract_reasoning_content_delta(chunk)
                sig = _extract_thinking_signature(chunk.content)
                if sig:
                    thinking_signature += sig

                text_delta = _extract_text_delta(chunk.content)
                if thought_splitter is not None:
                    ak = getattr(chunk, "additional_kwargs", None) or {}
                    is_google_thought = ak.get(GOOGLE_THOUGHT_FLAG) is True
                    if text_delta or is_google_thought:
                        split_thinking, text_delta = thought_splitter.feed(
                            text_delta, is_google_thought=is_google_thought
                        )
                        if split_thinking:
                            thinking_delta = (
                                thinking_delta + split_thinking
                                if thinking_delta
                                else split_thinking
                            )

                emit_thinking(thinking_delta)
                emit_text(text_delta)

                if details_gate_of_request is not None:
                    pieces = getattr(chunk, "additional_kwargs", None) or {}
                    kept_details.add(from_chunk(pieces.get(REASONING_DETAILS)))

                if hasattr(chunk, "tool_call_chunks") and chunk.tool_call_chunks:
                    flush_thought_splitter()
                    for tcc in chunk.tool_call_chunks:
                        idx = _tool_call_slot(tcc, tool_calls_acc, open_tool_call)
                        open_tool_call = idx
                        if idx not in tool_calls_acc:
                            tool_calls_acc[idx] = {"id": "", "name": "", "args": ""}
                            stream.push(
                                ToolCallStartEvent(
                                    partial=_snapshot(partial),
                                    content_index=idx + 1,
                                    tool_call_index=idx,
                                )
                            )
                        if tcc.get("id"):
                            tool_calls_acc[idx]["id"] = tcc["id"]
                        if tcc.get("name"):
                            tool_calls_acc[idx]["name"] = tcc["name"]
                        if tcc.get("args"):
                            tool_calls_acc[idx]["args"] += tcc["args"]
                            stream.push(
                                ToolCallDeltaEvent(
                                    partial=_snapshot(partial),
                                    delta=tcc["args"],
                                    content_index=idx + 1,
                                    tool_call_index=idx,
                                )
                            )

            max_retries = max(options.max_retries, 0)
            # The thinking that this request sends back to the endpoint (an opt-in; see
            # ``_replays_reasoning``). An endpoint that refuses it is asked again without it.
            # DeepSeek's own API is not asked again: it needs the thinking.
            replay_is_on = getattr(base_chat, "replay_reasoning", False) is True
            replay_can_be_dropped = replay_is_on and not _replay_is_required(model)
            replay_dropped = False
            # The ``reasoning_details`` of the earlier messages have their own refusal, and
            # OpenRouter gets them without an opt-in.
            details_dropped = False

            async def consume() -> None:
                # Retry transient failures, but only while no chunk has been
                # received: once deltas were emitted downstream they cannot be
                # rolled back, so mid-stream failures surface as error events
                # (mirrors pi's streamSimple retry scope).
                nonlocal replay_dropped, details_dropped
                attempt = 0
                while True:
                    got_chunk = False
                    try:
                        if native is None:
                            source: Any = chat.astream(lc_messages)
                        else:
                            source = native.stream(
                                native.finish(
                                    wire_messages,
                                    thinking_of,
                                    replay=getattr(base_chat, "replay_reasoning", False) is True,
                                    details=details_gate_of_request is not None
                                    and not (details_dropped or replay_dropped),
                                )
                            )
                        async for chunk in source:
                            got_chunk = True
                            # Poll-based abort for signals without wait_aborted support.
                            if signal is not None and getattr(signal, "aborted", False):
                                raise _Aborted()
                            handle_chunk(chunk)
                        if details_dropped and details_gate_of_request is not None:
                            details_gate_of_request.remember_refusal(partial.timestamp)
                        if replay_dropped:
                            # The request without the thinking worked, so the endpoint
                            # refused the thinking, and nothing else.
                            _REPLAY_REFUSED.add(_replay_key(model))
                            logger.warning(
                                "%s accepts the request without reasoning_content. The agent "
                                "sends no thinking back to %s until it restarts. Set "
                                "replay_reasoning = false for this model in agent.toml to skip "
                                "the first refused request.",
                                model.base_url or model.provider,
                                model.model_id,
                            )
                        return
                    except _Aborted:
                        raise
                    except Exception as e:
                        if (
                            not replay_dropped
                            and not details_dropped
                            and not got_chunk
                            and _carries_details(transformed, details_gate_of_request)
                            and is_refusal(_status_of(e), str(e))
                        ):
                            # As below, but only these entries go. The request can still bring
                            # the text of other messages.
                            base_chat.replay_details = False
                            details_dropped = True
                            logger.warning(
                                "%s refused a request with the thinking (reasoning_details) of "
                                "the earlier messages (%s). Asking again without it.",
                                service_address(model) or model.provider,
                                e,
                            )
                            continue
                        if (
                            replay_can_be_dropped
                            and not replay_dropped
                            and not got_chunk
                            and _is_replay_refusal(e)
                        ):
                            # The refusal came before the first chunk, so nothing was shown:
                            # ask again at once, without the thinking. It is not a retry of a
                            # transient failure, and it does not use one.
                            base_chat.replay_reasoning = False
                            base_chat.replay_details = False
                            replay_dropped = True
                            logger.warning(
                                "%s refused reasoning_content on the earlier messages (%s). "
                                "Asking again without it.",
                                model.base_url or model.provider,
                                e,
                            )
                            continue
                        if got_chunk or attempt >= max_retries or not _is_retryable_error(e):
                            raise
                        delay = _retry_delay(
                            e, attempt, options.retry_base_delay, options.retry_max_delay
                        )
                        attempt += 1
                        logger.warning(
                            "LLM stream failed before first token "
                            "(attempt %d/%d, retrying in %.1fs): %s",
                            attempt,
                            max_retries,
                            delay,
                            e,
                        )
                        await asyncio.sleep(delay)

            wait_aborted = getattr(signal, "wait_aborted", None) if signal is not None else None
            if wait_aborted is None:
                await consume()
            else:
                # Race the stream against abort so cancellation also fires while
                # waiting for the first token, and actually cancels the request.
                consume_task = asyncio.ensure_future(consume())
                abort_task = asyncio.ensure_future(wait_aborted())
                done, _ = await asyncio.wait(
                    {consume_task, abort_task}, return_when=asyncio.FIRST_COMPLETED
                )
                if consume_task in done:
                    abort_task.cancel()
                    with contextlib.suppress(asyncio.CancelledError):
                        await abort_task
                    consume_task.result()
                else:
                    consume_task.cancel()
                    with contextlib.suppress(asyncio.CancelledError, Exception):
                        await consume_task
                    raise _Aborted()

            # Close still-open granular segments (thinking-only responses, text
            # that ran to the end of the stream).
            flush_thought_splitter()
            end_thinking_if_open()
            if text_started:
                stream.push(
                    TextEndEvent(
                        partial=_snapshot(partial),
                        content=full_text,
                        content_index=text_index,
                    )
                )

            content_blocks: list = current_blocks()

            stop_reason = "stop"
            for idx in sorted(tool_calls_acc.keys()):
                acc = tool_calls_acc[idx]
                args_raw = acc.get("args") or "{}"
                try:
                    args = json.loads(args_raw) if isinstance(args_raw, str) else args_raw
                except json.JSONDecodeError:
                    logger.warning(
                        "Failed to parse tool call arguments for %s: %.200r",
                        acc.get("name") or "unknown",
                        args_raw,
                    )
                    args = {}
                tc_block: ToolCallContent = {
                    "type": "toolCall",
                    "id": acc.get("id") or f"call_{idx}",
                    "name": acc.get("name") or "unknown",
                    "arguments": args if isinstance(args, dict) else {},
                }
                content_blocks.append(tc_block)
                stop_reason = "toolUse"
                stream.push(
                    ToolCallEndEvent(
                        partial=_snapshot(partial),
                        tool_call=tc_block,
                        content_index=idx + 1,
                        tool_call_index=idx,
                    )
                )

            partial.content = content_blocks
            partial.stopReason = stop_reason  # type: ignore[assignment]
            if details_gate_of_request is not None:
                partial.reasoningReplay = kept_details.finish(details_gate_of_request.endpoint)

            # Tool-call turns are not the final answer; only parse plain
            # text completions into structured output.
            if response_schema is not None and full_text and stop_reason == "stop":
                partial.structured_output = _parse_structured_output(
                    full_text, options.response_schema
                )

            if usage_meta_acc:
                partial.usage = _apply_cost(_usage_from_meta(usage_meta_acc), model, options)

            if options.on_response:
                hook_result = options.on_response(partial.model_copy(deep=True))
                if inspect.isawaitable(hook_result):
                    await hook_result

            stream.push(
                DoneEvent(
                    partial=partial.model_copy(deep=True),
                    reason="toolUse" if stop_reason == "toolUse" else "stop",
                )
            )
            stream.set_final_message(partial)
            stream.end()

        except _Aborted:
            partial.stopReason = "aborted"
            partial.errorMessage = "Operation aborted"
            stream.push(
                ErrorEvent(
                    partial=partial.model_copy(deep=True),
                    reason="aborted",
                    error_message="Operation aborted",
                )
            )
            stream.set_final_message(partial)
            stream.end()
        except Exception as e:
            partial.stopReason = "error"
            partial.errorMessage = str(e)
            stream.push(
                ErrorEvent(
                    partial=partial.model_copy(deep=True),
                    reason="error",
                    error_message=str(e),
                )
            )
            stream.set_final_message(partial)
            stream.end()

    stream._task = asyncio.create_task(_produce())
    await asyncio.sleep(0)
    return stream
