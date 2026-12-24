// Runs `src/mcp_apps.js` (the host page of an MCP App) with a small stand-in for the browser.
// `tests/mcp_apps.rs` starts it with node: `node mcp_app_host_test.mjs <mcp_apps.js>`.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const source = readFileSync(process.argv[2], "utf8");
const APP = "http://127.0.0.1:2";

/** One host page: `nsh` is the desktop app's bridge, `embedded` a frame in VS Code, `rpc` answers the engine's requests. */
function open({ nsh = true, embedded = false, rpc = async () => ({ result: "ok" }), confirm = () => true } = {}) {
  const toApp = [];
  const toNative = [];
  const opened = [];
  const listeners = [];
  const appWindow = { postMessage: (message, origin) => toApp.push({ message, origin }) };
  const frame = { contentWindow: appWindow, style: {}, src: "" };
  const config = {
    key: "k", embedded, rpcPath: "/k/rpc", appOrigin: APP, appUrl: `${APP}/page/`,
    protocolVersion: "2026-01-26", hostInfo: { name: "zycode", version: "1" },
    hostContext: { theme: "light" }, arguments: { title: "a" },
    result: { content: [{ type: "text", text: "hi" }] },
  };
  const window = {
    addEventListener: (_type, listener) => listeners.push(listener),
    confirm,
    open: (url) => opened.push(url),
  };
  const parent = { postMessage: (text) => toNative.push(JSON.parse(text)) };
  if (embedded) window.parent = parent;
  else if (nsh) window.nsh = { postMessage: (text) => toNative.push(JSON.parse(text)) };
  const document = {
    getElementById: (id) => (id === "app" ? frame : { textContent: JSON.stringify(config) }),
  };
  const fetch = async (path, request) => {
    assert.equal(path, "/k/rpc");
    const body = await rpc(JSON.parse(request.body));
    return { ok: true, json: async () => body };
  };
  vm.runInNewContext(source, { window, document, fetch, URL, JSON, Map, Number, Math, String, Object });
  const say = (data, { source: from = appWindow, origin = APP } = {}) =>
    listeners.forEach((listener) => listener({ data: { jsonrpc: "2.0", ...data }, source: from, origin }));
  const tell = (data, source = parent) =>
    listeners.forEach((listener) => listener({ data, source, origin: "vscode-webview://x" }));
  const settle = () => new Promise((resolve) => setTimeout(resolve, 5));
  return { window, frame, toApp, toNative, opened, say, tell, settle, appWindow };
}

const plain = (value) => JSON.parse(JSON.stringify(value));

// The handshake: capabilities, then the arguments and the result, once.
{
  const page = open();
  assert.equal(page.frame.src, `${APP}/page/`);
  page.say({ id: 1, method: "ui/initialize", params: {} });
  const { message, origin } = plain(page.toApp[0]);
  assert.equal(origin, APP);
  assert.equal(message.result.protocolVersion, "2026-01-26");
  assert.deepEqual(Object.keys(message.result.hostCapabilities).sort(), [
    "logging", "openLinks", "serverResources", "serverTools",
  ]);
  assert.equal(message.result.hostContext.theme, "light");
  page.say({ method: "ui/notifications/initialized" });
  page.say({ method: "ui/notifications/initialized" });
  assert.deepEqual(plain(page.toApp.slice(1).map((m) => m.message)), [
    { jsonrpc: "2.0", method: "ui/notifications/tool-input", params: { arguments: { title: "a" } } },
    { jsonrpc: "2.0", method: "ui/notifications/tool-result", params: { content: [{ type: "text", text: "hi" }] } },
  ]);
  page.window.zycodeAppHost.setTheme("dark");
  page.window.zycodeAppHost.setTheme("red");
  assert.equal(page.toApp.length, 4);
  assert.deepEqual(plain(page.toApp[3].message.params), { theme: "dark" });
}

// Another window, another origin, or no JSON-RPC message: no answer.
{
  const page = open();
  page.say({ id: 1, method: "ping" }, { origin: "https://evil.example" });
  page.say({ id: 1, method: "ping" }, { source: {} });
  page.say({ id: 1, method: "ping", jsonrpc: "1.0" });
  page.say({ id: { a: 1 }, method: "ping" });
  assert.equal(page.toApp.length, 0);
}

// Tool calls and resources go to the engine; what this host lacks is refused.
{
  const asked = [];
  const page = open({
    rpc: async (request) => {
      asked.push(request);
      return request.method === "tools/call"
        ? { result: { content: [] } }
        : { error: { code: -32000, message: "User denied permission" } };
    },
  });
  page.say({ id: 1, method: "tools/call", params: { name: "refresh", arguments: { n: 1 } } });
  page.say({ id: "b", method: "resources/read", params: { uri: "ui://x" } });
  await page.settle();
  assert.deepEqual(asked, [
    { method: "tools/call", params: { name: "refresh", arguments: { n: 1 } } },
    { method: "resources/read", params: { uri: "ui://x" } },
  ]);
  assert.deepEqual(plain(page.toApp.map((m) => m.message)), [
    { jsonrpc: "2.0", id: 1, result: { content: [] } },
    { jsonrpc: "2.0", id: "b", error: { code: -32000, message: "User denied permission" } },
  ]);
  for (const method of ["ui/message", "ui/update-model-context", "sampling/createMessage"]) {
    page.say({ id: 9, method, params: {} });
    assert.equal(page.toApp.at(-1).message.error.code, -32601, method);
  }
  assert.equal(asked.length, 2);
}

// A link opens only after the user's yes: in the desktop app, and in a browser.
{
  const page = open();
  page.say({ id: 1, method: "ui/open-link", params: { url: "javascript:alert(1)" } });
  assert.equal(page.toApp.at(-1).message.error.code, -32602);
  assert.equal(page.toNative.length, 0);
  page.say({ id: 2, method: "ui/open-link", params: { url: "https://example.com/a" } });
  assert.deepEqual(page.toNative, [{ key: "k", type: "open-link", link: 1, url: "https://example.com/a" }]);
  assert.equal(page.toApp.length, 1);
  page.window.zycodeAppHost.linkAnswer(1, true);
  page.window.zycodeAppHost.linkAnswer(1, true);
  assert.deepEqual(plain(page.toApp.slice(1).map((m) => m.message)), [{ jsonrpc: "2.0", id: 2, result: {} }]);
  page.say({ id: 3, method: "ui/open-link", params: { url: "https://example.com/b" } });
  page.window.zycodeAppHost.linkAnswer(2, false);
  assert.equal(page.toApp.at(-1).message.error.code, -32000);

  const asked = [];
  const browser = open({ nsh: false, confirm: (text) => (asked.push(text), text.endsWith("/yes")) });
  browser.say({ id: 1, method: "ui/open-link", params: { url: "https://example.com/no" } });
  browser.say({ id: 2, method: "ui/open-link", params: { url: "https://example.com/yes" } });
  assert.deepEqual(asked, ["https://example.com/no", "https://example.com/yes"]);
  assert.deepEqual(browser.opened, ["https://example.com/yes"]);
}

// In VS Code the page talks to the view that frames it, and hears only from that view.
{
  const page = open({ embedded: true });
  page.say({ method: "ui/notifications/initialized" });
  page.say({ method: "ui/notifications/size-changed", params: { height: 200 } });
  page.say({ id: 1, method: "ui/open-link", params: { url: "https://example.com/a" } });
  assert.deepEqual(page.toNative, [
    { key: "k", type: "size", height: 200 },
    { key: "k", type: "open-link", link: 1, url: "https://example.com/a" },
  ]);
  const count = page.toApp.length;
  page.tell({ key: "k", type: "link-answer", link: 1, opened: true }, page.appWindow);
  page.tell({ key: "x", type: "link-answer", link: 1, opened: true });
  page.tell({ key: "k", type: "other" });
  page.tell(null);
  assert.equal(page.toApp.length, count);
  page.tell({ key: "k", type: "link-answer", link: 1, opened: true });
  assert.deepEqual(plain(page.toApp.at(-1).message), { jsonrpc: "2.0", id: 1, result: {} });
  page.tell({ key: "k", type: "theme", theme: "dark" });
  assert.deepEqual(plain(page.toApp.at(-1).message.params), { theme: "dark" });
}

// The height stays in its limits.
{
  const page = open();
  for (const height of [120.2, 1, 1e9, "x"]) {
    page.say({ method: "ui/notifications/size-changed", params: { height } });
  }
  assert.deepEqual(page.toNative.map((m) => m.height), [121, 40, 4000]);
  const browser = open({ nsh: false });
  browser.say({ method: "ui/notifications/size-changed", params: { height: 300 } });
  assert.equal(browser.frame.style.height, "300px");
}

console.log("ok");
