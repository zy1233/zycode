// Phase 1 Desktop ADE & Phase 1.0 Spike automated headless test suite (longbridge/nsh).
// Covers:
// 1. Phase 1.0 Spike Gates 1–4 (2k+ Markdown streaming, 2k+ multi-file DiffView, CJK IME, Bridge RM-1).
// 2. Phase 1 Desktop ADE E2E over real Local IPC against standalone zycode-daemon:
//    - RM-2 detached discover_or_spawn + chat prompt + X9 mid-turn steer + X10 /btw drawer isolation.
//    - RM-3 untrusted_project fail-closed guard -> explicit Project Trust -> real Git diff & status.
//    - RM-1 authoritative HITL Approval Center (full payload inspection + allow_once single-winner).
import { describe, expect, open, test } from "nsh/test";
import { ZycodeEnv, ZycodeNativeClient } from "zycode-nshm";
import {
  buildContextCard,
  parseContextArgument,
  parseContextBreakdown,
} from "./src/ade/contextBreakdown";
import { APP_FONT_FAMILIES } from "./src/ade/fonts";

const DESKTOP = { width: 1280, height: 860, platform: "linux" as const };

describe("Phase 1 Desktop ADE E2E (real zycode-daemon over Local IPC)", () => {
  test(
    "ADE E2E 1: connects to standalone zycode-daemon, streams chat, queues X9 mid-turn steer, and isolates X10 /btw side chat",
    async () => {
      const app = await open("./App.tsx", DESKTOP);

      try {
        // Launch isolated sandbox (spawns standalone zycode-daemon with --mock-engine + temp git repo).
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );

        // 1. Send normal prompt through IME-safe composer and verify reply in virtualized <List>.
        await app.type("id:chat-composer", "hello ADE");
        await app.press("id:chat-send-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("mock-echo: hello ADE")),
          { timeout: 10000 },
        );

        // 2. Start a turn and send X9 mid-turn steer while status=busy. The mock's
        // `/await-steer` turn stays busy until the steer reaches the daemon; a fixed-length
        // turn (`/slow`, 320 ms) raced the UI on slow CI runners and made this test flaky.
        await app.type("id:chat-composer", "/await-steer build");
        await app.press("id:chat-send-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=busy |")),
          { timeout: 5000 },
        );
        await app.type("id:chat-composer", "check docs too");
        await app.press("id:chat-send-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("[steered: check docs too]")),
          { timeout: 10000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 5000 },
        );

        // 3. Open X10 /btw side drawer and run ephemeral side Q&A.
        await app.press("id:btw-toggle-btn");
        await app.waitUntil(() => app.shows("id:btw-drawer"), { timeout: 5000 });
        await app.type("id:btw-input", "what is RM-1?");
        await app.press("id:btw-send-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("mock-btw: what is RM-1?")),
          { timeout: 10000 },
        );
      } finally {
        // Cleanly drain & stop the test sandbox daemon so no background process remains.
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    30000,
  );

  test(
    "ADE E2E 2: enforces RM-3 untrusted_project guard -> unlocks real git diff -> resolves HITL Approval Center",
    async () => {
      const app = await open("./App.tsx", DESKTOP);

      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.startsWith("status=idle |")) &&
            app.texts().some((t) => t.includes("Untrusted · 0 git spawns")),
          { timeout: 10000 },
        );

        // 1. Open Diff Reviewer: newly registered repo MUST be fail-closed untrusted (RM-3).
        await app.press("id:nav-ade-diff");
        await app.waitUntil(() => app.shows("id:rm3-trust-guard"), { timeout: 10000 });
        expect(app.shows("id:ade-diff-view")).toBe(false);

        // While untrusted, Session -> Permission Mode must block always-approve (disabled + trust required).
        await app.press("id:menubar-session");
        await app.waitUntil(() => app.texts().some((t) => t.includes("Permission Mode")), {
          timeout: 5000,
        });
        await app.press("text:Permission Mode");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("always-approve (trust required)")),
          { timeout: 5000 },
        );
        // Close menu cleanly and wait for exit animation before continuing.
        await app.press("id:menubar-session");
        await app.waitUntil(() => !app.texts().some((t) => t.includes("Permission Mode")), {
          timeout: 5000,
        });

        // 2. Explicitly grant Project Trust -> unlocks real git status, worktrees, and DiffView!
        await app.press("id:rm3-grant-trust-btn");
        await app.waitUntil(() => app.shows("id:ade-diff-view"), { timeout: 10000 });
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("branch=main") && t.includes("modified=1")),
          { timeout: 10000 },
        );
        expect(app.shows("id:rm3-trust-guard")).toBe(false);
        // A patch of one file still shows its file header (the DiffView hides it unless the app draws it).
        expect(app.shows("id:ade-diff-file-header-0")).toBe(true);

        // Once trusted, selecting always-approve MUST require explicit modal confirmation:
        // cancelling the dialog leaves mode at `ask`, confirming switches to `always-approve`.
        app.onDialog((dlg) => {
          expect(dlg.title ?? "").toContain("Always-Approve");
          return "Cancel";
        });
        await app.press("id:menubar-session");
        await app.waitUntil(() => app.texts().some((t) => t.includes("Permission Mode")), {
          timeout: 5000,
        });
        await app.press("text:Permission Mode");
        await app.waitUntil(() => app.texts().some((t) => t === "always-approve"), {
          timeout: 5000,
        });
        await app.press("text:always-approve");
        await app.waitUntil(
          () =>
            app.dialogs().length >= 1 && !app.texts().some((t) => t.includes("Permission Mode")),
          { timeout: 5000 },
        );
        expect(app.texts().some((t) => t.includes("ask · think:"))).toBe(true);

        app.onDialog(() => "Enable Always-Approve");
        await app.press("id:menubar-session");
        await app.waitUntil(() => app.texts().some((t) => t.includes("Permission Mode")), {
          timeout: 5000,
        });
        await app.press("text:Permission Mode");
        await app.waitUntil(() => app.texts().some((t) => t === "always-approve"), {
          timeout: 5000,
        });
        await app.press("text:always-approve");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.includes("always-approve · think:")) &&
            !app.texts().some((t) => t.includes("Permission Mode")),
          { timeout: 5000 },
        );

        // Switch back to ask before exercising HITL approval flow.
        await app.press("id:menubar-session");
        await app.waitUntil(() => app.texts().some((t) => t.includes("Permission Mode")), {
          timeout: 5000,
        });
        await app.press("text:Permission Mode");
        await app.waitUntil(() => app.texts().some((t) => t === "ask"), { timeout: 5000 });
        await app.press("text:ask");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.includes("ask · think:")) &&
            !app.texts().some((t) => t.includes("Permission Mode")),
          { timeout: 5000 },
        );

        // 3. Trigger real ApprovalBroker pause via /approve prompt and resolve from HITL Approval Center.
        await app.press("id:nav-ade-chat");
        await app.waitUntil(() => app.shows("id:chat-composer"), { timeout: 5000 });
        await app.type("id:chat-composer", "/approve cargo test");
        await app.press("id:chat-send-btn");

        await app.waitUntil(() => app.shows("id:chat-approval-banner"), { timeout: 10000 });
        await app.press("id:chat-open-approvals-btn");
        await app.waitUntil(() => app.shows("id:approve-first-once-btn"), { timeout: 5000 });
        expect(app.texts().some((t) => t.includes("pending=1"))).toBe(true);
        expect(app.texts().some((t) => t.includes("cargo test"))).toBe(true);

        await app.press("id:approve-first-once-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("pending=0") && t.includes("resolved=1")),
          { timeout: 10000 },
        );
        expect(app.texts().some((t) => t.includes("claimed=true"))).toBe(true);

        // Verify assistant resumed and completed the turn after approval (Markdown code span strips backticks).
        await app.press("id:nav-ade-chat");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Approved (allow_once) and ran cargo test.")),
          { timeout: 10000 },
        );
      } finally {
        // Cleanly drain & stop the test sandbox daemon.
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    30000,
  );

  test(
    "ADE E2E 3: drives the real default engine (pi-rust, an ACP worker) through standalone zycode-daemon (prompt + X10 /btw + RM-3 diff)",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      if (!app.shows("id:ade-py-sandbox-btn")) {
        console.log("[ADE E2E 3] skipping real pi-python Desktop E2E: Python agent not present on runner");
        return;
      }

      try {
        await app.press("id:ade-py-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (rust)")),
          { timeout: 20000 },
        );
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.startsWith("status=idle |") && t.includes("engine=rust")) &&
            app.texts().some((t) => t.includes("Untrusted · 0 git spawns")),
          { timeout: 15000 },
        );

        // 1. Send prompt to the REAL pi-rust over ACP stdio and verify live streamed reply in <List>.
        await app.type("id:chat-composer", "hello real pi-rust ADE");
        await app.press("id:chat-send-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Hello from mock")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () =>
            app.shows("id:history-sessions-section") &&
            app.texts().some((t) => t.includes("HISTORY (1)")),
          { timeout: 10000 },
        );

        // 2. Run X10 /btw side chat against the REAL pi-rust (_pi/session/btw + _pi/btw_update).
        await app.press("id:btw-toggle-btn");
        await app.waitUntil(() => app.shows("id:btw-drawer"), { timeout: 5000 });
        await app.type("id:btw-input", "side check via real pi-rust");
        await app.press("id:btw-send-btn");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.includes("Q: side check via real pi-rust")) &&
            app.texts().filter((t) => t.includes("Hello from mock")).length >= 2,
          { timeout: 15000 },
        );

        // 3. Verify RM-3 untrusted guard -> explicit trust -> real DiffView under the rust engine.
        await app.press("id:nav-ade-diff");
        await app.waitUntil(() => app.shows("id:rm3-trust-guard"), { timeout: 10000 });
        await app.press("id:rm3-grant-trust-btn");
        await app.waitUntil(() => app.shows("id:ade-diff-view"), { timeout: 10000 });
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("branch=main") && t.includes("modified=1")),
          { timeout: 10000 },
        );
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    45000,
  );

  test(
    "ADE E2E 4: renders menu bar & status bar, runs Setup Wizard into isolated home without leaking secrets, and cleans up exclusive daemon on exit",
    async () => {
      const app = await open("./App.tsx", DESKTOP);

      try {
        // 1. Verify desktop menu bar and persistent bottom status bar render immediately.
        expect(app.shows("id:desktop-menu-bar")).toBe(true);
        expect(app.shows("id:ade-status-bar")).toBe(true);
        expect(app.shows("id:menubar-file")).toBe(true);
        expect(app.shows("id:menubar-daemon")).toBe(true);

        // 2. Boot isolated mock sandbox (fresh temp home with no agent.toml) and wait for initial session.
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );

        // 3. Onboarding banner detects missing model config and opens Setup Wizard.
        await app.waitUntil(() => app.shows("id:onboarding-banner"), { timeout: 5000 });
        await app.press("id:banner-open-setup-btn");
        await app.waitUntil(() => app.shows("id:setup-wizard-card"), { timeout: 5000 });

        await app.press("id:setup-perm-auto");
        await app.press("id:setup-thinking-high");
        await app.type("id:setup-api-key-input", "sk-e2e-never-leak-999");
        await app.press("id:setup-save-btn");

        // 4. Setup Wizard closes after saving and status bar/settings reflect configured model without leaking API key.
        await app.waitUntil(() => !app.shows("id:setup-wizard-card"), { timeout: 10000 });
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("openai/gpt-4.1")),
          { timeout: 5000 },
        );

        await app.press("id:nav-ade-settings");
        await app.waitUntil(
          () =>
            app.texts().some(
              (t) =>
                t.includes("agent.toml=present") &&
                t.includes("model=openai/gpt-4.1") &&
                t.includes("api_key=configured"),
            ),
          { timeout: 5000 },
        );
        expect(app.texts().some((t) => t.includes("sk-e2e-never-leak-999"))).toBe(false);

        // 5. Verify tray-on-close setting defaults to Hide to Tray and toggles cleanly to Quit & Stop Daemon.
        expect(app.texts().some((t) => t.includes("Window Close: Hide to Tray"))).toBe(true);
        await app.press("id:settings-tray-toggle-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Window Close: Quit & Stop Daemon")),
          { timeout: 5000 },
        );
        await app.press("id:settings-close-tray");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Window Close: Hide to Tray")),
          { timeout: 5000 },
        );

        // 6. Verify Computer Use (cua-driver) card renders disabled by default, persists changes, and validates bounded mode.
        await app.waitUntil(() => app.shows("id:settings-computer-use-card"), { timeout: 5000 });
        expect(app.texts().some((t) => t.includes("Disabled (default)"))).toBe(true);

        await app.press("id:settings-cu-enabled-btn");
        await app.press("id:settings-cu-exp-all");
        await app.press("id:settings-cu-save-btn");
        await app.waitUntil(
          () =>
            app.shows("id:settings-cu-msg") &&
            app.texts().some((t) => t.includes("Saved Computer Use settings")),
          { timeout: 5000 },
        );
        expect(app.texts().some((t) => t.includes("Enabled (requires agent session restart to apply)"))).toBe(
          true,
        );

        // Bounded mode without an approved capability manifest path fails closed with inline validation error.
        await app.press("id:settings-cu-perm-bounded");
        await app.press("id:settings-cu-save-btn");
        await app.waitUntil(
          () =>
            app.shows("id:settings-cu-err") &&
            app.texts().some((t) => t.includes("bounded") && t.includes("capability_manifest")),
          { timeout: 5000 },
        );
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    30000,
  );

  test(
    "ADE E2E 5: follows OS light/dark Paper & Ink theme tokens, switches 3-state appearance, and validates Setup Wizard inputs after interaction",
    async () => {
      const app = await open("./App.tsx", { ...DESKTOP, colorScheme: "light" });

      // 1. Default appearance follows OS light theme (Paper & Ink palette: sidebar #ebe7da, timeline #f3f0e7).
      const lightSidebarBg = app.viewStyle("id:desktop-menu-bar")?.backgroundColor ?? "";
      const lightCanvasBg = app.viewStyle("id:chat-timeline")?.backgroundColor ?? "";
      expect(lightSidebarBg.toLowerCase()).toContain("#ebe7da");
      expect(lightCanvasBg.toLowerCase()).toContain("#f3f0e7");

      // 2. Switching OS colorScheme to dark updates semantic tokens live while in "system" mode.
      await app.setColorScheme("dark");
      await app.waitUntil(
        () => (app.viewStyle("id:chat-timeline")?.backgroundColor ?? "").toLowerCase().includes("#12110d"),
        { timeout: 5000 },
      );

      // 3. Explicit 3-state Appearance selector in Settings overrides OS and persists choice.
      await app.press("id:nav-ade-settings");
      await app.waitUntil(() => app.shows("id:settings-appearance-card"), { timeout: 5000 });
      expect(app.texts().some((t) => t.includes("System (Dark)"))).toBe(true);

      await app.press("id:settings-theme-light");
      await app.waitUntil(
        () => (app.viewStyle("id:desktop-menu-bar")?.backgroundColor ?? "").toLowerCase().includes("#ebe7da"),
        { timeout: 5000 },
      );
      expect(app.storage()["zycode.colorScheme"]).toBe("light");

      await app.press("id:settings-theme-dark");
      await app.waitUntil(
        () => (app.viewStyle("id:desktop-menu-bar")?.backgroundColor ?? "").toLowerCase().includes("#161410"),
        { timeout: 5000 },
      );
      expect(app.storage()["zycode.colorScheme"]).toBe("dark");

      // 4. Custom Paper & Ink styled dropdown menus open inside the app tree and execute actions.
      await app.press("id:menubar-file");
      await app.waitUntil(
        () =>
          app.texts().some((t) => t.includes("Settings & Project Trust")) &&
          app.texts().some((t) => t.includes("Quit zycode")),
        { timeout: 5000 },
      );
      await app.press("text:Setup Wizard / Configure Model...");
      await app.waitUntil(() => app.shows("id:setup-wizard-card"), { timeout: 5000 });

      // 5. Setup Wizard validates inputs only after interaction/submit (no premature error on open).
      expect(app.shows("id:setup-model-id-err")).toBe(false);
      expect(app.shows("id:setup-base-url-err")).toBe(false);

      // Invalid Base URL shows inline error only after submit attempt (without closing or saving) and clears once fixed.
      await app.clear("id:setup-base-url-input");
      await app.type("id:setup-base-url-input", "not-a-valid-url");
      await app.press("id:setup-save-btn");
      await app.waitUntil(() => app.shows("id:setup-base-url-err"), { timeout: 5000 });
      expect(app.shows("id:setup-wizard-card")).toBe(true);
      await app.clear("id:setup-base-url-input");
      await app.type("id:setup-base-url-input", "https://api.openai.com/v1");
      await app.waitUntil(() => !app.shows("id:setup-base-url-err"), { timeout: 5000 });

      // 6. Always-approve can be the default mode; choosing it shows what it does.
      expect(app.shows("id:setup-perm-always-approve-note")).toBe(false);
      await app.press("id:setup-perm-always-approve");
      await app.waitUntil(() => app.shows("id:setup-perm-always-approve-note"), { timeout: 5000 });
      await app.press("id:setup-perm-ask");
      await app.waitUntil(() => !app.shows("id:setup-perm-always-approve-note"), { timeout: 5000 });
    },
    20000,
  );

  test(
    "ADE E2E 6: shows U1 Cancelled chip without error on abort and renders U2 mid-turn tool completion",
    async () => {
      const app = await open("./App.tsx", DESKTOP);

      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );

        // 1. Trigger pending approval / active turn and cancel it -> U1 Cancelled chip, no "Operation aborted" error.
        await app.type("id:chat-composer", "/approve bash inspect");
        await app.press("id:chat-send-btn");
        await app.waitUntil(() => app.shows("id:chat-approval-banner"), { timeout: 10000 });
        await app.press("id:chat-cancel-btn");
        await app.waitUntil(() => app.shows("id:chat-cancelled-chip"), { timeout: 10000 });
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );
        expect(app.texts().some((t) => t.includes("Operation aborted"))).toBe(false);

        // 2. U2 mid-turn tool call transitions cleanly to completed while a later tool waits on approval.
        await app.type("id:chat-composer", "/tools-mid demo");
        await app.press("id:chat-send-btn");
        await app.waitUntil(
          () =>
            app.shows("id:chat-approval-banner") &&
            app.texts().some((t) => t.includes("workflow demo")) &&
            app.texts().some((t) => t === "(completed)"),
          { timeout: 10000 },
        );
        expect(app.texts().some((t) => t.includes("exit=0"))).toBe(true);
        expect(app.texts().some((t) => t.includes("step 1: inspect"))).toBe(true);

        await app.press("id:chat-quick-allow-btn");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.startsWith("status=idle |")) &&
            app.texts().some((t) => t.includes("codemode demo")),
          { timeout: 10000 },
        );
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    30000,
  );

  test(
    "ADE E2E 7: Diff Workbench views untracked files, stages, unstages, and commits real git changes",
    async () => {
      const app = await open("./App.tsx", DESKTOP);

      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );

        // 1. Discover sandbox repo_path from Settings and write an untracked file.
        await app.press("id:nav-ade-settings");
        await app.waitUntil(
          () => app.texts().some((t) => /[\\/]repo$/.test(t.trim())),
          { timeout: 5000 },
        );
        const repoPath = app.texts().find((t) => /[\\/]repo$/.test(t.trim()))?.trim();
        expect(repoPath).toBeTruthy();
        await ZycodeEnv.writeE2eFile(repoPath!, "notes.txt", "untracked line 1\n");

        // 2. Grant project trust on Diff Workbench so git diff/stage/unstage/commit unlock.
        await app.press("id:nav-ade-diff");
        await app.waitUntil(() => app.shows("id:rm3-trust-guard"), { timeout: 5000 });
        await app.press("id:rm3-grant-trust-btn");
        await app.waitUntil(() => !app.shows("id:rm3-trust-guard"), { timeout: 5000 });

        await app.press("id:ade-diff-refresh-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("notes.txt") || t.includes("untracked line 1")),
          { timeout: 10000 },
        );

        // 3. Stage All -> verify Staged view -> Unstage All -> Stage All -> Commit.
        await app.press("id:ade-diff-stage-all-btn");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.includes("Staged all changes")) &&
            app.texts().some((t) => t.includes("staged=2")),
          { timeout: 10000 },
        );
        await app.press("id:ade-diff-staged-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("[S] notes.txt")),
          { timeout: 10000 },
        );

        await app.press("id:ade-diff-unstage-all-btn");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.includes("Unstaged all staged files")) &&
            app.texts().some((t) => t.includes("staged=0")),
          { timeout: 10000 },
        );

        await app.press("id:ade-diff-stage-all-btn");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.includes("Staged all changes")) &&
            app.texts().some((t) => t.includes("staged=2")),
          { timeout: 10000 },
        );
        await app.type("id:ade-diff-commit-input", "feat: add notes");
        await app.press("id:ade-diff-commit-btn");
        await app.waitUntil(
          () =>
            app.shows("id:ade-diff-action-msg") &&
            app.texts().some((t) => t.includes("feat: add notes")) &&
            app.texts().some((t) => t.includes("staged=0 modified=0 untracked=0")),
          { timeout: 10000 },
        );
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    30000,
  );

  test(
    "ADE E2E 8: Settings configures secrets with secret isolation, adds MCP servers, and toggles skills",
    async () => {
      const app = await open("./App.tsx", DESKTOP);

      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );

        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-models-card"), { timeout: 5000 });

        // 1. Secret save confirms key storage without echoing the secret literal into UI text.
        await app.type("id:settings-secret-env-input", "E2E_DEMO_TOKEN");
        await app.type("id:settings-secret-val-input", "sk-super-secret-e2e-value");
        await app.press("id:settings-secret-save-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Stored E2E_DEMO_TOKEN in")),
          { timeout: 10000 },
        );
        expect(app.texts().some((t) => t.includes("sk-super-secret-e2e-value"))).toBe(false);

        // 2. MCP server add & persist.
        await app.waitUntil(() => app.shows("id:settings-mcp-card"), { timeout: 5000 });
        await app.type("id:settings-mcp-name-input", "demo-mcp");
        await app.type("id:settings-mcp-target-input", "npx");
        await app.type("id:settings-mcp-args-input", "-y @demo/server");
        await app.press("id:settings-mcp-add-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("demo-mcp (stdio)")),
          { timeout: 10000 },
        );

        // 3. Skill toggle updates status Disabled <-> Enabled.
        await app.waitUntil(() => app.shows("id:settings-skill-toggle-skill-creator"), {
          timeout: 5000,
        });
        await app.press("id:settings-skill-toggle-skill-creator");
        await app.waitUntil(
          () => app.texts().some((t) => t === "Disabled"),
          { timeout: 10000 },
        );
        await app.press("id:settings-skill-toggle-skill-creator");
        await app.waitUntil(
          () => !app.texts().some((t) => t === "Disabled"),
          { timeout: 10000 },
        );
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    30000,
  );

  test(
    "ADE E2E: Plan mode is in the menu, and the plan is shown as text with the agent's choices",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      const line = (part: string) => app.texts().some((t) => t.includes(part));

      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(() => line("Daemon Online (mock)"), { timeout: 15000 });
        await app.waitUntil(() => app.texts().some((t) => t.startsWith("status=idle |")), {
          timeout: 10000,
        });

        await app.press("id:menubar-session");
        await app.waitUntil(() => line("Permission Mode"), { timeout: 5000 });
        await app.press("text:Permission Mode");
        await app.waitUntil(() => app.texts().some((t) => t === "plan"), { timeout: 5000 });
        await app.press("text:plan");
        await app.waitUntil(() => line("plan · think:") && !line("Permission Mode"), {
          timeout: 5000,
        });

        await app.press("id:nav-ade-chat");
        await app.waitUntil(() => app.shows("id:chat-composer"), { timeout: 5000 });
        await app.type("id:chat-composer", "/plan-approve Add a cache");
        await app.press("id:chat-send-btn");
        await app.waitUntil(() => app.shows("id:chat-plan"), { timeout: 10000 });
        expect(app.texts().some((t) => t === "Plan: Add a cache")).toBe(true);
        expect(line("Start implementing")).toBe(true);
        expect(line("Keep planning")).toBe(true);
        expect(line("rawInput")).toBe(false);

        await app.press("id:chat-plan-auto-btn");
        await app.waitUntil(() => line("The plan is approved (auto).") && line("auto · think:"), {
          timeout: 10000,
        });
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(() => line("Daemon Offline"), { timeout: 5000 });
      }
    },
    30000,
  );

  test(
    "ADE E2E 9: Command Palette navigates views and RM-11 discriminates ProjectTrust approvals",
    async () => {
      const app = await open("./App.tsx", DESKTOP);

      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );

        // 1. Open Command Palette, filter for Diff Workbench, and navigate.
        await app.press("id:titlebar-cmd-palette-btn");
        await app.waitUntil(() => app.shows("id:command-palette"), { timeout: 5000 });
        await app.type("id:command-palette-input", "diff");
        await app.waitUntil(() => app.shows("id:cmd-item-nav-diff"), { timeout: 5000 });
        await app.press("id:cmd-item-nav-diff");
        await app.waitUntil(() => app.shows("id:rm3-trust-guard"), { timeout: 5000 });

        // 2. Return to Chat and trigger RM-11 ProjectTrust approval -> discriminates Trust vs Allow Once.
        await app.press("id:nav-ade-chat");
        await app.waitUntil(() => app.shows("id:chat-composer"), { timeout: 5000 });
        await app.type("id:chat-composer", "/trust-approve /tmp/untrusted-repo");
        await app.press("id:chat-send-btn");
        await app.waitUntil(() => app.shows("id:chat-approval-banner"), { timeout: 10000 });
        expect(app.shows("id:chat-trust-remember-btn")).toBe(true);
        expect(app.shows("id:chat-quick-allow-btn")).toBe(false);

        await app.press("id:chat-open-approvals-btn");
        await app.waitUntil(() => app.shows("id:approval-project-trust-card"), { timeout: 5000 });
        expect(app.shows("id:trust-project-remember-btn")).toBe(true);
        expect(app.shows("id:approve-first-once-btn")).toBe(false);

        await app.press("id:trust-project-remember-btn");
        await app.waitUntil(
          () =>
            !app.shows("id:approval-project-trust-card") &&
            app.texts().some((t) => t.includes("pending=0 | resolved=1")),
          { timeout: 10000 },
        );
        await app.press("id:nav-ade-chat");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.startsWith("status=idle |")) &&
            app.texts().some((t) => t.includes("Trusted project /tmp/untrusted-repo")),
          { timeout: 10000 },
        );
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    30000,
  );
});

describe("Chat timeline follows its tail", () => {
  test(
    "the newest reply stays in view as the conversation outgrows the window",
    async () => {
      const app = await open("./App.tsx", DESKTOP);

      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );

        // Each turn adds two cards of several lines: ten turns are far taller than the 860 pt window.
        const filler = "lorem ipsum dolor sit amet ".repeat(12).trim();
        const turns = 10;
        for (let i = 1; i <= turns; i++) {
          const prompt = `turn-${i} ${filler}`;
          await app.type("id:chat-composer", prompt);
          await app.press("id:chat-send-btn");
          await app.waitUntil(
            () => app.texts().some((t) => t.includes(`mock-echo: turn-${i} `)),
            { timeout: 10000 },
          );
          await app.waitUntil(
            () => app.texts().some((t) => t.startsWith("status=idle |")),
            { timeout: 5000 },
          );
        }

        // The last reply is laid out inside the timeline, not cut by its edge. Before the fix the
        // list stayed where it was and the newest cards sat below the window.
        const timeline = app.layout("id:chat-timeline");
        const lastReply = app.layout(`text:mock-echo: turn-${turns} ${filler}`);
        expect(timeline).not.toBeNull();
        expect(lastReply).not.toBeNull();
        expect(lastReply!.clipped).toBe(false);
        expect(lastReply!.y + lastReply!.height).toBeLessThanOrEqual(
          timeline!.y + timeline!.height,
        );
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    90000,
  );
});

describe("Fonts", () => {
  test("the bundled fonts register the families that nsh.json's theme names", () => {
    // nsh.json: "font-sans": "Inter, ...", "font-mono": "OpenMono, ...". A font file whose family
    // name differs would leave the theme on the system font without an error.
    // Inter Medium and SemiBold have two family names; the app needs the plain one.
    expect([...APP_FONT_FAMILIES.sans]).toEqual(Array(6).fill("Inter"));
    expect([...APP_FONT_FAMILIES.mono]).toEqual(["OpenMono", "OpenMono", "OpenMono", "OpenMono"]);
  });
});

describe("Phase 1.0 NSH Spike Gates (preserved)", () => {
  test(
    "Gate 1: streams >=2,000 lines of Markdown with fenced code blocks at >=60 chunks/s",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      await app.press("id:nav-ade-spike");
      await app.press("id:md-stream-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.startsWith("done: lines=")),
        { timeout: 25000 },
      );

      const status = app.texts().find((t) => t.startsWith("done: lines=")) ?? "";
      const received = app.texts().find((t) => t.startsWith("JS chunks received:")) ?? "";
      const linesMatch = /lines=(\d+)/.exec(status);
      const chunksMatch = /chunks=(\d+)/.exec(status);
      const rateMatch = /rate=([\d.]+)\/s/.exec(status);
      expect(Number(linesMatch?.[1] ?? 0)).toBeGreaterThanOrEqual(2000);
      expect(Number(chunksMatch?.[1] ?? 0)).toBe(200);
      expect(Number(rateMatch?.[1] ?? 0)).toBeGreaterThanOrEqual(60);
      expect(received).toBe("JS chunks received: 200");
      expect(app.shows("id:md-caret")).toBe(false);
    },
    30000,
  );

  test(
    "Gate 2: loads >=2,000-line multi-file DiffView inside SplitView with collapse, hunk nav, layout toggle, and annotations",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      await app.press("id:nav-ade-spike");
      await app.press("id:nav-diff");
      await app.press("id:diff-load-btn");

      await app.waitUntil(
        () => app.texts().some((t) => t.includes("(96 hunks)")),
        { timeout: 10000 },
      );

      const initialStats = app.texts().find((t) => t.startsWith("stats=")) ?? "";
      expect(initialStats).toContain("+672 -480 (96 hunks)");
      expect(initialStats).toContain("layout=split");

      await app.press("id:diff-collapse-first-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("collapsed=1")),
        { timeout: 5000 },
      );

      await app.press("id:diff-next-hunk-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("hunk=0")),
        { timeout: 5000 },
      );

      await app.press("id:diff-layout-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("layout=unified")),
        { timeout: 5000 },
      );

      await app.press("id:diff-add-note-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.includes("annotations=1")),
        { timeout: 5000 },
      );
    },
    20000,
  );

  test(
    "Gate 3: CJK IME composition suppresses submit while composing and commits cleanly after composition ends",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      await app.press("id:nav-ade-spike");
      await app.press("id:nav-ime");

      await app.compose("id:ime-composer", "nihao");
      const midState = app.texts().find((t) => t.startsWith("composing=")) ?? "";
      expect(midState).toContain("composing=true");
      expect(midState).toContain("preedit=nihao");
      expect(midState).toContain("submitted=0");

      await app.compose("id:ime-composer", "");
      await app.type("id:ime-composer", "你好世界 日本語 한국어");
      await app.submit("id:ime-composer");

      await app.waitUntil(
        () => app.texts().some((t) => t.includes("submitted=1")),
        { timeout: 5000 },
      );
      const afterState = app.texts().find((t) => t.startsWith("composing=")) ?? "";
      const lastSub = app.texts().find((t) => t.startsWith("last_submitted=")) ?? "";
      expect(afterState).toContain("composing=false");
      expect(lastSub).toBe("last_submitted=你好世界 日本語 한국어");
    },
    15000,
  );

  test(
    "Gate 4: TSX <-> ext/zycode-nshm Callback::post & RM-1 >2,500-event overflow gap:true snapshot resync",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      await app.press("id:nav-ade-spike");
      await app.press("id:nav-bridge");

      await app.press("id:bridge-resync-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.startsWith("gap=true")),
        { timeout: 5000 },
      );

      const resync = app.texts().find((t) => t.startsWith("gap=true")) ?? "";
      expect(resync).toContain("gap=true");
      expect(resync).toContain("seq=2508");
      expect(resync).toContain("text_len=2511");
      expect(resync).toContain("approvals=req-rm1-42");
      expect(resync).toContain("steers=steer-rm1-9");
      expect(resync).toContain("ring=2048");

      await app.press("id:bridge-bench-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.startsWith("bench: iters=100")),
        { timeout: 10000 },
      );
      const bench = app.texts().find((t) => t.startsWith("bench: iters=100")) ?? "";
      expect(bench).toContain("iters=100");
    },
    20000,
  );
});

describe("Sessions that another client opens (zycode/daemon/sessions_changed)", () => {
  test(
    "ADE E2E 11: a session that another client opens or closes shows in the list with no refresh",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      const other = new ZycodeNativeClient();
      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        // The sandbox's home, as the settings show it.
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.texts().some((t) => t.startsWith("home=")), {
          timeout: 5000,
        });
        const homeLine = app.texts().find((t) => t.startsWith("home=")) ?? "";
        const home = homeLine.slice("home=".length).replace(/ \(source=.*\)$/, "");
        expect(home.length).toBeGreaterThan(0);
        await app.press("id:nav-ade-chat");

        // Another client of the same daemon (the chat gateway, in real use) opens a session.
        await other.connect(home, null, true, "e2e-other-client", 120, false);
        const created = JSON.parse(await other.createSession(home, null, "mock", "ask")) as {
          session_id: string;
        };
        await app.waitUntil(() => app.shows(`id:session-item-${created.session_id}`), {
          timeout: 10000,
        });

        // It closes it: the item goes, with no refresh in the app either.
        await other.closeSession(created.session_id);
        await app.waitUntil(() => !app.shows(`id:session-item-${created.session_id}`), {
          timeout: 10000,
        });
      } finally {
        other.disconnect();
        // Cleanly drain & stop the test sandbox daemon.
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    40000,
  );
});

describe("Event pump of the native client", () => {
  test(
    "ADE E2E 13: a new attach replaces the event pump of a session and tells of no missing events",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      const client = new ZycodeNativeClient();
      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        // The sandbox's home, as the settings show it.
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.texts().some((t) => t.startsWith("home=")), {
          timeout: 5000,
        });
        const homeLine = app.texts().find((t) => t.startsWith("home=")) ?? "";
        const home = homeLine.slice("home=".length).replace(/ \(source=.*\)$/, "");

        await client.connect(home, null, true, "e2e-pump-client", 120, false);
        const { session_id: sid } = JSON.parse(
          await client.createSession(home, null, "mock", "ask"),
        ) as { session_id: string };
        const seen: { kind: string; session_id: string; envelope?: { seq: number; event: { type: string } } }[] =
          [];
        client.onEvent((raw: string) => {
          seen.push(JSON.parse(raw));
        });

        // As the app does when the user goes from one session to another and back.
        for (let i = 0; i < 3; i++) await client.attachSession(sid, null, null);
        await client.prompt(sid, "hello");
        await app.waitUntil(
          () => seen.some((m) => m.session_id === sid && m.envelope?.event.type === "turn_finished"),
          { timeout: 10000 },
        );

        // A pump that reports a gap makes the app attach again, which ends the next pump: a loop.
        expect(seen.filter((m) => m.kind === "gap")).toEqual([]);
        const seqs = seen.filter((m) => m.kind === "event").map((m) => m.envelope?.seq);
        expect(seqs.length).toBe(new Set(seqs).size);
      } finally {
        client.disconnect();
        // Cleanly drain & stop the test sandbox daemon.
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    40000,
  );
});

describe("Detailed usage card (/context, ACP X13 through zycode/session/context)", () => {
  test("the card logic: grid, legend, notes and the /context argument", () => {
    const raw = {
      sessionId: "s1",
      counter: { method: "tokenizer", tokenizer: "o200k" },
      parts: [
        { kind: "system_prompt", tokens: 3000, method: "tokenizer" },
        { kind: "context_files", tokens: 1000, count: 2, method: "tokenizer" },
        { kind: "tool_definitions", tokens: 4000, count: 1, method: "tokenizer" },
        { kind: "user_messages", tokens: 2000, count: 3, method: "estimate" },
        { kind: "reasoning", tokens: 0, method: "tokenizer" },
      ],
      estimatedTokens: 10000,
      prefixTokens: 8000,
      used: 50000,
      size: 200000,
    };
    const parsed = parseContextBreakdown(raw);
    expect(parsed).toBeDefined();
    const card = buildContextCard(parsed!, "local");
    expect(card.header).toBe("50.0k / 200k tokens (25.00%)");
    expect(card.cells.length).toBe(100);
    expect(card.cells.filter((c) => c === null).length).toBe(75);
    expect(card.cells.filter((c) => c === "system_prompt").length).toBe(8);
    expect(card.rows.map((r) => r.label)).toEqual([
      "System prompt",
      "Project files",
      "Tool definitions",
      "Your messages",
      "Free",
    ]);
    expect(card.rows[3]!.tokens).toBe("~2.0k");
    expect(card.rows[4]!.tokens).toBe("150k");
    expect(card.counter).toContain("Parts with ~ are estimates (images).");
    expect(card.counter).toContain("The total is the provider's count.");
    expect(parseContextBreakdown({ sessionId: "s1" })).toBeUndefined();
    expect(parseContextArgument("")).toBe("local");
    expect(parseContextArgument("exact")).toBe("provider");
    expect(typeof parseContextArgument("now")).toBe("object");
    expect(card.files).toBeUndefined();
  });

  test("the card lists the project files with their sizes and the agent's hint (rule U3)", () => {
    const parsed = parseContextBreakdown({
      sessionId: "s1",
      parts: [{ kind: "context_files", tokens: 2250, count: 2 }],
      contextFiles: [
        { path: "/w/AGENTS.md", bytes: 9000 },
        { path: "/w/CLAUDE.md", bytes: 12 },
      ],
      contextFilesHint: "Rules that a tool can check work better as a lint rule or a test.",
    });
    const card = buildContextCard(parsed!, "local");
    expect(card.files).toEqual(["/w/AGENTS.md (9000 bytes)", "/w/CLAUDE.md (12 bytes)"]);
    expect(card.filesHint).toContain("lint rule");
  });

  test(
    "ADE E2E 12: /context, a press on the context meter and /context exact show the usage card",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      try {
        await app.press("id:ade-sandbox-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Online (mock)")),
          { timeout: 15000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("status=idle |")),
          { timeout: 10000 },
        );

        // `/context`: the mock engine's breakdown (12.0k of a 200k window).
        await app.type("id:chat-composer", "/context");
        await app.press("id:chat-send-btn");
        await app.waitUntil(() => app.shows("id:context-card"), { timeout: 10000 });
        await app.waitUntil(
          () => app.texts().some((t) => t === "12.0k / 200k tokens (6.00%)"),
          { timeout: 10000 },
        );
        expect(app.texts()).toContain("Tool definitions (12 tools)");
        expect(app.texts()).toContain("3.4k tokens");
        expect(app.texts().some((t) => t.startsWith("Part sizes are estimates"))).toBe(true);
        // The command did not go to the agent.
        expect(app.texts().some((t) => t.includes("mock-echo: /context"))).toBe(false);

        // Close it; a press on the context meter shows it again.
        await app.press("id:context-card-close-btn");
        await app.waitUntil(() => !app.shows("id:context-card"), { timeout: 5000 });
        await app.press("id:chat-context-btn");
        await app.waitUntil(() => app.shows("id:context-card"), { timeout: 10000 });

        // `/context exact`: the provider's count.
        await app.type("id:chat-composer", "/context exact");
        await app.press("id:chat-send-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t === "Context (the provider's count)"),
          { timeout: 10000 },
        );
        await app.waitUntil(
          () => app.texts().some((t) => t.startsWith("Part sizes: the provider's count")),
          { timeout: 10000 },
        );

        // An unknown argument shows how to ask.
        await app.type("id:chat-composer", "/context please");
        await app.press("id:chat-send-btn");
        await app.waitUntil(
          () =>
            app.texts().some((t) => t.startsWith("Usage: /context, or /context exact")),
          { timeout: 5000 },
        );
      } finally {
        await app.press("id:nav-ade-settings");
        await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
        await app.press("id:settings-force-drain-btn");
        await app.waitUntil(
          () => app.texts().some((t) => t.includes("Daemon Offline")),
          { timeout: 5000 },
        );
      }
    },
    40000,
  );
});
