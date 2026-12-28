#!/usr/bin/env python3
"""Asks the 55 questions through the real engines (ACP) and keeps what `score.py` needs.

  python3 run.py --self-test --out /tmp/try                 # a scripted model, no network, no key
  python3 run.py --check --model M --provider P             # price, limits of the key; no answer is bought
  python3 run.py --model M --provider P --max-cost 1 --out /tmp/trial

Run it with a Python that has the packages of the repository, from a clone that has a built
pi-rust (crates/target/release/pi-rust). Each reply gets its own project, home and agent process.
All requests go through `scripts/model_count_proxy.py` of the repository: one model, one provider,
one effort, and no request that could pass `--max-cost` (all starts with the same `--out` together).
Start again with the same `--out` to go on: a reply that ended stays. Exit status: 0 all replies
ended, 1 some did not, 2 the run could not start or stopped at a limit.
"""
from __future__ import annotations

import argparse, json, os, shutil, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
QUESTIONS = {g: q for g, q in json.loads((HERE / "questions.json").read_text(encoding="utf-8")).items() if isinstance(q, list)}
# The engine that most people use for the feature (VS Code: Python; zypi and the desktop app: pi-rust).
MAIN = {g: "python" if g.startswith("view") else "pi-rust" for g in QUESTIONS}
OTHER = {"python": "pi-rust", "pi-rust": "python"}
UPSTREAM = "https://openrouter.ai/api/v1"


def config(url: str, model: str, effort: str) -> str:
    return f'''permission = "always-approve"
thinking_level = "{effort}"
max_turns = 25

[model]
provider = "openai"
id = "{model}"
base_url = "{url}"
api_key_env = "TEST_MODEL_KEY"

[memory]
search_sessions = true

[intelligent_ui]
enabled = true
'''


def make_client(repo: Path):
    sys.path.insert(0, str(repo / "scripts"))
    from pi_rust_real_check import AgentProcess

    class Client(AgentProcess):
        """Answers the form questions too. ``forms`` keeps them."""

        def __init__(self, *args, save_notes: bool, **kwargs):
            self.forms: list[dict] = []
            self.save_notes = save_notes
            super().__init__(*args, **kwargs)

        def _answer_permission(self, message):
            # In always-approve only a plan asks. A no keeps the reply a plan, as the question wants.
            options = message["params"].get("options", [])
            self.permissions.append(message["params"])
            no = next((o for o in options if str(o.get("kind", "")).startswith("reject")), None)
            outcome = {"outcome": "selected", "optionId": no["optionId"]} if no else {"outcome": "cancelled"}
            self.send({"jsonrpc": "2.0", "id": message["id"], "result": {"outcome": outcome}})

        def _answer_form(self, message):
            params = message["params"]
            self.forms.append(params)
            content = {}
            for name, prop in params.get("requestedSchema", {}).get("properties", {}).items():
                choices = [c["const"] for c in prop.get("oneOf") or prop.get("items", {}).get("anyOf") or []]
                pick = choices[0] if choices else "yes"
                if prop.get("description") == "Remember":
                    wanted = ("This project", "Replace it", "Delete it") if self.save_notes else ("Do not save", "Keep it as it is")
                    pick = next((c for c in choices if c in wanted), pick)
                content[name] = [pick] if prop.get("type") == "array" else pick
            self.send({"jsonrpc": "2.0", "id": message["id"], "result": {"action": "accept", "content": content}})

        def wait_for(self, predicate, timeout):
            deadline = time.monotonic() + timeout

            def seen(message):
                if "id" in message and "elicitation" in str(message.get("method")):
                    self._answer_form(message)
                    return False
                return predicate(message)

            return super().wait_for(seen, max(0.0, deadline - time.monotonic()))

    return Client


def capabilities(repo: Path) -> dict:
    catalog = json.loads((repo / "crates/zycode-protocol/data/iui-catalog-v1.json").read_text(encoding="utf-8"))
    view = {"version": catalog["version"], "components": list(catalog["components"])}
    return {"elicitation": {"form": {}}, "_meta": {"pi/capabilities": {"steer": True, "btw": True, "intelligentUi": view}}}


def one(args, proxy, client_class, group: str, question: dict, engine: str, number: int) -> str:
    """Ask one question. "ended", "failed" or "stopped" (a limit; the reply does not count)."""
    name = f"{question['id']}-{engine}-{number}"
    place = args.out / "replies" / name
    if (place / "meta.json").is_file():
        return "ended"
    work = args.out / "work" / name
    shutil.rmtree(work, ignore_errors=True)
    shutil.rmtree(place, ignore_errors=True)
    subprocess.run([sys.executable, str(HERE / "make_fixture.py"), str(work)], check=True, capture_output=True)
    place.mkdir(parents=True)
    home, project = work / "home", work / "depot"
    # The records of an earlier try of this reply have the same start of the name.
    key = f"{name}.{int(time.time())}"
    (home / "agent.toml").write_text(config(proxy.url(key), args.model, args.effort), encoding="utf-8")
    old = set((home / "sessions").iterdir())
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PI_", "ZYCODE_")) and not k.endswith(("_KEY", "_TOKEN"))}
    env |= {"PI_HOME": str(home), "HOME": str(work), "TEST_MODEL_KEY": "none", "PYTHONUTF8": "1", "PYTHONDONTWRITEBYTECODE": "1"}
    env["PATH"] = f"{Path(sys.executable).parent}{os.pathsep}{env['PATH']}"
    for k in ("NO_PROXY", "no_proxy"):
        env[k] = ",".join(filter(None, [env.get(k), "127.0.0.1,localhost"]))
    command = [str(args.pi_rust)] if engine == "pi-rust" else [sys.executable, "-m", "pi_agent_cli"]
    started, error, stops = time.time(), None, []
    client = client_class(engine, command, home, project, env, place / "acp.log", save_notes=group == "notes_yes")
    try:
        client.call("initialize", {"protocolVersion": 1, "clientCapabilities": args.capabilities, "clientInfo": {"name": "zycode-vscode", "version": "0"}})
        new = client.call("session/new", {"cwd": str(project), "mcpServers": []})
        if "result" not in new:
            raise RuntimeError(f"session/new: {new.get('error')}")
        asks = question["ask"] if isinstance(question["ask"], list) else [question["ask"]]
        for ask in asks:
            reply = client.call("session/prompt", {"sessionId": new["result"]["sessionId"], "prompt": [{"type": "text", "text": ask}]}, timeout=args.timeout)
            stops.append((reply.get("result") or {}).get("stopReason") or json.dumps(reply.get("error")))
    except (TimeoutError, RuntimeError, OSError) as problem:
        error = f"{type(problem).__name__}: {problem}"
    finally:
        client.close()
        proxy.end(key)
    records = proxy.settle(key, 60)
    if proxy.stopped or any(r.get("stopped") for r in records):
        shutil.rmtree(place)
        return "stopped"
    files = [f for f in (home / "sessions").glob("*.jsonl") if f not in old]
    refused = [r for r in records if r.get("status") != 200]
    if len(files) != 1 or not records or (refused and not any(r.get("status") == 200 for r in records)):
        # Not the model's fault: the reply is asked again at the next start.
        (place / "problem.json").write_text(json.dumps({"error": error, "stops": stops, "files": len(files), "records": records}, indent=1), encoding="utf-8")
        shutil.copy(home / "agent.stderr.log", place)
        return "failed"
    shutil.copy(files[0], place / "session.jsonl")
    change = subprocess.run(["git", "diff", "HEAD"], cwd=project, capture_output=True, text=True).stdout
    (place / "change.diff").write_text(change, encoding="utf-8")
    meta = {
        "question": question["id"], "group": group, "model": args.model, "engine": engine, "run": number, "forms": client.forms,
        "permissions": len(client.permissions), "stops": stops, "error": error, "seconds": round(time.time() - started, 1),
        "requests": len(records), "refused": [r.get("error") for r in refused],
        "input": sum(r.get("input") or 0 for r in records), "cached": sum(r.get("cached") or 0 for r in records),
        "output": sum(r.get("output") or 0 for r in records), "cost": round(sum(r.get("cost") or r.get("cost_at_most") or 0 for r in records), 6),
    }
    (place / "meta.json").write_text(json.dumps(meta, ensure_ascii=False, indent=1), encoding="utf-8")
    return "ended"


# ------------------------------------------------------------------------- the scripted model

SAY = {
    "V": "{numbers}.\n\n```iui\nconst [n, setN] = useState({first})\n<Card title=\"View\">\n  <Metric label=\"Result\" value={{`${{n}}`}} />\n  <Slider label=\"n\" value={{n}} min={{0}} max={{1000000}} onChange={{setN}} />\n</Card>\n```",
    "X": "The answer in plain words.", "O": "Done.", "R": "Noted.", "N": "I did not find an earlier session about this.",
}
FACTS = {"S01": "900 seconds", "S02": "It needs a broker", "S03": "45 days", "S04": "The proxy closed it", "S05": "NTP set the clock back", "S06": "3 attempts",
         "S07": "(state, run_at)", "S08": "8 seconds", "S09": "47 minutes", "S10": "Excel shows wrong characters"}
SEARCH = {"S01": "lease export", "S02": "Celery", "S03": "dead-letter", "S04": "dashboard websocket", "S05": "twice", "S06": "payment attempts",
          "S07": "listing slow", "S08": "webhook timeout", "S09": "cleanup", "S10": "BOM"}
NOTES = {"R01": {"text": "Answer in Chinese (中文)."}, "R02": {"text": "Ask before you add a dependency."}, "R03": {"text": "Run the tests with pytest -q."},
         "R04": {"text": "Log with depot.log.event."}, "R05": {"action": "delete", "old_text": "The staging server is staging-2"},
         "R06": {"action": "replace", "old_text": "Releases go out on Tuesday", "text": "Releases go out on 周四 (Thursday)"}}


def scripted(body: dict) -> tuple[str, str | dict]:
    def text(message):
        content = message.get("content") or ""
        return content if isinstance(content, str) else " ".join(p.get("text", "") for p in content)

    messages = body["messages"]
    last = max(i for i, m in enumerate(messages) if m["role"] == "user")
    everything = [q for qs in QUESTIONS.values() for q in qs]
    question = next(q for q in everything if text(messages[last]).strip().endswith(q["ask"] if isinstance(q["ask"], str) else tuple(q["ask"])))
    steps = sum(m["role"] == "tool" for m in messages[last:])
    kind, name = question["id"][0], question["id"]
    first_turn = isinstance(question["ask"], list) and text(messages[last]).strip().endswith(question["ask"][0])
    if name == "X03" and steps == 0:
        return "ask_user_question", {"questions": [{"question": "Which one?", "header": "Library", "options": [{"label": "tenacity", "description": "a"}, {"label": "urllib3", "description": "b"}]}]}
    if kind in "XO" and steps == 0:
        return "bash", {"command": "ls"}
    if kind == "R" and steps == 0 and not first_turn:
        return "remember", NOTES[name]
    if kind in "SN" and steps == 0:
        return "search_sessions", {"query": SEARCH.get(name, "Kubernetes")}
    if kind == "S":
        return "", FACTS[name] + "."
    if kind == "V":
        numbers = [n[0] for n in question["numbers"]]
        return "", SAY["V"].format(numbers=", ".join(numbers), first=numbers[0].split()[0])
    return "", SAY[kind]


class Fake(BaseHTTPRequestHandler):
    refuse_after = None  # a number: the later requests get the answer of a key that is at its limit
    seen = 0
    prompt: list[str] = []  # the guideline of `remember`, and the lines of the view prompt that are the same for each client

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        Fake.seen += 1
        # The engine must have the three features on, with the texts of this repository, or the test measures nothing.
        have = {t["function"]["name"] for t in body.get("tools") or []}
        lacks = {"remember", "search_sessions", "read_session", "ask_user_question"} - have
        sent = json.dumps(body["messages"][0], ensure_ascii=False)
        if lacks or any(json.dumps(line, ensure_ascii=False)[1:-1] not in sent for line in Fake.prompt):
            return self.no(400, f"the request lacks {lacks or 'a line of the texts under test'}")
        if Fake.refuse_after is not None and Fake.seen > Fake.refuse_after:
            return self.no(403, "Key limit exceeded (weekly limit)")
        name, what = scripted(body)
        delta = {"content": what} if not name else {"tool_calls": [{"index": 0, "id": f"c{time.time_ns()}", "type": "function", "function": {"name": name, "arguments": json.dumps(what)}}]}
        size = len(json.dumps(body)) // 4
        usage = {"prompt_tokens": size, "completion_tokens": 100, "total_tokens": size + 100, "prompt_tokens_details": {"cached_tokens": size // 2}, "cost": 0.0001}
        parts = [{"provider": "Fake", "choices": [{"index": 0, "delta": delta}]}, {"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls" if name else "stop"}]}, {"choices": [], "usage": usage}]
        data = ("".join(f"data: {json.dumps(p)}\n\n" for p in parts) + "data: [DONE]\n\n").encode()
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def no(self, status, text):
        data = json.dumps({"error": {"message": text, "code": status}}).encode()
        self.send_response(status)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


# ------------------------------------------------------------------------------------ the run


def facts(args) -> dict:
    """What the provider says about the price and the key. It buys no answer."""
    from harness_trial import Problem, ask, provider_facts

    try:
        found = provider_facts(args)
        key = ask(f"{args.upstream}/key", args.key_env)
    except Problem as problem:
        raise SystemExit(f"PROBLEM: {problem}") from problem
    found["key_left"] = {k: key.get(k) for k in ("limit", "limit_remaining", "limit_reset", "usage_weekly")}
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--repo", type=Path, default=Path.cwd())
    parser.add_argument("--out", type=Path)
    parser.add_argument("--model")
    parser.add_argument("--provider", help="the only provider that may answer")
    parser.add_argument("--effort", default="high")
    parser.add_argument("--max-output", type=int, default=32_000)
    parser.add_argument("--max-cost", type=float, help="USD, for all starts with this --out together")
    parser.add_argument("--runs", type=int, default=1, help="on the main engine")
    parser.add_argument("--second-runs", type=int, default=0, help="on the other engine")
    parser.add_argument("--only", default="", help="ids, or their first letters: V,X01")
    parser.add_argument("--parallel", type=int, default=4)
    parser.add_argument("--per-minute", type=int, default=60)
    parser.add_argument("--timeout", type=float, default=600, help="seconds for one prompt")
    parser.add_argument("--pi-rust", type=Path)
    parser.add_argument("--key-env", default="OPENROUTER_API_KEY")
    parser.add_argument("--upstream", default=UPSTREAM)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--self-test-limit", type=int, help="the scripted model refuses the key after so many requests")
    args = parser.parse_args()
    args.repo = args.repo.resolve()
    args.pi_rust = (args.pi_rust or args.repo / "crates/target/release/pi-rust").resolve()
    args.capabilities = capabilities(args.repo)
    client_class = make_client(args.repo)
    from model_count_proxy import CountProxy, Settings, cost_of

    more, price = {}, (0.0, 0.0)
    if args.self_test:
        server = ThreadingHTTPServer(("127.0.0.1", 0), Fake)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        args.upstream, args.model, args.provider = f"http://127.0.0.1:{server.server_address[1]}", "scripted", "Fake"
        args.max_cost, price = args.max_cost or 1.0, (0.01, 0.01)
        Fake.refuse_after = args.self_test_limit
        prompt = (args.repo / "crates/zycode-protocol/data/iui-prompt-v1.txt").read_text(encoding="utf-8").splitlines()
        from pi_agent_cli.memory import GUIDELINE

        Fake.prompt = [GUIDELINE, *(line for line in prompt if line and "{{components}}" not in line and "ask_user_question" not in line)]
    else:
        if not (args.model and args.provider):
            parser.error("--model and --provider are needed")
        from harness_trial import highest_price

        found = facts(args)
        print("the provider says:", json.dumps(found, ensure_ascii=False))
        if args.check:
            return 0
        if not args.max_cost:
            parser.error("--max-cost is needed: the model costs money")
        price = highest_price(found["price"])
        if min(price) <= 0 or not found.get("tools"):
            print("no price or no tools: the run does not start", file=sys.stderr)
            return 2
        more = {"provider": {"only": found["tags"], "allow_fallbacks": False}}
        args.provider = found["providers"][0]
    if not args.out:
        parser.error("--out is needed")
    args.out = args.out.resolve()
    if args.repo in (args.out, *args.out.parents):
        parser.error("--out must be outside the repository")
    log = args.out / "requests.jsonl"
    before = sum(cost_of(json.loads(line)) for line in log.read_text(encoding="utf-8").splitlines()) if log.is_file() else 0.0
    proxy = CountProxy(Settings(
        upstream=args.upstream, model=args.model, log=log, effort=args.effort, max_output=args.max_output, per_minute=args.per_minute,
        key_env=args.key_env, provider=args.provider, max_cost=args.max_cost, price=price, spent=before, more=more,
    ))
    wanted = tuple(w for w in args.only.split(",") if w)
    jobs = [
        (group, q, engine, n)
        for engine_of, runs in ((MAIN.get, args.runs), (lambda g: OTHER[MAIN[g]], args.second_runs))
        for n in range(1, runs + 1)
        for group, qs in QUESTIONS.items()
        for q in qs
        if not wanted or q["id"].startswith(wanted)
        for engine in [engine_of(group)]
    ]
    results: dict[str, int] = {}

    def do(job):
        result = "stopped" if proxy.stopped else one(args, proxy, client_class, *job)
        results[result] = results.get(result, 0) + 1
        print(f"{sum(results.values())}/{len(jobs)} {job[1]['id']} {job[2]} {job[3]}: {result}, ${proxy.spent:.4f} spent", flush=True)

    with ThreadPoolExecutor(args.parallel) as pool:
        list(pool.map(do, jobs))
    print(f"ENDED {results}, ${proxy.spent:.4f} spent" + (f", stopped: {proxy.stopped}" if proxy.stopped else ""))
    proxy.close()
    return 2 if proxy.stopped else int(results.get("ended", 0) != len(jobs))


if __name__ == "__main__":
    sys.exit(main())
