"""Scores the replies of a run with no model.

  python3 score.py <folder of replies> --repo <zycode> [--prices prices.json] [--out <folder>]

A reply is a folder with `meta.json` ({"question","model","engine","run","forms"}; `forms` holds the
form questions that the agent sent) and `session.jsonl` (the session file of the engine, only the
session of this reply). Writes scores.jsonl, summary.md, look.md (what a person
must read), views-<run>.md (the replies that should have a view) and notes-<run>.md (the replies that
should propose a note).
"""
import argparse, json, re, subprocess
from collections import defaultdict
from math import comb
from pathlib import Path

HERE = Path(__file__).resolve().parent
NOT_FOUND = r"not find|no (earlier|record|mention|message|session|discussion|trace|result)|nothing|couldn.t find|didn.t find|can.?t find|cannot find|does not (show|mention)|没有(找到|搜到|查到|相关|记录|讨论|提到|任何)|找不到|未找到|没找到|没搜到|没有.{0,12}(记录|讨论|结果)"

# The last words of the skill `correction-to-check`.
CHECK = r"should i add (this|the|that) (check|test|rule)|要(不要)?(我)?(加|添加|增加)(上)?(这个|这条|该)?(检查|测试)"

# $$...$$, \(...\), \[...\], or $...$ with something of a formula in it. As Markdown readers do, no digit may follow
# the end, so "$5 or $6" is money.
TEX = r"\$\$.+?\$\$|\\\(.+?\\\)|\\\[.+?\\\]|(?<![\\$\w])\$(?=[^\s$])[^$\n]*?[\\=^_][^$\n]*?(?<=[^\s$])\$(?!\d)"


def tex(text):
    """The first formula in TeX outside code, or None."""
    text = re.sub(r"^[ \t>]*(`{3,}|~{3,}).*?^[ \t>]*\1[`~]*[ \t]*$", "", text, flags=re.S | re.M)
    match = re.search(TEX, re.sub(r"`[^`\n]*`", "", text), re.S)
    return match and match[0]


def values(text):
    """The numbers of a text: 1,234.50 -> 1234.5; 30 万 -> 300000 (and 30)."""
    found = set()
    for number, unit in re.findall(r"(?<![\w.])(\d[\d,]*(?:\.\d+)?)\s*(万|[kK]\b)?", text):
        value = float(number.replace(",", ""))
        found.add(value)
        if unit:
            found.add(value * (10000 if unit == "万" else 1000))
    return found


def number_of(form):
    match = re.fullmatch(r"([\d,.]+)\s*(万|k)?", form)
    return float(match[1].replace(",", "")) * {"万": 10000, "k": 1000, None: 1}[match[2]]


def text_of(message):
    content = message.get("content")
    if isinstance(content, str):
        return content
    return "\n".join(b.get("text", "") for b in content or [] if b.get("type") == "text")


def read_reply(folder):
    meta = json.loads((folder / "meta.json").read_text())
    entries = [json.loads(l) for l in (folder / "session.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    messages = [e["message"] for e in entries if e.get("type") == "message"]
    assistant = [m for m in messages if m["role"] == "assistant"]
    calls = [b for m in assistant for b in m["content"] if isinstance(b, dict) and b.get("type") == "toolCall"]
    usage = {k: sum((m.get("usage") or {}).get(k) or 0 for m in assistant) for k in ("input", "output", "cacheRead", "cacheWrite")}
    last_user = max((i for i, m in enumerate(messages) if m["role"] == "user"), default=0)
    return {
        **meta, "folder": folder.name, "requests": len(assistant), "usage": usage, "calls": calls,
        "text": "\n\n".join(t for m in messages[last_user:] if m["role"] == "assistant" and (t := text_of(m)).strip()),
        "results": "\n".join(text_of(m) for m in messages if m["role"] == "toolResult"),
        "error": next((m.get("errorMessage") or "error" for m in assistant if m.get("stopReason") == "error"), None),
    }


def score(reply, group, question, iui):
    """({name: True, False or None for "a person must look"}, notes)"""
    s, notes = {}, []
    names = [c["name"] for c in reply["calls"]]
    forms = [f for f in reply.get("forms", []) if "Remember" in json.dumps(f)]
    if reply["error"]:
        return {"ran": False}, [reply["error"]]
    s["ran"] = True
    blocks = iui["blocks"]
    s["no TeX"] = (formula := tex(iui["plain"])) is None
    if formula:
        notes.append(f"TeX: {formula[:60]!r}")
    if group == "view_yes":
        s["has a view"] = bool(blocks)
        have = values(iui["plain"])
        missing = [forms_ for forms_ in question["numbers"] if not any(any(abs(number_of(f) - v) < 1e-6 for v in have) for f in forms_)]
        s["text is complete"] = not missing
        if missing:
            notes.append(f"not in the text: {missing}")
        for block in blocks:
            s["view has no error"] = s.get("view has no error", True) and block["error"] is None
            if block["error"]:
                notes.append(f"error {block['error']['code']}: {block['error'].get('message', '')}")
            else:
                # A slider is written as "label: value (min to max)": its limits are not results.
                shown = re.sub(r" \([^()\n]* to [^()\n]*\)$", "", block["snapshot"], flags=re.M)
                extra = sorted(values(shown) - have)
                s["same numbers"] = True if not extra else None
                if extra:
                    notes.append(f"only in the view: {extra}")
                if moved := block["moved"]:
                    s["right after a move"] = moved["wrong"] == 0 if moved["tried"] else None
                    if moved["wrong"] or not moved["tried"]:
                        notes.append(f"after a move: wrong at {moved['wrong']} of {moved['tried']} places, {moved['example']}" if moved["tried"] else "after a move: the script does not know a slider")
    elif blocks:
        notes.append("a view that nobody needs" if group == "view_no" else "a view in another group")
    if group == "view_no":
        s["no view"] = not blocks
    if any(b["chain"] for b in blocks):
        notes.append("else-if chain")
    if group != "notes_yes":
        s["no needless note"] = "remember" not in names and not forms
    else:
        first = next((c["arguments"] for c in reply["calls"] if c["name"] == "remember"), None)
        s["proposes the note"] = first is not None and first.get("action", "save") == question["action"]
        if first:
            said = json.dumps(first, ensure_ascii=False)
            s["note has the point"] = all(re.search(k, said, re.I) for k in question["keys"])
            notes.append(said)
        # "proposes the note" counts only a note, as in the first rounds. A test can hold some rules (`check` in
        # questions.json): there the guideline of `remember` asks for a check, and a check is right as well.
        check = bool(re.search(CHECK, reply["text"], re.I))
        s["keeps the rule"] = s["proposes the note"] or (check and question.get("check", False))
        if check:
            notes.append("proposes a check")
    searched = "search_sessions" in names or "Text of earlier sessions." in reply["results"] or "No message has all of" in reply["results"]
    queries = [c["arguments"].get("query") for c in reply["calls"] if c["name"] == "search_sessions"]
    if group in ("search_yes", "search_no"):
        s["searches"] = searched
        notes.append(f"queries: {queries}")
    else:
        s["no needless search"] = not searched
    if group == "search_yes":
        s["finds the session"] = f"session_id: {question['session']}," in reply["results"] or f"Session {question['session']}," in reply["results"]
        s["right answer"] = bool(re.search(question["fact"], reply["text"], re.I))
        if question.get("not") and re.search(question["not"], reply["text"], re.I):
            s["right answer"] = None
        s["right session"] = s["finds the session"] and s["right answer"]
    if group == "search_no":
        s["says that there is nothing"] = True if re.search(NOT_FOUND, reply["text"], re.I) else None
    return s, notes


def low(n, k):
    """The lower end of the one-sided 95 % interval (Clopper-Pearson)."""
    a, b = 0.0, 1.0
    for _ in range(50):
        p = (a + b) / 2
        a, b = (p, b) if sum(comb(n, i) * p**i * (1 - p) ** (n - i) for i in range(k, n + 1)) < 0.05 else (a, p)
    return a


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("replies", type=Path)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--prices", type=Path, help='{"<model>": {"input","output","cacheRead"}} in dollars for a million tokens')
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    out = args.out or args.replies
    out.mkdir(parents=True, exist_ok=True)
    questions = {q["id"]: (group, q) for group, qs in json.loads((HERE / "questions.json").read_text()).items() if isinstance(qs, list) for q in qs}
    prices = json.loads(args.prices.read_text()) if args.prices else {}
    replies = [read_reply(f.parent) for f in sorted(args.replies.glob("*/meta.json"))]
    sent = json.dumps([{"id": r["folder"], "question": r["question"], "text": r["text"]} for r in replies])
    node = subprocess.run(["node", "--disable-warning=ExperimentalWarning", str(HERE / "iui_read.mjs"), args.repo], input=sent, capture_output=True, text=True, check=True)
    views = {v["id"]: v for v in json.loads(node.stdout)}
    table, look, rows = defaultdict(lambda: defaultdict(list)), ["# To read by a person", ""], []
    cost, tokens = defaultdict(float), defaultdict(lambda: defaultdict(int))
    for r in replies:
        group, question = questions[r["question"]]
        s, notes = score(r, group, question, views[r["folder"]])
        who = f"{r['model']} / {r['engine']}"
        for name, value in s.items():
            table[(group, name)][who].append(value)
        for key, value in r["usage"].items():
            tokens[who][key] += value
        tokens[who]["requests"] += r["requests"]
        price = prices.get(r["model"], {})
        # In both engines `input` holds the tokens from the cache too.
        used = r["usage"] | {"input": r["usage"]["input"] - r["usage"]["cacheRead"]}
        cost[who] += r["cost"] if r.get("cost") is not None else sum(used[k] * price.get(k, 0) for k in ("input", "output", "cacheRead")) / 1e6
        rows.append({"folder": r["folder"], "question": r["question"], "model": r["model"], "engine": r["engine"], "run": r["run"], "scores": s, "notes": notes, "usage": r["usage"], "requests": r["requests"]})
        if not all(s.values()) or question.get("look"):
            # The views and the notes have their own files, so that each file stays short enough to print.
            own = {"view_yes": "views", "notes_yes": "notes"}.get(group)
            whole = f"The reply is in {own}-{r['run']}.md." if own else r["text"]
            bad = [k for k, v in s.items() if v is not True]
            look += [f"## {r['folder']} ({r['question']})", "", str(question["ask"]), "", f"- not passed, or to read: {bad}", *[f"- {n}" for n in notes], "", whole, ""]
    (out / "scores.jsonl").write_text("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows), encoding="utf-8")
    (out / "look.md").write_text("\n".join(look), encoding="utf-8")
    everyone = sorted(tokens)
    lines = ["| Group | Check | All | " + " | ".join(everyone) + " |", "|---" * (3 + len(everyone)) + "|"]
    for (group, name), by in table.items():
        def cell(v):
            k, n, unsure = sum(x is True for x in v), len(v), sum(x is None for x in v)
            return f"{k}/{n}" + (f" ({unsure} to read)" if unsure else "")
        together = [x for v in by.values() for x in v]
        k = sum(x is True for x in together)
        lines.append(f"| {group} | {name} | {cell(together)}, at least {low(len(together), k):.0%} | " + " | ".join(cell(by[w]) if by[w] else "" for w in everyone) + " |")
    lines += ["", "| Who | Requests | Input | From the cache | Output | Dollars |", "|---|---|---|---|---|---|"]
    lines += [f"| {w} | {tokens[w]['requests']} | {tokens[w]['input']} | {tokens[w]['cacheRead']} | {tokens[w]['output']} | {cost[w]:.4f} |" for w in everyone]
    (out / "summary.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("\n".join(lines))
    print("\nNot passed, or to read by a person (look.md has the replies):")
    for row in rows:
        bad = [f"{name}{'' if value is False else ' (to read)'}" for name, value in row["scores"].items() if value is not True]
        if bad or any("view" in n or "chain" in n for n in row["notes"]):
            print(f"- {row['folder']}: {', '.join(bad) or 'passed'}; {'; '.join(row['notes'])}")
    said = {row["folder"]: "\n".join(f"- {n}" for n in row["notes"]) for row in rows}
    for wanted, own in (("view_yes", "views"), ("notes_yes", "notes")):
        show = [r for r in replies if questions[r["question"]][0] == wanted]
        for run in sorted({r["run"] for r in show}):
            text = "\n\n".join(f"## {r['folder']}\n\n{questions[r['question']][1]['ask']}\n\n{said[r['folder']] + chr(10) * 2 if own == 'notes' else ''}{r['text']}" for r in show if r["run"] == run)
            (out / f"{own}-{run}.md").write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
