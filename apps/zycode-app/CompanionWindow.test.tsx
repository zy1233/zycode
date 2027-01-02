// The companion window: one state for all sessions, and what a click on it opens.

import { describe, expect, open, test } from "nsh/test";
import type { CompanionHarnessParams } from "./src/ade/CompanionWindowHarness";
import { firstPosition } from "./src/ade/CompanionWindow";
import { SEEN_AFTER_MS } from "./src/ade/companionFeed";

async function openHarness(params: CompanionHarnessParams = {}) {
  const app = await open("./src/ade/CompanionWindowHarness.tsx", {
    width: 600,
    height: 300,
    platform: "macos" as const,
    clock: {},
    host: { params: params as unknown as Record<string, unknown> },
  });
  const shows = (part: string) => app.texts().some((text) => text.includes(part));
  const until = (part: string) => app.waitUntil(() => shows(part), { timeout: 5000 });
  const turn = (name: string) => app.press(`id:turn-${name}`);
  return { app, shows, until, turn };
}

describe("Companion window", () => {
  test("it shows the most urgent of all sessions, and no text of a prompt, command or error", async () => {
    const { app, shows, until, turn } = await openHarness();
    expect(app.windowIds()).toEqual(["main", "companion"]);
    await until("Pipi · Ready");

    await turn("a-tool");
    await until("Running bash…");
    await until("api-folder");
    await turn("b-tool");
    await until("api-folder · 2 working");
    await turn("b-approval");
    await until("Pipi · Waiting on you");
    await until("web-folder · 2 working");
    await turn("b-error");
    await until("Running bash…");
    await turn("a-done");
    await until("Pipi · Hit a snag");
    expect(shows("SECRET")).toBe(false);
    await turn("offline");
    await until("Pipi · Offline");
  });

  test("a turn that ended stays until the user opens it, also with no window in front", async () => {
    const { app, shows, until, turn } = await openHarness();
    await turn("a-tool");
    await turn("a-done");
    await until("Pipi · All done");
    await app.clock?.runFor(SEEN_AFTER_MS * 10);
    expect(shows("Pipi · All done")).toBe(true);
    await app.press("id:companion-open-btn");
    await until("shown=1 tab=chat session=api");
    await until("Pipi · Ready");
  });

  test("a turn that ended in the chat on the screen goes away by itself", async () => {
    const { app, until, turn } = await openHarness({ watched: "api" });
    await turn("a-tool");
    await turn("a-done");
    await until("Pipi · All done");
    await app.clock?.runFor(SEEN_AFTER_MS + 100);
    await until("Pipi · Ready");
  });

  test("a turn that the user stopped is no news", async () => {
    const { until, turn } = await openHarness();
    await turn("a-tool");
    await until("Running bash…");
    await turn("a-cancelled");
    await until("Pipi · Ready");
  });

  test("a click on a waiting approval opens the approvals and answers nothing", async () => {
    const { app, until, turn } = await openHarness();
    await turn("b-approval");
    await until("Pipi · Waiting on you");
    await app.press("id:companion-open-btn");
    await until("shown=1 tab=approvals");
    await until("Pipi · Waiting on you");
  });

  test("it opens first in the bottom right corner of the primary display", () => {
    const display = (id: string, primary: boolean, x: number) => {
      const bounds = { origin: { x, y: 25 }, size: { width: 1440, height: 800 } };
      return { id, primary, name: id, scaleFactor: 2, cutouts: [], bounds, visibleBounds: bounds };
    };
    const all = [display("left", false, -1440), display("main", true, 0)];
    expect(firstPosition(all)).toEqual({ x: 1440 - 264 - 16, y: 25 + 800 - 88 - 16 });
    expect(firstPosition([])).toBe("center");
  });

  test("its button and its close press turn it off", async () => {
    const { app, until } = await openHarness();
    await app.press("id:companion-hide-btn");
    await until("window=false");
    expect(app.windowIds()).toEqual(["main"]);

    const second = await openHarness();
    await second.app.window("companion").pressClose();
    await second.until("window=false");
  });

  test(
    "the real app: the window stays when the main one is closed to the tray, and reads the daemon",
    async () => {
      const app = await open("./App.tsx", { width: 1280, height: 860, platform: "linux" as const });
      const until = (part: string) =>
        app.waitUntil(() => app.texts().some((text) => text.includes(part)), { timeout: 15000 });
      try {
        await app.press("id:ade-sandbox-btn");
        await until("Daemon Online (mock)");
        await until("status=idle |");
        expect(app.windowIds()).toEqual(["main"]);

        await app.type("id:chat-composer", "/avatar");
        await app.press("id:chat-send-btn");
        await app.press("id:avatar-studio-window-toggle");
        await app.waitUntil(() => app.windowIds().includes("companion"), { timeout: 5000 });
        await app.press("id:avatar-studio-close-btn");

        await app.type("id:chat-composer", "/await-steer build");
        await app.press("id:chat-send-btn");
        await until("Pipi · ");
        await until("Writing out the answer…");
        await app.window("main").pressClose();
        expect(app.windowIds()).toContain("companion");
        await app.press("id:companion-open-btn");
        await app.waitUntil(() => app.window("main").state()?.visible === true, { timeout: 5000 });
      } finally {
        // Stop the daemon of the sandbox, so that no process stays.
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await until("Daemon Offline");
      }
    },
    60000,
  );
});
