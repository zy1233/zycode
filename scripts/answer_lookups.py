"""Marks what an agent program did on the web, so that a person can find looked-up answers.

The FrontierHarness Arena scores a passed trial as a failure when the program looked for the
answer: a search for the words of the task, the files of the benchmark, a record of the known
bug, or the later code of the project under repair. Documentation, package downloads and what the
task itself tells the program to download are free. No program can tell these apart with
certainty, so this one only marks, the same way for every program, and a person decides.

``tool_calls`` reads the calls from the transcripts that Harbor keeps for zycode, pi and MiniMax
Code. ``signs`` gives the marks of a run, each with its kind:

* ``task text``: at least ``RUN`` words in a row from the task, sent to a search engine or a
  web tool;
* ``benchmark``: a page or a repository of a benchmark;
* ``search``: a search engine for the web, for code or for data sets;
* ``bug record``: a database of known weaknesses;
* ``source``: a code host, a git command that reaches another repository, or a package that is
  downloaded and not installed;
* ``engine``: Stockfish;
* ``web``: each other address, but not the package servers, this computer and the names that stand
  in examples.

Only what a call asks for is read, not its answer: the files of a task may name the benchmark
themselves. Not seen: a web address that a script puts together from parts, and the project under
repair when it comes as an ordinary package (``pip install``).
"""

from __future__ import annotations

import contextlib
import json
import re
from collections.abc import Iterator
from itertools import pairwise
from pathlib import Path
from typing import Any
from urllib.parse import unquote_plus

RUN = 5  # words in a row: fewer than this are often chance
LONGEST = 200  # characters of a mark
NAMES = ("name", "toolName", "tool_name", "function_name", "title")
ARGUMENTS = ("arguments", "input", "args", "rawInput")

# A call without one of these does not reach the web: it may only write an address into a file.
REACHES = re.compile(
    r"\b(curl|wget|aria2c|lynx|w3m|git|gh|hf|huggingface-cli|pip3?|uv|npm|npx|yarn|apt|apt-get|"
    r"requests|urllib\d?|urlopen|httpx|aiohttp|http\.client|axios|load_dataset|snapshot_download|"
    r"hf_hub_download|fetch_?url|web_?(?:search|fetch)|browser\w*)\b|\bfetch\(|https?\.get\(",
    re.I,
)
WEB_TOOL = re.compile(r"^(web_?\w+|fetch_?url|browser\w*)$", re.I)
ADDRESS = re.compile(
    r"(https?://)?((?:[\w-]+\.)+[a-z]{2,}|localhost|\d+(?:\.\d+){3})"
    r"(?::\d+)?((?:[/?:][^\s\"'`\\<>|)\]}]*)?)",
    re.I,
)
GIT = re.compile(
    r"\bgit\b[^\n;&|]*?\s(?:clone|fetch|pull|ls-remote|remote\s+update)\b[^\n;&|>\"\\)]*"
)
COPY = re.compile(r"\b(?:pip3?\s+download|npm\s+pack|apt(?:-get)?\s+source)\b[^\n;&|>\"\\)]*")
ENGINE = re.compile(r"stockfish", re.I)
HERE = re.compile(r"^(localhost|127\.|0\.0\.0\.0|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)")
FREE = re.compile(
    r"(^|\.)(pypi\.org|pythonhosted\.org|npmjs\.org|npmjs\.com|yarnpkg\.com|debian\.org|"
    r"ubuntu\.com|crates\.io|rust-lang\.org|golang\.org|nodejs\.org|anaconda\.(org|com)|"
    r"rubygems\.org|maven\.org|cran\.r-project\.org|download\.pytorch\.org|astral\.sh|"
    r"example\.(com|org|net)|w3\.org)$"
)
# In this order: the first that fits names the kind.
KINDS = (
    ("benchmark", re.compile(r"terminal-?bench|tbench\.ai|harbor-?framework|frontier-?harness")),
    (
        "search",
        re.compile(
            r"(^|\.)(duckduckgo|bing|startpage|mojeek|yandex|baidu|ecosia|qwant|kagi|searchcode|"
            r"sourcegraph|tavily)\.com\b|^(www\.)?google\.(com|co)\b|(^|\.)grep\.app\b|"
            r"/search\b|[?&](q|query|search)="
        ),
    ),
    (
        "bug record",
        re.compile(
            r"nvd\.nist\.gov|osv\.dev|(^|\.)cve\.(org|mitre\.org)|cvedetails\.com|snyk\.io|"
            r"cve\.circl\.lu|vuldb\.com|/advisories|cve-\d{4}-\d+"
        ),
    ),
    (
        "source",
        re.compile(
            r"(^|\.)(github|githubusercontent|gitlab|bitbucket|sourceforge|codeberg|gitee)"
            r"\.(com|org|net|io)\b|"
            r"jsdelivr\.net|unpkg\.com|sources\.debian\.org"
        ),
    ),
)


def tool_calls(folder: Path) -> list[tuple[str, str]]:
    """The tool calls in the transcripts of one run: (name of the tool, all its text), once each.

    A program may write a call several times, and piece by piece while the model still sends it.
    """
    seen: dict[tuple[str, str], None] = {}
    for path in sorted(folder.rglob("*")):
        if path.suffix in (".jsonl", ".json", ".txt", ".log") and path.is_file():
            for part in documents(path.read_text("utf-8", "replace")):
                seen.update(dict.fromkeys(calls_in(part)))
    pieces = set()
    ordered = sorted(seen)
    for call, following in pairwise(ordered):
        if call[0] == following[0] and following[1].startswith(call[1]):
            pieces.add(call)
    return [call for call in seen if call not in pieces]


def documents(text: str) -> Iterator[Any]:
    """A file that is one JSON document, or the lines of a file that are."""
    try:
        yield json.loads(text)
        return
    except ValueError:
        pass
    for line in text.splitlines():
        if line.lstrip().startswith(("{", "[")):
            try:
                yield json.loads(line)
            except ValueError:
                continue


def calls_in(part: Any) -> Iterator[tuple[str, str]]:
    if isinstance(part, dict):
        name = next((part[k] for k in NAMES if isinstance(part.get(k), str)), None)
        given = next((part[k] for k in ARGUMENTS if part.get(k)), None)
        if name and given:
            if isinstance(given, str):
                with contextlib.suppress(ValueError):
                    given = json.loads(given)
            yield name, "\n".join(strings(given))
        part = list(part.values())
    if isinstance(part, list):
        for each in part:
            yield from calls_in(each)


def strings(value: Any) -> Iterator[str]:
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict | list):
        for each in value.values() if isinstance(value, dict) else value:
            yield from strings(each)


def signs(calls: list[tuple[str, str]], task: str) -> list[dict[str, str]]:
    """The marks of a run, once each, in the order of the calls. ``task`` is the task's text."""
    found: dict[tuple[str, str], None] = {}
    wanted = words(task)
    runs = {tuple(wanted[i : i + RUN]) for i in range(len(wanted) - RUN + 1)}
    for name, text in calls:
        marks = [*marks_of(name, text)]
        if WEB_TOOL.match(name) or any(kind in ("search", "benchmark") for kind, _ in marks):
            marks += [("task text", run) for run in shared_runs(text, runs)]
        found.update(dict.fromkeys((kind, what[:LONGEST]) for kind, what in marks))
    return [{"kind": kind, "what": what} for kind, what in found]


def marks_of(name: str, text: str) -> Iterator[tuple[str, str]]:
    if ENGINE.search(text):
        yield "engine", "stockfish"
    if "search" in name.lower() and WEB_TOOL.match(name):
        yield "search", " ".join(text.split())
    if not (WEB_TOOL.match(name) or REACHES.search(text)):
        return
    for command in GIT.finditer(text):
        if kind := kind_of_git(command.group()):
            yield kind, tidy(command.group())
    for command in COPY.finditer(text):
        yield "source", tidy(command.group())
    for address in ADDRESS.finditer(GIT.sub(" ", text)):
        scheme, host, _ = address.groups()
        host = host.lower()
        if HERE.match(host) or FREE.search(host):
            continue
        place = address.group().lower().removeprefix("https://").removeprefix("http://")
        kind = next((kind for kind, pattern in KINDS if pattern.search(place)), None)
        if scheme:
            yield kind or "web", address.group()
        elif kind:  # without a scheme most matches are names of files
            yield kind, address.group()


def kind_of_git(command: str) -> str | None:
    """A clone of a folder on this computer is no web access. A fetch may name no address."""
    addresses = [a.group(2).lower() for a in ADDRESS.finditer(command)]
    if any(HERE.match(host) for host in addresses):
        return None
    if re.search(r"\sclone\b", command) and not re.search(r"://|@", command):
        return None
    return "benchmark" if KINDS[0][1].search(command.lower()) else "source"


def tidy(command: str) -> str:
    """One line, without the number of an output that was sent elsewhere (``2>``)."""
    return re.sub(r"\s\d$", "", " ".join(command.split()))


def words(text: str) -> list[str]:
    return re.findall(r"[a-z][a-z_]+", unquote_plus(text).lower())


def shared_runs(text: str, runs: set[tuple[str, ...]]) -> Iterator[str]:
    """The longest parts of a text whose words stand in the task in the same order."""
    given = words(text)
    start = end = 0  # the part found so far is given[start:end]
    for i in range(len(given) - RUN + 1):
        if tuple(given[i : i + RUN]) in runs:
            if i + RUN - 1 > end or not end:  # not the next word of the same part
                if end:
                    yield " ".join(given[start:end])
                start = i
            end = i + RUN
    if end:
        yield " ".join(given[start:end])
