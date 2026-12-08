"""The hidden reference pictures.

The pictures are the user's own files. They are not in the repository. A run names them in one
variable, ``PELICAN_COMPLEX_REFS`` (files, or folders of ``.svg`` files, separated by the path
separator of the system). They have one use: to calibrate and to compare, after the model has
finished.

A run keeps them out of the model in three ways:

* ``markers`` needs the paths only. The runner reads the variable before the run, removes it
  from the environment, and never opens a file until it scores.
* ``find_contact`` tells whether the text of a tool call or a tool result names a reference
  (a file name or the folder), so a run in which the agent went looking is known.
* ``copied_windows`` tells whether the finished picture holds long pieces of a reference.
"""

from __future__ import annotations

import hashlib
import os
import re
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path

from pi_agent_cli.benchmarks.pelican_complex.svg import extract_svg

REFERENCES_ENV = "PELICAN_COMPLEX_REFS"

MAX_REFERENCES = 8
MAX_REFERENCE_BYTES = 8_000_000

# A file name is a marker only when it is long enough to be a name and not a common word.
MIN_NAME_LENGTH = 6
MIN_STEM_LENGTH = 8

# Copy check: windows of this many characters, taken at this step, that have this many
# different characters (a long run of path numbers has few). A picture that holds this many
# windows of a reference has copied it.
WINDOW = 120
STEP = 60
MIN_DISTINCT = 20
COPY_LIMIT = 5

# Names that a run must not meet, whatever the references are: the benchmark's own code (it
# holds the answers), its tests and notes, its variable, and its folder of results. They are
# paths or long names, so that a file that the model names itself ("pelican_complex.svg") is
# not taken for contact.
BENCHMARK_MARKERS = (
    "/pelican_complex/",
    "/pelican-complex/",
    "test_pelican_complex",
    "pelican-complex.md",
    "pelican_complex_refs",
)


class ReferenceProblem(Exception):
    """The references that the user named cannot be used."""


@dataclass(frozen=True)
class Reference:
    name: str  # a neutral name for the report ("reference-1")
    path: Path
    svg: str

    @property
    def fingerprint(self) -> str:
        """A short digest of the SVG: it tells which file was used, and shows nothing of it."""
        return hashlib.sha256(self.svg.encode("utf-8")).hexdigest()[:12]


@dataclass(frozen=True)
class Marker:
    kind: str  # "reference file", "reference folder" or "benchmark"
    needle: str  # in the form of ``normalize``


@dataclass(frozen=True)
class Contact:
    kind: str
    where: str


def split_entries(raw: str) -> list[str]:
    """The entries of the variable: split at the path separator and at line ends."""
    parts = re.split(rf"[{re.escape(os.pathsep)}\r\n]+", raw)
    return [part.strip().strip("\"'") for part in parts if part.strip().strip("\"'")]


def expand(raw: str | None) -> list[Path]:
    """The files that ``raw`` names. A folder gives its ``.svg`` files, in name order.

    Only directory listings are read here, never a file.
    """
    if not raw or not raw.strip():
        return []
    files: list[Path] = []
    seen: set[str] = set()
    for entry in split_entries(raw):
        path = Path(os.path.expanduser(entry))
        found = sorted(path.glob("*.svg")) if path.is_dir() else [path]
        for item in found:
            key = str(item.resolve()) if item.exists() else str(item)
            if key not in seen:
                seen.add(key)
                files.append(item)
    return files[:MAX_REFERENCES]


def normalize(text: str) -> str:
    """The form in which names are compared: one kind of slash, no case.

    A run of slashes counts as one slash. The trace keeps a tool call as JSON, and JSON writes
    each backslash of a Windows path twice.
    """
    return re.sub(r"/{2,}", "/", text.replace("\\", "/")).casefold()


def _variants(path: str) -> list[str]:
    """The path in the forms that a shell can show it in (a drive of Windows, and its WSL form)."""
    base = normalize(path).rstrip("/")
    forms = [base]
    drive = re.match(r"^([a-z]):/(.*)$", base)
    if drive:
        forms.append(f"/mnt/{drive.group(1)}/{drive.group(2)}")
    mounted = re.match(r"^/mnt/([a-z])/(.*)$", base)
    if mounted:
        forms.append(f"{mounted.group(1)}:/{mounted.group(2)}")
    return forms


def markers(raw: str | None) -> list[Marker]:
    """What a run must not name. It is made from the paths only: no file is opened."""
    found: list[Marker] = [Marker("benchmark", name) for name in BENCHMARK_MARKERS]
    folders: set[str] = set()
    for path in expand(raw):
        name = path.name
        if len(name) >= MIN_NAME_LENGTH:
            found.append(Marker("reference file", normalize(name)))
        if len(path.stem) >= MIN_STEM_LENGTH:
            found.append(Marker("reference file", normalize(path.stem)))
        for form in _variants(str(path.parent.resolve() if path.parent.exists() else path.parent)):
            folders.add(form)
    found.extend(Marker("reference folder", form) for form in sorted(folders))
    unique: dict[tuple[str, str], Marker] = {(m.kind, m.needle): m for m in found}
    return list(unique.values())


def find_contact(found: Sequence[Marker], texts: Iterable[tuple[str, str]]) -> list[Contact]:
    """The markers that ``texts`` name. Each item of ``texts`` is a place and a text."""
    contacts: dict[tuple[str, str], Contact] = {}
    for where, text in texts:
        folded = normalize(text)
        for marker in found:
            if marker.needle in folded:
                contacts.setdefault((marker.kind, where), Contact(marker.kind, where))
    return list(contacts.values())


@dataclass(frozen=True)
class LoadedReferences:
    references: tuple[Reference, ...]
    problems: tuple[str, ...]  # a file that could not be used, as a sentence without its path


def load_references(raw: str | None) -> LoadedReferences:
    """Read the references. Call this when the picture is scored, and not before."""
    loaded: list[Reference] = []
    problems: list[str] = []
    files = expand(raw)
    if not files:
        raise ReferenceProblem(f"{REFERENCES_ENV} names no file.")
    for path in files:
        label = f"entry {len(loaded) + len(problems) + 1}"
        if not path.is_file():
            problems.append(f"{label}: not a file")
            continue
        if path.stat().st_size > MAX_REFERENCE_BYTES:
            problems.append(f"{label}: larger than {MAX_REFERENCE_BYTES} bytes")
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        svg = extract_svg(text).svg
        if svg is None:
            problems.append(f"{label}: no SVG document")
            continue
        loaded.append(Reference(f"reference-{len(loaded) + 1}", path.resolve(), svg))
    if not loaded:
        raise ReferenceProblem("No reference could be used: " + "; ".join(problems) + ".")
    return LoadedReferences(tuple(loaded), tuple(problems))


def _flat(svg: str) -> str:
    """The text in a form that does not change with the layout of the file.

    White space around the marks of the markup goes, a run of white space is one space, and one
    kind of quote is used. A copy that is indented again, or has its quotes changed, is then the
    same text as the reference.
    """
    text = svg.replace("'", '"')
    text = re.sub(r"\s*([<>=/])\s*", r"\1", text)
    return re.sub(r"\s+", " ", text).strip()


def _windows(svg: str) -> list[str]:
    flat = _flat(svg)
    pieces = (flat[start : start + WINDOW] for start in range(0, len(flat) - WINDOW, STEP))
    return [piece for piece in pieces if len(set(piece)) >= MIN_DISTINCT]


def copied_windows(reference: Reference, svg: str | None) -> int:
    """How many pieces of ``reference`` are in ``svg`` word for word (white space aside)."""
    if not svg:
        return 0
    flat = _flat(svg)
    return sum(1 for piece in _windows(reference.svg) if piece in flat)


def is_copy(references: Sequence[Reference], svg: str | None) -> bool:
    return any(copied_windows(reference, svg) >= COPY_LIMIT for reference in references)
