"""Run the complex Pelican benchmark: one prompt to one model, then the score.

Two modes. In ``model`` mode the harness has no tools, no extensions and a plain system prompt,
so the run measures the model. In ``agent`` mode it is the agent of the CLI, with its tools, in
a new empty folder, so the run measures the model and the agent together.

The run has two parts, and the second one is the only one that reads a hidden reference:

1. ``_generate``: the model works. The variable ``PELICAN_COMPLEX_REFS`` is out of the
   environment, and no reference file is opened.
2. ``_finish``: the picture is scored, and then it is compared with the references.
"""

from __future__ import annotations

import asyncio
import inspect
import os
import tempfile
from collections.abc import Callable, Iterator
from contextlib import contextmanager, suppress
from dataclasses import dataclass, field, replace
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from pi_agent_cli.benchmarks.pelican_complex.compare import Comparison, compare
from pi_agent_cli.benchmarks.pelican_complex.prompt import PELICAN_COMPLEX_PROMPT, prompt_sha256
from pi_agent_cli.benchmarks.pelican_complex.references import (
    REFERENCES_ENV,
    Contact,
    Marker,
    ReferenceProblem,
    expand,
    find_contact,
    is_copy,
    load_references,
    markers,
    normalize,
)
from pi_agent_cli.benchmarks.pelican_complex.report import (
    SAVED_ANSWER,
    STATUS_ABORTED,
    STATUS_ERROR,
    STATUS_FINISHED,
    STATUS_LENGTH,
    STATUS_TIMEOUT,
    RunReport,
    SvgFacts,
)
from pi_agent_cli.benchmarks.pelican_complex.rubric import ScoreReport, score_svg
from pi_agent_cli.benchmarks.pelican_complex.settings import (
    ENV_PREFIX,
    MODE_AGENT,
    Settings,
)
from pi_agent_cli.benchmarks.pelican_complex.svg import Extraction, extract_svg, strict_problem
from pi_agent_cli.benchmarks.pelican_complex.trace import Trace, text_of
from pi_agent_cli.config import (
    CliConfig,
    ModelChoice,
    config_problem,
    load_config,
    read_local_env,
)
from pi_agent_cli.extension_trust import ProjectTrust
from pi_agent_cli.factory import (
    api_key_for_choice,
    compaction_settings,
    create_session_harness,
    default_stream_fn,
    load_session_resources,
    model_for_choice,
)
from pi_agent_core.home import pi_home
from pi_agent_core.types import LlmContext, Model, StreamFn, StreamOptions, ThinkingLevel
from pi_agent_harness import AgentHarness, MemorySessionStorage, Session

# The system prompt of ``model`` mode. It says nothing about the task.
NEUTRAL_SYSTEM_PROMPT = "You are a helpful assistant."

# ``agent`` mode stops a loop that does not end: the most turns of one run.
AGENT_MAX_TURNS = 40

# The seconds that an aborted run has to end before it is cancelled.
GRACE_SECONDS = 60.0

# ``agent`` mode looks for the picture in files too, in the folder of the run.
MAX_SVG_FILE_BYTES = 20_000_000
MAX_SVG_FILES = 2_000
SKIPPED_FOLDERS = frozenset({".git", "node_modules", ".venv", "__pycache__"})


class SetupError(Exception):
    """The run cannot start (no model, no key, a reference file that is not there)."""


class ModelSetupError(SetupError):
    """The run cannot start for want of a usable model: none is set, or its key is missing.

    A live test skips on this error and fails on any other ``SetupError``.
    """


@dataclass
class _Setup:
    settings: Settings
    home: Path
    config: CliConfig
    choice: ModelChoice
    level: ThinkingLevel
    reasoning: bool
    stream_fn: StreamFn


@dataclass
class _Generation:
    """What the model did. Nothing here is a score, and no reference was read."""

    trace: Trace
    status: str
    error: str | None
    model: str
    cwd: str  # the folder of the run (``agent`` mode works in it)
    reply: str  # the last message, or what was being written when the run ended
    files: list[str] = field(default_factory=list)  # the text of the SVG files of ``agent`` mode


def _hidden(name: str) -> bool:
    """A variable that a run must not see: one of this benchmark, or the scripted test LLM."""
    upper = name.upper()
    return upper.startswith(ENV_PREFIX) or upper == "PI_USE_MOCK"


@contextmanager
def isolated_environment(home: Path | None) -> Iterator[None]:
    """The environment of a run, and its restore.

    The variables of this benchmark (the references among them) and ``PI_USE_MOCK`` are taken
    out, so that no tool of the agent can print them and the real model is used. The keys in
    ``local.env`` are put in unless the environment has them (and unless they are such
    variables).
    """
    saved: dict[str, str | None] = {}

    def put(name: str, value: str | None) -> None:
        saved.setdefault(name, os.environ.get(name))
        if value is None:
            os.environ.pop(name, None)
        else:
            os.environ[name] = value

    for name in list(os.environ):
        if _hidden(name):
            put(name, None)
    for key, value in read_local_env(home).items():
        if key not in os.environ and not _hidden(key):
            put(key, value)
    try:
        yield
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value


def _choose(config: CliConfig, wanted: str | None) -> ModelChoice:
    choices = config.model_choices()
    if wanted is None:
        return choices[0]
    for choice in choices:
        if choice.id == wanted:
            return choice
    known = ", ".join(choice.id for choice in choices)
    raise ModelSetupError(
        f"The configuration has no model with the id {wanted!r}. It has: {known}."
    )


def _limited(stream_fn: StreamFn, max_tokens: int | None) -> StreamFn:
    """``stream_fn`` with a limit on the length of each answer."""
    if max_tokens is None:
        return stream_fn

    async def limited(
        model: Model, context: LlmContext, options: StreamOptions | None = None
    ) -> Any:
        result = stream_fn(
            model, context, replace(options or StreamOptions(), max_tokens=max_tokens)
        )
        return await result if inspect.isawaitable(result) else result

    return limited


def _prepare(settings: Settings, stream_fn: StreamFn | None) -> _Setup:
    """Read the configuration and check, before any token is spent, that the run can start."""
    if settings.references:
        files = expand(settings.references)  # a listing of folders: no file is opened
        if not files or not all(path.is_file() for path in files):
            raise SetupError(f"{REFERENCES_ENV} names a file that is not there.")
    home = pi_home(settings.home)
    config = load_config(home)
    choice = _choose(config, settings.model)
    if stream_fn is None:
        problem = config_problem(
            replace(
                config,
                provider=choice.provider or config.provider,
                model_id=choice.id,
                api_key_env=choice.api_key_env,
            )
        )
        if problem is not None:
            raise ModelSetupError(problem)
        stream_fn = default_stream_fn()
    level = settings.thinking or config.thinking_level
    reasoning = (
        config.model_reasoning
        if settings.thinking is None or config.reasoning is not None
        else level != "off"
    )
    return _Setup(
        settings, home, config, choice, level, reasoning, _limited(stream_fn, settings.max_tokens)
    )


async def _model_harness(setup: _Setup) -> AgentHarness:
    """No tools, no extensions, no skills, no compaction: the model and the loop only."""
    session = Session(await MemorySessionStorage.create(session_id="pelican-complex"))
    return AgentHarness(
        session=session,
        model=model_for_choice(setup.choice, reasoning=setup.reasoning),
        stream_fn=setup.stream_fn,
        get_api_key=api_key_for_choice(setup.choice),
        tools=[],
        system_prompt=NEUTRAL_SYSTEM_PROMPT,
        thinking_level=setup.level,
        max_turns=2,
        compaction=compaction_settings(setup.choice, auto_compact=False),
    )


async def _agent_harness(setup: _Setup, cwd: Path) -> AgentHarness:
    """The agent of the CLI, in an empty folder, with the project not trusted."""
    config = replace(
        setup.config,
        permission="always-approve",
        max_turns=setup.config.max_turns or AGENT_MAX_TURNS,
    )
    session = Session(await MemorySessionStorage.create(session_id="pelican-complex"))
    resources = await load_session_resources(cwd=cwd, config=config, trusted=False)
    harness = await create_session_harness(
        session=session,
        cwd=cwd,
        config=config,
        stream_fn=setup.stream_fn,
        resources=resources,
        home=setup.home,
        trust=ProjectTrust(),
        model_choice=setup.choice,
        thinking_level=setup.settings.thinking,
    )
    await harness.load_extensions()
    return harness


def _svg_files(root: Path) -> list[str]:
    """The text of the SVG files under ``root``, the oldest first."""
    found: list[tuple[float, int, Path]] = []
    for folder, names, files in os.walk(root):
        names[:] = [name for name in names if name not in SKIPPED_FOLDERS]
        for name in files:
            path = Path(folder, name)
            if name.lower().endswith(".svg"):
                try:
                    stat = path.stat()
                except OSError:
                    continue
                if stat.st_size <= MAX_SVG_FILE_BYTES:
                    found.append((stat.st_mtime, stat.st_size, path))
        if len(found) > MAX_SVG_FILES:
            break
    texts: list[str] = []
    for _, _, path in sorted(found):
        try:
            texts.append(path.read_text(encoding="utf-8", errors="replace"))
        except OSError:
            continue
    return texts


async def _wait(task: asyncio.Future[Any], timeout: float) -> bool:
    """Wait for ``task``. False when it did not end in ``timeout`` seconds."""
    done, _ = await asyncio.wait({task}, timeout=timeout)
    return bool(done)


async def _drive(
    harness: AgentHarness, trace: Trace, timeout: float
) -> tuple[Any, str, str | None]:
    """Send the prompt. Returns the last message, the status and the error text."""
    trace.start()
    task: asyncio.Future[Any] = asyncio.ensure_future(harness.prompt(PELICAN_COMPLEX_PROMPT))
    if not await _wait(task, timeout):
        trace.finish()
        with suppress(Exception):  # an abort that fails must not hide the run
            await asyncio.wait_for(harness.abort(), GRACE_SECONDS)
        if not await _wait(task, GRACE_SECONDS):
            task.cancel()
            await _wait(task, GRACE_SECONDS)
        if task.done() and not task.cancelled():
            task.exception()  # read it: nobody else will
        return None, STATUS_TIMEOUT, f"The run took more than {timeout:g} seconds."
    trace.finish()
    if task.cancelled():
        return None, STATUS_ABORTED, "The run was cancelled."
    error = task.exception()
    if error is not None:
        return None, STATUS_ERROR, f"{type(error).__name__}: {error}"
    message = task.result()
    reason = getattr(message, "stopReason", "stop")
    if reason == "length":
        return message, STATUS_LENGTH, None
    if reason == "error":
        return message, STATUS_ERROR, getattr(message, "errorMessage", None) or "the model failed"
    if reason == "aborted":
        return message, STATUS_ABORTED, getattr(message, "errorMessage", None) or "aborted"
    return message, STATUS_FINISHED, None


async def _generate(setup: _Setup, progress: Callable[[str], None] | None) -> _Generation:
    trace = Trace(progress=progress)
    agent = setup.settings.mode == MODE_AGENT
    # A name that says nothing of the benchmark: the agent sees the path of its folder.
    with tempfile.TemporaryDirectory(prefix="run-", ignore_cleanup_errors=True) as folder:
        cwd = Path(folder).resolve()
        try:
            harness = await (_agent_harness(setup, cwd) if agent else _model_harness(setup))
        except Exception as error:
            raise SetupError(
                f"The harness could not be built: {type(error).__name__}: {error}"
            ) from error
        harness.subscribe(trace.listener)
        label = f"{harness.model.provider}:{harness.model.model_id}"
        try:
            final, status, error_text = await _drive(harness, trace, setup.settings.timeout)
        finally:
            with suppress(Exception):
                await asyncio.wait_for(harness.close(), GRACE_SECONDS)
        files = _svg_files(cwd) if agent else []
    reply = (text_of(final) if final is not None else "") or trace.partial
    return _Generation(trace, status, error_text, label, str(cwd), reply, files)


def _pick(generation: _Generation) -> tuple[str | None, str | None, Extraction | None]:
    """The picture of the run: its text, where it came from, and what was found.

    A complete document is better than a cut one. Among complete ones the answer comes first,
    then an earlier message, then a file (the newest).
    """
    candidates: list[tuple[str, Extraction]] = []
    for source, text in (
        ("reply", generation.reply),
        *(("earlier reply", text_of(message)) for message in reversed(generation.trace.messages)),
        *(("file", text) for text in reversed(generation.files)),
    ):
        found = extract_svg(text)
        if found.svg is not None:
            candidates.append((source, found))
    for source, found in candidates:
        if not found.truncated:
            return found.svg, source, found
    if candidates:
        source, found = candidates[0]
        return found.svg, source, found
    return None, None, None


def _finish(settings: Settings, generation: _Generation, found: list[Marker]) -> RunReport:
    svg, source, extraction = _pick(generation)
    truncated = bool(extraction and extraction.truncated)
    score: ScoreReport = score_svg(svg, truncated=truncated)
    status = generation.status
    if status == STATUS_FINISHED and truncated:
        # The adapter of the provider does not say why a reply ended. A picture with no closing
        # tag was cut, and ``length`` says so.
        status = STATUS_LENGTH
    # A folder that holds the folder of the run is named by every path of the run.
    here = normalize(generation.cwd) + "/"
    names = [
        m for m in found if not (m.kind == "reference folder" and here.startswith(m.needle + "/"))
    ]
    contact: list[Contact] = find_contact(names, generation.trace.texts())
    comparison: Comparison | None = None
    copied = False
    notes: list[str] = []
    if settings.references:
        try:
            loaded = load_references(settings.references)
        except ReferenceProblem as error:
            notes.append(str(error))
        else:
            comparison = compare(svg, score, loaded.references, loaded.problems)
            copied = is_copy(loaded.references, svg)
    else:
        notes.append(f"{REFERENCES_ENV} is not set: the score has no comparison.")
    trace = generation.trace
    facts = SvgFacts(
        source=source,
        characters=len(svg or ""),
        documents=extraction.documents if extraction else 0,
        truncated=truncated,
        strict_problem=strict_problem(svg) if svg else None,
    )
    return RunReport(
        settings=settings,
        prompt_sha256=prompt_sha256(PELICAN_COMPLEX_PROMPT),
        status=status,
        error=generation.error,
        model=generation.model,
        seconds=trace.seconds,
        first_token_seconds=trace.first_token_seconds,
        usage=trace.usage.to_dict(),
        tool_calls=len(trace.tools),
        tool_errors=sum(1 for tool in trace.tools if tool.is_error),
        svg=svg,
        facts=facts,
        score=score,
        comparison=comparison,
        contact=tuple(contact),
        copied=copied,
        reply=generation.reply,
        notes=tuple(notes),
    )


async def run_benchmark(
    settings: Settings,
    *,
    stream_fn: StreamFn | None = None,
    progress: Callable[[str], None] | None = None,
) -> RunReport:
    """Run the benchmark once and return its report. Raises ``SetupError`` when it cannot start.

    ``stream_fn`` is for tests. Without it the model of the configuration is used.
    """
    found = markers(settings.references)  # the paths only: no file is opened
    with isolated_environment(settings.home):
        setup = _prepare(settings, stream_fn)
        generation = await _generate(setup, progress)
    return _finish(settings, generation, found)


def score_text(settings: Settings, text: str) -> RunReport:
    """Score an answer that exists already (a saved reply, or a file of SVG). No model runs."""
    generation = _Generation(Trace(), STATUS_FINISHED, None, SAVED_ANSWER, "", text)
    return _finish(settings, generation, markers(settings.references))


def default_out_dir(settings: Settings, now: datetime | None = None) -> Path:
    """The folder for the report of a run, in the pi home (outside any project)."""
    stamp = (now or datetime.now(UTC)).strftime("%Y%m%dT%H%M%SZ")
    return pi_home(settings.home) / "benchmarks" / "pelican-complex" / f"{stamp}-{settings.mode}"
