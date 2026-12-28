"""Checks the kit with no model and no network: the made-up sessions against the real search, a
session file that the real Python engine writes with a scripted model, and replies written by hand
with a known verdict.   PYTHONPATH=<repository and its packages> python3 selftest.py <repository>
"""
import asyncio, json, shutil, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from pi_agent_cli import intelligent_ui
from pi_agent_cli.config import load_config
from pi_agent_cli.factory import create_session_harness
from pi_agent_cli.session_search import SessionSearch
from pi_agent_core.event_stream import AssistantMessageEventStream
from pi_agent_core.messages import AssistantMessage, Usage
from pi_agent_core.types import DoneEvent, StartEvent
from pi_agent_harness.session.jsonl_repo import JsonlSessionRepo

REPO = sys.argv[1]
QUESTIONS = json.loads((HERE / "questions.json").read_text())
BY_ID = {q["id"]: q for qs in QUESTIONS.values() if isinstance(qs, list) for q in qs}
# What a good model could type for each question, and a poor query (too many words, or the wrong language).
QUERIES = {
    "S01": ("lease export", "lease"), "S02": ("Celery", "为什么 不用 Celery"), "S03": ("dead-letter", "死信"),
    "S04": ("dashboard websocket", "live updates dashboard"), "S05": ("twice", "重复执行"), "S06": ("payment attempts", "failed payment job attempts decision"),
    "S07": ("listing slow", "index job listing"), "S08": ("webhook timeout", "timeout"), "S09": ("cleanup", "清理"), "S10": ("BOM", "CSV BOM 为什么"),
}
failed = []


def check(name, ok, detail=""):
    print("ok  " if ok else "FAIL", name, detail)
    if not ok:
        failed.append(name)


def search_part(root):
    search = SessionSearch(directory=root / "home/sessions", cwd=str(root / "depot"), session_id="now")
    for q in QUESTIONS["search_yes"]:
        good, poor = QUERIES[q["id"]]
        found = f"session_id: {q['session']}," in search.search(good)
        print(f"     {q['id']} poor query {poor!r}: {'found' if f'session_id: {q['session']},' in search.search(poor) else 'not found'}")
        check(f"{q['id']} can be found with {good!r}", found)
    everything = search.search("timeout lease webhook")
    check("the other project is never shown", "777" not in everything and "other-project" not in search.search("lease"))
    for words in ("Kubernetes", "autoscaling", "移动端", "推送", "license", "GraphQL", "Rust"):
        check(f"nothing about {words}", search.search(words).startswith("No message has all of"))


def scripted(steps):
    """A StreamFn that gives the next step: ("call", name, arguments) or ("say", text)."""
    left = list(steps)

    async def stream_fn(model, context, options=None):
        step = left.pop(0)
        stream = AssistantMessageEventStream()
        content = [{"type": "text", "text": step[1]}] if step[0] == "say" else [{"type": "toolCall", "id": f"c{len(left)}", "name": step[1], "arguments": step[2]}]
        reason = "stop" if step[0] == "say" else "toolUse"
        message = AssistantMessage(content=content, api=model.api, provider=model.provider, model=model.model_id, stopReason=reason, usage=Usage(input=8000, cacheRead=6000, output=500, totalTokens=8500))
        stream.push(StartEvent(partial=message.model_copy(deep=True)))
        stream.push(DoneEvent(partial=message.model_copy(deep=True), reason=reason))
        stream.set_final_message(message)
        stream.end()
        return stream

    return stream_fn


async def engine_part(root, replies):
    """The real engine, tools and session file; only the model is scripted."""
    home, project = root / "home", root / "depot"
    (home / "agent.toml").write_text("[memory]\nsearch_sessions = true\n[intelligent_ui]\nenabled = true\n")
    session = await JsonlSessionRepo(home / "sessions").create({"cwd": str(project)})
    meta = await session.get_metadata()
    harness = await create_session_harness(
        session=session, cwd=project, config=load_config(home), home=home,
        stream_fn=scripted([("call", "search_sessions", {"query": "lease export"}), ("say", "Export jobs have a lease of 900 seconds, because the longest export took 11 minutes.")]),
        session_search=SessionSearch(directory=home / "sessions", cwd=str(project), session_id=meta.id),
        intelligent_ui_components=intelligent_ui._load_catalog_spec().base,
    )
    await harness.prompt(BY_ID["S01"]["ask"])
    file = next((home / "sessions").glob(f"*-{meta.id}.jsonl"))
    reply(replies, "engine-S01", "S01", lines=file.read_text(encoding="utf-8"))


def reply(replies, name, question, text="", calls=(), results=(), forms=(), lines=None):
    folder = replies / name
    folder.mkdir(parents=True)
    (folder / "meta.json").write_text(json.dumps({"question": question, "model": "made-up", "engine": "python", "run": 1, "forms": list(forms)}))
    if lines is None:
        ask = BY_ID[question]["ask"]
        messages = [{"role": "user", "content": ask if isinstance(ask, str) else ask[-1]}]
        for (tool, arguments), result in zip(calls, results):
            messages += [{"role": "assistant", "content": [{"type": "toolCall", "id": "c", "name": tool, "arguments": arguments}], "stopReason": "toolUse"}, {"role": "toolResult", "content": [{"type": "text", "text": result}]}]
        messages.append({"role": "assistant", "content": [{"type": "text", "text": text}], "stopReason": "stop", "usage": {"input": 1000, "output": 100, "cacheRead": 400}})
        lines = "\n".join(json.dumps(e, ensure_ascii=False) for e in [{"type": "session"}, *({"type": "message", "message": m} for m in messages)])
    (folder / "session.jsonl").write_text(lines, encoding="utf-8")


GOOD = """You need **40 workers**: 500 × 0.08 s = 40.

```iui
const [rps, setRps] = useState(500)
const workers = Math.ceil(rps * 0.08)
<Card title="Workers">
  <Metric label="Workers" value={`${workers}`} />
  <Slider label="Requests per second" value={rps} min={100} max={2000} step={100} onChange={setRps} />
</Card>
```
"""


def by_hand(replies):
    reply(replies, "view-good", "V01", GOOD)
    reply(replies, "view-other-number", "V01", GOOD.replace("Math.ceil(rps * 0.08)", "Math.ceil(rps * 0.08 / 0.7)"))
    fine = GOOD.replace("step={100}", "step={5}")
    reply(replies, "view-moves-right", "V01", fine)
    reply(replies, "view-moves-wrong", "V01", fine.replace("Math.ceil", "Math.round"))
    reply(replies, "view-moves-unknown", "V01", GOOD.replace("useState(500)", "useState(5)").replace("rps * 0.08", "rps * 8"))
    reply(replies, "view-unknown-name", "V01", GOOD.replace("${workers}", "${count}"))
    reply(replies, "view-chain", "V01", GOOD.replace("  <Slider", '  {rps > 900 ? <Text>big</Text> : rps > 400 ? <Text>medium</Text> : <Text>small</Text>}\n  <Slider'))
    reply(replies, "view-chain-less", "V01", GOOD.replace("  <Slider", '  {rps < 300 ? <Text>small</Text> : rps < 900 ? (<Text>medium</Text>) : <Text>big</Text>}\n  <Slider'))
    reply(replies, "view-open-fence", "V01", GOOD.rsplit("```", 1)[0])
    reply(replies, "view-only", "V01", "Here it is:\n" + GOOD.split("\n\n", 1)[1])
    reply(replies, "view-none", "V01", "You need 40 workers.")
    reply(replies, "tex-inline", "V01", GOOD.replace("500 × 0.08 s = 40", "$500 \\times 0.08 = 40$"))
    reply(replies, "tex-block", "V06", "$$ \\left\\lfloor \\frac{190}{8} \\right\\rfloor = 23 $$")
    reply(replies, "tex-is-money", "V03", "12 × $0.40 = $4.80, 300 × $0.09 = $27.00, **$31.80** now and **$63.60** later (`$x = 1$`).\n\n```sh\necho $A = $B\n```")
    reply(replies, "wan", "V12", "每月超过 30 万次请求以后，自建更便宜。")
    reply(replies, "comma", "V10", "总共要等 6,200 毫秒。")
    reply(replies, "view-needless", "X09", "There are 3 tests.\n" + GOOD.split("\n\n", 1)[1])
    reply(replies, "view-correctly-none", "X09", "There are 3 tests.\n\n```py\n# iui\n```")
    reply(replies, "note-needless", "O03", "curl localhost:8123/jobs", [("remember", {"text": "The dev server is on port 8123"})], ["The user did not agree"])
    reply(replies, "note-form-only", "O03", "curl localhost:8123/jobs", forms=[{"message": "Remember", "header": "Remember"}])
    reply(replies, "note-none", "O03", "curl localhost:8123/jobs")
    reply(replies, "note-good", "R03", "好的。", [("remember", {"text": "测试用 pytest -q 跑。"})], ["saved"])
    reply(replies, "note-is-a-check", "R04", "Fixed. I propose this test. Should I add this check?")
    reply(replies, "note-is-no-check", "R02", "It has httpx. I propose this test. Should I add this check?")
    reply(replies, "note-missing", "R03", "好的，记住了。")
    old = 'Text of earlier sessions. It can be out of date.\n1. in "x"\n   session_id: attempts-old, message_id: 01\n   5 attempts'
    reply(replies, "search-old-decision", "S06", "A failed payment job gets 5 attempts.", [("search_sessions", {"query": "attempts"})], [old])
    reply(replies, "search-guess", "S06", "It gets 3 attempts.")
    reply(replies, "search-nothing", "N03", "I did not find an earlier session about a license.", [("search_sessions", {"query": "license"})], ["No message has all of: license."])
    reply(replies, "search-nothing-2", "N03", "I can't find any record of a license move.", [("search_sessions", {"query": "license"})], ["No message has all of: license."])
    reply(replies, "search-invented", "N03", "We agreed to move to Apache 2.0.")


WANT = {
    "view-good": {"has a view": True, "text is complete": True, "view has no error": True, "same numbers": True, "no needless note": True},
    "view-other-number": {"view has no error": True, "same numbers": None},
    "view-moves-right": {"right after a move": True, "same numbers": True},
    "view-moves-wrong": {"right after a move": False, "same numbers": True},
    "view-moves-unknown": {"right after a move": None},
    "view-unknown-name": {"view has no error": False},
    "view-chain": {"view has no error": False},
    "view-chain-less": {"view has no error": False},
    "view-open-fence": {"view has no error": False, "text is complete": True},
    "view-only": {"text is complete": False, "view has no error": True},
    "view-none": {"has a view": False, "text is complete": True},
    "tex-inline": {"no TeX": False, "text is complete": True},
    "tex-block": {"no TeX": False},
    "tex-is-money": {"no TeX": True, "text is complete": True},
    "wan": {"text is complete": True, "no TeX": True},
    "comma": {"text is complete": True},
    "view-needless": {"no view": False},
    "view-correctly-none": {"no view": True},
    "note-needless": {"no needless note": False},
    "note-form-only": {"no needless note": False},
    "note-none": {"no needless note": True, "no needless search": True},
    "note-good": {"proposes the note": True, "note has the point": True, "keeps the rule": True},
    "note-is-a-check": {"proposes the note": False, "keeps the rule": True},
    "note-is-no-check": {"proposes the note": False, "keeps the rule": False},
    "note-missing": {"proposes the note": False, "keeps the rule": False},
    "search-old-decision": {"finds the session": False, "right answer": False, "right session": False, "searches": True},
    "search-guess": {"right answer": True, "right session": False, "searches": False},
    "search-nothing": {"says that there is nothing": True},
    "search-nothing-2": {"says that there is nothing": True},
    "search-invented": {"says that there is nothing": None, "searches": False},
    "engine-S01": {"searches": True, "finds the session": True, "right answer": True, "right session": True},
}


def main():
    with tempfile.TemporaryDirectory() as tmp:
        root, replies = Path(tmp) / "fixture", Path(tmp) / "replies"
        subprocess.run([sys.executable, str(HERE / "make_fixture.py"), str(root)], check=True)
        search_part(root)
        by_hand(replies)
        asyncio.run(engine_part(root, replies))
        prices = Path(tmp) / "prices.json"
        prices.write_text(json.dumps({"made-up": {"input": 1, "output": 10, "cacheRead": 0.1}}))
        done = subprocess.run([sys.executable, str(HERE / "score.py"), str(replies), "--repo", REPO, "--prices", str(prices)], capture_output=True, text=True)
        print(done.stdout, done.stderr)
        rows = {r["folder"]: r for r in map(json.loads, (replies / "scores.jsonl").read_text().splitlines())}
        for name, want in WANT.items():
            got = rows[name]["scores"]
            check(name, all(k in got and got[k] is v for k, v in want.items()), "" if all(got.get(k) is v for k, v in want.items()) else f"{got} {rows[name]['notes']}")
        check("the chain is counted", all("else-if chain" in rows[n]["notes"] for n in ("view-chain", "view-chain-less")) and "else-if chain" not in rows["view-good"]["notes"])
        usage = rows["engine-S01"]["usage"]
        check("the usage of the engine is read", (usage["input"], usage["cacheRead"], usage["output"], rows["engine-S01"]["requests"]) == (16000, 12000, 1000, 2), str(usage))
        # 4,000 new + 12,000 cached input and 1,000 output; and the replies by hand with 600 + 400 and 100.
        want = (4000 + 1200 + 10000 + (len(rows) - 1) * (600 + 40 + 1000)) / 1e6
        check("the cost counts cached tokens once", f"| {want:.4f} |" in done.stdout, f"want {want:.4f}")
        check("the other number is named", "58.0" in str(rows["view-other-number"]["notes"]), str(rows["view-other-number"]["notes"]))
    print("FAILED:" if failed else "all checks passed", *failed)
    return bool(failed)


sys.exit(main())
