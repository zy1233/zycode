"""Real token counts for the context breakdown (``pi/session/context``, ACP extension X13).

The breakdown (``context_usage.context_breakdown``) estimates each part of the context with
4 characters for 1 token. This module counts the same text in two better ways:

* **The tokenizer of the model.** Many models publish their tokenizer as a Hugging Face
  ``tokenizer.json`` file. ``data/tokenizers.json`` (the manifest) says which file to use for
  which model ids, at a pinned revision. The file is downloaded on first use into
  ``<home>/cache/tokenizers`` and read with the ``tokenizers`` library. ``pi-rust`` uses the
  Rust crate of the same library, so the two engines count the same.
* **The count of the provider.** Anthropic does not publish its tokenizer. Its
  ``/v1/messages/count_tokens`` endpoint counts a request for free. The agent asks it only when
  the client asks (``count: "provider"``), never on each turn.

The record is ``docs/specs/2026-12-12-context-breakdown.md``, section 7.
``crates/zycode-acp/src/token_count.rs`` has the same code for ``pi-rust``: keep the two the
same.
"""

from __future__ import annotations

import asyncio
import hashlib
import json
import os
from collections import OrderedDict
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from functools import cache
from importlib import resources
from pathlib import Path
from typing import Any, Protocol

#: The ``count`` values of the request.
COUNT_LOCAL = "local"
COUNT_PROVIDER = "provider"

#: How a part was counted (the ``method`` of a part, and of ``counter``).
METHOD_ESTIMATE = "estimate"
METHOD_TOKENIZER = "tokenizer"
METHOD_PROVIDER = "provider"

#: Why a count is less than the client asked for (``counter.note``).
NOTE_NO_TOKENIZER = "no_tokenizer"
NOTE_DOWNLOADING = "downloading"
NOTE_DOWNLOAD_OFF = "download_off"
NOTE_DOWNLOAD_FAILED = "download_failed"
NOTE_LIBRARY_MISSING = "library_missing"
NOTE_PROVIDER_UNSUPPORTED = "provider_unsupported"
NOTE_PROVIDER_FAILED = "provider_failed"

#: The config value that turns the tokenizer of a model off.
TOKENIZER_NONE = "none"

#: The seconds that one request waits for a download. A longer download goes on in the
#: background, and the answer is the estimate with the note ``downloading``.
DOWNLOAD_WAIT_SECONDS = 15.0
#: The largest tokenizer file that is accepted.
MAX_TOKENIZER_BYTES = 64 * 1024 * 1024
#: The environment variable that turns the downloads off (``0``).
DOWNLOAD_ENV = "ZYCODE_TOKENIZER_DOWNLOAD"
#: The Hugging Face mirror to download from (the variable of the Hugging Face tools).
ENDPOINT_ENV = "HF_ENDPOINT"
DEFAULT_ENDPOINT = "https://huggingface.co"

ANTHROPIC_DEFAULT_BASE_URL = "https://api.anthropic.com"
ANTHROPIC_VERSION = "2023-06-01"
#: The seconds that one ``count_tokens`` call may take.
PROVIDER_TIMEOUT_SECONDS = 20.0
#: The counts of the provider that the agent keeps, so a second open asks again only for the
#: parts that changed.
PROVIDER_CACHE_SIZE = 256


@dataclass(frozen=True)
class TokenizerSpec:
    """One tokenizer of the manifest: the file ``file`` of the Hugging Face repo ``repo``."""

    name: str
    label: str
    repo: str
    revision: str
    file: str
    sha256: str | None

    def cache_name(self) -> str:
        """The name of the file in the cache: the name and the start of the revision."""
        return f"{self.name}-{self.revision[:12]}.json"

    def url(self, endpoint: str) -> str:
        return f"{endpoint.rstrip('/')}/{self.repo}/resolve/{self.revision}/{self.file}"


@dataclass(frozen=True)
class Manifest:
    tokenizers: Mapping[str, TokenizerSpec]
    #: ``(prefix, tokenizer name)``, in order: the first prefix that matches wins.
    models: tuple[tuple[str, str], ...]


def parse_manifest(data: Mapping[str, Any]) -> Manifest:
    specs = {
        name: TokenizerSpec(
            name=name,
            label=str(item["label"]),
            repo=str(item["repo"]),
            revision=str(item["revision"]),
            file=str(item["file"]),
            sha256=item.get("sha256"),
        )
        for name, item in data["tokenizers"].items()
    }
    models = tuple((str(rule["prefix"]), str(rule["tokenizer"])) for rule in data["models"])
    return Manifest(tokenizers=specs, models=models)


@cache
def manifest() -> Manifest:
    """The manifest that ships with the agent (``data/tokenizers.json``)."""
    text = resources.files("pi_agent_cli").joinpath("data/tokenizers.json").read_text("utf-8")
    return parse_manifest(json.loads(text))


def tokenizer_names() -> tuple[str, ...]:
    """The names that ``tokenizer`` of a model in ``agent.toml`` can have, without ``none``."""
    return tuple(manifest().tokenizers)


def tokenizer_for_model(
    model_id: str, override: str | None, table: Manifest | None = None
) -> str | None:
    """The tokenizer of a model, or ``None`` when there is none.

    ``override`` is the ``tokenizer`` that the user wrote for the model: a name of the manifest,
    or ``none``. Without one, the manifest decides from the model id: the last part after a
    ``/`` (``openai/gpt-4o`` is ``gpt-4o``), in lower case, against the prefixes in order.
    """
    table = table or manifest()
    if override is not None:
        if override == TOKENIZER_NONE:
            return None
        return override if override in table.tokenizers else None
    name = model_id.rsplit("/", 1)[-1].strip().lower()
    for prefix, tokenizer in table.models:
        if name.startswith(prefix):
            return tokenizer
    return None


class TextCounter(Protocol):
    """Counts the tokens of some texts (one number for each text)."""

    def count(self, texts: Sequence[str]) -> list[int]: ...


class HfTokenizerCounter:
    """A ``tokenizers.Tokenizer``: the count of a text is the length of its encoding, with no
    special tokens (the provider adds its own for roles and format)."""

    def __init__(self, tokenizer: Any) -> None:
        self._tokenizer = tokenizer

    def count(self, texts: Sequence[str]) -> list[int]:
        if not texts:
            return []
        encodings = self._tokenizer.encode_batch(list(texts), add_special_tokens=False)
        return [len(encoding.ids) for encoding in encodings]


def load_tokenizer_file(path: Path) -> HfTokenizerCounter:
    """A counter for the ``tokenizer.json`` at ``path``. ``ImportError`` without the library."""
    from tokenizers import Tokenizer

    return HfTokenizerCounter(Tokenizer.from_file(str(path)))


@dataclass(frozen=True)
class Loaded:
    """What ``TokenizerStore.get`` found: a counter, or a note that says why there is none."""

    counter: TextCounter | None
    note: str | None = None
    detail: str | None = None


class TokenizerStore:
    """The tokenizer files of one agent: the cache directory, the files that are loaded, and the
    downloads that run.

    A file is used from the cache when it is there (a user with no network can put it there:
    ``<cache>/<name>-<first 12 characters of the revision>.json``). Else it is downloaded once,
    from ``HF_ENDPOINT`` (default ``https://huggingface.co``), at the pinned revision, and its
    SHA-256 is checked when the manifest has one. ``ZYCODE_TOKENIZER_DOWNLOAD=0`` turns the
    downloads off.
    """

    def __init__(
        self,
        cache_dir: Path,
        *,
        table: Manifest | None = None,
        env: Mapping[str, str] | None = None,
        wait_seconds: float = DOWNLOAD_WAIT_SECONDS,
    ) -> None:
        self.cache_dir = cache_dir
        self._table = table
        self._env = env
        self._wait = wait_seconds
        self._loaded: dict[str, TextCounter] = {}
        self._downloads: dict[str, asyncio.Task[None]] = {}

    @property
    def table(self) -> Manifest:
        return self._table or manifest()

    def _getenv(self, name: str) -> str | None:
        env = self._env if self._env is not None else os.environ
        return env.get(name)

    def path(self, spec: TokenizerSpec) -> Path:
        return self.cache_dir / spec.cache_name()

    async def get(self, name: str) -> Loaded:
        """The counter of the tokenizer ``name``. It can wait up to ``DOWNLOAD_WAIT_SECONDS``
        for a download; a longer one goes on, and the note is ``downloading``."""
        if name in self._loaded:
            return Loaded(self._loaded[name])
        spec = self.table.tokenizers.get(name)
        if spec is None:
            return Loaded(None, NOTE_NO_TOKENIZER)
        try:
            import tokenizers  # noqa: F401
        except ImportError:
            return Loaded(None, NOTE_LIBRARY_MISSING, "the Python package tokenizers is missing")
        path = self.path(spec)
        if not path.is_file():
            if (self._getenv(DOWNLOAD_ENV) or "").strip() == "0":
                return Loaded(None, NOTE_DOWNLOAD_OFF)
            task = self._downloads.get(name)
            if task is None or (task.done() and task.exception() is not None):
                task = asyncio.get_running_loop().create_task(self._download(spec, path))
                self._downloads[name] = task
            try:
                await asyncio.wait_for(asyncio.shield(task), self._wait)
            except TimeoutError:
                return Loaded(None, NOTE_DOWNLOADING)
            except Exception as exc:  # the reason goes to the client
                return Loaded(None, NOTE_DOWNLOAD_FAILED, _short(exc))
        try:
            counter = await asyncio.to_thread(load_tokenizer_file, path)
        except Exception as exc:  # a bad file is reported, not raised
            return Loaded(None, NOTE_DOWNLOAD_FAILED, f"cannot read {path.name}: {_short(exc)}")
        self._loaded[name] = counter
        return Loaded(counter)

    async def _download(self, spec: TokenizerSpec, path: Path) -> None:
        import httpx

        endpoint = (self._getenv(ENDPOINT_ENV) or "").strip() or DEFAULT_ENDPOINT
        url = spec.url(endpoint)
        digest = hashlib.sha256()
        chunks: list[bytes] = []
        size = 0
        async with (
            httpx.AsyncClient(follow_redirects=True, timeout=60.0) as client,
            client.stream("GET", url) as response,
        ):
            if response.status_code != 200:
                raise RuntimeError(f"HTTP {response.status_code} from {url}")
            async for chunk in response.aiter_bytes():
                size += len(chunk)
                if size > MAX_TOKENIZER_BYTES:
                    raise RuntimeError(f"{url} is larger than {MAX_TOKENIZER_BYTES} bytes")
                digest.update(chunk)
                chunks.append(chunk)
        if spec.sha256 is not None and digest.hexdigest() != spec.sha256:
            raise RuntimeError(f"the SHA-256 of {url} is not the one in the manifest")
        data = b"".join(chunks)
        await asyncio.to_thread(_write_atomic, path, data)


def _write_atomic(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.part")
    tmp.write_bytes(data)
    # A file that the library cannot read is not kept.
    try:
        load_tokenizer_file(tmp)
    except Exception:
        tmp.unlink(missing_ok=True)
        raise
    tmp.replace(path)


def _short(exc: BaseException) -> str:
    text = str(exc).strip() or type(exc).__name__
    return text[:300]


# ── The count of the provider (Anthropic ``count_tokens``) ──────────────────────────────────


class ProviderError(Exception):
    """A ``count_tokens`` call that failed. The message has no key."""


#: Sends one ``count_tokens`` body and returns ``input_tokens``.
CountCall = Callable[[dict[str, Any]], Any]


class AnthropicCounter:
    """Counts with ``POST {base_url}/v1/messages/count_tokens``.

    The endpoint counts a whole request, not a text. So each part is counted by difference: the
    count of a small base request (one user message ``.``) with the part's text as the system
    prompt, less the count of the base request. The tool definitions are counted the same way
    with the ``tools`` field, so the tokens that the provider adds for tool use are in that
    part. The counts are kept by the hash of what was sent: a second open asks only for what
    changed. The calls are sent one by one.
    """

    def __init__(
        self,
        model_id: str,
        call: CountCall,
        cache: OrderedDict[str, int] | None = None,
    ) -> None:
        self.model_id = model_id
        self._call = call
        self._cache = cache if cache is not None else OrderedDict()

    def _base(self) -> dict[str, Any]:
        return {"model": self.model_id, "messages": [{"role": "user", "content": "."}]}

    async def _count(self, extra: dict[str, Any]) -> int:
        body = {**self._base(), **extra}
        key = hashlib.sha256(json.dumps(body, sort_keys=True).encode()).hexdigest()
        if key in self._cache:
            self._cache.move_to_end(key)
            return self._cache[key]
        result = self._call(body)
        if asyncio.iscoroutine(result):
            result = await result
        tokens = int(result)
        self._cache[key] = tokens
        while len(self._cache) > PROVIDER_CACHE_SIZE:
            self._cache.popitem(last=False)
        return tokens

    async def count_texts(self, texts: Sequence[str]) -> list[int]:
        """The count of each text as a system prompt, less the base request."""
        base = await self._count({})
        out = []
        for text in texts:
            if not text:
                out.append(0)
                continue
            out.append(max(0, await self._count({"system": text}) - base))
        return out

    async def count_tools(self, tools: Sequence[dict[str, Any]]) -> int:
        """The tokens that the tool definitions add to the base request."""
        if not tools:
            return 0
        base = await self._count({})
        return max(0, await self._count({"tools": list(tools)}) - base)


def anthropic_count_call(
    base_url: str | None, api_key: str | None
) -> Callable[[dict[str, Any]], Any]:
    """A ``CountCall`` that posts to the Anthropic endpoint at ``base_url``."""

    async def call(body: dict[str, Any]) -> int:
        import httpx

        base = (base_url or "").strip() or ANTHROPIC_DEFAULT_BASE_URL
        url = f"{base.rstrip('/')}/v1/messages/count_tokens"
        headers = {"anthropic-version": ANTHROPIC_VERSION, "content-type": "application/json"}
        if api_key:
            headers["x-api-key"] = api_key
        try:
            async with httpx.AsyncClient(timeout=PROVIDER_TIMEOUT_SECONDS) as client:
                response = await client.post(url, headers=headers, json=body)
        except httpx.HTTPError as exc:
            raise ProviderError(f"{type(exc).__name__} from {url}") from None
        if response.status_code != 200:
            raise ProviderError(f"HTTP {response.status_code} from {url}: {_error_text(response)}")
        try:
            return int(response.json()["input_tokens"])
        except (ValueError, KeyError, TypeError):
            raise ProviderError(f"no input_tokens in the answer of {url}") from None

    return call


def _error_text(response: Any) -> str:
    try:
        data = response.json()
        message = data.get("error", {}).get("message")
        if isinstance(message, str):
            return message[:200]
    except Exception:  # only for the message
        pass
    return response.text[:200]
