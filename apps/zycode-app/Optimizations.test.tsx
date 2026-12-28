// Automated tests for the five desktop ADE optimizations:
// 1. Workspaces appear above History Sessions in the sidebar.
// 2. History Sessions are grouped by workspace, collapsible, persisted, and auto-expand on search.
// 3. Long commands, tool call cards, and palettes stay within conversation display bounds.
// 4. i18n follows OS locale by default, switches live, and persists user preference.
import { describe, expect, open, test } from "nsh/test";
import { fencedCodeMarkdown } from "./src/ade/ChatWorkspace";
import {
  groupHistoryByWorkspace,
  normalizePathForPlatform,
  relativeSubpath,
} from "./src/ade/historyGroups";
import { ICON_NAMES, iconSvgUri } from "./src/ade/icons";
import { checklistMark, fileLines, knownBlocks, tableLines, textColumns } from "./src/ade/resultBlocks";
import { optionName, planQuestion } from "./src/ade/planApproval";
import { progressRows, progressSummary, statusMark } from "./src/ade/toolProgress";
import {
  acceptResult,
  allAnswered,
  formQuestions,
  toggleOption,
  typeOther,
} from "./src/ade/formQuestions";
import {
  CONTEXT_GRID_COLUMNS,
  contextCellTooltip,
  contextGridRows,
} from "./src/ade/contextBreakdown";
import { buildTrayMenu } from "./src/ade/DesktopChrome";
import { alertTarget, pendingAlerts } from "./src/ade/pendingAlerts";
import {
  createAdeStore,
  MINIMIZE_TO_TRAY_STORAGE_KEY,
  resolveWindowCloseAction,
} from "./src/ade/store";

const DESKTOP = { width: 1280, height: 860, platform: "linux" as const };
const HARNESS = "./src/ade/OptimizationsHarness.tsx";
const normUnix = (p: string) => p.replace(/[\\/]+$/, "");

describe("Plan mode", () => {
  const approval = (toolCall: unknown) => ({
    request_id: "r1",
    session_id: "s1",
    tool_name: "Plan: Add a cache",
    summary: "{}",
    payload: { toolCall },
    requested_at_ms: 1,
    seq: 1,
    options: [{ option_id: "approve-plan", name: "Start implementing", kind: "allow_once" }],
  });

  test("finds the plan of submit_plan, and no other tool's input", () => {
    const call = {
      title: "Plan: Add a cache",
      rawInput: { plan: "# Add a cache" },
      _meta: { "pi/toolName": "submit_plan" },
    };
    expect(planQuestion(approval(call))).toEqual({
      title: "Plan: Add a cache",
      plan: "# Add a cache",
    });
    expect(planQuestion(approval({ ...call, _meta: { "pi/toolName": "write" } }))).toBeNull();
    expect(planQuestion(approval({ ...call, rawInput: { path: "plans/a.md" } }))).toBeNull();
    expect(planQuestion(approval(null))).toBeNull();
    expect(optionName(approval(call), "allow_once")).toBe("Start implementing");
    expect(optionName(approval(call), "allow_always")).toBeNull();
  });
});

describe("Sidebar layout and history grouping", () => {
  test("places Workspaces section above History Sessions in the sidebar", async () => {
    const app = await open("./App.tsx", DESKTOP);
    await app.waitFor("id:workspaces-section");
    await app.waitFor("id:history-sessions-section");

    const wsLayout = app.layout("id:workspaces-section");
    const histLayout = app.layout("id:history-sessions-section");
    expect(wsLayout).not.toBeNull();
    expect(histLayout).not.toBeNull();
    expect(wsLayout!.y).toBeLessThan(histLayout!.y);
  });

  test("groups history by deepest registered workspace, disambiguates tails, and sorts active first", () => {
    const workspaces = [
      { path: "/work/alpha/repo", trusted: true, registered_at_ms: 1 },
      { path: "/work/alpha/repo/nested", trusted: true, registered_at_ms: 2 },
      { path: "/work/beta/repo", trusted: false, registered_at_ms: 3 },
    ];
    const items = [
      { session_id: "s1", cwd: "/work/alpha/repo/nested/sub", title: "Nested", created_at: "", updated_at_ms: 5000 },
      { session_id: "s2", cwd: "/work/alpha/repo/wt", title: "Alpha WT", created_at: "", updated_at_ms: 2000 },
      { session_id: "s3", cwd: "/work/beta/repo", title: "Beta", created_at: "", updated_at_ms: 1000 },
      { session_id: "s4", cwd: "/tmp/unregistered", title: "Unreg", created_at: "", updated_at_ms: 9000 },
      { session_id: "s5", cwd: "", title: "Empty CWD", created_at: "", updated_at_ms: 100 },
    ];

    const groups = groupHistoryByWorkspace(items, workspaces, normUnix, "/work/beta/repo", "Other");
    // Active workspace first, then newestAtMs descending.
    expect(groups.map((g) => g.key)).toEqual([
      "/work/beta/repo",
      "/tmp/unregistered",
      "/work/alpha/repo/nested",
      "/work/alpha/repo",
      "__unknown__",
    ]);
    // Duplicate folder tail ("repo") gets parent subtitle and unique hashed slugs.
    const beta = groups[0]!;
    const alpha = groups[3]!;
    expect(beta.subtitle).toBe("beta");
    expect(alpha.subtitle).toBe("alpha");
    expect(beta.slug).not.toBe(alpha.slug);
    expect(groups[4]!.label).toBe("Other");

    expect(relativeSubpath("/work/alpha/repo/nested/sub", "/work/alpha/repo/nested", normUnix)).toBe("sub");
    expect(relativeSubpath("/work/beta/repo", "/work/beta/repo", normUnix)).toBeNull();
    expect(relativeSubpath("/other/place", "/work/beta/repo", normUnix)).toBe("place");
  });

  test("groups Windows paths with either separator and any letter case", () => {
    // The same rule as store.normalizePathForCompare on Windows.
    const normWin = (p: string) => p.replace(/[\\/]+$/, "").replace(/\//g, "\\").toLowerCase();
    const workspaces = [
      { path: "C:\\Work\\Repo", trusted: true, registered_at_ms: 1 },
      { path: "D:\\Other\\Repo\\", trusted: true, registered_at_ms: 2 },
    ];
    const items = [
      { session_id: "w1", cwd: "c:/work/repo/src/app", title: "Forward slashes", created_at: "", updated_at_ms: 3000 },
      { session_id: "w2", cwd: "C:\\WORK\\REPO", title: "Upper case", created_at: "", updated_at_ms: 2000 },
      { session_id: "w3", cwd: "D:\\Other\\Repo\\pkg", title: "Trailing slash root", created_at: "", updated_at_ms: 1000 },
      { session_id: "w4", cwd: "C:\\Work\\RepoTwo", title: "Sibling prefix", created_at: "", updated_at_ms: 500 },
    ];

    const groups = groupHistoryByWorkspace(items, workspaces, normWin, "c:/work/repo/", "Other");
    expect(groups.map((g) => g.key)).toEqual(["c:\\work\\repo", "d:\\other\\repo", "c:\\work\\repotwo"]);
    expect(groups[0]!.isActiveWorkspace).toBe(true);
    expect(groups[0]!.items.map((i) => i.session_id)).toEqual(["w1", "w2"]);
    expect(groups[1]!.items.map((i) => i.session_id)).toEqual(["w3"]);
    // Both "Repo" groups show their parent folder, and their slugs differ.
    expect(groups[0]!.subtitle).toBe("Work");
    expect(groups[1]!.subtitle).toBe("Other");
    expect(groups[0]!.slug).not.toBe(groups[1]!.slug);

    expect(relativeSubpath("c:/work/repo/src/app", "C:\\Work\\Repo", normWin)).toBe("src/app");
    expect(relativeSubpath("D:\\Other\\Repo\\pkg", "D:\\Other\\Repo\\", normWin)).toBe("pkg");
    expect(relativeSubpath("C:\\WORK\\REPO", "C:\\Work\\Repo", normWin)).toBeNull();
    expect(relativeSubpath("C:\\Work\\RepoTwo", "C:\\Work\\Repo", normWin)).toBe("RepoTwo");
  });

  test("groups macOS /tmp, /var, and /etc paths with /private canonical roots and computes relative subpaths", () => {
    const normMac = (p: string) => normalizePathForPlatform(p, "macos");
    const workspaces = [
      { path: "/private/tmp/zy-ws-a", trusted: true, registered_at_ms: 1 },
      { path: "/private/var/folders/demo/repo", trusted: false, registered_at_ms: 2 },
    ];
    const items = [
      { session_id: "m1", cwd: "/tmp/zy-ws-a", title: "Symlink root", created_at: "", updated_at_ms: 4000 },
      { session_id: "m2", cwd: "/tmp/zy-ws-a/wt-feat", title: "Symlink worktree", created_at: "", updated_at_ms: 3000 },
      { session_id: "m3", cwd: "/private/tmp/zy-ws-a", title: "Canonical root", created_at: "", updated_at_ms: 2000 },
      { session_id: "m4", cwd: "/var/folders/demo/repo/pkg", title: "Var symlink", created_at: "", updated_at_ms: 1000 },
      { session_id: "m5", cwd: "/tmp2/sibling", title: "Prefix sibling", created_at: "", updated_at_ms: 500 },
    ];

    const groups = groupHistoryByWorkspace(items, workspaces, normMac, "/private/tmp/zy-ws-a", "Other");
    expect(groups.map((g) => g.key)).toEqual([
      "/private/tmp/zy-ws-a",
      "/private/var/folders/demo/repo",
      "/tmp2/sibling",
    ]);
    expect(groups[0]!.items.map((i) => i.session_id)).toEqual(["m1", "m2", "m3"]);
    expect(groups[1]!.items.map((i) => i.session_id)).toEqual(["m4"]);
    expect(relativeSubpath("/tmp/zy-ws-a/wt-feat", "/private/tmp/zy-ws-a", normMac)).toBe("wt-feat");
    expect(relativeSubpath("/tmp/zy-ws-a", "/private/tmp/zy-ws-a", normMac)).toBeNull();
    expect(relativeSubpath("/var/folders/demo/repo/pkg", "/private/var/folders/demo/repo", normMac)).toBe("pkg");
    expect(normalizePathForPlatform("/tmp/zy-ws-a", "linux")).toBe("/tmp/zy-ws-a");
    expect(normalizePathForPlatform("/etc/zy", "macos")).toBe("/private/etc/zy");
  });

  test("collapses workspace history groups, persists state, and auto-expands during search", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "sidebar" } },
    });
    const groups = groupHistoryByWorkspace(
      [
        { session_id: "h-beta-1", cwd: "/work/beta/repo", title: "Beta Main Session", created_at: "", updated_at_ms: 1000 },
        { session_id: "h-alpha-1", cwd: "/work/alpha/repo", title: "Alpha Main Session", created_at: "", updated_at_ms: 3000 },
      ],
      [
        { path: "/work/alpha/repo", trusted: true, registered_at_ms: 1 },
        { path: "/work/beta/repo", trusted: false, registered_at_ms: 2 },
      ],
      normUnix,
      "/work/beta/repo",
      "Other",
    );
    const alphaSlug = groups.find((g) => g.key === "/work/alpha/repo")!.slug;
    const betaSlug = groups.find((g) => g.key === "/work/beta/repo")!.slug;

    await app.waitFor(`id:history-group-${betaSlug}`);
    await app.waitFor(`id:history-group-${alphaSlug}`);
    await app.waitFor("id:history-group-scratch");
    expect(app.shows("id:history-item-h-alpha-1")).toBe(true);
    expect(app.shows("id:history-item-h-alpha-wt")).toBe(true);
    // Relative subpath shown for worktree session under registered workspace.
    expect(app.texts().some((t) => t.includes("wt-feat · h-alpha-"))).toBe(true);
    const delIcon = app.layout("id:icon-history-delete-h-alpha-1");
    expect(delIcon).not.toBeNull();
    expect(delIcon!.width).toBeGreaterThan(0);
    expect(delIcon!.height).toBeGreaterThan(0);
    expect(app.texts().some((t) => t.includes("🗑"))).toBe(false);

    // Collapse the alpha group and verify persistence.
    await app.press(`id:history-group-toggle-${alphaSlug}`);
    await app.waitUntil(() => !app.shows("id:history-item-h-alpha-1"), { timeout: 5000 });
    await app.waitUntil(
      () => {
        const raw = app.storage()["zycode.historyCollapsedGroups"];
        return Boolean(raw && JSON.parse(raw).includes("/work/alpha/repo"));
      },
      { timeout: 5000 },
    );

    // Searching auto-expands matching collapsed group without clearing saved collapsed state.
    await app.type("id:sidebar-search-input", "Alpha Worktree");
    await app.waitUntil(() => app.shows("id:history-item-h-alpha-wt"), { timeout: 5000 });
    // A press during a search does not change the saved collapse state. The search shows only the
    // alpha group, so its "repo" label is unique and its slug has no hash.
    await app.press("id:history-group-toggle-repo");
    expect(app.shows("id:history-item-h-alpha-wt")).toBe(true);
    expect(JSON.parse(app.storage()["zycode.historyCollapsedGroups"]!)).toContain("/work/alpha/repo");
    await app.clear("id:sidebar-search-input");
    await app.waitUntil(() => !app.shows("id:history-item-h-alpha-wt"), { timeout: 5000 });

    // Expanding again restores items and removes key from storage.
    await app.press(`id:history-group-toggle-${alphaSlug}`);
    await app.waitUntil(() => app.shows("id:history-item-h-alpha-1"), { timeout: 5000 });
    await app.waitUntil(
      () => {
        const raw = app.storage()["zycode.historyCollapsedGroups"];
        return Boolean(raw && !JSON.parse(raw).includes("/work/alpha/repo"));
      },
      { timeout: 5000 },
    );
  });
});

describe("Command and palette overflow protection", () => {
  test("fencedCodeMarkdown chooses a fence longer than any backtick run in content", () => {
    const md = fencedCodeMarkdown("sh", "echo ```hello``` && ````world````");
    expect(md.startsWith("`````sh\n")).toBe(true);
    expect(md.endsWith("\n`````")).toBe(true);
  });

  test("keeps long single-token tool commands and controls within narrow viewport bounds", async () => {
    const narrow = { width: 520, height: 700, platform: "linux" as const };
    const app = await open(HARNESS, {
      ...narrow,
      host: { params: { mode: "tool-overflow" } },
    });
    await app.waitFor("id:chat-tool-tc-long");

    const card = app.layout("id:chat-tool-tc-long")!;
    const title = app.layout("id:chat-tool-title-tc-long")!;
    const toggle = app.layout("id:chat-tool-toggle-tc-long")!;
    expect(card.x + card.width).toBeLessThanOrEqual(narrow.width + 1);
    expect(title.x + title.width).toBeLessThanOrEqual(card.x + card.width + 1);
    expect(toggle.x + toggle.width).toBeLessThanOrEqual(card.x + card.width + 1);

    await app.press("id:chat-tool-toggle-tc-long");
    await app.waitUntil(() => app.texts().some((t) => t === "Input"), { timeout: 5000 });
    expect(app.texts().some((t) => t.includes("inside-backticks"))).toBe(true);
    const expandedCard = app.layout("id:chat-tool-tc-long")!;
    expect(expandedCard.x + expandedCard.width).toBeLessThanOrEqual(narrow.width + 1);
  });

  test("keeps slash command palette within narrow viewport bounds", async () => {
    const app = await open("./App.tsx", DESKTOP);
    await app.setViewport(900, 620);
    await app.type("id:chat-composer", "/");
    await app.waitFor("id:chat-slash-palette");

    const winWidth = app.window("main")!.state()!.contentBounds.size.width;
    const timeline = app.layout("id:chat-timeline")!;
    const palette = app.layout("id:chat-slash-palette")!;
    expect(palette.x).toBeGreaterThanOrEqual(timeline.x - 1);
    expect(palette.x + palette.width).toBeLessThanOrEqual(timeline.x + timeline.width + 1);
    expect(palette.x + palette.width).toBeLessThanOrEqual(winWidth + 1);
  });
});

describe("Internationalization (nsh/i18n)", () => {
  test("starts in Simplified Chinese when OS locale is zh-CN", async () => {
    const app = await open("./App.tsx", { ...DESKTOP, locale: "zh-CN" });
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "工作区") &&
        app.texts().some((t) => t.includes("历史会话")) &&
        app.texts().some((t) => t === "设置") &&
        app.texts().some((t) => t === "视图"),
      { timeout: 5000 },
    );
  });

  test("switches language live from Settings and persists choice", async () => {
    const app = await open("./App.tsx", DESKTOP);
    await app.press("id:nav-ade-settings");
    await app.waitFor("id:settings-language-card");

    await app.press("id:settings-lang-zh");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "工作区") &&
        app.texts().some((t) => t === "语言") &&
        app.storage()["zycode.locale"] === "zh-CN",
      { timeout: 5000 },
    );

    await app.press("id:settings-lang-en");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "WORKSPACES") &&
        app.texts().some((t) => t === "Language") &&
        app.storage()["zycode.locale"] === "en",
      { timeout: 5000 },
    );

    await app.press("id:settings-lang-system");
    await app.waitUntil(() => app.storage()["zycode.locale"] === "system", { timeout: 5000 });
  });

  test("keeps the System option showing the OS locale after switching to an explicit language", async () => {
    const zhApp = await open("./App.tsx", { ...DESKTOP, locale: "zh-CN" });
    await zhApp.press("id:nav-ade-settings");
    await zhApp.waitFor("id:settings-language-card");
    expect(zhApp.texts().some((t) => t === "跟随系统（简体中文）")).toBe(true);

    await zhApp.press("id:settings-lang-en");
    await zhApp.waitUntil(() => zhApp.texts().some((t) => t === "Language"), { timeout: 5000 });
    expect(zhApp.texts().some((t) => t === "System (简体中文)")).toBe(true);
    expect(zhApp.texts().some((t) => t === "System (English)")).toBe(false);

    const enApp = await open("./App.tsx", { ...DESKTOP, locale: "en-US" });
    await enApp.press("id:nav-ade-settings");
    await enApp.waitFor("id:settings-language-card");
    expect(enApp.texts().some((t) => t === "System (English)")).toBe(true);

    await enApp.press("id:settings-lang-zh");
    await enApp.waitUntil(() => enApp.texts().some((t) => t === "语言"), { timeout: 5000 });
    expect(enApp.texts().some((t) => t === "跟随系统（English）")).toBe(true);
    expect(enApp.texts().some((t) => t === "跟随系统（简体中文）")).toBe(false);
  });

  test("switches live to Japanese, Korean, French, and Spanish and persists choice", async () => {
    const app = await open("./App.tsx", DESKTOP);
    await app.press("id:nav-ade-settings");
    await app.waitFor("id:settings-language-card");

    const cases = [
      { testId: "ja", storage: "ja", ws: "ワークスペース", langTitle: "言語" },
      { testId: "ko", storage: "ko", ws: "워크스페이스", langTitle: "언어" },
      { testId: "fr", storage: "fr", ws: "ESPACES DE TRAVAIL", langTitle: "Langue" },
      { testId: "es", storage: "es", ws: "ESPACIOS", langTitle: "Idioma" },
    ] as const;

    for (const c of cases) {
      await app.press(`id:settings-lang-${c.testId}`);
      await app.waitUntil(
        () =>
          app.texts().some((t) => t === c.ws) &&
          app.texts().some((t) => t === c.langTitle) &&
          app.storage()["zycode.locale"] === c.storage,
        { timeout: 5000 },
      );
    }
  });

  test("starts in ja-JP, ko-KR, fr-FR, and es-ES and preserves OS locale in System label", async () => {
    const cases = [
      {
        locale: "ja-JP",
        ws: "ワークスペース",
        hist: "履歴",
        settings: "設定",
        view: "表示",
        sysNative: "システム（日本語）",
        sysEn: "System (日本語)",
      },
      {
        locale: "ko-KR",
        ws: "워크스페이스",
        hist: "기록",
        settings: "설정",
        view: "보기",
        sysNative: "시스템 (한국어)",
        sysEn: "System (한국어)",
      },
      {
        locale: "fr-FR",
        ws: "ESPACES DE TRAVAIL",
        hist: "HISTORIQUE",
        settings: "Paramètres",
        view: "Affichage",
        sysNative: "Système (Français)",
        sysEn: "System (Français)",
      },
      {
        locale: "es-ES",
        ws: "ESPACIOS",
        hist: "HISTORIAL",
        settings: "Ajustes",
        view: "Ver",
        sysNative: "Sistema (Español)",
        sysEn: "System (Español)",
      },
    ] as const;

    for (const c of cases) {
      const app = await open("./App.tsx", { ...DESKTOP, locale: c.locale });
      await app.waitUntil(
        () =>
          app.texts().some((t) => t === c.ws) &&
          app.texts().some((t) => t.includes(c.hist)) &&
          app.texts().some((t) => t === c.settings) &&
          app.texts().some((t) => t === c.view),
        { timeout: 5000 },
      );
      await app.press("id:nav-ade-settings");
      await app.waitFor("id:settings-language-card");
      expect(app.texts().some((t) => t === c.sysNative)).toBe(true);

      await app.press("id:settings-lang-en");
      await app.waitUntil(() => app.texts().some((t) => t === "Language"), { timeout: 5000 });
      expect(app.texts().some((t) => t === c.sysEn)).toBe(true);
      expect(app.texts().some((t) => t === "System (English)")).toBe(false);
    }
  });
});

describe("Vector button icons", () => {
  test("encodes and memoizes every icon as a valid 24x24 SVG data URI", () => {
    expect(ICON_NAMES.length).toBeGreaterThanOrEqual(50);
    for (const name of ICON_NAMES) {
      const uri = iconSvgUri(name);
      expect(uri.startsWith("data:image/svg+xml,")).toBe(true);
      expect(iconSvgUri(name)).toBe(uri);
      const svg = decodeURIComponent(uri.slice("data:image/svg+xml,".length));
      expect(svg).toContain('viewBox="0 0 24 24"');
      expect(svg).toContain('stroke="#000"');
      expect(/<(path|circle|rect|line|polyline|polygon)\b/.test(svg)).toBe(true);
    }
  });

  test("renders primary desktop button icons with non-zero bounds and replaces glyph placeholders", async () => {
    const app = await open("./App.tsx", DESKTOP);
    await app.waitFor("id:icon-titlebar-sidebar");
    await app.waitFor("id:icon-nav-chat");
    await app.waitFor("id:icon-chat-send");

    const requiredIds = [
      "icon-titlebar-sidebar",
      "icon-nav-chat",
      "icon-nav-swarm",
      "icon-nav-diff",
      "icon-nav-approvals",
      "icon-nav-settings",
      "icon-session-new",
      "icon-history-refresh",
      "icon-chat-send",
    ];
    for (const id of requiredIds) {
      const rect = app.layout(`id:${id}`);
      expect(rect).not.toBeNull();
      expect(rect!.width).toBeGreaterThan(0);
      expect(rect!.height).toBeGreaterThan(0);
    }
    expect(app.texts().some((t) => t.includes("◧"))).toBe(false);
    expect(app.texts().some((t) => t.includes("🗑"))).toBe(false);
  });

  test("hides redundant toolbar text labels and shows tooltips on hover", async () => {
    const app = await open("./App.tsx", { ...DESKTOP, clock: {} });
    await app.waitFor("id:titlebar-cmd-palette-btn");
    await app.waitFor("id:titlebar-sidebar-btn");
    await app.waitFor("id:chat-send-btn");

    // Old visible labels on icon-only toolbar/header buttons should no longer render statically.
    expect(app.texts()).not.toContain("Commands");
    expect(app.texts()).not.toContain("Add Image");
    expect(app.texts()).not.toContain("Path");
    expect(app.texts()).not.toContain("Send");
    expect(app.texts()).not.toContain("Refresh");

    // Hovering command palette button shows its tooltip after the delay.
    await app.hover("id:titlebar-cmd-palette-btn");
    await app.clock!.runFor(500);
    await app.waitUntil(() => app.texts().includes("Open Command Palette"), { timeout: 5000 });

    // Hovering sidebar toggle shows Collapse sidebar when expanded, Expand sidebar when collapsed.
    await app.hover("id:titlebar-sidebar-btn");
    await app.clock!.runFor(500);
    await app.waitUntil(() => app.texts().includes("Collapse sidebar"), { timeout: 5000 });

    await app.press("id:titlebar-sidebar-btn");
    await app.waitUntil(() => !app.shows("id:workspaces-section"), { timeout: 5000 });
    await app.hover("id:titlebar-cmd-palette-btn");
    await app.hover("id:titlebar-sidebar-btn");
    await app.clock!.runFor(500);
    await app.waitUntil(() => app.texts().includes("Expand sidebar"), { timeout: 5000 });
  });
});

describe("Collapsible left sidebar (Ctrl+B)", () => {
  test("collapses and expands via Ctrl+B even when chat input is focused, via titlebar button, and persists state", async () => {
    const app = await open("./App.tsx", { ...DESKTOP, clock: {} });
    await app.waitFor("id:workspaces-section");
    await app.waitFor("id:main-detail-panel");

    // Toggle button sits on the right side of the titlebar, immediately beside the command palette button.
    const sidebarBtn = app.layout("id:titlebar-sidebar-btn");
    const cmdBtn = app.layout("id:titlebar-cmd-palette-btn");
    expect(sidebarBtn).not.toBeNull();
    expect(cmdBtn).not.toBeNull();
    expect(sidebarBtn!.x).toBeGreaterThan(600);
    expect(sidebarBtn!.x).toBeLessThan(cmdBtn!.x);
    expect(cmdBtn!.x - sidebarBtn!.x).toBeLessThan(60);

    const detailBefore = app.layout("id:main-detail-panel")!;
    expect(detailBefore.x).toBeGreaterThanOrEqual(180);

    // Focus the chat composer and press Ctrl+B (mod+b).
    await app.type("id:chat-composer", "draft");
    await app.keyboard.press("mod+b");
    await app.waitUntil(() => !app.shows("id:workspaces-section"), { timeout: 5000 });
    const detailAfter = app.layout("id:main-detail-panel")!;
    expect(detailAfter.x).toBeLessThanOrEqual(4);
    expect(detailAfter.width).toBeGreaterThan(detailBefore.width + 150);
    await app.waitUntil(() => app.storage()["zycode.sidebarCollapsed"] === "true", {
      timeout: 5000,
    });

    // Press Ctrl+B again to restore.
    await app.keyboard.press("mod+b");
    await app.waitUntil(() => app.shows("id:workspaces-section"), { timeout: 5000 });
    await app.waitUntil(() => app.storage()["zycode.sidebarCollapsed"] === "false", {
      timeout: 5000,
    });

    // Titlebar toggle button also collapses and expands.
    await app.press("id:titlebar-sidebar-btn");
    await app.waitUntil(() => !app.shows("id:workspaces-section"), { timeout: 5000 });
    await app.press("id:titlebar-sidebar-btn");
    await app.waitUntil(() => app.shows("id:workspaces-section"), { timeout: 5000 });

    // Restores collapsed state from storage on launch.
    const restored = await open("./App.tsx", {
      ...DESKTOP,
      storage: { "zycode.sidebarCollapsed": "true" },
    });
    await restored.waitFor("id:main-detail-panel");
    expect(restored.shows("id:workspaces-section")).toBe(false);
    await restored.keyboard.press("mod+b");
    await restored.waitUntil(() => restored.shows("id:workspaces-section"), { timeout: 5000 });
  });
});

describe("Diff Reviewer while the git state refreshes", () => {
  // `refreshGitState` gives a new status object after each stage, unstage and turn. When the
  // section with the commit input was built again for each one, the input lost the focus and the
  // user's next keys (and ADE E2E 7 failed at times on slow runners).
  test("a refresh keeps the focus and the text of the commit input", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "diff-refresh" } },
      clock: {},
    });
    await app.waitFor("id:ade-diff-commit-input");
    await app.type("id:ade-diff-commit-input", "ab");
    await app.clock!.runFor(1000);
    await app.keyboard.press("c");
    expect(app.value("id:ade-diff-commit-input")).toBe("abc");
  });
});

describe("OnboardingBanner reactivity", () => {
  test("OnboardingBanner reacts when configSummary changes after mount and hides on dismiss", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "onboarding-reactive" } },
    });
    expect(app.shows("id:onboarding-banner")).toBe(false);

    await app.press("id:toggle-model-missing");
    await app.waitUntil(() => app.shows("id:onboarding-banner"), { timeout: 5000 });

    await app.press("id:banner-dismiss-btn");
    await app.waitUntil(() => !app.shows("id:onboarding-banner"), { timeout: 5000 });
  });
});

describe("Sub-agent progress card (ACP extension X14)", () => {
  test("a swarm card sums up its board and lists its first tasks", () => {
    const card = {
      kind: "swarm" as const,
      goal: "Fix the parser",
      counts: { done: 2, doing: 1, todo: 2 },
      tasks: [
        { id: "t1", title: "Read", status: "done", worker: "w1" },
        { id: "t2", title: "Fix", status: "doing", worker: "w2" },
        { id: "t3", title: "Test", status: "todo" },
      ],
      more: 2,
    };
    // The same line as `ToolProgress::summary` in zycode-protocol.
    expect(progressSummary(card)).toBe("2/5 done · 1 doing · 2 todo");
    expect(progressRows(card)).toEqual([
      "✓ t1 Read [w1]",
      "▸ t2 Fix [w2]",
      "· t3 Test",
      "+2 more",
    ]);
  });

  test("a task card counts its tool calls and has no task rows", () => {
    const card = { kind: "task" as const, description: "Find it", toolCalls: 1, last: "read a.rs" };
    expect(progressSummary(card)).toBe("1 tool call");
    expect(progressRows(card)).toEqual([]);
    expect(statusMark("failed")).toBe("✗");
  });
});

describe("Result blocks (ACP extension X15)", () => {
  test("a table lines up its columns as zycode-protocol does", () => {
    // The same lines as `ResultBlock::text_lines` in zycode-protocol, without the title.
    expect(
      tableLines({
        kind: "table",
        title: "Board",
        columns: [{ name: "Task" }, { name: "Status" }, { name: "Tokens", align: "right" }],
        rows: [
          ["t1 write the note", "done", "27"],
          ["t2 check", "failed", "1500"],
        ],
        more: 3,
      }),
    ).toEqual([
      "Task               Status  Tokens",
      "t1 write the note  done        27",
      "t2 check           failed    1500",
      "+3 more rows",
    ]);
  });

  test("a wide character takes two columns, as in zycode-protocol", () => {
    expect(
      tableLines({
        kind: "table",
        columns: [{ name: "Task" }, { name: "Status" }],
        rows: [
          ["t1 读取与解析", "done"],
          ["t2 check", "doing"],
        ],
      }),
    ).toEqual(["Task           Status", "t1 读取与解析  done", "t2 check       doing"]);
    expect(textColumns("e\u0301")).toBe(1);
    expect(textColumns("ｗ")).toBe(2);
  });

  test("a block of an unknown kind is left out", () => {
    const blocks = [
      { kind: "facts" as const, title: "Sub-agent", items: [{ label: "Agent", value: "explore" }] },
      { kind: "chart" } as never,
    ];
    expect(knownBlocks(blocks).map((b) => b.kind)).toEqual(["facts"]);
    expect(knownBlocks(null)).toEqual([]);
  });

  test("files and checklist marks match zycode-protocol", () => {
    expect(
      fileLines({
        kind: "files",
        title: "4 matches in 2 files",
        items: [
          { path: "src/a.rs", line: 3, count: 3 },
          { path: "b.rs", line: 9, count: 1 },
        ],
        more: 1,
      }),
    ).toEqual(["src/a.rs:3  (3)", "b.rs:9  (1)", "+1 more files"]);
    expect(["done", "doing", "blocked", "new"].map(checklistMark)).toEqual(["✓", "▸", "!", "·"]);
  });
});

describe("Form questions (ask_user_question)", () => {
  const params = {
    message: "The agent asks 2 questions.",
    requestedSchema: {
      type: "object",
      properties: {
        q1: {
          type: "string",
          title: "Which database?",
          description: "Database",
          oneOf: [
            { const: "Postgres", title: "Postgres" },
            { const: "SQLite", title: "SQLite" },
          ],
        },
        q2: {
          type: "array",
          title: "Which checks?",
          description: "Checks",
          items: { anyOf: [{ const: "Lint", title: "Lint" }, { const: "Tests", title: "Tests" }] },
        },
      },
      required: ["q1", "q2"],
    },
    _meta: {
      "pi/questions": [
        {
          question: "Which database?",
          header: "Database",
          multiSelect: false,
          options: [
            { label: "Postgres", description: "The server one" },
            { label: "SQLite", description: "" },
          ],
        },
        {
          question: "Which checks?",
          header: "Checks",
          multiSelect: true,
          options: [
            { label: "Lint", description: "" },
            { label: "Tests", description: "" },
          ],
        },
      ],
    },
  };

  test("reads the metadata first and the schema without it", () => {
    const fromMeta = formQuestions(params);
    expect(fromMeta.map((q) => q.key)).toEqual(["q1", "q2"]);
    expect(fromMeta[0]!.options[0]!.description).toBe("The server one");
    const bare: Record<string, unknown> = { ...params };
    delete bare._meta;
    const fromSchema = formQuestions(bare);
    expect(fromSchema.map((q) => q.question)).toEqual(["Which database?", "Which checks?"]);
    expect(fromSchema[1]!.multiSelect).toBe(true);
    expect(fromSchema[1]!.options.map((o) => o.label)).toEqual(["Lint", "Tests"]);
    expect(formQuestions(null)).toEqual([]);
  });

  test("builds the ACP result: typed text replaces a single choice, adds to a multiple one", () => {
    const qs = formQuestions(params);
    let a1 = toggleOption(qs[0]!, undefined, "SQLite");
    a1 = typeOther(qs[0]!, a1, "MySQL");
    expect(a1).toEqual({ picked: [], other: "MySQL" });
    let a2 = toggleOption(qs[1]!, undefined, "Lint");
    a2 = toggleOption(qs[1]!, a2, "Tests");
    a2 = typeOther(qs[1]!, a2, "Fuzz");
    const answers = { q1: a1, q2: a2 };
    expect(allAnswered(qs, answers)).toBe(true);
    expect(allAnswered(qs, { q1: a1 })).toBe(false);
    expect(acceptResult(qs, answers)).toEqual({
      action: "accept",
      content: { q1: "MySQL", q2: ["Lint", "Tests", "Fuzz"] },
    });
  });
});

describe("Context card grid and tooltips", () => {
  test("splits 100 cells into 4 rows of 25 and formats per-cell tooltip labels", () => {
    const card = {
      header: "12.0k / 200k tokens (6.00%)",
      cells: [...Array<string>(6).fill("tool_definitions"), ...Array<null>(94).fill(null)],
      rows: [
        { kind: "tool_definitions", label: "Tool definitions", tokens: "3.4k", share: "34%", detail: "12 tools" },
        { kind: "free", label: "Free", tokens: "188k" },
      ],
      counter: "Part sizes are estimates.",
      count: "local" as const,
    };
    const rows = contextGridRows(card.cells);
    expect(CONTEXT_GRID_COLUMNS).toBe(25);
    expect(rows).toHaveLength(4);
    expect(rows.every((r) => r.length === 25)).toBe(true);
    expect(contextCellTooltip(card, "tool_definitions")).toBe(
      "Tool definitions (12 tools) · 3.4k tokens · 6% of window (34% of used)",
    );
    expect(contextCellTooltip(card, null)).toBe("Free · 188k tokens · 94% of window");

    const noWindowCard = {
      ...card,
      cells: Array<string>(100).fill("tool_definitions"),
      rows: [card.rows[0]!],
    };
    expect(contextCellTooltip(noWindowCard, "tool_definitions")).toBe(
      "Tool definitions (12 tools) · 3.4k tokens (34%)",
    );
  });

  test("renders 4 full-width rows of 25 cells and shows tooltips when hovering cells", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "context-card" } },
      clock: {},
    });
    await app.waitFor("id:context-card-grid");

    // 4 rows (within 3-5 rows max) and no 5th row.
    expect(app.shows("id:context-card-grid-row-0")).toBe(true);
    expect(app.shows("id:context-card-grid-row-3")).toBe(true);
    expect(app.shows("id:context-card-grid-row-4")).toBe(false);

    // Grid spans the inner width of the card (768px card minus 32px horizontal padding).
    const shell = app.layout("id:context-card-shell");
    const grid = app.layout("id:context-card-grid");
    const cell0 = app.layout("id:context-card-cell-0");
    const cell24 = app.layout("id:context-card-cell-24");
    const cell25 = app.layout("id:context-card-cell-25");
    expect(shell).not.toBeNull();
    expect(grid).not.toBeNull();
    expect(cell0).not.toBeNull();
    expect(cell24).not.toBeNull();
    expect(cell25).not.toBeNull();
    expect(grid!.width).toBeGreaterThanOrEqual(shell!.width - 40);
    expect(Math.round(cell0!.y)).toBe(Math.round(cell24!.y));
    expect(cell25!.y).toBeGreaterThan(cell0!.y);

    // Hovering a filled cell shows its category tooltip.
    await app.hover("id:context-card-cell-0");
    await app.clock!.runFor(200);
    await app.waitUntil(
      () => app.texts().includes("Tool definitions (12 tools) · 3.4k tokens · 6% of window (34% of used)"),
      { timeout: 5000 },
    );

    // Moving to a free cell shows the free-space tooltip.
    await app.hover("id:context-card-cell-50");
    await app.clock!.runFor(200);
    await app.waitUntil(
      () => app.texts().includes("Free · 188k tokens · 94% of window"),
      { timeout: 5000 },
    );
  });
});

describe("Window close behavior", () => {
  test("hides to tray when tray exists, minimizes when tray is missing, and quits when configured or on OS shutdown", () => {
    expect(resolveWindowCloseAction(true, "closeButton", true)).toBe("hide");
    expect(resolveWindowCloseAction(true, "shortcut", true)).toBe("hide");
    expect(resolveWindowCloseAction(true, undefined, true)).toBe("hide");
    expect(resolveWindowCloseAction(true, "closeButton", false)).toBe("minimize");
    expect(resolveWindowCloseAction(false, "closeButton", true)).toBe("quit");
    expect(resolveWindowCloseAction(false, "closeButton", false)).toBe("quit");
    expect(resolveWindowCloseAction(true, "system", true)).toBe("quit");
    expect(resolveWindowCloseAction(true, "system", false)).toBe("quit");
  });

  test("surfaces pending approvals at the top of the tray menu", () => {
    const store = createAdeStore();
    const actions = {
      showMainWindow: () => {},
      hideMainWindow: () => {},
      toggleSidebar: () => {},
      quitApp: () => {},
    };
    const labels = () =>
      buildTrayMenu(store, actions)
        .filter(
          (x): x is { label: string } =>
            typeof x === "object" && x !== null && "label" in x && typeof x.label === "string",
        )
        .map((x) => x.label);

    expect(labels().some((l) => l.includes("Pending Approvals"))).toBe(false);

    store.snapshots.set({
      s1: {
        snapshot_seq: 1,
        daemon_epoch: "epoch-1",
        committed_messages: [],
        in_flight_assistant: null,
        running_tools: [],
        pending_approvals: [
          {
            request_id: "ap-1",
            session_id: "s1",
            tool_name: "bash",
            summary: "echo hi",
            payload: {},
            requested_at_ms: 1,
            seq: 1,
            options: [],
          },
        ],
        pending_steers: [],
        session_meta: {
          session_id: "s1",
          cwd: "/tmp",
          status: "busy",
          engine: "rust",
          thinking_level: "off",
          permission_mode: "ask",
        },
      },
    });
    expect(labels()[0]).toBe("Review Pending Approvals (1)");
  });

  test("surfaces the agent's open questions in the tray menu, and opens the chat that asks", () => {
    const store = createAdeStore();
    let shown = 0;
    const actions = {
      showMainWindow: () => {
        shown += 1;
      },
      hideMainWindow: () => {},
      toggleSidebar: () => {},
      quitApp: () => {},
    };
    const questionItem = () =>
      buildTrayMenu(store, actions).find(
        (x): x is { label: string; onSelect: () => void } =>
          typeof x === "object" &&
          x !== null &&
          "label" in x &&
          typeof x.label === "string" &&
          x.label.startsWith("Answer the Agent's Questions"),
      );
    const snapshot = (sessionId: string) => ({
      snapshot_seq: 1,
      daemon_epoch: "epoch-1",
      committed_messages: [],
      in_flight_assistant: null,
      running_tools: [],
      pending_approvals: [],
      pending_steers: [],
      session_meta: {
        session_id: sessionId,
        cwd: "/tmp",
        status: "busy" as const,
        engine: "rust",
        thinking_level: "off",
        permission_mode: "ask",
      },
    });
    const question = (sessionId: string, requestId: string, at: number) => ({
      request_id: requestId,
      session_id: sessionId,
      params: {},
      requested_at_ms: at,
    });

    expect(questionItem()).toBe(undefined);

    store.snapshots.set({ s1: snapshot("s1"), s2: snapshot("s2") });
    store.pendingQuestions.set({
      s1: [question("s1", "q-new", 20)],
      s2: [question("s2", "q-old", 10)],
      // A deleted session: no snapshot, so its question counts no more.
      gone: [question("gone", "q-gone", 1)],
    });
    store.activeSessionId.set("s1");
    store.activeTab.set("settings");
    expect(store.allPendingQuestions().map((q) => q.request_id)).toEqual(["q-old", "q-new"]);
    expect(questionItem()?.label).toBe("Answer the Agent's Questions (2)");

    // The menu item shows the window and the chat with the oldest question.
    questionItem()!.onSelect();
    expect(shown).toBe(1);
    expect(store.activeTab()).toBe("chat");
    expect(store.activeSessionId()).toBe("s2");

    // A pressed notification names its question.
    store.openPendingQuestion("q-new");
    expect(store.activeSessionId()).toBe("s1");

    store.pendingQuestions.set({});
    expect(questionItem()).toBe(undefined);
  });

  test("notifies of approvals and questions, oldest first, without the text of a question", () => {
    const alerts = pendingAlerts(
      [
        {
          request_id: "ap-1",
          session_id: "s1",
          tool_name: "bash",
          summary: "echo hi",
          payload: {},
          requested_at_ms: 20,
          seq: 1,
          options: [],
        },
      ],
      [
        {
          request_id: "q-1",
          session_id: "s2",
          params: { message: "Which secret database?" },
          requested_at_ms: 10,
        },
      ],
    );
    expect(alerts).toEqual([
      {
        id: "question:q-1",
        title: "zycode has a question for you",
        body: "The agent waits for your answer.",
      },
      {
        id: "approval:ap-1",
        title: "zycode needs your approval",
        body: "Action waiting for approval: bash",
      },
    ]);
    expect(alerts.map((alert) => alertTarget(alert.id))).toEqual([
      { kind: "question", requestId: "q-1" },
      { kind: "approval", requestId: "ap-1" },
    ]);
    expect(alertTarget("tray-hidden")).toBe(null);
  });

  test("defaults to Hide to System Tray in Settings, switches to Quit App, and persists across restarts", async () => {
    const app = await open("./App.tsx", DESKTOP);
    await app.waitFor("id:nav-ade-settings");
    await app.press("id:nav-ade-settings");
    await app.waitFor("id:settings-window-close-card");

    // Default behavior is Hide to System Tray.
    expect(app.shows("id:settings-close-tray")).toBe(true);
    expect(app.shows("id:settings-close-quit")).toBe(true);
    expect(app.texts()).toContain("Window Close: Hide to Tray");

    // Switch to Quit App in Settings and verify storage persistence and Daemon button sync.
    await app.press("id:settings-close-quit");
    await app.waitUntil(
      () => app.storage()[MINIMIZE_TO_TRAY_STORAGE_KEY] === "false",
      { timeout: 5000 },
    );
    await app.waitUntil(
      () => app.texts().includes("Window Close: Quit & Stop Daemon"),
      { timeout: 5000 },
    );

    // Restores Quit App preference from storage on next launch and can switch back to tray.
    const restored = await open("./App.tsx", {
      ...DESKTOP,
      storage: { [MINIMIZE_TO_TRAY_STORAGE_KEY]: "false" },
    });
    await restored.waitFor("id:nav-ade-settings");
    await restored.press("id:nav-ade-settings");
    await restored.waitFor("id:settings-window-close-card");
    await restored.waitUntil(
      () => restored.texts().includes("Window Close: Quit & Stop Daemon"),
      { timeout: 5000 },
    );

    await restored.press("id:settings-close-tray");
    await restored.waitUntil(
      () => restored.storage()[MINIMIZE_TO_TRAY_STORAGE_KEY] === "true",
      { timeout: 5000 },
    );
    await restored.waitUntil(
      () => restored.texts().includes("Window Close: Hide to Tray"),
      { timeout: 5000 },
    );
  });
});
