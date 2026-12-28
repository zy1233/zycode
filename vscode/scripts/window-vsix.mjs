// Starts an extension package in a real VS Code window and has one short chat in it, on Windows.
// smoke-vsix.mjs speaks to the agent program and never opens the chat view, so it did not see that
// the view of 1.32.0 took no message from the extension and stayed at "Stopped".
// For each engine of the package (`python`, and `rust` when it has pi-rust):
// 1. a new home (a model on a fake server on 127.0.0.1), new user data and a new folder;
// 2. VS Code starts, and "zycode: Open chat" runs from the command palette;
// 3. the view must show "Ready", and after a message it must show the answer of the fake model.
//   node scripts/window-vsix.mjs <folder of VS Code> <file.vsix | zycode.zycode@1.34.0>
// It drives VS Code with the DevTools protocol. No dependencies; Node 22+ (WebSocket).
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";

import { FAKE_ANSWER, fakeModelToml, startFakeModel } from "./fake-model.mjs";

const READY_MS = 90_000;
const ANSWER_MS = 60_000;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Calls `check` until it gives a value that is not `undefined`. */
async function until(check, what, ms) {
  const end = Date.now() + ms;
  for (;;) {
    const value = await check();
    if (value !== undefined) return value;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(500);
  }
}

async function freePort() {
  const server = net.createServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

/** One DevTools connection to the whole browser; `send` takes the session of a page or a frame. */
class DevTools {
  static async connect(port) {
    const url = await until(
      () =>
        fetch(`http://127.0.0.1:${port}/json/version`)
          .then((response) => response.json())
          .then((json) => json.webSocketDebuggerUrl)
          .catch(() => undefined),
      "the DevTools port of VS Code",
      60_000,
    );
    const socket = new WebSocket(url);
    await new Promise((resolve, reject) => {
      socket.onopen = resolve;
      socket.onerror = () => reject(new Error("no DevTools connection"));
    });
    return new DevTools(socket);
  }

  constructor(socket) {
    this.socket = socket;
    this.next = 0;
    this.calls = new Map();
    this.sessions = new Map();
    socket.onmessage = (event) => {
      const message = JSON.parse(event.data);
      const call = this.calls.get(message.id);
      if (!call) return;
      this.calls.delete(message.id);
      if (message.error) call.reject(new Error(message.error.message));
      else call.resolve(message.result);
    };
    socket.onclose = () => {
      for (const call of this.calls.values()) call.reject(new Error("VS Code closed"));
      this.calls.clear();
    };
  }

  send(method, params = {}, sessionId = undefined) {
    const id = ++this.next;
    return new Promise((resolve, reject) => {
      this.calls.set(id, { resolve, reject });
      this.socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
  }

  /** The sessions of the targets that `match` takes (a webview is a target of its own). */
  async attach(match) {
    const { targetInfos } = await this.send("Target.getTargets");
    const found = [];
    for (const { targetId } of targetInfos.filter(match)) {
      if (!this.sessions.has(targetId)) {
        this.sessions.set(targetId, (await this.send("Target.attachToTarget", { targetId, flatten: true })).sessionId);
      }
      found.push(this.sessions.get(targetId));
    }
    return found;
  }

  async evaluate(expression, sessionId) {
    const { result, exceptionDetails } = await this.send("Runtime.evaluate", { expression, returnByValue: true }, sessionId);
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  }

  async key(key, code, sessionId) {
    const event = { key, code: key, windowsVirtualKeyCode: code };
    await this.send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...event }, sessionId);
    await this.send("Input.dispatchKeyEvent", { type: "keyUp", ...event }, sessionId);
  }

  close() {
    this.socket.close();
  }
}

// VS Code puts the page of the extension in the frame `active-frame` of the webview, same origin.
const VIEW = `document.getElementById("active-frame")?.contentDocument`;
const READ_VIEW = `(() => {
  const root = ${VIEW}?.getElementById("root");
  if (!root?.querySelector("textarea")) return null;
  return { status: root.querySelector(".status")?.textContent ?? "", text: root.innerText };
})()`;
const SEND_HELLO = `(() => {
  const page = ${VIEW};
  const input = page.querySelector("#root textarea");
  input.value = "hello window";
  input.dispatchEvent(new page.defaultView.Event("input", { bubbles: true }));
  input.dispatchEvent(new page.defaultView.KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
})()`;

/** What the chat view shows now, with its session; `undefined` when no window has it yet. */
async function readView(tools) {
  for (const session of await tools.attach((target) => target.url.startsWith("vscode-webview://"))) {
    const view = await tools.evaluate(READ_VIEW, session).catch(() => null);
    if (view) return { ...view, session };
  }
  return undefined;
}

async function openChat(tools) {
  const [window] = await until(
    async () => {
      const pages = await tools.attach((target) => target.type === "page" && target.url.includes("workbench"));
      return pages.length > 0 ? pages : undefined;
    },
    "the window of VS Code",
    60_000,
  );
  // The first keys can come before the window takes them, so this repeats until the view is there.
  return until(
    async () => {
      const ready = await tools.evaluate(`document.querySelector(".monaco-workbench .statusbar") !== null`, window);
      if (!ready) return undefined;
      await tools.key("Escape", 27, window);
      await tools.key("F1", 112, window);
      await sleep(1000);
      await tools.send("Input.insertText", { text: "zycode: Open chat" }, window);
      await sleep(1500);
      await tools.key("Enter", 13, window);
      for (let i = 0; i < 10; i++) {
        const view = await readView(tools);
        if (view) return view;
        await sleep(1000);
      }
      return undefined;
    },
    "the chat view",
    READY_MS,
  );
}

function zycodeLog(userData) {
  const logs = path.join(userData, "logs");
  if (!existsSync(logs)) return "(no log)";
  const files = readdirSync(logs, { recursive: true }).filter((file) => /zycode\.log$/.test(String(file)));
  return files.map((file) => readFileSync(path.join(logs, String(file)), "utf8")).join("\n") || "(no log)";
}

async function chatWith(engine, { program, extensions, dir }) {
  const root = path.join(dir, engine);
  const home = path.join(root, "home");
  const userData = path.join(root, "user-data");
  const project = path.join(root, "project");
  for (const folder of [home, path.join(userData, "User"), project]) mkdirSync(folder, { recursive: true });
  const model = await startFakeModel();
  writeFileSync(path.join(home, "agent.toml"), fakeModelToml(model.port));
  writeFileSync(
    path.join(userData, "User", "settings.json"),
    JSON.stringify({
      "zycode.engine": engine,
      "security.workspace.trust.enabled": false,
      "workbench.startupEditor": "none",
      "update.mode": "none",
      "extensions.autoUpdate": false,
      "telemetry.telemetryLevel": "off",
    }),
  );
  const port = await freePort();
  const args = [`--remote-debugging-port=${port}`, `--user-data-dir=${userData}`, `--extensions-dir=${extensions}`, "--skip-welcome", "--skip-release-notes", "--disable-gpu", project];
  const child = spawn(program, args, { env: { ...process.env, ZYCODE_HOME: home, PI_HOME: home, SMOKE_API_KEY: "not-a-key" }, stdio: "ignore" });
  let tools;
  let view;
  try {
    tools = await DevTools.connect(port);
    view = await openChat(tools);
    await until(async () => ((view = (await readView(tools)) ?? view).status === "Ready" ? true : undefined), 'the status "Ready"', READY_MS);
    await tools.evaluate(SEND_HELLO, view.session);
    await until(async () => ((view = (await readView(tools)) ?? view).text.includes(FAKE_ANSWER) ? true : undefined), "the answer in the view", ANSWER_MS);
    console.log(`${engine}: the chat view shows "Ready" and the answer`);
  } catch (error) {
    throw new Error(`${engine}: ${error.message}\nThe view shows: ${JSON.stringify(view?.text ?? null)}\nThe log of the extension:\n${zycodeLog(userData)}`, { cause: error });
  } finally {
    tools?.close();
    try {
      execFileSync("taskkill", ["/T", "/F", "/PID", String(child.pid)], { stdio: "ignore" });
    } catch {
      // It has ended.
    }
    model.close();
  }
}

async function main([folder, extension]) {
  if (!folder || !extension) throw new Error("usage: node scripts/window-vsix.mjs <folder of VS Code> <file.vsix | zycode.zycode@version>");
  if (process.platform !== "win32") throw new Error("this check runs on Windows only");
  const dir = mkdtempSync(path.join(tmpdir(), "zycode-window-"));
  try {
    const extensions = path.join(dir, "extensions");
    const install = [`--extensions-dir=${extensions}`, `--user-data-dir=${path.join(dir, "install")}`, "--install-extension", extension];
    execFileSync("cmd.exe", ["/d", "/c", path.join(folder, "bin", "code.cmd"), ...install], { stdio: "inherit" });
    const installed = readdirSync(extensions).find((name) => name.startsWith("zycode.zycode-"));
    if (!installed) throw new Error(`${extension} was not installed`);
    const engines = ["python", ...(existsSync(path.join(extensions, installed, "bin", "pi-rust.exe")) ? ["rust"] : [])];
    console.log(`${installed}: ${engines.join(", ")}`);
    for (const engine of engines) await chatWith(engine, { program: path.join(folder, "Code.exe"), extensions, dir });
  } finally {
    // A program of the window can hold a file for a moment more.
    rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
  }
}

main(process.argv.slice(2)).then(
  () => process.exit(0),
  (error) => {
    console.error(error instanceof Error ? error.message : error);
    process.exit(1);
  },
);
