"""Rules of this repository that used to be text in ``AGENTS.md`` and ``.cursor/rules``.

Each test replaces one sentence that an agent had to read and remember. When a test here
fails, its message says what the rule is and why it exists. Change the rule here, in code,
not in a document. The audit that moved the rules here:
``docs/AUDIT/AUDIT-AGENT-TEXT-2026-12-04.md``.
"""

from __future__ import annotations

import ast
import re
import subprocess
import sys
import tomllib
from collections.abc import Iterator
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]

pytestmark = pytest.mark.skipif(
    not (REPO / ".github" / "workflows" / "ci.yml").is_file(),
    reason="needs the monorepo checkout",
)

CORE = REPO / "pi_agent_core"
HARNESS = REPO / "packages" / "pi-agent-harness" / "pi_agent_harness"
CLI = REPO / "packages" / "pi-agent-cli" / "pi_agent_cli"


def _sources(root: Path) -> Iterator[Path]:
    for path in sorted(root.rglob("*.py")):
        parts = set(path.relative_to(root).parts)
        if "tests" in parts or "__pycache__" in parts:
            continue
        yield path


def _imported_modules(path: Path) -> Iterator[tuple[int, str]]:
    tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                yield node.lineno, alias.name
        elif isinstance(node, ast.ImportFrom) and node.module and node.level == 0:
            yield node.lineno, node.module
        elif (
            isinstance(node, ast.Call)
            and isinstance(node.func, ast.Attribute)
            and node.func.attr == "import_module"
            and node.args
            and isinstance(node.args[0], ast.Constant)
            and isinstance(node.args[0].value, str)
        ):
            yield node.lineno, node.args[0].value


def _rel(path: Path) -> str:
    return path.relative_to(REPO).as_posix()


# --- architecture boundaries ------------------------------------------------------------


def test_langchain_is_imported_only_by_the_adapters():
    """LangChain is the ``StreamFn`` boundary only. The loop, tools and events do not know it."""
    adapters = CORE / "adapters"
    offenders = [
        f"{_rel(path)}:{line} imports {name}"
        for root in (CORE, HARNESS, CLI)
        for path in _sources(root)
        if adapters not in path.parents
        for line, name in _imported_modules(path)
        if name.split(".")[0].startswith("langchain")
    ]
    assert not offenders, (
        "LangChain is boundary-only: import it in pi_agent_core/adapters/ and nowhere else in "
        "core, harness or CLI.\n" + "\n".join(offenders)
    )


def test_core_harness_and_cli_have_no_mcp_client():
    """MCP servers are data for an extension (``pi-mcp``); the agent itself opens no MCP link."""
    offenders = [
        f"{_rel(path)}:{line} imports {name}"
        for root in (CORE, HARNESS, CLI)
        for path in _sources(root)
        for line, name in _imported_modules(path)
        if name == "mcp" or name.startswith("mcp.")
    ]
    assert not offenders, (
        "Core, harness and CLI have no MCP client. Put MCP code in packages/pi-mcp.\n"
        + "\n".join(offenders)
    )


# The layers of the Python packages: each package may import only the packages named here.
# A new edge is a design decision: add it here, with the reason, in the same change.
PACKAGE_DEPENDS_ON: dict[str, set[str]] = {
    "pi_agent_core": set(),
    "pi_agent_harness": {"pi_agent_core"},
    "pi_agent_cli": {"pi_agent_core", "pi_agent_harness"},
    # Extensions build on the core; the CLI loads them, never the other way round.
    "pi_codemode": {"pi_agent_core"},
    "pi_computer_use": {"pi_agent_core"},
    "pi_goal_x": {"pi_agent_core"},
    "pi_mcp": {"pi_agent_core"},
    "pi_web_access": {"pi_agent_core"},
    "pi_dynamic_workflows": {"pi_agent_core", "pi_agent_harness"},  # subagents are harnesses
    "pi_chat_gateway": {"pi_agent_core", "pi_agent_cli"},  # it runs the agent of the CLI
}

# The one import against the layers: ``pi_agent_core.harness`` re-exports ``pi_agent_harness``
# for code written before the split (it imports nothing when the harness is not installed).
LAYER_EXCEPTIONS = {("pi_agent_core/harness/__init__.py", "pi_agent_harness")}


def _package_roots() -> dict[str, Path]:
    roots = {"pi_agent_core": CORE}
    for project in sorted((REPO / "packages").iterdir()):
        for sub in sorted(project.glob("pi_*/__init__.py")):
            roots[sub.parent.name] = sub.parent
    return roots


def test_every_python_package_has_its_layer():
    missing = sorted(set(_package_roots()) - set(PACKAGE_DEPENDS_ON))
    assert not missing, (
        "Add each new package to PACKAGE_DEPENDS_ON in this file, with the packages it may "
        f"import: {missing}"
    )


def test_python_packages_import_only_their_lower_layers():
    roots = _package_roots()
    offenders = []
    for name, root in roots.items():
        allowed = PACKAGE_DEPENDS_ON.get(name, set())
        for path in _sources(root):
            for line, module in _imported_modules(path):
                top = module.split(".")[0]
                if top == name or top not in roots or top in allowed:
                    continue
                if (_rel(path), top) in LAYER_EXCEPTIONS:
                    continue
                offenders.append(f"{_rel(path)}:{line} imports {module}")
    assert not offenders, (
        "A package imports a package that is not below it (PACKAGE_DEPENDS_ON in this file). "
        "Move the code down a layer, or pass it in from above; change the table only for a "
        "design decision.\n" + "\n".join(offenders)
    )


# The layers of the Rust crates (the folder names in ``crates/``): each crate may depend only
# on the crates named here, in ``[dependencies]``, ``[dev-dependencies]`` and per-target tables.
# ``pi-rust`` builds up from ``zycode-core``; the daemon builds up from ``zycode-protocol``.
CRATE_DEPENDS_ON: dict[str, set[str]] = {
    "zycode-core": set(),
    "zycode-llm": {"zycode-core"},
    "zycode-safety": {"zycode-core"},
    "zycode-harness": {"zycode-core"},
    "zycode-tools": {"zycode-core", "zycode-safety"},
    "zycode-mcp": {"zycode-core", "zycode-llm", "zycode-safety", "zycode-tools"},
    "zycode-web": {"zycode-core", "zycode-llm", "zycode-safety", "zycode-tools"},
    # Code mode of pi-rust: runs scripts, and knows no tool and no permission.
    "zycode-codemode": {"zycode-core"},
    "zycode-acp": {
        "zycode-codemode",
        "zycode-core",
        "zycode-harness",
        "zycode-llm",
        "zycode-mcp",
        "zycode-protocol",
        "zycode-safety",
        "zycode-session",
        "zycode-tools",
        "zycode-web",
    },
    # The typed session service (Phase 3, S1): its types and the client port, no zycode crate.
    "zycode-session": set(),
    "zycode-protocol": set(),
    # Paid clips of the companion: only the desktop app depends on it, and no crate here.
    "zycode-avatar": {"zycode-protocol"},
    "zycode-ahp": {"zycode-protocol"},
    # The encrypted channel of a paired device: bytes only, no `zycode/*` method.
    "zycode-remote": set(),
    "zycode-daemon": {"zycode-ahp", "zycode-protocol", "zycode-remote"},
    # The daemon only for its tests; the channel to connect to another computer (Phase 4, step C2).
    "zycode-client": {"zycode-protocol", "zycode-daemon", "zycode-remote"},
}


def _crate_dependencies(manifest: dict) -> set[str]:
    tables = [manifest]
    tables += list(manifest.get("target", {}).values())
    found = set()
    for table in tables:
        for section in ("dependencies", "dev-dependencies", "build-dependencies"):
            found |= {name for name in table.get(section, {}) if name.startswith("zycode-")}
    return found


def _crate_manifests() -> dict[str, dict]:
    crates = REPO / "crates"
    workspace = tomllib.loads((crates / "Cargo.toml").read_text(encoding="utf-8"))
    return {
        member: tomllib.loads((crates / member / "Cargo.toml").read_text(encoding="utf-8"))
        for member in workspace["workspace"]["members"]
    }


def test_rust_crates_depend_only_on_their_lower_layers():
    manifests = _crate_manifests()
    missing = sorted(set(manifests) - set(CRATE_DEPENDS_ON))
    assert not missing, (
        "Add each new crate to CRATE_DEPENDS_ON in this file, with the crates it may use: "
        f"{missing}"
    )
    offenders = [
        f"crates/{member}/Cargo.toml depends on {dep}"
        for member, manifest in sorted(manifests.items())
        for dep in sorted(_crate_dependencies(manifest) - CRATE_DEPENDS_ON[member])
    ]
    assert not offenders, (
        "A crate depends on a crate that is not below it (CRATE_DEPENDS_ON in this file). "
        "Move the code down a layer; change the table only for a design decision.\n"
        + "\n".join(offenders)
    )


@pytest.mark.parametrize("table", [PACKAGE_DEPENDS_ON, CRATE_DEPENDS_ON], ids=["python", "rust"])
def test_the_layer_tables_have_no_cycle(table):
    done: set[str] = set()

    def visit(node: str, path: tuple[str, ...]) -> None:
        assert node not in path, "a cycle of layers: " + " -> ".join((*path, node))
        if node in done:
            return
        for below in table.get(node, set()):
            visit(below, (*path, node))
        done.add(node)

    for node in table:
        visit(node, ())


# Modules that may start a ``git`` process by themselves (not as a tool call of the model).
# ``git status`` runs the program that ``core.fsmonitor`` of the project's own ``.git/config``
# names, so a ``git`` that runs at session start must wait for project trust (invariant 9).
GIT_RUNNERS = {
    "packages/pi-agent-cli/pi_agent_cli/git_context.py",  # behind ProjectTrust
    "packages/pi-agent-cli/pi_agent_cli/benchmarks/golden_seed.py",  # eval harness
}


_SPAWNERS = {"run", "Popen", "call", "check_call", "check_output", "create_subprocess_exec"}


def _spawns_git(path: Path) -> list[int]:
    """Lines with a ``["git", ...]`` argument list, or a process call whose program is git."""
    tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
    lines = []
    for node in ast.walk(tree):
        if isinstance(node, ast.List | ast.Tuple) and node.elts:
            first = node.elts[0]
            if isinstance(first, ast.Constant) and first.value in ("git", "git.exe"):
                lines.append(node.lineno)
        elif isinstance(node, ast.Call) and node.args:
            name = getattr(node.func, "attr", getattr(node.func, "id", None))
            first = node.args[0]
            if name in _SPAWNERS and isinstance(first, ast.Constant) and first.value == "git":
                lines.append(node.lineno)
    return sorted(set(lines))


def test_only_known_modules_start_git_by_themselves():
    found = {
        _rel(path): lines
        for root in (CORE, HARNESS, CLI)
        for path in _sources(root)
        if (lines := _spawns_git(path))
    }
    new = {name: lines for name, lines in found.items() if name not in GIT_RUNNERS}
    assert not new, (
        "A new place starts git. If it runs at session start, it must wait for project trust "
        "(ProjectTrust, like git_context.py), because git runs programs that the project's "
        "own .git/config names. Then add the module to GIT_RUNNERS with the reason.\n"
        + "\n".join(f"{name}: lines {lines}" for name, lines in new.items())
    )
    gone = GIT_RUNNERS - set(found)
    assert not gone, f"Remove these from GIT_RUNNERS, they start no git now: {sorted(gone)}"


def _inside_writing(node: ast.AST, parents: dict[ast.AST, ast.AST]) -> bool:
    while node in parents:
        node = parents[node]
        if isinstance(node, ast.AsyncWith | ast.With):
            for item in node.items:
                call = item.context_expr
                if (
                    isinstance(call, ast.Call)
                    and isinstance(call.func, ast.Attribute)
                    and call.func.attr == "writing"
                ):
                    return True
    return False


def test_every_write_of_session_goes_through_writing():
    """Invariant 10: one writer per session file. ``writing`` takes the file lock and syncs."""
    path = HARNESS / "session" / "session.py"
    tree = ast.parse(path.read_text(encoding="utf-8"))
    parents = {child: parent for parent in ast.walk(tree) for child in ast.iter_child_nodes(parent)}
    session = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "Session")
    writes = [
        node
        for node in ast.walk(session)
        if isinstance(node, ast.Call)
        and isinstance(node.func, ast.Attribute)
        and node.func.attr in {"append_entry", "set_leaf_id", "write_file", "append_file"}
    ]
    assert writes, "no storage write found: update this test to the new write methods"
    outside = [n.lineno for n in writes if not _inside_writing(n, parents)]
    assert not outside, (
        "Session writes to its storage outside `async with self.writing()` at lines "
        f"{outside}. Every write must hold the file lock and take in what another process "
        "appended first (invariant 10, register item X11)."
    )


# --- names that something outside the repository uses ------------------------------------


def test_the_publish_workflow_and_its_environment_keep_their_names():
    """Open VSX and the Marketplace trust exactly this workflow file and environment (OIDC)."""
    workflow = REPO / ".github" / "workflows" / "vscode-extension.yml"
    assert workflow.is_file(), (
        "Do not rename vscode-extension.yml: the registries' Trusted Publishing names it."
    )
    assert re.search(r"^\s*environment:\s*vscode-publish\s*$", workflow.read_text(), re.M), (
        "Do not rename the environment vscode-publish: the registries name it."
    )


def _install_lines(workflow: str) -> list[str]:
    text = (REPO / ".github" / "workflows" / workflow).read_text(encoding="utf-8")
    # The release job skips the step (`if:`) when ci.yml tested the same git tree.
    step = re.compile(
        r"^\s*- name: Install packages \(dev\)\n(?:\s*#.*\n)*(?:\s*if: .*\n)?\s*run: (.+)$", re.M
    )
    return step.findall(text)


def test_the_release_tests_install_what_ci_tests_install():
    """The pre-release tests of release.yml run on the packages that the CI tests run on.

    The first v1.5.0 tag failed: release.yml installed fewer extras than ci.yml, so tests that
    passed in CI failed in the release, and nothing was published.
    """
    ci = _install_lines("ci.yml")
    release = _install_lines("release.yml")
    assert len(ci) == 1, "ci.yml: expected one 'Install packages (dev)' step"
    assert len(release) == 1, "release.yml: expected one 'Install packages (dev)' step"
    assert release == ci, (
        "Give the 'Install packages (dev)' step of release.yml the same line as ci.yml"
    )


# --- git workflow ---------------------------------------------------------------------------


def _ci_lint_commands() -> list[str]:
    text = (REPO / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    commands = re.findall(r"^\s*run:\s*(ruff .+)$", text, re.M)
    return [re.sub(r"\s--output-format=\S+", "", c).strip() for c in commands]


def test_the_pre_push_hook_runs_the_ruff_commands_of_ci():
    """``.githooks/pre-push`` (``git config core.hooksPath .githooks``) runs what CI lint runs."""
    hook = (REPO / ".githooks" / "pre-push").read_text(encoding="utf-8")
    commands = _ci_lint_commands()
    assert commands == ["ruff check .", "ruff format --check ."]
    for command in commands:
        assert command.replace("ruff ", '"$RUFF" ', 1) in hook, (
            f"the pre-push hook does not run `{command}` as CI does"
        )


@pytest.mark.parametrize("command", ["ruff check .", "ruff format --check ."])
def test_the_tree_passes_the_ruff_commands_of_ci(command):
    """A plain ``pytest`` runs the lint of CI too. In the 2026-12-04 ablation, agents ran Ruff
    on the files they changed only (or not at all), and CI's whole-tree run then failed."""
    ruff = pytest.importorskip("ruff.__main__", reason="install the [dev] extra").find_ruff_bin()
    assert command in _ci_lint_commands()
    result = subprocess.run(
        [ruff, *command.split()[1:]], cwd=REPO, capture_output=True, text=True, check=False
    )
    assert result.returncode == 0, f"`{command}` fails:\n{result.stdout[-3000:]}{result.stderr}"


def _ci_type_check_commands() -> list[str]:
    text = (REPO / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    return [c.strip() for c in re.findall(r"^\s*run:\s*(mypy\b.*)$", text, re.M)]


def test_ci_type_checks_python_on_linux_and_for_windows():
    """Types are a check, not a comment. The second run reads the ``sys.platform == "win32"``
    branches, which a Linux run skips; Python tests run on Linux only."""
    assert _ci_type_check_commands() == ["mypy", "mypy --platform win32"]


@pytest.mark.parametrize("command", ["mypy", "mypy --platform win32"])
def test_the_tree_passes_the_type_check_of_ci(command):
    """A plain ``pytest`` runs the type check of CI too, as it runs Ruff (above). Fix the type;
    a ``# type: ignore[code]`` is the last way out, and mypy reports one that hides nothing."""
    pytest.importorskip("mypy", reason="install the [dev] extra")
    assert command in _ci_type_check_commands()
    result = subprocess.run(
        [sys.executable, "-m", *command.split()],
        cwd=REPO,
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, f"`{command}` fails:\n{result.stdout[-3000:]}{result.stderr}"


def _check_branch():
    import importlib.util

    spec = importlib.util.spec_from_file_location(
        "check_branch_name", REPO / "scripts" / "check_branch_name.py"
    )
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


@pytest.mark.parametrize(
    ("name", "ok"),
    [
        ("feat/session-lock", True),
        ("docs/archive-plan-execution-log", True),
        ("claude/nifty-faraday-fyfy70", True),
        ("main", True),
        ("codex/phase1-mode-a", False),
        ("Codex/x", False),
    ],
)
def test_branch_names(name, ok):
    assert (_check_branch().problem(name) is None) is ok


def test_ci_checks_the_branch_name_of_a_pull_request():
    text = (REPO / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    assert "scripts/check_branch_name.py" in text


# --- docs/PLAN --------------------------------------------------------------------------

PLAN = REPO / "docs" / "PLAN" / "PLAN-RUST-AGENT-RUNTIME-REMOVAL.md"
EXECUTION_LOG = (
    REPO / "docs" / "PLAN" / "archive" / "PLAN-RUST-AGENT-RUNTIME-REMOVAL-EXECUTION-LOG.md"
)

# The plan holds the state; what a round did goes to the execution log. The plan was trimmed
# twice after it grew to 600-700 lines. This is a ratchet: lower it when the plan gets shorter.
PLAN_MAX_LINES = 770


def test_the_plan_does_not_grow():
    lines = len(PLAN.read_text(encoding="utf-8").splitlines())
    assert lines <= PLAN_MAX_LINES, (
        f"{_rel(PLAN)} has {lines} lines (limit {PLAN_MAX_LINES}). The plan holds only the "
        f"state, what is left and the decisions; put what a round did into {_rel(EXECUTION_LOG)}."
    )


def _text_files() -> Iterator[Path]:
    for pattern in ("**/*.py", "**/*.rs", "**/*.md", "**/*.toml", "**/*.ts"):
        for path in REPO.glob(pattern):
            rel = path.relative_to(REPO).parts
            if rel[0] in {".git", ".venv", "node_modules"} or "node_modules" in rel:
                continue
            if "target" in rel or rel[0].startswith(".venv"):
                continue
            yield path


def test_every_cited_execution_log_section_exists():
    """Code and docs cite "plan §10.N"; renumbering a section breaks those citations."""
    sections = set(re.findall(r"^### (10\.\d+) ", EXECUTION_LOG.read_text(encoding="utf-8"), re.M))
    missing = {}
    for path in _text_files():
        try:
            text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        for cited in set(re.findall(r"§ ?(10\.\d+)\b", text)):
            if cited not in sections:
                missing.setdefault(cited, []).append(_rel(path))
    assert not missing, (
        "These §10.N are cited but have no `### 10.N` heading in the execution log. Do not "
        f"renumber sections; search with rg and fix every citation together: {missing}"
    )


def _bold_leftovers(text: str) -> list[tuple[int, str]]:
    from markdown_it import MarkdownIt

    md = MarkdownIt("commonmark").enable("table").enable("strikethrough")
    found = []
    for token in md.parse(text):
        if token.type != "inline":
            continue
        for child in token.children or []:
            if child.type == "text" and "**" in child.content:
                found.append(((token.map[0] + 1) if token.map else 0, child.content.strip()[:60]))
    return found


def test_the_bold_lint_finds_a_closing_mark_after_chinese_punctuation():
    pytest.importorskip("markdown_it")
    assert _bold_leftovers("a **本地。**后面\n")
    assert not _bold_leftovers("a **本地**。后面 and **本地。** 后面\n")


@pytest.mark.parametrize("path", [PLAN, EXECUTION_LOG], ids=lambda p: p.name)
def test_plan_docs_render_every_bold_mark(path):
    """A closing ``**`` after Chinese punctuation and before a character shows as two stars.

    Put the punctuation outside the bold, or a space after the closing ``**``.
    """
    pytest.importorskip("markdown_it")
    leftovers = _bold_leftovers(path.read_text(encoding="utf-8"))
    assert not leftovers, "\n".join(f"{_rel(path)}:{n}: {t}" for n, t in leftovers)


# Strings that must never be in a committed doc of docs/PLAN (internal gateways, keys).
SECRET_PATTERNS = [
    re.compile(r"sk-[A-Za-z0-9_-]{20,}"),
    re.compile(
        r"(?<![\d.])(?:10\.\d{1,3}|192\.168|172\.(?:1[6-9]|2\d|3[01]))\.\d{1,3}\.\d{1,3}(?![\d.-])"
    ),
    re.compile(r"https?://(?:localhost|127\.0\.0\.1):\d+/v1\b"),
]


def test_plan_docs_hold_no_secret_or_internal_address():
    hits = []
    for path in sorted((REPO / "docs" / "PLAN").rglob("*.md")):
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            hits.extend(f"{_rel(path)}:{n}" for p in SECRET_PATTERNS if p.search(line))
    assert not hits, "No key, private address or local gateway in docs/PLAN:\n" + "\n".join(hits)


# --- the agent instructions themselves ----------------------------------------------------

# The project overview stays in the root file (user's decision, 2026-12-04). The size limit of
# the root AGENTS.md (6,144 bytes) is removed (user's decision, 2026-12-18), so that the testing
# rules for agents can be written there. A rule that a check can hold still goes into a check.


def _repository_files() -> list[Path]:
    """The files that belong to the repository: the tracked ones, and the new ones that git does
    not ignore.

    A file that git ignores is not part of the repository, so it cannot add an instruction file.
    Example: ``.pi-eval/`` keeps the workspaces of the evaluation runs, and each one holds the
    ``AGENTS.md`` or ``CLAUDE.md`` of the project under test.
    """
    try:
        listed = subprocess.run(
            ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
            cwd=REPO,
            capture_output=True,
            check=True,
        ).stdout.decode("utf-8")
    except (OSError, subprocess.CalledProcessError):
        # No git, or no git checkout: look at the files on the disk.
        skipped = {".git", "node_modules", "target"}
        return [
            p
            for p in REPO.rglob("*")
            if not (skipped & set(p.relative_to(REPO).parts))
            and not p.relative_to(REPO).parts[0].startswith(".venv")
        ]
    return [REPO / name for name in listed.split("\0") if name and (REPO / name).is_file()]


def test_agent_instruction_files_are_only_the_known_ones():
    names = {"AGENTS.md", "CLAUDE.md", "GEMINI.md", ".cursorrules"}
    found = sorted(_rel(p) for p in _repository_files() if p.name in names or p.suffix == ".mdc")
    # Kept by the user's decision (2026-12-04): the Cursor rules (for the Cursor agent only)
    # and the CLI's own AGENTS.md.
    known = [
        ".cursor/rules/branch-naming.mdc",
        ".cursor/rules/plan-docs.mdc",
        ".cursor/rules/pre-push-ruff.mdc",
        "AGENTS.md",
        "packages/pi-agent-cli/AGENTS.md",
    ]
    assert found == known, (
        "A new instruction file was added. Turn its rules into checks here; see "
        f"docs/AUDIT/AUDIT-AGENT-TEXT-2026-12-04.md. Found: {found}"
    )


def test_git_ignores_the_build_folders_of_each_nsh_app():
    """`nsh check` and `nsh test` write gigabytes there; `git add -A` must not take them."""
    apps = sorted(p.parent for p in (REPO / "apps").glob("*/nsh.json"))
    assert apps, "no NSH app found in apps/"
    folders = [
        _rel(folder) + "/x"
        for app in apps
        for folder in (app / "target", app / "dist", *(e / "target" for e in app.glob("ext/*")))
    ]
    ignored = subprocess.run(
        ["git", "check-ignore", "--no-index", *folders], cwd=REPO, capture_output=True, text=True
    ).stdout.splitlines()
    missing = sorted(set(folders) - set(ignored))
    assert not missing, f"Add a .gitignore to the app, as apps/zycode-app has: {missing}"


def test_pyproject_lists_markdown_it_for_these_tests():
    # The bold lint needs markdown-it-py; the chat gateway installs it in CI.
    data = tomllib.loads((REPO / "packages" / "pi-chat-gateway" / "pyproject.toml").read_text())
    assert any(d.startswith("markdown-it-py") for d in data["project"]["dependencies"])


def test_the_dev_extra_installs_the_ruff_that_ci_runs():
    """A newer local Ruff can format differently from CI; one pin for both."""
    ci = (REPO / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    pinned = re.search(r'pip install "ruff==([\d.]+)"', ci)
    assert pinned, "the CI lint job no longer pins Ruff"
    for path in [REPO / "pyproject.toml", *sorted((REPO / "packages").glob("*/pyproject.toml"))]:
        extras = tomllib.loads(path.read_text())["project"].get("optional-dependencies", {})
        for name, deps in extras.items():
            for dep in deps:
                if re.match(r"ruff\b", dep):
                    assert dep == f"ruff=={pinned.group(1)}", (
                        f"{_rel(path)} [{name}] has {dep!r}; "
                        f"pin ruff=={pinned.group(1)} as ci.yml does"
                    )


def test_the_dev_extra_installs_the_mypy_that_ci_runs():
    """A newer mypy can find errors that CI does not; one pin for both."""
    ci = (REPO / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    pinned = re.search(r'pip install "mypy==([\d.]+)"', ci)
    assert pinned, "the CI type-check job no longer pins mypy"
    project = tomllib.loads((REPO / "pyproject.toml").read_text())["project"]
    extras = project["optional-dependencies"]
    assert f"mypy=={pinned.group(1)}" in extras["dev"], (
        f"pin mypy=={pinned.group(1)} in the [dev] extra of pyproject.toml, as ci.yml does"
    )


def test_both_engines_ship_the_same_tokenizer_manifest():
    """``pi/session/context`` picks the tokenizer of a model from one table (``tokenizers.json``).
    pi-python and pi-rust each ship a copy; they must pick the same tokenizer and file for the
    same model (docs/specs/2026-12-12-context-breakdown.md, section 7)."""
    python = CLI / "data" / "tokenizers.json"
    rust = REPO / "crates" / "zycode-acp" / "data" / "tokenizers.json"
    assert python.read_bytes() == rust.read_bytes(), (
        f"{_rel(python)} and {_rel(rust)} differ; change both in the same commit"
    )


def test_intelligent_ui_shared_files_stay_identical():
    """Single-source Intelligent UI v1 catalog, prompt, and TS core copies must stay byte-equal."""
    catalog = REPO / "crates" / "zycode-protocol" / "data" / "iui-catalog-v1.json"
    catalog_copies = [
        CLI / "data" / "iui-catalog-v1.json",
        REPO / "vscode" / "src" / "core" / "iui-catalog-v1.json",
        REPO / "apps" / "zycode-app" / "src" / "ade" / "iui-catalog-v1.json",
        REPO / "tui" / "crates" / "codegen" / "pi-iui" / "data" / "iui-catalog-v1.json",
    ]
    for copy in catalog_copies:
        assert copy.read_bytes() == catalog.read_bytes(), (
            f"{_rel(copy)} differs from {_rel(catalog)}; sync both copies"
        )

    prompt = REPO / "crates" / "zycode-protocol" / "data" / "iui-prompt-v1.txt"
    py_prompt = CLI / "data" / "iui-prompt-v1.txt"
    assert py_prompt.read_bytes() == prompt.read_bytes(), (
        f"{_rel(py_prompt)} differs from {_rel(prompt)}; sync both copies"
    )

    vscode_core = REPO / "vscode" / "src" / "core" / "intelligent-ui.ts"
    desktop_core = REPO / "apps" / "zycode-app" / "src" / "ade" / "intelligent-ui.ts"
    assert desktop_core.read_bytes() == vscode_core.read_bytes(), (
        f"{_rel(desktop_core)} differs from {_rel(vscode_core)}; sync both copies"
    )
