// The pages of MCP tools in the chat (src/core/mcp-app.ts and the controller; ACP extension X17).
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";

import { appFailure, pageKey, parseOpenedApp, parsePageMessage, readAppRef, sameLocalPage } from "../src/core/mcp-app.js";
import { parseWebviewMessage } from "../src/core/protocol.js";
import { TestHost, newController, ofType, readLog, tempDir, waitFor, type TestHostOptions } from "./helpers.js";

const KEY = "a".repeat(64);
const URL_A = `http://127.0.0.1:4001/${KEY}/`;
const URL_B = `http://127.0.0.1:4002/${"b".repeat(64)}/`;

describe("what the agent and the page say", () => {
  it("reads the page of a call, and nothing that is not one", () => {
    expect(readAppRef({ "pi/mcpApp": { server: "s", tool: "t", resourceUri: "ui://s/t" } })).toEqual({ server: "s", tool: "t" });
    for (const meta of [undefined, {}, { "pi/mcpApp": true }, { "pi/mcpApp": { server: "s" } }]) expect(readAppRef(meta)).toBeUndefined();
  });

  it("takes only the address of a page on this computer", () => {
    expect(pageKey(URL_A)).toBe(KEY);
    for (const url of [
      `https://127.0.0.1:4001/${KEY}/`,
      `http://127.0.0.1.evil.example:4001/${KEY}/`,
      `http://127.0.0.1:4001@evil.example/${KEY}/`,
      `http://localhost:4001/${KEY}/`,
      `http://127.0.0.1:4001/${KEY}/x`,
      `http://127.0.0.1:4001/${KEY}/?a`,
      "javascript:alert(1)",
      "",
    ]) {
      expect(pageKey(url), url).toBeUndefined();
    }
    expect(parseOpenedApp({ appId: "1", url: URL_A, appUrl: URL_B, prefersBorder: null })).toEqual({ appId: "1", url: URL_A, appUrl: URL_B });
    expect(parseOpenedApp({ appId: "1", url: URL_A, appUrl: "https://evil.example/" })).toBeUndefined();
    expect(parseOpenedApp({ appId: "1", url: URL_A })).toBeUndefined();
  });

  it("accepts a forwarded port only when it is the same one", () => {
    expect(sameLocalPage(URL_A, "http://127.0.0.1:4001/")).toBe(true);
    expect(sameLocalPage(URL_A, "http://localhost:4001/")).toBe(true);
    expect(sameLocalPage(URL_A, "http://localhost:4003/")).toBe(false);
    expect(sameLocalPage(URL_A, "https://x-4001.app.github.dev/")).toBe(false);
    expect(sameLocalPage(URL_A, "?")).toBe(false);
  });

  it("reads the messages of a page that knows its key, with the height in its limits", () => {
    const say = (message: object) => parsePageMessage(JSON.stringify({ key: KEY, ...message }), KEY);
    expect(say({ type: "size", height: 120.2 })).toEqual({ type: "size", height: 121 });
    expect(say({ type: "size", height: 1e9 })).toEqual({ type: "size", height: 4000 });
    expect(say({ type: "size", height: "9" })).toBeUndefined();
    expect(say({ type: "open-link", link: 1, url: "https://a.example" })).toEqual({ type: "open-link", link: 1, url: "https://a.example" });
    expect(say({ type: "other" })).toBeUndefined();
    expect(parsePageMessage(JSON.stringify({ key: "x", type: "size", height: 1 }), KEY)).toBeUndefined();
    expect(parsePageMessage({ key: KEY, type: "size", height: 1 }, KEY)).toBeUndefined();
    expect(parsePageMessage("{", KEY)).toBeUndefined();
  });

  it("checks the messages of the view", () => {
    expect(parseWebviewMessage({ type: "openApp", toolCallId: "t", theme: "x" })).toEqual({ type: "openApp", toolCallId: "t", theme: "dark" });
    expect(parseWebviewMessage({ type: "openApp" })).toBeUndefined();
    expect(parseWebviewMessage({ type: "closeApp", toolCallId: "t" })).toEqual({ type: "closeApp", toolCallId: "t" });
    expect(parseWebviewMessage({ type: "appLink", toolCallId: "t", link: 1.5, url: "https://a" })).toBeUndefined();
  });

  it("says why a page did not open", () => {
    expect(appFailure(Object.assign(new Error("Invalid params"), { data: { reason: "app_gone" } }))).toContain("gone");
    expect(appFailure(new Error("The server gave no page."))).toContain("The server gave no page.");
  });
});

describe("the controller", () => {
  const cleanups: (() => Promise<void> | void)[] = [];
  const saved = { ...process.env };
  afterEach(async () => {
    for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
    process.env = { ...saved };
  });

  async function rig(apps: string, options: TestHostOptions = {}) {
    const host = new TestHost(options);
    const log = path.join(tempDir([], "apps-"), "log.txt");
    process.env.FAKE_APPS = apps;
    process.env.FAKE_LOG = log;
    const { controller, messages } = newController(host);
    cleanups.push(() => host.cleanup(), () => controller.dispose());
    await controller.start();
    await controller.send("tool:app");
    await waitFor(() => ofType(messages, "turnEnd").length === 1, "the turn");
    return { host, controller, messages, log: () => readLog(log).filter((line) => line.startsWith("pi/session/mcp_app")) };
  }

  it("opens the page of a call, and closes it", async () => {
    const { host, controller, messages, log } = await rig("1");
    const call = controller.transcript().find((item) => item.type === "tool");
    expect(call?.type === "tool" && call.toolCall.app).toEqual({ server: "mock", tool: "chart" });

    await controller.openApp("call_a", "light");
    expect(ofType(messages, "appOpened")).toEqual([{ type: "appOpened", toolCallId: "call_a", url: URL_A, prefersBorder: false }]);
    expect(host.reachedPages.map((page) => page.appUrl)).toEqual([URL_B]);
    await controller.openApp("call_a", "light"); // it is open: nothing happens
    controller.closeApp("call_a");
    controller.closeApp("call_a");
    await waitFor(() => log().length === 2, "the close");
    const [open, close] = log();
    expect(JSON.parse(open!.slice("pi/session/mcp_app_open ".length))).toMatchObject({ toolCallId: "call_a", theme: "light", locale: "zh-cn", embed: "vscode" });
    expect(close).toBe("pi/session/mcp_app_close app-1");
    expect(ofType(messages, "appClosed")).toEqual([{ type: "appClosed", toolCallId: "call_a" }]);
  });

  it.each([
    ["gone", "gone"],
    ["failed", "The server gave no page."],
    ["odd", "no address"],
  ])("says why there is no page (%s)", async (apps, text) => {
    const { controller, messages } = await rig(apps);
    await controller.openApp("call_a", "dark");
    expect(ofType(messages, "appOpened")).toEqual([]);
    expect(ofType(messages, "appClosed")[0]?.error).toContain(text);
    await controller.openApp("other", "dark");
    expect(ofType(messages, "appClosed")).toHaveLength(2);
  });

  it("ends a page that this window cannot show", async () => {
    const { host, controller, messages, log } = await rig("1");
    host.pageProblem = "not here";
    await controller.openApp("call_a", "dark");
    expect(ofType(messages, "appClosed")).toEqual([{ type: "appClosed", toolCallId: "call_a", error: "not here" }]);
    await waitFor(() => log().length === 2, "the close");
  });

  it("ends the pages when the agent ends by itself", async () => {
    const { controller, messages } = await rig("1");
    await controller.openApp("call_a", "dark");
    await controller.send("crash");
    await waitFor(() => controller.currentStatus === "error", "the error state");
    expect(ofType(messages, "appClosed")).toEqual([{ type: "appClosed", toolCallId: "call_a" }]);
  });

  it("ends the pages when the agent starts again and the chat stays", async () => {
    // The setup does this. The new agent does not serve the pages of the old one.
    const { controller, messages } = await rig("1");
    await controller.openApp("call_a", "dark");
    await controller.restart(true);
    expect(ofType(messages, "appClosed")).toEqual([{ type: "appClosed", toolCallId: "call_a" }]);
  });

  it("asks the user about each link of a page", async () => {
    let yes = true;
    const { host, controller, messages } = await rig("1", { confirm: () => yes });
    await controller.openAppLink("call_a", 1, "https://example.com/a"); // no page is open
    expect(host.confirmations).toEqual([]);
    await controller.openApp("call_a", "dark");
    await controller.openAppLink("call_a", 2, "https://example.com/b");
    await controller.openAppLink("call_a", 3, "file:///etc/passwd");
    yes = false;
    await controller.openAppLink("call_a", 4, "https://example.com/c");
    expect(host.confirmations.map((c) => c.detail.split("\n")[0])).toEqual(["https://example.com/b", "https://example.com/c"]);
    expect(host.openedLinks).toEqual(["https://example.com/b"]);
    expect(ofType(messages, "appLinkAnswer").map((m) => [m.link, m.opened])).toEqual([[2, true], [3, false], [4, false]]);
  });
});
