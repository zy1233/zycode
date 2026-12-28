import { spawn, execSync } from "node:child_process";
import { mkdirSync, writeFileSync, readdirSync, readFileSync, statSync } from "node:fs";
import http from "node:http";
import path from "node:path";
import { chromium } from "playwright-core";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const raw = (v) => `data: ${JSON.stringify(v)}\n\n`;
const server = http.createServer((q, s) => { q.resume(); q.on("end", () => {
  const b = { id: "c", object: "chat.completion.chunk", created: 0, model: "m" };
  s.writeHead(200, { "Content-Type": "text/event-stream", Connection: "close" });
  s.write(raw({ ...b, choices: [{ index: 0, delta: { role: "assistant", content: "SMOKE-ANSWER" }, finish_reason: null }] }));
  s.write(raw({ ...b, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })); s.end("data: [DONE]\n\n"); }); });
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const model = `[model]\nprovider = "openai"\nid = "m"\nbase_url = "http://127.0.0.1:${server.address().port}/v1"\napi_key_env = "K"\n`;
mkdirSync("C:\\shots", { recursive: true });
const walk = (d) => readdirSync(d).flatMap((f) => { const p = path.join(d, f); return statSync(p).isDirectory() ? walk(p) : [p]; });
let port = 9300;
for (const [name, engine, toml, ext = "C:\\ext"] of [["up", "python", model], ["up", "python", model]]) {
  const root = `C:\\t-${name}`, home = `${root}\\home`, ud = `${root}\\ud`, proj = `${root}\\proj`;
  for (const d of [home, `${ud}\\User`, proj]) mkdirSync(d, { recursive: true });
  if (toml) writeFileSync(`${home}\\agent.toml`, toml);
  writeFileSync(`${ud}\\User\\settings.json`, JSON.stringify({ "zycode.agentsWindow.enabled": true, "zycode.engine": engine, "security.workspace.trust.enabled": false, "workbench.startupEditor": "none", "chat.disableAIFeatures": true, "update.mode": "none", "extensions.autoUpdate": false }));
  port++;
  spawn("C:\\vsc\\Code.exe", [`--remote-debugging-port=${port}`, `--user-data-dir=${ud}`, `--extensions-dir=${ext}`, "--disable-workspace-trust", "--skip-welcome", "--skip-release-notes", "--disable-gpu", proj], { env: { ...process.env, ZYCODE_HOME: home, PI_HOME: home, K: "x" }, stdio: "ignore" });
  try {
    let browser; for (let i = 0; i < 40 && !browser; i++) { await sleep(1000); browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`).catch(() => undefined); }
    let page; for (let i = 0; i < 30 && !page; i++) { page = browser.contexts().flatMap((c) => c.pages()).find((p) => p.url().includes("workbench")); await sleep(500); }
    page.on("console", (m) => { if (m.type() === "error") console.log(`[${name} console] ${m.text().slice(0, 400)}`); });
    await page.waitForSelector(".monaco-workbench", { timeout: 60000 });
    await sleep(5000);
    const cmd = async (text) => { await page.keyboard.press("F1"); await sleep(800); await page.keyboard.type(text); await sleep(1500); await page.keyboard.press("Enter"); };
    await cmd("zycode: Open chat"); await sleep(12000);
    await page.screenshot({ path: `C:\\shots\\${name}-1.png` });
    const dump = async () => { for (const f of page.frames()) { const t = await f.evaluate(() => { const r = document.getElementById("root"); return r ? `parent=${String(window.parent)} own=${Object.hasOwn(window, 'parent')} same=${window.parent === window} origin=${location.origin} status=${r.innerText}` : undefined; }).catch(() => undefined); if (t) console.log(`[${name} view] ${JSON.stringify(t.slice(0, 1500))}`); } };
    await dump();
    for (const f of page.frames()) { const t = f.locator("#root textarea"); if (await t.count().catch(() => 0)) { await t.first().fill("hello"); await t.first().press("Enter"); } } await sleep(6000);
    await page.screenshot({ path: `C:\\shots\\${name}-2.png` }); await dump();
    await cmd("zycode: Restart"); await sleep(8000);
    await page.screenshot({ path: `C:\\shots\\${name}-3.png` }); await dump();
  } catch (e) { console.log(name, "FAILED", e); }
  try { execSync("taskkill /F /T /IM Code.exe", { stdio: "ignore" }); } catch {}
  await sleep(1000);
  for (const f of walk(`${ud}\\logs`)) if (/zycode|exthost\.log|renderer\.log/i.test(f)) console.log(`===== ${f}\n${readFileSync(f, "utf8").slice(-5000)}`);
  if (port === 9301) console.log(execSync('C:\\vsc\\bin\\code.cmd --extensions-dir C:\\ext --user-data-dir C:\\t-up\\ud --install-extension zycode.zycode@1.30.0 & C:\\vsc\\bin\\code.cmd --extensions-dir C:\\ext --user-data-dir C:\\t-up\\ud --list-extensions --show-versions', { encoding: "utf8" }), readFileSync("C:\\ext\\extensions.json", "utf8").match(/"pinned":\w+/g));
}
server.close(); process.exit(0);
