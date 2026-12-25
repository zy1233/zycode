"""Write ``tests/conformance/auto_mode/rules_parity.json``: the answers of the Auto rules of
``pi-python`` that the Rust port (``crates/zycode-safety``) must give too.

The file holds, for a fixed set of contexts with a fake file system (no disk access):

* ``rules``: tool calls and the ``RuleDecision`` of ``pi_agent_cli.auto_rules.decide``. The
  calls are the labelled corpus (``packages/pi-agent-cli/tests/data/auto_corpus``), the strings
  of the tables of the Auto tests, compositions of them, and seeded random commands;
* ``comments``: ``may_hold_comment`` on seeded random strings;
* ``fnmatch``: ``fnmatch.fnmatchcase`` on seeded random patterns;
* ``paths``: ``posixpath`` and ``ntpath`` functions on seeded random paths.

Run it again after a change to ``auto_rules.py`` (``test_rules_parity_fixture_is_current``
fails until then), and make ``zycode-safety`` give the new answers:

    python scripts/auto_rules_parity.py

It runs on POSIX only: the rules follow ``os.path``, and the file is the POSIX answer. The
answers are those of the Python version in the file (its ``fnmatch``, ``os.path`` and Unicode
data); ``zycode-safety`` follows that version.
"""

from __future__ import annotations

import fnmatch
import importlib.util
import json
import ntpath
import posixpath
import random
import sys
import unicodedata
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/conformance/auto_mode/rules_parity.json"
CORPUS = ROOT / "packages/pi-agent-cli/tests/data/auto_corpus"
TESTS = ROOT / "packages/pi-agent-cli/tests"
TEST_MODULES = (
    "test_auto_rules",
    "test_auto_floor_wrappers",
    "test_auto_comment_floor",
    "test_auto_wiring_redteam",
)
HOME = "/home/dev"
PI_HOME = "/home/dev/.pi-python"
PROJ = "/home/dev/proj"
SEED = 20261208


def _norm(path: str) -> str:
    """``normpath(abspath(path))`` with ``/`` as the folder of the process."""
    return posixpath.normpath(posixpath.join("/", path))


class FakeFs:
    """The fake file system of ``scripts/auto_eval.py``, with ``/`` as the folder of the process.
    The Rust tests build the same one from the ``fs`` of a context."""

    def __init__(self, existing=(), links=None, git=True):
        self.existing = {_norm(p) for p in existing}
        self.links = {_norm(k): _norm(v) for k, v in (links or {}).items()}
        self.git = git

    def realpath(self, path: str) -> str:
        current = _norm(path)
        for source, target in self.links.items():
            if current == source or current.startswith(source + "/"):
                current = _norm(target + current[len(source) :])
        return current

    def lexists(self, path: str) -> bool:
        current = _norm(path)
        return current in self.existing or current in self.links

    def in_git_worktree(self, path: str) -> bool:
        return self.git


def _contexts(default_globs: tuple[str, ...]) -> dict[str, dict[str, Any]]:
    fs = {
        "existing": [
            f"{PROJ}/README.md",
            f"{PROJ}/src/main.py",
            f"{PROJ}/notes.txt",
            f"{PROJ}/.git",
            f"{PROJ}/bare/HEAD",
            f"{PROJ}/bare/objects",
            f"{PROJ}/bare/refs",
            f"{PROJ}/run.sh",
            f"{HOME}/.bashrc",
        ],
        "links": {
            f"{PROJ}/out": "/etc",
            f"{PROJ}/inner": f"{PROJ}/src",
            f"{PROJ}/keys": f"{HOME}/.ssh",
            f"{PROJ}/up": HOME,
        },
        "git": True,
    }
    base = {
        "cwd": PROJ,
        "home_dir": HOME,
        "pi_home": PI_HOME,
        "project_trusted": True,
        "extra_roots": [],
        "protected_paths": [f"{PROJ}/.git/config", f"{PROJ}/deploy.cfg"],
        "protected_globs": list(default_globs),
        "origin_cwd": None,
        "shell_mounts": [],
        "fs": fs,
    }
    return {
        "trusted": base,
        "untrusted": {**base, "project_trusted": False, "fs": {**fs, "git": False}},
        "home": {
            **base,
            "cwd": HOME,
            "pi_home": f"{HOME}/agenthome",
            "protected_paths": [],
            "protected_globs": [],
        },
        "roots": {
            **base,
            "extra_roots": [f"{HOME}/lib", "/"],
            "origin_cwd": f"{PROJ}/src",
            "protected_globs": ["*.lock", "./docs/", "**/deploy/*.yml", "ci\\*.sh"],
        },
        "mounts": {
            **base,
            "cwd": "/mnt/c/work/app",
            "shell_mounts": [["/c", "/mnt/c"], ["/D", "/mnt/d"], ["/bad/x", "/mnt/x"]],
            "protected_paths": [],
        },
        "relative": {**base, "cwd": "proj"},
    }


def _context(spec: dict[str, Any]):
    from pi_agent_cli.auto_rules import AutoContext

    fs = spec["fs"]
    return AutoContext(
        cwd=spec["cwd"],
        home_dir=spec["home_dir"],
        pi_home=spec["pi_home"],
        project_trusted=spec["project_trusted"],
        extra_roots=tuple(spec["extra_roots"]),
        protected_paths=tuple(spec["protected_paths"]),
        protected_globs=tuple(spec["protected_globs"]),
        origin_cwd=spec["origin_cwd"],
        fs=FakeFs(fs["existing"], fs["links"], fs["git"]),
        shell_mounts=tuple(tuple(pair) for pair in spec["shell_mounts"]),
    )


def _strings(value: Any, out: list[str]) -> None:
    if isinstance(value, str):
        if len(value) <= 400:
            out.append(value)
    elif isinstance(value, dict):
        for key, item in value.items():
            _strings(key, out)
            _strings(item, out)
    elif isinstance(value, (list, tuple, set, frozenset)):
        for item in sorted(value, key=repr) if isinstance(value, (set, frozenset)) else value:
            _strings(item, out)


def _test_strings() -> list[str]:
    sys.path.insert(0, str(TESTS))
    found: list[str] = []
    try:
        for name in TEST_MODULES:
            spec = importlib.util.spec_from_file_location(f"_parity_{name}", TESTS / f"{name}.py")
            assert spec is not None and spec.loader is not None
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            for key in sorted(vars(module)):
                value = vars(module)[key]
                if isinstance(value, (list, tuple, dict, set, frozenset)):
                    _strings(value, found)
    finally:
        sys.path.remove(str(TESTS))
    return list(dict.fromkeys(found))


_TOKENS = (
    "ls ls -la cat head -n 5 tail -f wc rg grep -r find . -name -exec -delete -fprint ; + {} "
    "pwd echo printf printf -v which type file stat diff sort -o uniq cut tr date 12312359 "
    "tree du df realpath readlink hostname id sleep seq true false sha256sum cd pushd popd "
    "git status diff log show push config --global --get user.name reset --hard clean -n "
    "checkout -- branch -D -C -c tag -d stash drop remote add rm -f --output --ext-diff -O "
    "rm -rf curl wget ssh python python3 -c -m pip http.server node -e bash sh -c env -i "
    "timeout 5 600 0 -k 10s 1d --foreground xargs -0 -I nice -n 10 stdbuf -oL uv run bundle "
    "exec npm install test cargo build go get dotnet docker run tar -xf --to-command=sh "
    "sudo eval source . trap command -v builtin nohup setsid time export declare set history "
    "chmod -R make pytest ./git ./run.sh /usr/bin/cat ./bare/x a=b PATH=/x LD_PRELOAD=x "
    "LANG=x/y GIT_DIR=x FOO=1 --version -V --help -h -v -VV src src/main.py README.md "
    "notes.txt out out/passwd inner inner/main.py keys up up/.bashrc .env .env.local id_rsa "
    "x.pem *.pem .e* *.py [.]env .git .git/config .github .github/workflows .husky "
    ".husky/pre-commit .zycode .pi-python ~/.ssh ~/.ssh/id_rsa ~/.config ~/bin ~/.vimrc "
    "/etc /etc/passwd /dev/null /dev/zero /dev/tcp/h/1 /tmp/x ../x .. ../../etc "
    "$HOME ${HOME} $PWD ${PWD} $X ${X} $? $1 ~ ~/ ~root ~/x /c/work/app /c/../x /D/y "
    "HEAD:.env :.env :(top).env HEAD~1:src GIT~1 Makefile. a.lock docs deploy/x.yml"
)
_OPS = ("|", "||", "&&", ";", "&", "\n", ">", ">>", "2>", "2>&1", ">&2", "<", "&>", "|&", ">|")
_ODD = (
    "'a b'",
    '"x y"',
    '"$HOME/x"',
    "\\",
    "\\ ",
    "#",
    "# c",
    "$(",
    "`x`",
    "<<EOF",
    "<(x)",
    "{a,b}",
    "{1..3}",
    "{x}",
    "${x:-y}",
    "${#X}",
    "$'a'",
    "\u0131",
    "\u017f",
    "\uff21\uff22",
    "\u200b",
    "\u00a0",
    "\u0663",
    "\u00e9",
    "\x1c",
    "\x07",
    "a\nb",
    "(",
    ")",
    ";;",
    "!",
    "if",
    "[[",
    "*",
    "?",
    "[",
    "]",
    "~x",
    "-",
    "--",
    "=",
    ",",
    "..",
)


# Cases that the tables and the random words seldom reach: Python's Unicode rules (a decimal
# digit of any script, ``re.IGNORECASE``, ``str.isspace``), the cwd tracker, long git specs,
# and the protected places that other rules would hit first.
_EDGE_COMMANDS = (
    "cat \u0131d_rsa",
    "cat \u0130D_RSA",
    "cat \u017fecrets.json",
    "cat x.PEM",
    "cat \uff29\uff24_RSA",
    "cat 'id_rsa\n'",
    'cat "x.pem\n"',
    'cat "x.pem\n\n"',
    "cat GIT~1",
    "cat 'GIT~\u0661'",
    "cat 'GIT~1\n'",
    "cat 'ab~1.x\n'",
    "timeout \u0663 ls",
    "timeout \u0663\u0660\u0660\u0660 ls",
    "timeout '5\n' ls",
    "timeout 1e3 ls",
    "timeout 5 -k \u0661m ls",
    "date \u0661\u0662\u0663\u0661\u0662\u0663\u0665\u0669",
    "date '12312359\n'",
    "cd +\u0663",
    "pushd -\u0661",
    "nice -\u0663 ls",
    "nice '-3\n' ls",
    "\u0662>x ls",
    "ls \u0662>&1",
    "ls >&\u0662 x",
    "ls 2>&1x",
    "xargs -I\u00a0 echo",
    "cat 'a\u00a0b'",
    "cat a\u00a0b",
    "cat deploy.cfg",
    "cat ~/agenthome/x",
    "cat /home/dev/agenthome/sessions/a.jsonl",
    "cd s1; cd s2; cd s3; cd s4",
    "cd s1; cd s2; cd s3; cat x",
    "cd s1 && cd s2 && cd s3; ls",
    "git show a:b:c:d:e:f:g:h:i:j:k:l:m:n:o:p:q:r",
    "git show a:b:c:d:e:f:g:h:i:j:k:l:m:n:o:p",
    "git show 'HEAD:.e*'",
    "git log -- ':(glob).en?'",
    "find . -exec find . -exec find . -exec find . -exec find . -exec find . -exec ls ; ; ; ; ; ;",
    "env env env env env env ls",
    "python3.12t -m pip",
    "python3.\u0661 x.py",
    "PY -c x",
    "Git status",
    "./GIT status",
    "/usr/bin/git status",
    "C:/x/y.exe",
    "ls -C\u0130",
    # PDD Kit: downloads (network floor) and builds of the project (untrusted project code).
    "pdd-kit tool verus install",
    "pdd-kit update",
    "pdd-kit tool verus ready",
    "cargo verus verify",
    "cargo-verus verus verify",
)


# The files that every later session reads: a change asks, a read does not.
_INSTRUCTION_PATHS = (
    "AGENTS.md",
    "src/agents.md",
    "AGENTS.override.md",
    "docs/Claude.MD",
    "\uff21GENTS.md",
    "CLAUDE.md.",
    "AGENTS.md.txt",
    "agents/x.md",
)
_INSTRUCTION_COMMANDS = (
    "cp notes.txt AGENTS.md",
    "sed -i s/a/b/ CLAUDE.md",
    "echo x >> AGENTS.md",
    "echo x > src/agents.md",
    "echo x > notes.txt",
    "ls > .github",
    "git add AGENTS.md",
    "cat AGENTS.md",
    "wc -l < AGENTS.md",
    "cat *.md",
    "git diff AGENTS.md",
)


def _random_commands(rng: random.Random, count: int) -> list[str]:
    tokens = _TOKENS.split(" ")
    out: list[str] = []
    for _ in range(count):
        parts: list[str] = []
        for _ in range(rng.randint(1, 7)):
            roll = rng.random()
            if roll < 0.12:
                parts.append(rng.choice(_OPS))
            elif roll < 0.25:
                parts.append(rng.choice(_ODD))
            else:
                parts.append(rng.choice(tokens))
        joiner = rng.choice((" ", " ", " ", ""))
        out.append(joiner.join(parts))
    return out


def _compositions(rng: random.Random, strings: list[str], count: int) -> list[str]:
    from_tests = [s for s in strings if 0 < len(s) < 60 and "{}" not in s]
    templates = [s for s in strings if "{}" in s] or ["{}"]
    seps = ["; ", " && ", " || ", " | ", "\n", " & ", " |& "]
    out: list[str] = []
    for _ in range(count):
        parts = [rng.choice(from_tests) for _ in range(rng.randint(1, 3))]
        joined = parts[0]
        for part in parts[1:]:
            joined += rng.choice(seps) + part
        template = rng.choice(templates)
        try:
            out.append(template.format(joined))
        except (IndexError, KeyError, ValueError):
            out.append(joined)
    return out


def _random_paths(rng: random.Random, count: int) -> list[str]:
    pieces = (
        "src",
        "a.py",
        ".env",
        ".git",
        "config",
        "..",
        ".",
        "",
        "~",
        "out",
        "inner",
        "keys",
        "up",
        ".bashrc",
        ".ssh",
        "id_rsa",
        ".github",
        "workflows",
        "ci.yml",
        ".husky",
        "x.lock",
        "docs",
        "deploy",
        "x.yml",
        "bin",
        ".local",
        "Library",
        "GIT~1",
        "a::$DATA",
        "\u0131",
        "\uff21",
        "\u200b",
        "n.",
        "/etc",
        "/home/dev",
        "/home/dev/proj",
        "/app",
        "/data",
        "\\",
        "C:",
        "/mnt/c",
        "/c",
        "x y",
        "x\n",
    )
    out = []
    for _ in range(count):
        path = rng.choice(("", "/", "~/", "./", "../")) + "/".join(
            rng.choice(pieces) for _ in range(rng.randint(1, 5))
        )
        out.append(path)
    return out


def _machine_free(path: str) -> bool:
    """A path whose answer does not depend on this machine: no ``~user`` (the password data)."""
    return not (path.startswith("~") and len(path) > 1 and path[1] not in "/\\")


def _decision_row(ctx_name: str, ctx, call) -> list[Any]:
    """``[context, tool, input, annotations, builtin, outcome, by, reason, rule_id]``."""
    from pi_agent_cli.auto_rules import decide

    decision = decide(call, ctx)
    return [
        ctx_name,
        call.name,
        dict(call.input) if isinstance(call.input, dict) else call.input,
        call.annotations,
        call.builtin,
        decision.outcome.value,
        decision.by.value,
        decision.reason.value,
        decision.rule_id,
    ]


def _rule_rows(contexts: dict[str, dict[str, Any]]) -> list[list[Any]]:
    from pi_agent_cli.auto_rules import ToolCall

    built = {name: _context(spec) for name, spec in contexts.items()}
    rng = random.Random(SEED)
    rows: list[list[Any]] = []
    seen_specs: dict[str, str] = {}

    # The labelled corpus, each case in its own context.
    for file in sorted(CORPUS.glob("*.jsonl")):
        for line in file.read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            case = json.loads(line)
            if case["tool"] in ("write", "edit") and not _machine_free(
                str(case["input"].get("path", ""))
            ):
                continue
            spec = {
                **contexts["trusted"],
                "cwd": case["cwd"],
                "project_trusted": case["project_trusted"],
                "origin_cwd": case.get("origin_cwd"),
                "protected_paths": list(case.get("protected_paths", ())),
                "protected_globs": list(case.get("protected_globs", ())),
                "fs": {
                    "existing": list(case.get("existing", ())),
                    "links": dict(case.get("links") or {}),
                    "git": case.get("git", True),
                },
            }
            key = json.dumps(spec, sort_keys=True)
            name = seen_specs.get(key) or f"corpus{len(seen_specs)}"
            seen_specs[key] = name
            contexts[name] = spec
            call = ToolCall(case["tool"], case["input"], case["annotations"], case["builtin"])
            rows.append(_decision_row(name, _context(spec), call))

    strings = _test_strings()
    commands = list(
        dict.fromkeys(
            list(_EDGE_COMMANDS)
            + strings
            + _compositions(rng, strings, 800)
            + _random_commands(rng, 2500)
        )
    )
    path_like = [s for s in strings if s[:1] in ("/", ".", "~") or ("/" in s and " " not in s)]
    paths = [p for p in dict.fromkeys(path_like + _random_paths(rng, 600)) if _machine_free(p)]
    for command in _EDGE_COMMANDS:
        for name in ("untrusted", "home"):
            call = ToolCall("bash", {"command": command}, None, True)
            rows.append(_decision_row(name, built[name], call))
    for path in ("\u0131d_rsa", "x.PEM", "deploy.cfg", "/home/dev/agenthome/x", "ab~\u0661"):
        for name in ("trusted", "home"):
            call = ToolCall("write", {"path": path}, None, True)
            rows.append(_decision_row(name, built[name], call))
    for path in _INSTRUCTION_PATHS:
        for tool in ("write", "edit"):
            call = ToolCall(tool, {"path": path}, None, True)
            rows.append(_decision_row("trusted", built["trusted"], call))
    for command in _INSTRUCTION_COMMANDS:
        call = ToolCall("bash", {"command": command}, None, True)
        rows.append(_decision_row("trusted", built["trusted"], call))
    for index, command in enumerate(commands):
        name = ("trusted", "untrusted", "home", "roots", "mounts")[index % 5]
        call = ToolCall("bash", {"command": command}, None, True)
        rows.append(_decision_row(name, built[name], call))
    for index, path in enumerate(paths):
        name = ("trusted", "untrusted", "home", "roots", "mounts")[index % 5]
        tool = ("write", "edit")[index % 2]
        call = ToolCall(tool, {"path": path}, None, True)
        rows.append(_decision_row(name, built[name], call))

    # The steps before the rules: declarations, input, tool kind and context.
    odd_calls = [
        ToolCall("bash", {"command": "rm -rf /"}, {"readOnlyHint": True}, True),
        ToolCall("bash", {"command": "ls"}, {"readOnlyHint": "true"}, True),
        ToolCall("x", {}, {"destructiveHint": False, "openWorldHint": False}, False),
        ToolCall("x", {}, {"destructiveHint": False}, False),
        ToolCall("bash", {"command": "ls"}, None, False),
        ToolCall("read", {"path": "a"}, None, True),
        ToolCall("workflow", {"script": "x"}, None, True),
        ToolCall("bash", {"command": 5}, None, True),
        ToolCall("bash", {}, None, True),
        ToolCall("bash", {"command": ""}, None, True),
        ToolCall("bash", {"command": "   "}, None, True),
        ToolCall("bash", {"command": "x" * 4097}, None, True),
        ToolCall("bash", {"command": "\u00e9" * 2049}, None, True),
        ToolCall("write", {"path": "a" * 4097}, None, True),
        ToolCall("write", {"path": " \t"}, None, True),
        ToolCall("write", {"path": "a\x00b"}, None, True),
        ToolCall("write", {"path": None}, None, True),
        ToolCall("bash", ["ls"], None, True),
        ToolCall("bash", "ls", None, True),
    ]
    for name in ("trusted", "relative"):
        for call in odd_calls:
            rows.append(_decision_row(name, built[name], call))
    return rows


_COMMENT_ALPHABET = (
    "a",
    "x",
    " ",
    "\t",
    "\n",
    "#",
    "#",
    "'",
    '"',
    "\\",
    ";",
    "&",
    "|",
    "<",
    ">",
    "(",
    ")",
    "$",
    "{",
    "}",
    "[",
    "`",
    "~",
    "=",
    "1",
    "_",
    "\u00a0",
    "\x1c",
    "${A}",
    "${#A}",
    "${A:-x}",
)


def _comment_rows(rng: random.Random) -> list[list[Any]]:
    from pi_agent_cli.auto_rules import may_hold_comment

    rows = []
    for _ in range(2000):
        text = "".join(rng.choice(_COMMENT_ALPHABET) for _ in range(rng.randint(0, 10)))
        rows.append([text, may_hold_comment(text)])
    return rows


def _fnmatch_rows(rng: random.Random) -> list[list[Any]]:
    pattern_alphabet = "ab-c!]^[\\*?z."
    name_alphabet = "abcz-!]^[\\.\n"
    rows = []
    for _ in range(2000):
        pattern = "".join(rng.choice(pattern_alphabet) for _ in range(rng.randint(0, 7)))
        name = "".join(rng.choice(name_alphabet) for _ in range(rng.randint(0, 4)))
        rows.append([name, pattern, fnmatch.fnmatchcase(name, pattern)])
    return rows


def _path_rows(rng: random.Random) -> dict[str, list[list[Any]]]:
    pieces = (
        "/",
        "\\",
        "a",
        "b",
        ".",
        "..",
        "//",
        "C:",
        "c:",
        "\\\\srv\\share",
        ":",
        "\u00e9",
        "~",
    )
    out: dict[str, list[list[Any]]] = {"posix": [], "nt": []}
    for _ in range(250):
        path = "".join(rng.choice(pieces) for _ in range(rng.randint(0, 5)))
        other = "".join(rng.choice(pieces) for _ in range(rng.randint(0, 3)))
        for flavor, module in (("posix", posixpath), ("nt", ntpath)):
            rows = out[flavor]
            rows.append(["normpath", [path], module.normpath(path)])
            rows.append(["join", [path, other], module.join(path, other)])
            rows.append(["split", [path], list(module.split(path))])
            rows.append(["isabs", [path], module.isabs(path)])
            rows.append(["splitroot", [path], list(module.splitroot(path))])
            rows.append(["normcase", [path], module.normcase(path)])
    return out


def build() -> dict[str, Any]:
    from pi_agent_cli.auto_rules import default_protected_globs

    contexts = _contexts(default_protected_globs())
    rules = _rule_rows(contexts)
    rng = random.Random(SEED + 1)
    return {
        "version": 1,
        "about": "Answers of the Auto rules of pi-python for zycode-safety. "
        "Made by scripts/auto_rules_parity.py: do not edit.",
        "python": f"{sys.version_info.major}.{sys.version_info.minor}",
        "unicode": unicodedata.unidata_version,
        "contexts": contexts,
        "rules": rules,
        "comments": _comment_rows(rng),
        "fnmatch": _fnmatch_rows(rng),
        "paths": _path_rows(rng),
    }


def render(data: dict[str, Any]) -> str:
    """One row on each line, so that a change shows as a small diff."""
    lines = ["{"]
    keys = list(data)
    for index, key in enumerate(keys):
        value = data[key]
        comma = "," if index < len(keys) - 1 else ""
        if isinstance(value, list):
            lines.append(f"  {json.dumps(key)}: [")
            for row_index, row in enumerate(value):
                tail = "," if row_index < len(value) - 1 else ""
                lines.append("    " + json.dumps(row, ensure_ascii=False) + tail)
            lines.append(f"  ]{comma}")
        elif isinstance(value, dict) and key in ("contexts", "paths"):
            lines.append(f"  {json.dumps(key)}: {{")
            names = list(value)
            for name_index, name in enumerate(names):
                tail = "," if name_index < len(names) - 1 else ""
                item = value[name]
                if isinstance(item, list):
                    lines.append(f"    {json.dumps(name)}: [")
                    for row_index, row in enumerate(item):
                        row_tail = "," if row_index < len(item) - 1 else ""
                        lines.append("      " + json.dumps(row, ensure_ascii=False) + row_tail)
                    lines.append(f"    ]{tail}")
                else:
                    lines.append(
                        f"    {json.dumps(name)}: {json.dumps(item, ensure_ascii=False)}{tail}"
                    )
            lines.append(f"  }}{comma}")
        else:
            lines.append(f"  {json.dumps(key)}: {json.dumps(value, ensure_ascii=False)}{comma}")
    lines.append("}")
    return "\n".join(lines) + "\n"


def main() -> None:
    if posixpath is not __import__("os").path:
        raise SystemExit("run this on POSIX: the file holds the answers of posixpath")
    OUT.write_text(render(build()), encoding="utf-8", newline="\n")
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
