// Tests for the redesigned desktop agent UX (Codex / Claude Code workflow):
// - Pure presentation & navigation helpers (toolPresentation.ts, paletteNav.ts)
// - Composer inline Model / Thinking / Permission popovers + Shift+Tab cycling
// - Command Palette grouped sections & keyboard navigation
// - Slash autocomplete keyboard navigation
// - Docked approval card with command preview & Split Diff Workbench layout

import { describe, expect, open, test } from "nsh/test";
import {
  clampSelection,
  groupPaletteItems,
  scorePaletteMatch,
  stepSelection,
} from "./src/ade/paletteNav";
import {
  bytesToBase64,
  extractApprovalPreview,
  formatToolDuration,
  isImageFile,
  nextSafePermissionMode,
  parseFileUriToPath,
  permissionModeIcon,
  shortModelLabel,
  summarizeToolDiffs,
  toolIconName,
} from "./src/ade/toolPresentation";
import type { PendingApproval } from "./src/ade/types";

const DESKTOP = { width: 1280, height: 860, platform: "linux" as const };
const HARNESS = "./src/ade/AgentExperienceHarness.tsx";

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

  test("summarizes file diffs with prefix/suffix trimming", () => {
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

  test("parses dropped file URIs, detects images, and encodes base64", () => {
    expect(parseFileUriToPath("file:///tmp/my%20shot.png")).toBe("/tmp/my shot.png");
    expect(parseFileUriToPath("file:///C:/Users/dev/pic.jpg")).toBe("C:/Users/dev/pic.jpg");
    expect(parseFileUriToPath("https://example.com/a.png")).toBeNull();

    expect(isImageFile("/tmp/shot.PNG")).toBe(true);
    expect(isImageFile("clipboard", "image/webp")).toBe(true);
    expect(isImageFile("src/App.tsx")).toBe(false);

    expect(bytesToBase64(new Uint8Array([104, 105, 33]))).toBe("aGkh");
    expect(bytesToBase64(new Uint8Array([65]))).toBe("QQ==");
  });
});

describe("paletteNav helpers", () => {
  test("wraps circular selection, clamps bounds, groups sections, and ranks prefix matches first", () => {
    expect(stepSelection(0, -1, 4)).toBe(3);
    expect(stepSelection(3, 1, 4)).toBe(0);
    expect(stepSelection(1, 1, 4)).toBe(2);
    expect(stepSelection(0, 1, 0)).toBe(0);
    expect(clampSelection(5, 3)).toBe(2);
    expect(clampSelection(-1, 3)).toBe(0);

    const grouped = groupPaletteItems([
      { id: "a", section: "Nav" },
      { id: "b", section: "Session" },
      { id: "c", section: "Nav" },
    ]);
    expect(grouped.map((g) => g.section)).toEqual(["Nav", "Session"]);
    expect(grouped[0]!.entries.map((e) => e.flatIndex)).toEqual([0, 2]);
    expect(grouped[1]!.entries.map((e) => e.flatIndex)).toEqual([1]);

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

describe("Composer Dock inline pickers, Shift+Tab cycling, and Slash keyboard nav", () => {
  test("switches model, thinking level, and permission mode from composer popovers and Shift+Tab", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat", trusted: false } },
    });
    await app.waitFor("id:chat-model-picker-btn");
    await app.waitFor("id:chat-think-picker-btn");
    await app.waitFor("id:chat-mode-picker-btn");

    // Tool call card shows inline diff stats (+2 -1) and duration (1.2s).
    expect(app.texts()).toContain("+2");
    expect(app.texts()).toContain("-1");
    expect(app.texts()).toContain("1.2s");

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

    // Shift+Tab cycles plan -> ask -> auto -> plan cleanly.
    await app.keyboard.press("shift+tab");
    await app.waitUntil(() => app.texts().some((t) => t.includes("mode=ask")), { timeout: 5000 });
    await app.keyboard.press("shift+tab");
    await app.waitUntil(() => app.texts().some((t) => t.includes("mode=auto")), { timeout: 5000 });
    await app.keyboard.press("shift+tab");
    await app.waitUntil(() => app.texts().some((t) => t.includes("mode=plan")), { timeout: 5000 });
  });

  test("navigates slash autocomplete with Down and accepts with Tab", async () => {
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

  test("docks approval card cleanly above the composer with formatted shell command preview", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat-approval", trusted: true } },
    });
    await app.waitFor("id:chat-approval-banner");
    await app.waitFor("id:chat-approval-preview");
    await app.waitFor("id:chat-composer");

    expect(app.texts().some((t) => t.includes("$ nsh test apps/zycode-app -v"))).toBe(true);
    const timeline = app.layout("id:chat-timeline")!;
    const approval = app.layout("id:chat-approval-banner")!;
    const composer = app.layout("id:chat-composer")!;
    // Approval sits docked at the bottom: below the timeline and above the composer input.
    expect(approval.y).toBeGreaterThanOrEqual(timeline.y + timeline.height - 2);
    expect(approval.y + approval.height).toBeLessThanOrEqual(composer.y + 4);
  });
});

describe("Command Palette grouped sections and keyboard navigation", () => {
  test("groups commands by section, shows real session title, and runs highlighted item via Down + Submit", async () => {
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

    // Filter to permission modes and move selection with Down before submitting.
    await app.type("id:command-palette-input", "Permission Mode");
    await app.waitFor("id:cmd-item-mode-ask");
    await app.waitFor("id:cmd-item-mode-auto");
    await app.keyboard.press("down");
    await app.submit("id:command-palette-input");
    await app.waitFor("id:command-palette", { state: "gone" });
    await app.waitUntil(() => app.texts().some((t) => t.includes("mode=auto")), { timeout: 5000 });
  });
});

describe("Split Diff Workbench layout", () => {
  test("places grouped changed-files sidebar beside full-height DiffView", async () => {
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
  });
});
