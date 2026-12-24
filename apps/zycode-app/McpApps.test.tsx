// The pages of MCP tools in the chat (src/ade/mcpApps.ts, src/ade/McpAppView.tsx): what opens
// one, what the app believes of the messages of a page, and the question about a link. The
// engine is a stand-in; `crates/zycode-acp/tests/mcp_apps.rs` tests the real page server.
import { describe, expect, open, test } from "nsh/test";
import {
  callsWithPage,
  createMcpApps,
  MAX_PAGE_HEIGHT,
  type McpAppsBackend,
  pageAddress,
  pageId,
  readPageMessage,
} from "./src/ade/mcpApps";

const KEY = "ab".repeat(32);
const URL_OF_PAGE = `http://127.0.0.1:4100/${KEY}/`;
const APP = { server: "charts", tool: "chart", resourceUri: "ui://charts/chart" };
const LOOK = { theme: "dark" as const, locale: "en-US" };
const ID = pageId("s1", "c1");

function stand(overrides: Partial<McpAppsBackend> = {}) {
  const calls: string[] = [];
  const apps = createMcpApps({
    open: async (r) => {
      calls.push(`open ${r.sessionId} ${r.toolCallId} ${r.theme} browser=${r.browser}`);
      return { app_id: "a1", url: URL_OF_PAGE, prefers_border: null };
    },
    close: async (sessionId, appId) => {
      calls.push(`close ${sessionId} ${appId}`);
    },
    webViewAvailable: async () => true,
    openUrl: async (url) => {
      calls.push(`url ${url}`);
    },
    ...overrides,
  });
  return { apps, calls };
}

describe("MCP Apps", () => {
  test("only a finished call with a page offers one", () => {
    const call = (part: object) => ({
      tool_call_id: "c1",
      title: "chart",
      status: "completed",
      started_at_ms: 1,
      ...part,
    });
    const message = {
      id: "m1",
      role: "assistant",
      text: "",
      timestamp_ms: 1,
      tool_calls: [call({ mcp_app: APP }), call({}), call({ mcp_app: APP, status: "failed" })],
    };
    expect(callsWithPage(message as never).length).toBe(1);
  });

  test("a message counts only with the key of the page", () => {
    const read = (message: object, url = URL_OF_PAGE) => readPageMessage(JSON.stringify(message), url);
    expect(read({ key: KEY, type: "size", height: 120.4 })).toEqual({ type: "size", height: 121 });
    expect(read({ key: KEY, type: "size", height: 1e9 })).toEqual({ type: "size", height: MAX_PAGE_HEIGHT });
    expect(read({ type: "size", height: 120 })).toBe(null);
    expect(read({ key: "other", type: "size", height: 120 })).toBe(null);
    expect(read({ key: KEY, type: "size", height: "120" })).toBe(null);
    expect(read({ key: KEY, type: "open-link", link: 1, url: "file:///etc/passwd" })).toBe(null);
    expect(read({ key: KEY, type: "open-link", link: 1, url: "https://example.com" })).toEqual({
      type: "open-link",
      link: 1,
      url: "https://example.com",
    });
    expect(readPageMessage("not json", URL_OF_PAGE)).toBe(null);
    expect(readPageMessage("null", URL_OF_PAGE)).toBe(null);
    for (const url of [`https://evil.example/${KEY}/`, `http://127.0.0.1.evil.example:1/${KEY}/`, "http://127.0.0.1:1/"]) {
      expect(pageAddress(url)).toBe(null);
    }
  });

  test("a page opens in the app, follows its height, and closes in the engine", async () => {
    const { apps, calls } = stand();
    await apps.open("s1", "c1", APP, LOOK);
    expect(apps.page(ID)?.phase).toBe("open");
    // The same call id in another session is another page.
    expect(apps.page(pageId("s2", "c1"))).toBe(undefined);
    apps.onMessage(ID, JSON.stringify({ key: KEY, type: "size", height: 200 }));
    expect(apps.page(ID)?.height).toBe(200);
    await apps.close(ID);
    expect(apps.page(ID)).toBe(undefined);
    expect(calls).toEqual(["open s1 c1 dark browser=false", "close s1 a1"]);
  });

  test("with no web view the page opens in the browser", async () => {
    const { apps, calls } = stand({ webViewAvailable: async () => false });
    await apps.open("s1", "c1", APP, LOOK);
    expect(apps.page(ID)?.phase).toBe("browser");
    expect(calls).toEqual(["open s1 c1 dark browser=true", `url ${URL_OF_PAGE}`]);
  });

  test("an address that is not a page of the engine is not shown", async () => {
    const { apps, calls } = stand({
      open: async () => ({ app_id: "a1", url: "https://evil.example/" }),
    });
    await apps.open("s1", "c1", APP, LOOK);
    expect(apps.page(ID)?.phase).toBe("error");
    expect(calls).toEqual(["close s1 a1"]);
  });

  test("a page that the engine no longer has says so", async () => {
    const { apps } = stand({
      open: async () => {
        throw new Error("[code=-32602 reason=app_gone] the page can no longer be opened");
      },
    });
    await apps.open("s1", "c1", APP, LOOK);
    expect(apps.page(ID)?.error).toEqual({ gone: true, text: "the page can no longer be opened" });
  });

  test("a page that was closed while it opened does not come back", async () => {
    let finish: () => void = () => {};
    const wait = new Promise<void>((resolve) => {
      finish = resolve;
    });
    const { apps, calls } = stand({
      open: async () => {
        await wait;
        return { app_id: "late", url: URL_OF_PAGE };
      },
    });
    const opening = apps.open("s1", "c1", APP, LOOK);
    await apps.close(ID);
    finish();
    await opening;
    expect(apps.page(ID)).toBe(undefined);
    expect(calls).toEqual(["close s1 late"]);
  });

  test("a link opens only after the user's yes, one question at a time", async () => {
    const { apps, calls } = stand();
    await apps.open("s1", "c1", APP, LOOK);
    const ask = (link: number) =>
      apps.onMessage(ID, JSON.stringify({ key: KEY, type: "open-link", link, url: `https://example.com/${link}` }));
    expect(ask(1)).toBe(null);
    expect(ask(2)).toBe(2);
    expect(apps.page(ID)?.link?.url).toBe("https://example.com/1");
    expect(await apps.answerLink(ID, false)).toEqual({ id: 1, opened: false });
    expect(calls.length).toBe(1);
    ask(3);
    expect(await apps.answerLink(ID, true)).toEqual({ id: 3, opened: true });
    expect(calls[1]).toBe("url https://example.com/3");
    expect(await apps.answerLink(ID, true)).toBe(null);
  });

  test("the pages of a closed session are forgotten", async () => {
    const { apps } = stand();
    await apps.open("s1", "c1", APP, LOOK);
    await apps.open("s2", "c1", APP, LOOK);
    apps.forget("s1");
    expect(apps.page(ID)).toBe(undefined);
    expect(apps.page(pageId("s2", "c1"))?.phase).toBe("open");
    apps.forget();
    expect(apps.page(pageId("s2", "c1"))).toBe(undefined);
  });

  test("the card asks before it opens anything", async () => {
    const app = await open("./src/ade/McpAppsHarness.tsx", {
      width: 900,
      height: 700,
      platform: "macos" as const,
    });
    expect(app.shows("id:mcp-app-c1")).toBe(true);
    expect(app.texts().some((text) => text.includes("charts"))).toBe(true);
    expect(app.shows("id:mcp-app-c1-web")).toBe(false);
    await app.press("id:mcp-app-c1-open");
    await app.waitUntil(() => app.shows("id:mcp-app-c1-close"), { timeout: 5000 });
    await app.press("id:harness-ask-link");
    await app.waitUntil(() => app.shows("id:mcp-app-c1-link"), { timeout: 5000 });
    expect(app.openedUrls()).toEqual([]);
    await app.press("id:mcp-app-c1-link-yes");
    await app.waitUntil(() => !app.shows("id:mcp-app-c1-link"), { timeout: 5000 });
    expect(app.openedUrls()).toEqual(["https://example.com/docs"]);
    await app.press("id:mcp-app-c1-close");
    await app.waitUntil(() => app.shows("id:mcp-app-c1-open"), { timeout: 5000 });
  });
});
