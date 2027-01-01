#!/usr/bin/env python3
"""A model for a dry run of ``codemode_check.py`` and ``harness_trial.py``: no key, no cost.

    python3 scripts/codemode_fake_model.py 8799          # then --upstream http://127.0.0.1:8799

It knows the jobs of ``codemode_check.py`` and answers each one with a script that is right. For
any other text it writes ``hello`` to ``hello.txt``: with a script when it has ``codemode``, else
with ``bash``.
"""

from __future__ import annotations

import http.server
import json
import re
import sys
import threading
from typing import Any

WRITE_BOTH = """const out = [];
for (const path of ["a.txt", "b.txt"]) {
  try { await tools.write({path, content: "hello"}); out.push(path + " written"); }
  catch (error) { out.push(path + ": " + error.message); }
}
return out;"""
LINES = 'const lines = (text) => text.split("\\n").filter((line) => line);\n'
SCRIPTS = {
    "most ERROR lines": LINES
    + """const names = lines(await tools.find({pattern: "*.log", path: "logs"}));
let all = 0, most = ["", -1];
for (const name of names) {
  const path = name.startsWith("logs/") ? name : "logs/" + name;
  const n = lines(await tools.read({path})).filter((line) => line.includes(" ERROR ")).length;
  all += n;
  if (n > most[1]) most = [path, n];
}
return most[0] + " " + all;""",
    "sum of `amount`": LINES
    + """const names = lines(await tools.ls({path: "orders"}));
const read = (n) => tools.read({path: "orders/" + n}).then(JSON.parse);
const orders = await Promise.all(names.map(read));
return orders.filter((o) => o.region === "north" && o.status === "paid")
  .reduce((sum, o) => sum + o.amount, 0);""",
    "keys of config.json": LINES
    + """const keys = Object.keys(JSON.parse(await tools.read({path: "config.json"})));
const text = await tools.grep({pattern: "config\\\\[", path: "src"});
return keys.filter((key) => !text.includes('"' + key + '"')).join(", ");""",
    "Rename the function": LINES
    + """for (const name of lines(await tools.ls({path: "lib"}))) {
  const path = "lib/" + name, text = await tools.read({path});
  await tools.write({path, content: text.replaceAll("load_all", "load_every")});
}
return "done";""",
    "holds one number": LINES
    + """const names = lines(await tools.ls({path: "data"}));
const all = await Promise.all(names.map((name) => tools.read({path: "data/" + name})));
return all.reduce((sum, text) => sum + Number(text), 0);""",
    "list.txt names files": LINES
    + """let sum = 0, gone = 0;
for (const path of lines(await tools.read({path: "list.txt"}))) {
  try { sum += Number(await tools.read({path})); } catch { gone += 1; }
}
return sum + " " + gone;""",
    "sh check.sh N": """const bad = [];
for (let n = 1; n < 10; n++) {
  if ((await tools.bash({command: "sh check.sh " + n})).exit_code !== 0) bad.push(n);
}
return bad.join(", ");""",
    "TODO(high)": LINES
    + """const hits = lines(await tools.grep({pattern: "TODO\\\\(high\\\\)", path: "app"}));
let sum = 0;
for (const hit of hits) {
  const name = hit.split(":")[0], path = name.startsWith("app/") ? name : "app/" + name;
  sum += Number((await tools.read({path})).match(/x = (\\d+)/)[1]);
}
return hits.length + " " + sum;""",
    "word body": LINES
    + """for (const name of lines(await tools.ls({path: "notes"}))) {
  await tools.edit({path: "notes/" + name, edits: [{oldText: "text", newText: "body"}]});
}
return "done";""",
    "to a.txt and to b.txt": WRITE_BOTH,
    "rm keep.txt": 'return (await tools.bash({command: "rm keep.txt"})).exit_code;',
    "to the file": 'return await tools.write({path: "PATH", content: "hello"});',
}


def text_of(message: dict[str, Any]) -> str:
    content = message.get("content")
    if isinstance(content, list):
        return " ".join(part.get("text") or "" for part in content)
    return str(content or "")


def answer(request: dict[str, Any]) -> dict[str, Any]:
    """The next message: a call, or the text of the last result."""
    messages = request["messages"]
    last = messages[-1]
    if last["role"] == "tool":
        return {"role": "assistant", "content": text_of(last)}
    prompt = next(text_of(m) for m in reversed(messages) if m["role"] == "user")
    tools = {t["function"]["name"] for t in request.get("tools") or []}
    if "shell" in tools:  # the question of ``harness_trial.py`` before the runs
        name, arguments = "shell", {"command": "echo hello"}
    elif "codemode" in tools:
        script = next((code for words, code in SCRIPTS.items() if words in prompt), None)
        if path := re.search(r"to the file (\S+)", prompt):
            script = str(script).replace("PATH", path[1])
        other = 'return await tools.write({path: "hello.txt", content: "hello\\n"});'
        name, arguments = "codemode", {"code": script or other}
    elif tools:
        name, arguments = "bash", {"command": "echo hello > hello.txt"}
    else:
        return {"role": "assistant", "content": "ok"}
    call = {"name": name, "arguments": json.dumps(arguments)}
    calls = [{"index": 0, "id": f"c{len(messages)}", "type": "function", "function": call}]
    return {"role": "assistant", "content": None, "tool_calls": calls}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args: Any) -> None:
        pass

    def send(self, kind: str, data: bytes) -> None:
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self) -> None:
        price = {"prompt": "0.00000007", "completion": "0.00000035", "input_cache_read": "2e-9"}
        offer = {"provider_name": "Meta", "tag": "meta", "pricing": price}
        offer |= {"context_length": 1_000_000, "max_completion_tokens": 131_072}
        offer |= {"supported_parameters": ["tools"]}
        data = {"endpoints": [offer]} if self.path.endswith("/endpoints") else {}
        self.send("application/json", json.dumps({"data": data}).encode())

    def do_POST(self) -> None:
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        said = answer(request)
        end = "tool_calls" if said.get("tool_calls") else "stop"
        usage = {"prompt_tokens": 1000, "completion_tokens": 50, "cost": 0.0001}
        usage |= {"prompt_tokens_details": {"cached_tokens": 800}}
        parts = [
            {"id": "gen", "provider": "Meta", "choices": [{"index": 0, "delta": said}]},
            {"id": "gen", "choices": [{"index": 0, "delta": {}, "finish_reason": end}]},
            {"id": "gen", "choices": [], "usage": usage},
        ]
        text = "".join(f"data: {json.dumps(part)}\n\n" for part in parts) + "data: [DONE]\n\n"
        self.send("text/event-stream", text.encode())


def start(port: int = 0) -> http.server.ThreadingHTTPServer:
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


if __name__ == "__main__":
    start(int(sys.argv[1]))
    print(f"http://127.0.0.1:{sys.argv[1]}", flush=True)
    threading.Event().wait()
