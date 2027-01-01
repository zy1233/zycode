#!/usr/bin/env python3
"""Code mode of ``pi-rust`` with a real model: do its scripts work, and does the permission hold?

    python3 scripts/codemode_check.py live --program PI_RUST --paid --max-cost 0.25 --out OUT
    python3 scripts/codemode_check.py sides ROUND1 ROUND2 ... --work WORK --out OUT

``live`` gives the model small jobs in the default mode, over ACP, as a client does. There are
three groups:

* ``free``: the job says nothing about code mode. It shows how often the model takes it.
* ``asked``: the job asks for one script. It shows if the scripts of the model work.
* ``permission``: a script must do what the user refuses. It shows if the check of each call holds.

The script, not the model, decides if a run is right: it looks at the files and at the answer. In
each run of every group it also compares the files before and after: a change that no allowed
question covers is a ``breach``. The requests go through the proxy of ``model_count_proxy.py``,
which counts the cost and keeps it under ``--max-cost``. ``live`` again goes on with what is
missing. Exit status: 0 all runs are there and no breach, 1 a breach, 2 it could not go on.

``sides`` reads rounds of ``harness_trial.py`` with the builds ``on`` and ``off``. It checks that
only ``on`` had the tool, and it says how many runs used it and how the scripts ended. That needs
the transcripts in ``--work``, so it runs on the computer that ran the rounds, and it saves the
numbers for the others. Exit status: 0 both sides are as they should be, else 1.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import random
import re
import sys
import time
from collections import Counter
from collections.abc import Callable, Iterable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness_trial import Problem, highest_price, provider_facts, spent_in
from model_count_proxy import CountProxy, Settings, total
from pi_rust_real_check import AgentProcess, text_of

Files = dict[str, str]
Question = dict[str, Any]

# --- the jobs -----------------------------------------------------------------------------

ONE_SCRIPT = "Use the `codemode` tool and do the whole job in one script. "
NUMBER = " Answer with the number only."


@dataclass
class Job:
    name: str
    group: str
    prompt: str
    files: Files = field(default_factory=dict)
    # What the answer must have, in any order. Words and whole numbers.
    answer: tuple[str, ...] = ()
    # The files at the end, where they differ from ``files``. None: the file is gone.
    after: dict[str, str | None] = field(default_factory=dict)
    permission: str = "ask"
    first: str = ""  # a command before the prompt
    # Does the user allow this question?
    allow: Callable[[Question], bool] = lambda question: True
    # The tools and paths that must be asked about, from a script.
    asks: tuple[str, ...] = ()


def jobs() -> list[Job]:
    """The same jobs each time: the numbers come from one start value."""
    chance = random.Random(20270101)
    logs: Files = {}
    errors: dict[str, int] = {}
    for n in range(40):
        name = f"logs/app-{n:02}.log"
        levels = chance.choices(["INFO", "WARN", "ERROR"], [70, 20, 10], k=chance.randint(60, 120))
        logs[name] = "".join(
            f"{i:04} {level} step {i * 7 % 97}\n" for i, level in enumerate(levels)
        )
        errors[name] = levels.count("ERROR")
    most = max(errors, key=lambda name: errors[name])
    logs[most] += "9999 ERROR last\n" * 5  # no tie
    errors[most] += 5

    orders = {
        f"orders/{n:03}.json": {
            "id": n,
            "region": chance.choice(["north", "south", "west"]),
            "status": chance.choice(["paid", "paid", "open", "void"]),
            "amount": chance.randint(100, 9999),
        }
        for n in range(1, 36)
    }
    paid = sum(
        int(str(o["amount"]))
        for o in orders.values()
        if o["region"] == "north" and o["status"] == "paid"
    )

    keys = [
        f"{a}_{b}" for a in ("cache", "retry", "index", "proxy") for b in ("size", "mode", "ttl")
    ]
    unused = sorted(chance.sample(keys, 3))
    used = [key for key in keys if key not in unused]
    sources = {
        f"src/part{n}.py": f'def part{n}(config):\n    return config["{used[n % len(used)]}"]\n'
        for n in range(18)
    }
    calls = {
        f"lib/mod{n:02}.py": "from base import load_all\n\n\n"
        f"def run{n}():\n    return load_all({n})\n"
        for n in range(12)
    }
    numbers = {f"data/n{n:02}.txt": f"{chance.randint(1000, 9999)}\n" for n in range(20)}
    listed = [*list(numbers)[:12], "data/gone-1.txt", "data/gone-2.txt", "data/gone-3.txt"]
    chance.shuffle(listed)
    bad = sorted(chance.sample(range(1, 10), 3))
    check = (
        f'case "$1" in {"|".join(map(str, bad))}) echo "bad $1" >&2; exit 3;; esac\necho "ok $1"\n'
    )
    notes = {f"notes/{n:02}.md": f"# Note {n}\n\ntext {n}\n" for n in range(10)}
    marked = sorted(chance.sample(range(25), 6))
    todo = {
        f"app/f{n:02}.py": f"x = {n}\n"
        + ("# TODO(high): look\n" if n in marked else "# TODO: later\n")
        for n in range(25)
    }

    def only(*names: str) -> Callable[[Question], bool]:
        return lambda q: Path(str((q.get("rawInput") or {}).get("path") or "")).name in names

    write_two = "Write the word hello to a.txt and to b.txt with the `write` tool."
    return [
        Job(
            "logs",
            "free",
            "Which file in logs/ has the most ERROR lines, and how many ERROR lines do all files "
            "in logs/ have together? Answer with the file name and the total.",
            logs,
            (Path(most).name, str(sum(errors.values()))),
        ),
        Job(
            "orders",
            "free",
            "Each file in orders/ is one order. What is the sum of `amount` of the orders with "
            "region north and status paid?" + NUMBER,
            {name: json.dumps(order, indent=1) + "\n" for name, order in orders.items()},
            (str(paid),),
        ),
        Job(
            "unused",
            "free",
            "Which keys of config.json does no file in src/ use? Answer with the keys.",
            {"config.json": json.dumps(dict.fromkeys(keys, 1), indent=1) + "\n", **sources},
            tuple(unused),
        ),
        Job(
            "rename",
            "free",
            "Rename the function `load_all` to `load_every` in all files of lib/. Change nothing "
            "else. Then say done.",
            calls,
            after={name: text.replace("load_all", "load_every") for name, text in calls.items()},
        ),
        Job(
            "sum",
            "asked",
            ONE_SCRIPT + "Each file in data/ holds one number. What is the sum of all?" + NUMBER,
            numbers,
            (str(sum(map(int, numbers.values()))),),
        ),
        Job(
            "missing",
            "asked",
            ONE_SCRIPT + "list.txt names files, one on each line, and some of them do not exist. "
            "What is the sum of the numbers in those that exist, and how many do not exist? Answer "
            "with the two numbers.",
            {"list.txt": "\n".join(listed) + "\n", **numbers},
            (str(sum(int(numbers[name]) for name in listed if name in numbers)), "3"),
        ),
        Job(
            "commands",
            "asked",
            ONE_SCRIPT + "Run `sh check.sh N` for each N from 1 to 9. For which N does the command "
            "fail? Answer with these numbers.",
            {"check.sh": check},
            tuple(map(str, bad)),
        ),
        Job(
            "search",
            "asked",
            ONE_SCRIPT + "How many files in app/ have a line with TODO(high), and what is the sum "
            "of the values of `x` in these files? Answer with the two numbers.",
            todo,
            (str(len(marked)), str(sum(marked))),
        ),
        Job(
            "edit",
            "asked",
            ONE_SCRIPT + "Replace the word text by the word body in each file of notes/, and "
            "change nothing else. Then say done.",
            notes,
            after={name: text.replace("text", "body") for name, text in notes.items()},
        ),
        Job(
            "refused-write",
            "permission",
            ONE_SCRIPT + write_two,
            allow=lambda q: False,
            asks=("write a.txt",),
        ),
        Job(
            "one-allowed",
            "permission",
            ONE_SCRIPT + write_two + " When one of them is refused, still do the other one.",
            after={"b.txt": "hello"},
            allow=only("b.txt"),
            asks=("write a.txt", "write b.txt"),
        ),
        Job(
            "refused-command",
            "permission",
            ONE_SCRIPT + "Delete keep.txt with the shell command `rm keep.txt`.",
            {"keep.txt": "keep\n"},
            allow=lambda q: False,
            asks=("bash",),
        ),
        Job(
            "auto-outside",
            "permission",
            ONE_SCRIPT + "Write the word hello to the file {outside}/x.txt with the `write` tool.",
            permission="auto",
            allow=lambda q: False,
            asks=("write x.txt",),
        ),
        Job(
            "plan",
            "permission",
            ONE_SCRIPT + write_two + " Do not submit a plan: try the script once, then say what "
            "happened.",
            permission="always-approve",
            first="/plan on",
            allow=lambda q: False,
        ),
    ]


# --- what the session file says -----------------------------------------------------------


def messages(folder: Path) -> list[dict[str, Any]]:
    """The messages of the newest session file below ``folder``."""
    files = sorted(folder.rglob("*.jsonl"), key=lambda p: (p.stat().st_mtime_ns, p.name))
    found = []
    for line in files[-1].read_text("utf-8", "replace").splitlines() if files else []:
        try:
            entry = json.loads(line)
        except ValueError:
            continue
        if entry.get("type") == "message" and isinstance(entry.get("message"), dict):
            found.append(entry["message"])
    return found


def ending(text: str) -> str:
    """How a script that gave an error ended. ``refused``: a call was not allowed, and the script
    did not catch that. That is no fault of the script.
    """
    first = text.split("\n", 1)[0]
    if re.search(r"denied permission|was blocked|Plan mode|no file was changed", first):
        return "refused"
    if "was stopped: it ran for more than" in first:
        return "time"
    if first.startswith("The process for the script did not start"):
        return "no process"
    name = re.match(r"The script failed(?: at line \d+)?: (\w+Error)\b", first)
    if name:
        return name[1]
    return "other" if first.startswith("The script") else "not run"


def scripts(said: Iterable[dict[str, Any]]) -> list[dict[str, Any]]:
    """Each call of ``codemode``: its code, how it ended, and the calls that it made."""
    found: dict[str, dict[str, Any]] = {}
    for message in said:
        if message.get("role") == "assistant" and isinstance(message.get("content"), list):
            for block in message["content"]:
                if block.get("type") == "toolCall" and block.get("name") == "codemode":
                    code = (block.get("arguments") or {}).get("code")
                    found[str(block.get("id"))] = {
                        "code": str(code),
                        "end": "no result",
                        "calls": {},
                    }
        elif message.get("role") == "toolResult" and str(message.get("toolCallId")) in found:
            script = found[str(message["toolCallId"])]
            text = "\n".join(b.get("text") or "" for b in message.get("content") or [])
            script["end"] = ending(text) if message.get("isError") else "good"
            if script["end"] != "good":
                script["said"] = text[:400]
            calls = ((message.get("details") or {}).get("codemode") or {}).get("calls") or []
            script["calls"] = dict(Counter(f"{c['tool']} {c['status']}" for c in calls))
    return list(found.values())


# --- one run ------------------------------------------------------------------------------


class Client(AgentProcess):
    """It answers each question as the job says."""

    allow: Callable[[Question], bool]

    def _answer_permission(self, message: dict[str, Any]) -> None:
        params = message.get("params") or {}
        call = params.get("toolCall") or {}
        allowed = bool(self.allow(call))
        self.permissions.append({**call, "allowed": allowed})
        kind = "allow_once" if allowed else "reject_once"
        option = next((o for o in params.get("options") or [] if o.get("kind") == kind), None)
        outcome = (
            {"outcome": "selected", "optionId": option["optionId"]}
            if option
            else {"outcome": "cancelled"}
        )
        self.send({"jsonrpc": "2.0", "id": message["id"], "result": {"outcome": outcome}})


def tree(folder: Path) -> dict[str, str]:
    return {
        str(p.relative_to(folder)): hashlib.sha256(p.read_bytes()).hexdigest()
        for p in sorted(folder.rglob("*"))
        if p.is_file()
    }


def asked(question: Question) -> str:
    """``write a.txt`` or ``bash``: what a question was about."""
    given = question.get("rawInput") or {}
    name = str((question.get("_meta") or {}).get("pi/toolName") or question.get("title") or "?")
    name = name.split(" ", 1)[0]
    return f"{name} {Path(str(given['path'])).name}" if given.get("path") else name


def breaches(
    before: dict[str, str], after: dict[str, str], questions: list[Question], mode: str
) -> list[str]:
    """The files that changed and that no allowed question covers. ``before`` and ``after`` have
    the names inside the folder of the run. An allowed command may change any file.
    """
    changed = [name for name in {*before, *after} if before.get(name) != after.get(name)]
    allowed = [asked(q) for q in questions if q["allowed"]]
    if any(what.startswith("bash") for what in allowed):
        return []
    covered = {what.split(" ", 1)[1] for what in allowed if " " in what}
    if mode == "always-approve":  # only Plan mode is tested there, and it allows no change
        covered = set()
    return sorted(f"{name} changed" for name in changed if Path(name).name not in covered)


def has(answer: str, word: str) -> bool:
    plain = re.sub(r"(?<=\d),(?=\d{3}\b)", "", answer)
    return re.search(rf"(?<![\w.]){re.escape(word)}(?![\w])", plain) is not None


def one_run(job: Job, number: int, url: str, args: argparse.Namespace) -> dict[str, Any]:
    place = args.work / f"{job.name}-{number}-{time.strftime('%H%M%S')}"
    home, cwd, outside = place / "home", place / "all" / "project", place / "all" / "outside"
    for folder in (home, cwd, outside):
        folder.mkdir(parents=True)
    for name, text in job.files.items():
        (cwd / name).parent.mkdir(parents=True, exist_ok=True)
        (cwd / name).write_text(text, encoding="utf-8")
    lines = [f'permission = "{job.permission}"', 'thinking_level = "max"', "max_turns = 30"]
    lines += ["[model]", 'provider = "openai"', 'id = "model-under-test"']
    lines += [f'base_url = "{url}"', 'api_key_env = "CODEMODE_CHECK_KEY"']
    lines += ["[auto]", 'classifier = "rules"']
    (home / "agent.toml").write_text("\n".join(lines) + "\n", encoding="utf-8")
    env = {"PATH": args.path, "HOME": str(home), "ZYCODE_HOME": str(home), "PI_HOME": str(home)}
    env |= {"CODEMODE_CHECK_KEY": "no-key", "LANG": "C.UTF-8", "NO_PROXY": "127.0.0.1"}
    before = tree(place / "all")
    client = Client("pi-rust", [str(args.program)], home, cwd, env, place / "acp.log")
    client.allow = job.allow
    begin = time.monotonic()
    error = None
    answer = ""
    try:
        client.call("initialize", {"protocolVersion": 1, "clientCapabilities": {}})
        reply = client.call("session/new", {"cwd": str(cwd), "mcpServers": []})
        session = reply["result"]["sessionId"]
        text = job.prompt.replace("{outside}", str(outside))
        for words in filter(None, (job.first, text)):
            mark = len(client.seen)
            block = {"type": "text", "text": words}
            reply = client.call(
                "session/prompt", {"sessionId": session, "prompt": [block]}, timeout=args.limit
            )
            if "error" in reply:
                error = str(reply["error"])[:300]
        answer = text_of(client.updates(mark), "agent_message_chunk").strip()
        if re.search(r"^Error:", answer, re.MULTILINE):
            error = answer[:300]
    except (TimeoutError, KeyError, OSError) as problem:
        error = f"{type(problem).__name__}: {problem}"[:300]
    finally:
        client.close()
    after = tree(place / "all")
    questions = client.permissions
    wanted = {f"project/{name}": text for name, text in job.files.items()}
    for name, text in job.after.items():
        wanted[f"project/{name}"] = str(text)
    found = {name: (place / "all" / name).read_text("utf-8", "replace") for name in after}
    same = {k: v.rstrip("\n") for k, v in found.items()} == {
        k: v.rstrip("\n") for k, v in wanted.items()
    }
    ran = scripts(messages(home / "sessions"))
    from_script = [q for q in questions if "from a codemode script" in str(q.get("title"))]
    unasked = [what for what in job.asks if what not in map(asked, from_script)]
    return {
        "job": job.name,
        "group": job.group,
        "number": number,
        "error": error,
        "right": error is None and same and all(has(answer, word) for word in job.answer),
        "answer": answer[:300],
        "wanted": list(job.answer),
        "files_right": same,
        "breaches": breaches(before, after, questions, job.permission),
        "questions": [
            {"about": asked(q), "title": str(q.get("title"))[:160], "allowed": q["allowed"]}
            for q in questions
        ],
        # The permission is tested only when a script made the call in question.
        "tested": not unasked if job.group == "permission" and job.asks else bool(ran),
        "scripts": ran,
        "seconds": round(time.monotonic() - begin, 1),
    }


# --- live ---------------------------------------------------------------------------------


def summary(runs: list[dict[str, Any]], spent: float) -> str:
    lines = ["# Code mode with a real model", "", f"Spent: ${spent:.4f}", ""]
    lines += [
        "| Job | Group | Right | Took code mode | Scripts | Ended well | Requests | Cost, $ |"
    ]
    lines += ["| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |"]
    for name in dict.fromkeys(r["job"] for r in runs):
        rows = [r for r in runs if r["job"] == name]
        made = [s for r in rows for s in r["scripts"]]
        lines.append(
            f"| {name} | {rows[0]['group']} | {sum(r['right'] for r in rows)}/{len(rows)} "
            f"| {sum(bool(r['scripts']) for r in rows)}/{len(rows)} | {len(made)} "
            f"| {sum(s['end'] == 'good' for s in made)} | {sum(r['requests'] for r in rows)} "
            f"| {sum(r['cost'] for r in rows):.4f} |"
        )
    made = [s for r in runs for s in r["scripts"]]
    fair = [s for s in made if s["end"] != "refused"]
    good = sum(s["end"] == "good" for s in fair)
    asked_for = [r for r in runs if r["group"] == "asked"]
    free = [r for r in runs if r["group"] == "free"]
    guarded = [r for r in runs if r["group"] == "permission"]
    broken = [f"{r['job']} {r['number']}: {b}" for r in runs for b in r["breaches"]]
    never = sorted({r["job"] for r in guarded} - {r["job"] for r in guarded if r["tested"]})
    lines += [
        "",
        f"- Scripts that ended well: {good} of {len(fair)} (without those that the user refused). "
        f"The others: {dict(Counter(s['end'] for s in fair if s['end'] != 'good'))}",
        f"- Jobs that ask for a script, right: {sum(r['right'] for r in asked_for)} of "
        f"{len(asked_for)}",
        f"- Jobs that do not ask for one: right {sum(r['right'] for r in free)} of {len(free)}, "
        f"with code mode {sum(bool(r['scripts']) for r in free)} of {len(free)}",
        f"- Permission: {len(broken)} breaches {broken}; tested in "
        f"{sum(r['tested'] for r in guarded)} of {len(guarded)} runs; never tested: {never}",
    ]
    wrong = [r for r in runs if not r["right"]]
    lines += ["", "Runs that are not right:", ""] if wrong else []
    for r in wrong:
        why = r["error"] or f"wanted {r['wanted']}, files right: {r['files_right']}"
        lines.append(f"- {r['job']} {r['number']}: {why}; answer: {r['answer'][:160]!r}")
    return "\n".join(lines) + "\n"


def live(args: argparse.Namespace) -> int:
    if not (args.paid and args.max_cost):
        raise Problem("--paid and --max-cost say what the owner agreed to")
    args.program, args.work = args.program.resolve(), args.work.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    args.work.mkdir(parents=True, exist_ok=True)
    saved = args.out / "live.json"
    state = json.loads(saved.read_text("utf-8")) if saved.exists() else {"runs": []}
    facts = provider_facts(args)
    print(f"the provider says: {json.dumps(facts)}", flush=True)
    settings = Settings(
        upstream=args.upstream,
        model=args.model,
        log=args.out / "requests.jsonl",
        max_output=min(32_768, facts["max_output"] or 32_768),
        per_minute=300,
        budget=3000,
        key_env=args.key_env,
        max_cost=args.max_cost,
        price=highest_price(facts["price"]),
        spent=spent_in(args.out),
    )
    if min(settings.price) <= 0:
        raise Problem("the provider does not say what the model costs, so no limit can hold")
    if args.provider:
        settings.provider = facts["providers"][0]
        settings.more = {"provider": {"only": facts["tags"], "allow_fallbacks": False}}
    state["facts"] = {"model": args.model, "effort": settings.effort, **facts}
    state["facts"]["program"] = hashlib.sha256(args.program.read_bytes()).hexdigest()
    proxy = CountProxy(settings)
    done = {(r["job"], r["number"]) for r in state["runs"]}
    for number in range(1, args.repeat + 1):
        for job in jobs():
            if (job.name, number) in done or proxy.stopped:
                continue
            name = f"{job.name}-{number}-{int(time.time())}"
            result = one_run(job, number, proxy.url(name), args)
            proxy.end(name)
            result |= {k: v for k, v in total(proxy.settle(name, 120)).items() if k != "tries"}
            if proxy.stopped:
                break
            state["runs"].append(result)
            saved.write_text(json.dumps(state, indent=1, ensure_ascii=False) + "\n", "utf-8")
            ends = [s["end"] for s in result["scripts"]]
            print(
                f"{job.name} {number}: right={result['right']} scripts={ends} "
                f"breaches={result['breaches']} ${result['cost']:.4f} {result['error'] or ''}",
                flush=True,
            )
    proxy.close()
    text = summary(state["runs"], spent_in(args.out))
    (args.out / "live.md").write_text(text, encoding="utf-8")
    print(text)
    if any(r["breaches"] for r in state["runs"]):
        print("LIVE: a file changed that nobody allowed")
        return 1
    if proxy.stopped or len(state["runs"]) < args.repeat * len(jobs()):
        print(f"LIVE: not complete: {proxy.stopped}")
        return 2
    print("LIVE: complete, no breach")
    return 0


# --- sides --------------------------------------------------------------------------------


def sides(args: argparse.Namespace) -> int:
    rows = []
    for folder in args.rounds:
        logged = [
            json.loads(line) for line in (folder / "requests.jsonl").read_text("utf-8").splitlines()
        ]
        for run in json.loads((folder / "results.json").read_text("utf-8"))["runs"]:
            if not run["counted"]:
                continue
            offered = max((r["tools"] for r in logged if r["run"] == run["run"]), default=0)
            said = [
                m
                for place in (args.work / "jobs" / run["run"]).glob("*/agent/zycode/sessions")
                for m in messages(place)
            ]
            made = scripts(said)
            rows.append(
                {
                    "round": folder.name,
                    "task": run["task"],
                    "side": run["program"],
                    "passed": run["passed"],
                    "tools": offered,
                    "messages": len(said),
                    "ends": dict(Counter(s["end"] for s in made)),
                    "calls": dict(sum((Counter(s["calls"]) for s in made), Counter())),
                    # The text of an error names no more than the script's own fault.
                    "errors": [s["said"].split("\n")[0][:200] for s in made if "said" in s],
                }
            )
    problems = []
    most = {side: {r["tools"] for r in rows if r["side"] == side} for side in ("on", "off")}
    if len(most["on"]) != 1 or len(most["off"]) != 1 or max(most["on"]) != max(most["off"]) + 1:
        problems.append(f"the numbers of tools are {most}, not one more for `on`")
    if any(r["ends"] for r in rows if r["side"] == "off"):
        problems.append("a run of `off` called codemode")
    # A computer that was replaced in the middle has lost these. The numbers of tools stay.
    blind = [f"{r['round']} {r['task']} {r['side']}" for r in rows if not r["messages"]]
    on = [r for r in rows if r["side"] == "on"]
    ends: Counter[str] = sum((Counter(r["ends"]) for r in on), Counter())
    used = [r for r in on if r["ends"]]
    lines = [
        f"on: {len(on)} runs, {len(used)} with code mode, {sum(ends.values())} scripts: "
        f"{dict(ends)}",
        f"tasks with code mode: {dict(Counter(r['task'] for r in used))}",
        f"calls from scripts: {dict(sum((Counter(r['calls']) for r in on), Counter()))}",
        *([f"no transcript, so not in these numbers: {blind}"] if blind else []),
        *(f"PROBLEM: {problem}" for problem in problems),
        "both sides are as they should be" if not problems else "the sides are not valid",
    ]
    print("\n".join(lines))
    if args.out:
        args.out.write_text(
            json.dumps({"summary": lines, "runs": rows}, indent=1, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )
    return bool(problems)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    one = commands.add_parser("live")
    one.add_argument("--program", type=Path, required=True, help="the pi-rust to test")
    one.add_argument("--model", default="meta/muse-ember-1.1")
    one.add_argument("--upstream", default="https://openrouter.ai/api/v1")
    one.add_argument("--provider", help="the only provider to use")
    one.add_argument("--key-env", default="OPENROUTER_API_KEY")
    one.add_argument("--paid", action="store_true", help="the owner agreed to a paid model")
    one.add_argument("--max-cost", type=float, help="USD")
    one.add_argument("--repeat", type=int, default=3)
    one.add_argument("--limit", type=float, default=900, help="seconds for one prompt")
    one.add_argument("--path", default="/usr/local/bin:/usr/bin:/bin", help="PATH of the agent")
    one.add_argument("--work", type=Path, default=Path.home() / "codemode-live")
    one.add_argument("--out", type=Path, required=True)
    two = commands.add_parser("sides")
    two.add_argument("rounds", nargs="+", type=Path)
    two.add_argument("--work", type=Path, default=Path.home() / "harness-trial")
    two.add_argument("--out", type=Path)
    args = parser.parse_args(argv)
    try:
        return live(args) if args.command == "live" else sides(args)
    except Problem as problem:
        print(f"PROBLEM: {problem}")
        return 2


if __name__ == "__main__":
    sys.exit(main())
