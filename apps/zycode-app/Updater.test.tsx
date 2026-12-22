// App updates (src/ade/updater.ts, src/ade/UpdatePanel.tsx): the banner and Settings' card over
// a stand-in `nsh/updater`, and the stop of zycode-daemon before the files are replaced.
import { describe, expect, open, test } from "nsh/test";
import { createUpdater, type DaemonStopOutcome } from "./src/ade/updater";

const HARNESS = "./src/ade/UpdaterHarness.tsx";
const SIZE = { width: 1100, height: 700, platform: "linux" as const };
const UPDATE = {
  version: "9.9.0",
  notes: "Faster startup.\nMore details.",
  url: "https://dl.zycode.dev/desktop/update/zycode-9.9.0-linux-x86_64.tar.gz",
  canInstall: true,
  shell: false,
};
const SHELL = { version: "1.6.0", build: 1, nshVersion: "0.10.1", packages: false };

function stopped(): DaemonStopOutcome {
  return { was_running: true, drained: true, exited: true, active_turns: 0, pending_approvals: 0 };
}
function busy(): DaemonStopOutcome {
  return { was_running: true, drained: false, exited: false, active_turns: 1, pending_approvals: 2 };
}

function updaterModule(overrides: Record<string, unknown> = {}) {
  return {
    "nsh/updater": {
      shellInfo: SHELL,
      checkForUpdate: UPDATE,
      downloadUpdate: null,
      installAndRestart: () => {
        throw new Error("restart stand-in");
      },
      ...overrides,
    },
  };
}

const textIncludes = (app: Awaited<ReturnType<typeof open>>, part: string) =>
  app.texts().some((t) => t.includes(part));

describe("App updates", () => {
  test("a build without an update source says so and offers no check", async () => {
    const app = await open(HARNESS, {
      ...SIZE,
      modules: updaterModule({ shellInfo: { version: null, nshVersion: "0.10.1", packages: false } }),
    });
    expect(textIncludes(app, "Automatic updates are not available in this build.")).toBe(true);
    expect(app.shows("id:settings-updates-check-btn")).toBe(false);
    expect(app.shows("id:update-banner")).toBe(false);
  });

  test("check, download, stop the daemon, install", async () => {
    const app = await open(HARNESS, {
      ...SIZE,
      modules: updaterModule(),
      host: { params: { stopOutcomes: [stopped()] } },
    });
    expect(textIncludes(app, "Installed version: 1.6.0")).toBe(true);
    expect(app.shows("id:update-banner")).toBe(false);

    await app.press("id:settings-updates-check-btn");
    await app.waitUntil(() => app.shows("id:update-banner"), { timeout: 5000 });
    expect(textIncludes(app, "zycode 9.9.0 is available.")).toBe(true);
    expect(textIncludes(app, "Faster startup.")).toBe(true);

    await app.press("id:update-banner-download-btn");
    await app.waitUntil(() => app.shows("id:update-banner-install-btn"), { timeout: 5000 });
    expect(textIncludes(app, "zycode 9.9.0 is ready. Restart zycode to update.")).toBe(true);

    await app.press("id:update-banner-install-btn");
    // The daemon is stopped without force, then nsh installs (the stand-in refuses).
    await app.waitUntil(() => textIncludes(app, "The update was not installed"), {
      timeout: 5000,
    });
    expect(textIncludes(app, "stop calls: false")).toBe(true);
    expect(textIncludes(app, "restart stand-in")).toBe(true);
  });

  test("a busy daemon holds the update until the user stops the tasks", async () => {
    const app = await open(HARNESS, {
      ...SIZE,
      modules: updaterModule(),
      host: { params: { stopOutcomes: [busy(), busy(), stopped()] } },
    });
    await app.press("id:settings-updates-check-btn");
    await app.waitUntil(() => app.shows("id:update-banner-download-btn"), { timeout: 5000 });
    await app.press("id:update-banner-download-btn");
    await app.waitUntil(() => app.shows("id:update-banner-install-btn"), { timeout: 5000 });

    await app.press("id:update-banner-install-btn");
    await app.waitUntil(() => app.shows("id:update-banner-force-btn"), { timeout: 5000 });
    expect(textIncludes(app, "1 running turn, 2 pending approvals")).toBe(true);

    // "Try again" asks again without force; the daemon is still busy.
    await app.press("id:update-banner-retry-btn");
    await app.waitUntil(() => textIncludes(app, "stop calls: false,false"), { timeout: 5000 });
    expect(app.shows("id:update-banner-force-btn")).toBe(true);

    // Stopping the tasks takes two presses.
    await app.press("id:update-banner-force-btn");
    expect(textIncludes(app, "Press again to stop the tasks")).toBe(true);
    expect(textIncludes(app, "stop calls: false,false")).toBe(true);
    await app.press("id:update-banner-force-btn");
    await app.waitUntil(() => textIncludes(app, "stop calls: false,false,true"), {
      timeout: 5000,
    });
    await app.waitUntil(() => textIncludes(app, "The update was not installed"), {
      timeout: 5000,
    });
  });

  test("Later hides the banner; the settings card still shows the update", async () => {
    const app = await open(HARNESS, { ...SIZE, modules: updaterModule() });
    await app.press("id:settings-updates-check-btn");
    await app.waitUntil(() => app.shows("id:update-banner"), { timeout: 5000 });
    await app.press("id:update-banner-later-btn");
    await app.waitUntil(() => !app.shows("id:update-banner"), { timeout: 5000 });
    expect(app.shows("id:settings-updates-download-btn")).toBe(true);
  });

  test("an app that cannot replace itself offers the download page", async () => {
    const app = await open(HARNESS, {
      ...SIZE,
      modules: updaterModule({ checkForUpdate: { ...UPDATE, canInstall: false } }),
    });
    await app.press("id:settings-updates-check-btn");
    await app.waitUntil(() => app.shows("id:update-banner-open-page-btn"), { timeout: 5000 });
    expect(app.shows("id:update-banner-download-btn")).toBe(false);
    expect(textIncludes(app, "This copy cannot replace itself")).toBe(true);
  });

  test("a failed manual check says why; the automatic check is on by default and saved", async () => {
    const app = await open(HARNESS, {
      ...SIZE,
      modules: updaterModule({
        checkForUpdate: () => {
          throw new Error("the signature does not match");
        },
      }),
    });
    expect(textIncludes(app, "Check automatically: on")).toBe(true);
    await app.press("id:settings-updates-check-btn");
    await app.waitUntil(() => textIncludes(app, "The update failed: "), { timeout: 5000 });
    expect(textIncludes(app, "the signature does not match")).toBe(true);
    // No update was found, so no banner.
    expect(app.shows("id:update-banner")).toBe(false);

    await app.press("id:settings-updates-auto-btn");
    await app.waitUntil(() => textIncludes(app, "Check automatically: off"), { timeout: 5000 });
    await app.waitUntil(() => app.storage()["zycode.autoCheckUpdates"] === "false", {
      timeout: 5000,
    });
  });

  test("a saved choice turns the automatic check off", async () => {
    const app = await open(HARNESS, {
      ...SIZE,
      modules: updaterModule(),
      storage: { "zycode.autoCheckUpdates": "false" },
    });
    await app.waitUntil(() => textIncludes(app, "Check automatically: off"), { timeout: 5000 });
  });

  test("a manual check during a failing background check surfaces the error", async () => {
    let calls = 0;
    const deferred: { reject?: (err: Error) => void } = {};
    const updater = createUpdater({
      backend: {
        installedVersion: () => "1.6.0",
        check: () => {
          calls += 1;
          return new Promise((_resolve, reject) => {
            deferred.reject = reject;
          });
        },
        download: async () => {},
        installAndRestart: async () => {},
        openDownloadPage: async () => {},
      },
      stopDaemon: async () => stopped(),
    });

    const bg = updater.checkInBackground();
    expect(calls).toBe(1);
    expect(updater.phase()).toBe("checking");

    // Promote the in-flight background check to a manual check without starting a duplicate request.
    await updater.checkNow();
    expect(calls).toBe(1);

    deferred.reject?.(new Error("HTTP 403 Forbidden"));
    await bg;
    expect(updater.phase()).toBe("error");
    expect(updater.error()).toBe("HTTP 403 Forbidden");
  });
});
