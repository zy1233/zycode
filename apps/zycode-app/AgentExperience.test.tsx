// Tests for the redesigned desktop agent UX (Codex / Claude Code workflow):
// - Pure presentation & navigation helpers (toolPresentation.ts, paletteNav.ts)
// - Composer inline Model / Thinking / Permission popovers + focus-scoped & rapid Shift+Tab
// - File drop & clipboard paste path/MIME/size handling
// - Command Palette screen-order grouped sections & keyboard navigation
// - Slash autocomplete keyboard navigation
// - Docked scrollable approval card with command preview & Split Diff Workbench layout

import { describe, expect, open, test } from "nsh/test";
import { ZycodeEnv } from "zycode-nshm";
import {
  clampSelection,
  computeScrollIntoViewY,
  groupPaletteItems,
  scorePaletteMatch,
  stepSelection,
} from "./src/ade/paletteNav";
import {
  bytesToBase64,
  extractApprovalPreview,
  formatFileMentionPath,
  formatToolDuration,
  isImageFile,
  MAX_IMAGE_ATTACHMENT_BYTES,
  nextSafePermissionMode,
  parseFileUriToPath,
  permissionModeIcon,
  resolveSupportedImageMime,
  shortModelLabel,
  summarizeToolDiffs,
  toolIconName,
} from "./src/ade/toolPresentation";
import type { PendingApproval } from "./src/ade/types";

const DESKTOP = { width: 1280, height: 860, platform: "linux" as const };
const HARNESS = "./src/ade/AgentExperienceHarness.tsx";
const normUnix = (p: string) => p.replace(/[\\/]+$/, "");
const normWin = (p: string) => p.replace(/[\\/]+$/, "").replace(/\//g, "\\").toLowerCase();

describe("toolPresentation helpers", () => {
  test("maps built-in and MCP tool names to semantic icons", () => {
    expect(toolIconName("bash")).toBe("terminal");
    expect(toolIconName("shell")).toBe("terminal");
    expect(toolIconName("read")).toBe("file-text");
    expect(toolIconName("edit")).toBe("pencil");
    expect(toolIconName("write")).toBe("pencil");
    expect(toolIconName("grep")).toBe("search");
    expect(toolIconName("find")).toBe("search");
    expect(toolIconName("ls")).toBe("folder-open");
    expect(toolIconName("swarm")).toBe("kanban");
    expect(toolIconName("task")).toBe("kanban");
    expect(toolIconName("submit_plan")).toBe("list-checks");
    expect(toolIconName("mcp/web_fetch")).toBe("globe");
    expect(toolIconName("workflow")).toBe("code");
    expect(toolIconName("unknown_custom_tool")).toBe("wrench");
    expect(toolIconName(null)).toBe("wrench");
  });

  test("summarizes single-hunk and multi-hunk file diffs accurately using Myers line diff", () => {
    expect(summarizeToolDiffs(null)).toBeNull();
    expect(summarizeToolDiffs([])).toBeNull();
    expect(
      summarizeToolDiffs([
        {
          path: "src/a.ts",
          old_text: "line1\nold2\nline3\nline4\n",
          new_text: "line1\nnew2a\nnew2b\nline3\nline4\n",
        },
        {
          path: "src/b.ts",
          old_text: "",
          new_text: "hello\nworld\n",
        },
      ]),
    ).toEqual({ files: 2, added: 4, deleted: 1 });

    // Multi-hunk edit inside a 120-line file (lines 10 and 100 changed) must report +2 -2, not +91 -91.
    const oldLines = Array.from({ length: 120 }, (_, i) => `const line_${i + 1} = ${i + 1};`);
    const newLines = [...oldLines];
    newLines[9] = "const line_10 = 10_000;";
    newLines[99] = "const line_100 = 100_000;";
    expect(
      summarizeToolDiffs([
        {
          path: "src/large.ts",
          old_text: `${oldLines.join("\n")}\n`,
          new_text: `${newLines.join("\n")}\n`,
        },
      ]),
    ).toEqual({ files: 1, added: 2, deleted: 2 });

    // Rewrite whose edit distance exceeds maxD (500) cleanly falls back to trimmed hunk counts.
    const oldRewrite = Array.from({ length: 300 }, (_, i) => `old_line_${i}`).join("\n");
    const newRewrite = Array.from({ length: 300 }, (_, i) => `new_line_${i}`).join("\n");
    expect(
      summarizeToolDiffs([{ path: "src/rewrite.ts", old_text: oldRewrite, new_text: newRewrite }]),
    ).toEqual({ files: 1, added: 300, deleted: 300 });
  });

  test("formats elapsed tool durations cleanly", () => {
    expect(formatToolDuration(1000, 1450)).toBe("450ms");
    expect(formatToolDuration(1000, 3500)).toBe("2.5s");
    expect(formatToolDuration(1000, 16000)).toBe("15s");
    expect(formatToolDuration(1000, 73000)).toBe("1m 12s");
    expect(formatToolDuration(1000, 121000)).toBe("2m");
    expect(formatToolDuration(1000, 1000)).toBeNull();
    expect(formatToolDuration(1000, null)).toBeNull();
  });

  test("extracts shell command and path previews from HITL approval payloads", () => {
    const mkApproval = (payload: unknown, summary = "{}"): PendingApproval => ({
      request_id: "r1",
      session_id: "s1",
      tool_name: "bash",
      summary,
      payload,
      requested_at_ms: 1,
      seq: 1,
      options: [],
    });

    expect(
      extractApprovalPreview(mkApproval({ toolCall: { rawInput: { command: "cargo test --lib" } } })),
    ).toEqual({ kind: "bash", content: "cargo test --lib" });
    expect(
      extractApprovalPreview(mkApproval({ input: { file_path: "apps/zycode-app/App.tsx" } })),
    ).toEqual({ kind: "path", content: "apps/zycode-app/App.tsx" });
    expect(extractApprovalPreview(mkApproval({}, "Run custom step"))).toEqual({
      kind: "text",
      content: "Run custom step",
    });
    expect(extractApprovalPreview(mkApproval({}, "{}"))).toBeNull();
  });

  test("shortens model labels and cycles safe permission modes without entering always-approve", () => {
    expect(shortModelLabel("openai/gpt-4.1", [{ id: "openai/gpt-4.1", name: "GPT-4.1" }])).toBe(
      "GPT-4.1",
    );
    expect(shortModelLabel("anthropic/claude-sonnet-4-5")).toBe("claude-sonnet-4-5");
    expect(shortModelLabel("gpt-4.1")).toBe("gpt-4.1");

    expect(nextSafePermissionMode("ask")).toBe("auto");
    expect(nextSafePermissionMode("auto")).toBe("plan");
    expect(nextSafePermissionMode("plan")).toBe("ask");
    expect(nextSafePermissionMode("always-approve")).toBe("ask");

    expect(permissionModeIcon("plan")).toBe("compass");
    expect(permissionModeIcon("auto")).toBe("zap");
    expect(permissionModeIcon("ask")).toBe("shield-check");
    expect(permissionModeIcon("always-approve")).toBe("alert-triangle");
  });

  test("resolves dropped file mentions relative to session cwd and keeps outside paths absolute", () => {
    // Session cwd is /work/zycode
    expect(formatFileMentionPath("/home/u/Downloads/README.md", "/work/zycode", normUnix)).toBe(
      "/home/u/Downloads/README.md",
    );
    expect(formatFileMentionPath("/work/zycode-wt/src/a.ts", "/work/zycode", normUnix)).toBe(
      "/work/zycode-wt/src/a.ts",
    );
    expect(formatFileMentionPath("/work/zycode/.wt/x/src/a.ts", "/work/zycode", normUnix)).toBe(
      ".wt/x/src/a.ts",
    );
    // Session cwd is a worktree under /work/zycode/.wt/x
    expect(
      formatFileMentionPath("/work/zycode/.wt/x/src/a.ts", "/work/zycode/.wt/x", normUnix),
    ).toBe("src/a.ts");
    expect(formatFileMentionPath("/work/zycode/README.md", "/work/zycode/.wt/x", normUnix)).toBe(
      "/work/zycode/README.md",
    );
    // Windows separator and case insensitivity
    expect(formatFileMentionPath("C:\\Work\\Repo\\src\\App.tsx", "c:/work/repo", normWin)).toBe(
      "src/App.tsx",
    );
    expect(formatFileMentionPath("D:\\Other\\README.md", "C:\\Work\\Repo", normWin)).toBe(
      "D:\\Other\\README.md",
    );
  });

  test("parses dropped file URIs, enforces picker image MIME & 10 MiB limits, and encodes base64", () => {
    expect(parseFileUriToPath("file:///tmp/my%20shot.png")).toBe("/tmp/my shot.png");
    expect(parseFileUriToPath("file:///C:/Users/dev/pic.jpg")).toBe("C:/Users/dev/pic.jpg");
    expect(parseFileUriToPath("https://example.com/a.png")).toBeNull();

    expect(MAX_IMAGE_ATTACHMENT_BYTES).toBe(10 * 1024 * 1024);
    expect(resolveSupportedImageMime("/tmp/shot.PNG")).toBe("image/png");
    expect(resolveSupportedImageMime("clipboard", "image/webp")).toBe("image/webp");
    expect(resolveSupportedImageMime("photo.jpeg", "image/jpg")).toBe("image/jpeg");
    expect(resolveSupportedImageMime("scan.tiff", "image/tiff")).toBeNull();
    expect(resolveSupportedImageMime("raw.bmp")).toBeNull();
    expect(resolveSupportedImageMime("vector.svg", "image/svg+xml")).toBeNull();
    expect(isImageFile("/tmp/shot.PNG")).toBe(true);
    expect(isImageFile("scan.tiff", "image/tiff")).toBe(false);
    expect(isImageFile("src/App.tsx")).toBe(false);

    expect(bytesToBase64(new Uint8Array([104, 105, 33]))).toBe("aGkh");
    expect(bytesToBase64(new Uint8Array([65]))).toBe("QQ==");
  });
});

describe("paletteNav helpers", () => {
  test("wraps circular selection, clamps bounds, groups in screen order, ranks prefix first, and computes scroll", () => {
    expect(stepSelection(0, -1, 4)).toBe(3);
    expect(stepSelection(3, 1, 4)).toBe(0);
    expect(stepSelection(1, 1, 4)).toBe(2);
    expect(stepSelection(0, 1, 0)).toBe(0);
    expect(clampSelection(5, 3)).toBe(2);
    expect(clampSelection(-1, 3)).toBe(0);

    // Grouping assigns sequential flatIndex in screen order and exposes matching orderedItems.
    const grouped = groupPaletteItems([
      { id: "a", section: "Nav" },
      { id: "b", section: "Session" },
      { id: "c", section: "Nav" },
    ]);
    expect(grouped.groups.map((g) => g.section)).toEqual(["Nav", "Session"]);
    expect(grouped.groups[0]!.entries.map((e) => e.flatIndex)).toEqual([0, 1]);
    expect(grouped.groups[1]!.entries.map((e) => e.flatIndex)).toEqual([2]);
    expect(grouped.orderedItems.map((i) => i.id)).toEqual(["a", "c", "b"]);

    // Scroll-into-view calculations.
    expect(computeScrollIntoViewY(20, 34, 0, 320)).toBeNull();
    expect(computeScrollIntoViewY(340, 34, 0, 320, 6)).toBe(60);
    expect(computeScrollIntoViewY(12, 34, 100, 320, 6)).toBe(6);

    const exact = scorePaletteMatch("diff", ["diff", "Nav"]);
    const prefix = scorePaletteMatch("diff", ["Diff Reviewer", "Nav"]);
    const boundary = scorePaletteMatch("diff", ["Go to Diff Reviewer", "Nav"]);
    const sub = scorePaletteMatch("diff", ["Modify indifference", "Nav"]);
    const miss = scorePaletteMatch("diff", ["Settings", "View"]);
    expect(exact).toBeLessThan(prefix);
    expect(prefix).toBeLessThan(boundary);
    expect(boundary).toBeLessThan(sub);
    expect(miss).toBe(-1);
  });
});

describe("Composer Dock inline pickers, focus-scoped Shift+Tab, Slash nav, and Drop/Paste", () => {
  test("switches model, thinking level, and mode from popovers, scopes Shift+Tab to composer focus, and handles rapid double press", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat", trusted: false, delayModeMs: 40 } },
    });
    await app.waitFor("id:chat-model-picker-btn");
    await app.waitFor("id:chat-think-picker-btn");
    await app.waitFor("id:chat-mode-picker-btn");
    await app.waitFor("id:chat-composer-newline-hint");

    // Tool call card shows inline diff stats (+2 -1) and duration (1.2s).
    expect(app.texts()).toContain("+2");
    expect(app.texts()).toContain("-1");
    expect(app.texts()).toContain("1.2s");
    expect(app.texts().some((t) => t.includes("Shift+Enter"))).toBe(true);

    // Finished messages expose speaker group containers ("You" / "zycode") without hiding child controls.
    const userMsgA11y = app.accessibility("id:chat-msg-u1");
    const assistantMsgA11y = app.accessibility("id:chat-msg-a1");
    expect(userMsgA11y?.role).toBe("group");
    expect(userMsgA11y?.name).toBe("You");
    expect(assistantMsgA11y?.role).toBe("group");
    expect(assistantMsgA11y?.name).toBe("zycode");
    expect(assistantMsgA11y?.children.some((c) => c.name === "Copy message")).toBe(true);
    expect(assistantMsgA11y?.children.some((c) => c.name === "Copy code")).toBe(true);

    // Model picker popover opens and switches model.
    await app.press("id:chat-model-picker-btn");
    await app.waitFor("id:chat-model-popover");
    await app.press("id:chat-model-anthropic/claude-sonnet-4-5");
    await app.waitFor("id:chat-model-popover", { state: "gone" });
    await app.waitUntil(() => app.texts().includes("Claude Sonnet 4.5"), { timeout: 5000 });

    // Thinking depth picker popover switches level.
    await app.press("id:chat-think-picker-btn");
    await app.waitFor("id:chat-think-popover");
    await app.press("id:chat-think-high");
    await app.waitFor("id:chat-think-popover", { state: "gone" });
    await app.waitUntil(() => app.texts().includes("high"), { timeout: 5000 });

    // Mode picker disables always-approve on untrusted workspace and allows switching to plan.
    await app.press("id:chat-mode-picker-btn");
    await app.waitFor("id:chat-mode-popover");
    expect(app.enabled("id:chat-mode-always-approve")).toBe(false);
    await app.press("id:chat-mode-plan");
    await app.waitFor("id:chat-mode-popover", { state: "gone" });
    await app.waitUntil(() => app.texts().some((t) => t.includes("mode=plan")), { timeout: 5000 });

    // When focus is inside /btw input (not main composer), Shift+Tab MUST NOT change permission mode.
    await app.press("id:btw-toggle-btn");
    await app.waitFor("id:btw-input");
    await app.type("id:btw-input", "side check");
    await app.keyboard.press("shift+tab");
    await app.wait(80);
    expect(app.texts().some((t) => t.includes("mode=plan"))).toBe(true);
    await app.press("id:btw-close-btn");

    // Focus the main composer: two rapid Shift+Tab presses advance two steps (plan -> ask -> auto)
    // even while the async permission update is in flight.
    await app.type("id:chat-composer", "check");
    await app.keyboard.press("shift+tab");
    await app.keyboard.press("shift+tab");
    await app.waitUntil(() => app.texts().some((t) => t.includes("mode=auto")), { timeout: 5000 });

    // One more Shift+Tab wraps auto -> plan cleanly.
    await app.keyboard.press("shift+tab");
    await app.waitUntil(() => app.texts().some((t) => t.includes("mode=plan")), { timeout: 5000 });
  });

  test("navigates slash autocomplete with Down and accepts with Tab while composer has focus", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat", trusted: true } },
    });
    await app.waitFor("id:chat-composer");
    await app.type("id:chat-composer", "/");
    await app.waitFor("id:chat-slash-palette");

    // First command is /review, second is /plan: Down + Tab completes /plan.
    await app.keyboard.press("down");
    await app.keyboard.press("tab");
    await app.waitUntil(() => app.value("id:chat-composer") === "/plan ", { timeout: 5000 });
  });

  test("drops files using session cwd (keeping external files absolute) and ignores image on text+image paste", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat", trusted: true, cwd: "/work/zycode/.wt/x" } },
    });
    await app.waitFor("id:chat-composer-dropzone");

    // File outside cwd stays absolute; file inside worktree cwd becomes relative to cwd.
    await app.dropFiles("id:chat-composer-dropzone", [
      "file:///home/u/Downloads/README.md",
      "file:///work/zycode-wt/src/a.ts",
      "file:///work/zycode/.wt/x/src/a.ts",
    ]);
    await app.waitUntil(
      () =>
        app.value("id:chat-composer") ===
        "@/home/u/Downloads/README.md @/work/zycode-wt/src/a.ts @src/a.ts ",
      { timeout: 5000 },
    );

    // Prepare tiny real files in a temp sandbox directory to exercise real clipboard paste.
    const sandbox = JSON.parse(ZycodeEnv.createE2eSandbox("paste-ux")) as {
      root: string;
      repo_path: string;
    };
    await ZycodeEnv.writeE2eFile(sandbox.root, "tiny.png", "png-placeholder");
    await ZycodeEnv.writeE2eFile(sandbox.root, "scan.tiff", "tiff-placeholder");

    // Text + image clipboard (e.g. spreadsheet cells): inserts text and skips image attachment.
    await app.clear("id:chat-composer");
    await app.paste("id:chat-composer", {
      text: "A1\tB1",
      files: [`${sandbox.root}/tiny.png`],
    });
    await app.wait(60);
    expect(app.shows("id:chat-attach-chip-0")).toBe(false);

    // Unsupported image format (TIFF) without text reports error and does not attach.
    await app.paste("id:chat-composer", {
      files: [`${sandbox.root}/scan.tiff`],
    });
    await app.waitFor("id:chat-attach-error");
    expect(app.shows("id:chat-attach-chip-0")).toBe(false);

    // Supported PNG without text attaches cleanly.
    await app.paste("id:chat-composer", {
      files: [`${sandbox.root}/tiny.png`],
    });
    await app.waitFor("id:chat-attach-chip-0");
  });

  test("docks approval card cleanly above the composer with scrollable command preview", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat-approval", trusted: true, longApproval: true } },
    });
    await app.waitFor("id:chat-approval-banner");
    await app.waitFor("id:chat-approval-preview");
    await app.waitFor("id:chat-composer");

    // Long multi-line command is rendered inside a scrollable preview without truncating lines.
    expect(app.texts().some((t) => t.includes("echo line-6-visible-when-scrollable"))).toBe(true);
    const timeline = app.layout("id:chat-timeline")!;
    const approval = app.layout("id:chat-approval-banner")!;
    const composer = app.layout("id:chat-composer")!;
    // Approval sits docked at the bottom: below the timeline and above the composer input.
    expect(approval.y).toBeGreaterThanOrEqual(timeline.y + timeline.height - 2);
    expect(approval.y + approval.height).toBeLessThanOrEqual(composer.y + 4);
  });
});

describe("Command Palette grouped sections and screen-order keyboard navigation", () => {
  test("groups commands in screen order when filtered and executes the highlighted screen row on Submit", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "palette" } },
    });
    await app.waitFor("id:titlebar-cmd-palette-btn");
    await app.press("id:titlebar-cmd-palette-btn");
    await app.waitFor("id:command-palette");

    // Renders section headers rather than flat "Navigation: Go to..." prefixes.
    expect(app.shows("id:cmd-section-Navigation")).toBe(true);
    expect(app.texts().some((t) => t.startsWith("Navigation: "))).toBe(false);
    // Shows real session title (first user prompt) in Sessions section.
    expect(app.texts().some((t) => t.includes("Refactor the composer to match Codex"))).toBe(true);

    // Filter with "s" (interleaves sections by score before grouping), press Down twice, and
    // verify the 3rd rendered row in screen order receives the highlight (never jumping sections).
    await app.type("id:command-palette-input", "s");
    await app.waitFor("id:command-palette-scroll");
    const renderedIds = app
      .layoutTree()
      .flatMap(function collect(node): { id: string; y: number }[] {
        const own = node.testID?.startsWith("cmd-item-")
          ? [{ id: node.testID, y: node.frame.y }]
          : [];
        return [...own, ...node.children.flatMap(collect)];
      })
      .sort((a, b) => a.y - b.y);
    expect(renderedIds.length).toBeGreaterThanOrEqual(4);
    const activeBg0 = app.viewStyle(`id:${renderedIds[0]!.id}`)?.backgroundColor;
    const idleBg2Before = app.viewStyle(`id:${renderedIds[2]!.id}`)?.backgroundColor;
    expect(activeBg0).not.toBe(idleBg2Before);

    await app.keyboard.press("down");
    await app.keyboard.press("down");
    await app.waitUntil(
      () => app.viewStyle(`id:${renderedIds[2]!.id}`)?.backgroundColor === activeBg0,
      { timeout: 5000 },
    );

    // Filter to permission modes and move selection with Down before submitting.
    await app.clear("id:command-palette-input");
    await app.type("id:command-palette-input", "Permission Mode");
    await app.waitFor("id:cmd-item-mode-ask");
    await app.waitFor("id:cmd-item-mode-auto");
    await app.keyboard.press("down");
    await app.submit("id:command-palette-input");
    await app.waitFor("id:command-palette", { state: "gone" });
    await app.waitUntil(() => app.texts().some((t) => t.includes("mode=auto")), { timeout: 5000 });
  });
});

describe("Split Diff Workbench layout, strict segments, and Master-Detail file jump", () => {
  test("places grouped changed-files sidebar beside DiffView, keeps segments strict, and jumps on file click", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "diff" } },
    });
    await app.waitFor("id:ade-diff-files-panel");
    await app.waitFor("id:ade-diff-view");

    const filesPanel = app.layout("id:ade-diff-files-panel")!;
    const diffView = app.layout("id:ade-diff-view")!;
    // Side-by-side master-detail layout: file rail on the left, DiffView on the right.
    expect(filesPanel.x + filesPanel.width).toBeLessThanOrEqual(diffView.x + 12);
    expect(diffView.height).toBeGreaterThan(600);
    expect(app.texts().some((t) => t.includes("Staged (1)"))).toBe(true);
    expect(app.texts().some((t) => t.includes("Modified (1)"))).toBe(true);
    expect(app.texts().some((t) => t.includes("Untracked (1)"))).toBe(true);

    // Pressing Split again keeps layout=split (never toggles back to unified).
    await app.press("id:ade-diff-layout-btn");
    expect(app.texts().some((t) => t.includes("layout=split"))).toBe(true);
    await app.press("id:ade-diff-unified-btn");
    await app.waitUntil(() => app.texts().some((t) => t.includes("layout=unified")), { timeout: 5000 });
    await app.press("id:ade-diff-layout-btn");
    await app.waitUntil(() => app.texts().some((t) => t.includes("layout=split")), { timeout: 5000 });

    // Initially in Unstaged scope: shows ChatWorkspace.tsx patch line, not App.tsx staged patch line.
    await app.waitUntil(() => app.texts().some((t) => t.includes("const sleek = true;")), {
      timeout: 5000,
    });
    expect(app.texts().some((t) => t.includes('const header = "slim";'))).toBe(false);

    // Pressing Staged switches to App.tsx patch; pressing Staged a second time stays in Staged scope.
    await app.press("id:ade-diff-staged-btn");
    await app.waitUntil(() => app.texts().some((t) => t.includes('const header = "slim";')), {
      timeout: 5000,
    });
    expect(app.texts().some((t) => t.includes("const sleek = true;"))).toBe(false);
    await app.press("id:ade-diff-staged-btn");
    await app.wait(40);
    expect(app.texts().some((t) => t.includes('const header = "slim";'))).toBe(true);
    expect(app.texts().some((t) => t.includes("const sleek = true;"))).toBe(false);

    // Switch back to Unstaged (staged patch disappears), then click the staged file row -> jumps to Staged App.tsx diff.
    await app.press("id:ade-diff-unstaged-btn");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes("const sleek = true;")) &&
        !app.texts().some((t) => t.includes('const header = "slim";')),
      { timeout: 5000 },
    );
    await app.press("id:ade-diff-file-staged-apps/zycode-app/App.tsx");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t.includes('const header = "slim";')) &&
        !app.texts().some((t) => t.includes("const sleek = true;")),
      { timeout: 5000 },
    );
  });

  test("clears stale gitStatus when switching to a non-git workspace or when git status errors", async () => {
    const { createAdeStore } = await import("./src/ade/store");
    const store = createAdeStore();
    store.connected.set(true);
    store.activeWorkspacePath.set("/work/repo-a");
    store.gitStatus.set({
      branch: "feat/old-branch",
      staged: ["a.ts"],
      modified: ["b.ts"],
      untracked: [],
    });
    store.gitDiff.set("diff --git a/b.ts b/b.ts");

    // Switching to another workspace immediately clears stale git status & diff even before RPC resolves
    // (and if the RPC errors because the new folder is not a git repo, gitStatus stays null).
    await store.selectWorkspace("/work/plain-folder");
    expect(store.activeWorkspacePath()).toBe("/work/plain-folder");
    expect(store.gitStatus()).toBeNull();
    expect(store.gitDiff()).toBe("");
  });

  test("store pendingPermissionMode advances across rapid calls, ignores stale resolutions, and rolls back on error", async () => {
    const { createAdeStore } = await import("./src/ade/store");
    const pendingResolvers: Array<{
      mode: string;
      resolve: (v: string) => void;
      reject: (e: Error) => void;
    }> = [];
    let serverMode = "ask";
    let seq = 1;
    const makeSnap = (mode: string) => ({
      snapshot_seq: ++seq,
      daemon_epoch: "epoch-store-mode",
      session_meta: {
        session_id: "sess-mode-1",
        cwd: "/work/zycode",
        workspace_root: "/work/zycode",
        engine: "rust",
        status: "idle" as const,
        permission_mode: mode,
        thinking_level: "medium",
      },
      committed_messages: [],
      in_flight_assistant: null,
      active_tool_calls: [],
      running_tools: [],
      pending_approvals: [],
      pending_steers: [],
      has_more_history: false,
    });

    const store = createAdeStore({
      native: {
        setPermissionMode: (_sid: string, mode: string) =>
          new Promise<string>((resolve, reject) => {
            pendingResolvers.push({ mode, resolve, reject });
          }),
        attachSession: async () => JSON.stringify({ snapshot: makeSnap(serverMode) }),
        listSessions: async () => JSON.stringify([makeSnap(serverMode).session_meta]),
        listQuestions: async () => "[]",
      },
    });
    const initial = makeSnap("ask");
    store.connected.set(true);
    store.sessions.set([initial.session_meta]);
    store.activeSessionId.set("sess-mode-1");
    store.snapshots.set({ "sess-mode-1": initial });

    // Two rapid mode changes before either RPC finishes: activePermissionMode steps synchronously.
    const first = store.setActivePermissionMode("auto");
    expect(store.activePermissionMode()).toBe("auto");
    const second = store.setActivePermissionMode("plan");
    expect(store.activePermissionMode()).toBe("plan");
    expect(pendingResolvers.map((r) => r.mode)).toEqual(["auto", "plan"]);

    // Resolve the second call first, then let the stale first call settle: mode MUST stay "plan".
    serverMode = "plan";
    pendingResolvers[1]!.resolve("plan");
    await second;
    expect(store.activePermissionMode()).toBe("plan");

    pendingResolvers[0]!.resolve("auto");
    await first;
    expect(store.activePermissionMode()).toBe("plan");

    // Failed RPC clears pendingPermissionMode and rolls back to the server snapshot mode ("plan").
    const failing = store.setActivePermissionMode("ask");
    expect(store.activePermissionMode()).toBe("ask");
    pendingResolvers[2]!.reject(new Error("daemon busy"));
    await failing;
    expect(store.activePermissionMode()).toBe("plan");
    expect(store.sessionError()).toContain("daemon busy");
  });
});
