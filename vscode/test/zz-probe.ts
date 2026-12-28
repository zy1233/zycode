import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import http from "node:http";
import { ChatController } from "../src/core/chat-controller.js";
import { TestHost } from "./helpers.js";

const ext = process.argv[2]!;
const raw = (v: unknown) => `data: ${JSON.stringify(v)}\n\n`;
const server = http.createServer((req, res) => { req.resume(); req.on("end", () => {
  const base = { id: "c", object: "chat.completion.chunk", created: 0, model: "m" };
  res.writeHead(200, { "Content-Type": "text/event-stream", Connection: "close" });
  res.write(raw({ ...base, choices: [{ index: 0, delta: { role: "assistant", content: "SMOKE" }, finish_reason: null }] }));
  res.write(raw({ ...base, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] }));
  res.end("data: [DONE]\n\n"); }); });
await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
const port = (server.address() as { port: number }).port;
const model = `[model]\nprovider = "openai"\nid = "m"\nbase_url = "http://127.0.0.1:${port}/v1"\napi_key_env = "K"\n`;
const homes: Record<string, string | null> = {
  empty: null, plain: model, approve: `permission = "always-approve"\n${model}`,
  all: `${model}\n[mcp_apps]\nenabled = true\n[intelligent_ui]\nenabled = true\n[memory]\nsearch_sessions = true\n[codemode]\nenabled = true\n[swarm]\nenabled = true\n`,
};
process.env.K = "x";
for (const engine of ["python", "rust"] as const) for (const [name, toml] of Object.entries(homes)) {
  const home = mkdtempSync(path.join(tmpdir(), "zh-"));
  const proj = path.join(home, "项目 a"); mkdirSync(proj);
  if (toml !== null) writeFileSync(path.join(home, "agent.toml"), toml);
  Object.assign(process.env, { ZYCODE_HOME: home, PI_HOME: home });
  const host = new TestHost({ settings: { agentPath: "", agentArgs: [], engine }, extensionPath: ext, folder: proj, pin: "1.11.0" });
  const c = new ChatController(host);
  const t = Date.now();
  await c.start();
  const ms = Date.now() - t;
  let turn = "";
  if (c.currentStatus === "ready") {
    await c.send("hi");
    const end = Date.now() + 20000;
    while (c.currentStatus !== "ready" && Date.now() < end) await new Promise((r) => setTimeout(r, 50));
    turn = JSON.stringify(c.transcript()).includes("SMOKE") ? "answer ok" : JSON.stringify(c.transcript()).slice(0, 500);
  }
  const before = c.stateMessage();
  const t2 = Date.now(); await c.stop();
  console.log(JSON.stringify({ engine, name, ms, status: before.status, detail: before.detail, turn, stopMs: Date.now() - t2, log: host.log.lines }));
}
server.close(); process.exit(0);
