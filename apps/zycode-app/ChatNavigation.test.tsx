// Tests for Chat scrollbar visibility, key-content anchor extraction/navigation, and
// Paper & Ink right-click context menus on ThemedInput.

import { describe, expect, type LayoutTreeNode, open, test } from "nsh/test";
import {
  extractChatAnchors,
  filterChatAnchors,
  findActiveAnchorId,
  selectRailAnchors,
} from "./src/ade/chatAnchors";
import type { CommittedMessage } from "./src/ade/types";

const DESKTOP = { width: 1280, height: 860, platform: "linux" as const };
const HARNESS = "./src/ade/ChatNavigationHarness.tsx";

function findNode(nodes: LayoutTreeNode[], testID: string): LayoutTreeNode | null {
  for (const n of nodes) {
    if (n.testID === testID) return n;
    const found = findNode(n.children, testID);
    if (found) return found;
  }
  return null;
}

function collectScrollbarThumbs(timeline: LayoutTreeNode): LayoutTreeNode[] {
  const out: LayoutTreeNode[] = [];
  const visit = (node: LayoutTreeNode) => {
    for (const child of node.children) {
      const atRightEdge =
        child.type === "view" &&
        child.frame.width > 0 &&
        child.frame.width <= 20 &&
        Math.abs(child.frame.x + child.frame.width - (timeline.frame.x + timeline.frame.width)) <= 2 &&
        child.frame.height >= timeline.frame.height * 0.5 &&
        child.children.length > 0;
      if (atRightEdge) {
        out.push(...child.children);
      } else {
        visit(child);
      }
    }
  };
  visit(timeline);
  return out;
}

describe("chatAnchors pure helpers", () => {
  const fixture: CommittedMessage[] = [
    { id: "u1", role: "user", text: "  # First prompt\nsecond line", timestamp_ms: 1 },
    { id: "a1", role: "assistant", text: "Short plain answer.", timestamp_ms: 2 },
    {
      id: "a2",
      role: "assistant",
      text: "## Design\n```ts\nconst x = 1;\n```",
      timestamp_ms: 3,
    },
    {
      id: "u2",
      role: "user",
      text: "",
      attachments: [{ kind: "image", mime_type: "image/png", name: "shot.png" }],
      steered: true,
      timestamp_ms: 4,
    },
    {
      id: "a3",
      role: "assistant",
      text: "Running swarm",
      tool_calls: [{ tool_call_id: "s1", tool_name: "swarm", title: "Spawn team", status: "completed", started_at_ms: 5 }],
      timestamp_ms: 5,
    },
    {
      id: "a4",
      role: "assistant",
      text: "Failed build",
      tool_calls: [{ tool_call_id: "e1", tool_name: "bash", title: "cargo test", status: "failed", started_at_ms: 6 }],
      timestamp_ms: 6,
    },
    {
      id: "a5",
      role: "assistant",
      text: "Edited file",
      tool_calls: [
        {
          tool_call_id: "d1",
          tool_name: "edit",
          title: "Patch App",
          status: "completed",
          diffs: [{ path: "apps/zycode-app/App.tsx", new_text: "ok" }],
          started_at_ms: 7,
        },
      ],
      timestamp_ms: 7,
    },
    {
      id: "a6",
      role: "assistant",
      text: "Gathered info",
      tool_calls: [
        { tool_call_id: "t1", tool_name: "read", title: "Read A", status: "completed", started_at_ms: 8 },
        { tool_call_id: "t2", tool_name: "grep", title: "Search B", status: "completed", started_at_ms: 9 },
      ],
      timestamp_ms: 9,
    },
    { id: "sys1", role: "system", text: "Context compacted", timestamp_ms: 10 },
  ];

  test("extracts user turns and key milestones while skipping plain replies", () => {
    const anchors = extractChatAnchors(fixture);
    expect(anchors.map((a) => `${a.kind}@${a.messageIndex}`)).toEqual([
      "user@0",
      "code@2",
      "user@3",
      "swarm@4",
      "error@5",
      "diff@6",
      "tools@7",
      "notice@8",
    ]);
    expect(anchors[0].turnNumber).toBe(1);
    expect(anchors[0].title).toBe("First prompt");
    expect(anchors[1].title).toBe("Design");
    expect(anchors[2].turnNumber).toBe(2);
    expect(anchors[2].steered).toBe(true);
    expect(anchors[2].hasAttachment).toBe(true);
    expect(anchors[2].title).toBe("");
    expect(anchors[3].title).toBe("Spawn team");
    expect(anchors[4].title).toBe("cargo test");
    expect(anchors[5].title).toBe("apps/zycode-app/App.tsx");
    expect(anchors[6].toolCount).toBe(2);
    expect(anchors[7].isMilestone).toBe(true);

    expect(filterChatAnchors(anchors, "user").length).toBe(2);
    expect(filterChatAnchors(anchors, "key").length).toBe(6);
    expect(filterChatAnchors(anchors, "all").length).toBe(8);
  });

  test("tracks active anchor and caps rail ticks while preserving priority items", () => {
    const anchors = extractChatAnchors(fixture);
    expect(findActiveAnchorId([], 0, true)).toBeNull();
    expect(findActiveAnchorId(anchors, null, true)).toBe("msg-sys1");
    expect(findActiveAnchorId(anchors, null, false)).toBe("msg-u1");
    expect(findActiveAnchorId(anchors, 4, false)).toBe("msg-a3");
    expect(findActiveAnchorId(anchors, 1, false)).toBe("msg-u1");

    const many: CommittedMessage[] = Array.from({ length: 40 }, (_, i) => ({
      id: `m-${i}`,
      role: i === 15 ? "assistant" : "user",
      text: `Prompt ${i}`,
      tool_calls:
        i === 15
          ? [{ tool_call_id: "err", tool_name: "bash", title: "Boom", status: "failed", started_at_ms: i }]
          : undefined,
      timestamp_ms: i,
    }));
    const manyAnchors = extractChatAnchors(many);
    const active = manyAnchors[20].id;
    const sampled = selectRailAnchors(manyAnchors, active, 12);
    expect(sampled.length).toBe(12);
    expect(sampled[0].id).toBe(manyAnchors[0].id);
    expect(sampled[sampled.length - 1].id).toBe(manyAnchors[manyAnchors.length - 1].id);
    expect(sampled.some((a) => a.id === active)).toBe(true);
    expect(sampled.some((a) => a.kind === "error")).toBe(true);
  });
});

describe("Chat anchor UI & narrow viewport", () => {
  test("opens outline popover, filters anchors, jumps via item and rail tick", async () => {
    const app = await open(HARNESS, DESKTOP);
    await app.waitFor("id:chat-anchors-toggle-btn");
    await app.waitFor("id:chat-anchor-rail");

    await app.press("id:chat-anchors-toggle-btn");
    await app.waitFor("id:chat-anchors-popover");
    expect((app.viewStyle("id:chat-anchors-popover")?.backgroundColor ?? "").toLowerCase()).toContain(
      "#faf8f3",
    );
    expect(app.shows("id:chat-anchor-item-msg-m5")).toBe(true);
    expect(app.shows("id:chat-anchor-item-msg-m1")).toBe(true);

    // Filter to Prompts only.
    await app.press("id:chat-anchors-filter-user");
    expect(app.shows("id:chat-anchor-item-msg-m1")).toBe(true);
    expect(app.shows("id:chat-anchor-item-msg-m5")).toBe(false);

    // Filter to Key milestones only.
    await app.press("id:chat-anchors-filter-key");
    expect(app.shows("id:chat-anchor-item-msg-m1")).toBe(false);
    expect(app.shows("id:chat-anchor-item-msg-m5")).toBe(true);
    expect(app.shows("id:chat-anchor-item-msg-m7")).toBe(true);

    // Clicking an anchor jumps and closes the popover.
    await app.press("id:chat-anchor-item-msg-m3");
    await app.waitFor("id:chat-anchors-popover", { state: "gone" });
    await app.press("id:chat-anchor-tick-msg-m1");
    await app.press("id:chat-anchors-toggle-btn");
    await app.waitFor("id:chat-anchors-popover");
    await app.press("id:chat-anchor-top-btn");
    await app.waitFor("id:chat-anchors-popover", { state: "gone" });

    // Jump to latest button closes the popover.
    await app.press("id:chat-anchors-toggle-btn");
    await app.waitFor("id:chat-anchors-popover");
    await app.press("id:chat-anchor-bottom-btn");
    await app.waitFor("id:chat-anchors-popover", { state: "gone" });

    // Re-open in dark mode to verify themed popover background token.
    await app.setColorScheme("dark");
    await app.press("id:chat-anchors-toggle-btn");
    await app.waitFor("id:chat-anchors-popover");
    await app.waitUntil(
      () =>
        (app.viewStyle("id:chat-anchors-popover")?.backgroundColor ?? "").toLowerCase().includes(
          "#222019",
        ),
      { timeout: 5000 },
    );
  });

  test("disables Copy and Cut on masked inputs even after Select All", async () => {
    const app = await open(HARNESS, DESKTOP);
    await app.waitFor("id:harness-masked-input");
    await app.rightClick("id:harness-masked-input");
    await app.waitFor("id:input-context-menu");
    await app.press("id:input-ctx-select-all");
    await app.waitFor("id:input-context-menu", { state: "gone" });

    await app.rightClick("id:harness-masked-input");
    await app.waitFor("id:input-context-menu");
    expect(app.enabled("id:input-ctx-copy")).toBe(false);
    expect(app.enabled("id:input-ctx-cut")).toBe(false);
    expect(app.enabled("id:input-ctx-select-all")).toBe(true);
    await app.keyboard.press("escape");
    await app.waitFor("id:input-context-menu", { state: "gone" });
  });

  test("right-clicking chat output opens themed Paper & Ink context menu with Copy All and Copy Markdown", async () => {
    const app = await open(HARNESS, DESKTOP);
    await app.waitFor("id:chat-msg-text-m3");

    await app.rightClick("id:chat-msg-text-m3");
    await app.waitFor("id:textview-context-menu");
    expect(
      (app.viewStyle("id:textview-context-menu")?.backgroundColor ?? "").toLowerCase(),
    ).toContain("#faf8f3");
    expect(app.enabled("id:textview-ctx-copy")).toBe(false);
    expect(app.enabled("id:textview-ctx-copy-all")).toBe(true);
    expect(app.enabled("id:textview-ctx-copy-markdown")).toBe(true);

    // Copy Markdown
    await app.press("id:textview-ctx-copy-markdown");
    await app.waitFor("id:textview-context-menu", { state: "gone" });
    await app.waitUntil(() => (app.clipboard() ?? "").includes("## Architecture Notes"), {
      timeout: 5000,
    });

    // Copy All (plain text)
    await app.rightClick("id:chat-msg-text-m3");
    await app.waitFor("id:textview-context-menu");
    await app.press("id:textview-ctx-copy-all");
    await app.waitFor("id:textview-context-menu", { state: "gone" });
    await app.waitUntil(() => (app.clipboard() ?? "").includes("Architecture Notes"), {
      timeout: 5000,
    });

    // Dark mode styling + Escape dismissal
    await app.setColorScheme("dark");
    await app.rightClick("id:chat-msg-text-m3");
    await app.waitFor("id:textview-context-menu");
    await app.waitUntil(
      () =>
        (app.viewStyle("id:textview-context-menu")?.backgroundColor ?? "").toLowerCase().includes(
          "#222019",
        ),
      { timeout: 5000 },
    );
    await app.keyboard.press("escape");
    await app.waitFor("id:textview-context-menu", { state: "gone" });
  });

  test("keeps expanded streaming thinking disclosure open without remounting on thinking deltas", async () => {
    const app = await open(HARNESS, DESKTOP);
    await app.waitFor("id:harness-stream-thinking-btn");

    await app.press("id:harness-stream-thinking-btn");
    await app.waitFor("id:chat-inflight-thinking-toggle");
    await app.press("id:chat-inflight-thinking-toggle");
    await app.waitUntil(() => app.texts().some((t) => t.includes("step-1 reasoning line")), {
      timeout: 5000,
    });

    // Push additional thinking_delta snapshots: expanded disclosure must stay open and update in place.
    await app.press("id:harness-stream-thinking-btn");
    await app.press("id:harness-stream-thinking-btn");
    await app.waitUntil(() => app.texts().some((t) => t.includes("step-3 reasoning line")), {
      timeout: 5000,
    });
    expect(app.shows("id:chat-inflight-thinking-scroll")).toBe(true);
  });

  test("keeps the reply under the tool calls, at the end of the chat, during the turn and after it", async () => {
    const app = await open(HARNESS, DESKTOP);
    await app.waitFor("id:harness-turn-step-btn");
    const top = (id: string) => app.layout(id)!.y;
    const bottom = (id: string) => app.layout(id)!.y + app.layout(id)!.height;

    // A tool call before any text: the reply card is there already, under the call.
    await app.press("id:harness-turn-step-btn");
    await app.waitFor("id:chat-tool-tc-live-1");
    await app.waitFor("id:chat-inflight-card");
    expect(top("id:chat-inflight-card")).toBeGreaterThanOrEqual(bottom("id:chat-tool-tc-live-1"));

    // More calls than the window can show: the thinking and the reply stay in view.
    await app.press("id:harness-turn-step-btn");
    await app.waitFor("id:chat-tool-tc-live-14");
    await app.waitUntil(
      () => bottom("id:chat-inflight-card") <= bottom("id:chat-timeline") + 1,
      { timeout: 5000 },
    );
    expect(top("id:chat-inflight-card")).toBeGreaterThanOrEqual(bottom("id:chat-tool-tc-live-14"));
    expect(top("id:chat-inflight-thinking-toggle")).toBeGreaterThanOrEqual(top("id:chat-timeline"));
    expect(top("id:chat-inflight-text")).toBeGreaterThanOrEqual(top("id:chat-timeline"));

    // The end of the turn keeps the order: the user's message, the calls, the reply.
    await app.press("id:harness-turn-step-btn");
    await app.waitFor("id:chat-msg-text-m10");
    expect(app.shows("id:chat-inflight-card")).toBe(false);
    expect(top("id:chat-msg-m10")).toBeGreaterThanOrEqual(bottom("id:persisted-tool-tc-live-14"));

    // A turn that ended with a tool call and no words has no empty reply card.
    await app.waitFor("id:chat-msg-tools-m11");
    expect(app.shows("id:chat-msg-m11")).toBe(false);
  });
});

describe("Scrollbar visibility and themed input context menu in App.tsx", () => {
  test("renders non-zero scrollbar thumb on overflowing chat timeline", async () => {
    const app = await open("./App.tsx", DESKTOP);
    try {
      await app.press("id:ade-sandbox-btn");
      await app.waitUntil(() => app.texts().some((t) => t.includes("Daemon Online (mock)")), {
        timeout: 15000,
      });
      await app.waitUntil(() => app.texts().some((t) => t.startsWith("status=idle |")), {
        timeout: 10000,
      });

      const filler = "lorem ipsum dolor sit amet ".repeat(12).trim();
      for (let i = 1; i <= 8; i++) {
        await app.type("id:chat-composer", `turn-${i} ${filler}`);
        await app.press("id:chat-send-btn");
        await app.waitUntil(() => app.texts().some((t) => t.includes(`mock-echo: turn-${i} `)), {
          timeout: 10000,
        });
        await app.waitUntil(() => app.texts().some((t) => t.startsWith("status=idle |")), {
          timeout: 5000,
        });
      }

      const timelineNode = findNode(app.layoutTree(), "chat-timeline");
      expect(timelineNode).not.toBeNull();
      const thumbs = collectScrollbarThumbs(timelineNode!);
      expect(thumbs.length).toBeGreaterThan(0);
      expect(thumbs[0].hidden).toBe(false);
      expect(thumbs[0].frame.width).toBeGreaterThanOrEqual(4);
      expect(thumbs[0].frame.height).toBeGreaterThanOrEqual(30);
    } finally {
      await app.press("id:nav-ade-settings");
      await app.waitUntil(() => app.shows("id:settings-force-drain-btn"), { timeout: 5000 });
      await app.press("id:settings-force-drain-btn");
      await app.waitUntil(() => app.texts().some((t) => t.includes("Daemon Offline")), {
        timeout: 5000,
      });
    }
  }, 90000);

  test("right-clicking chat-composer opens themed Paper & Ink context menu with edit actions", async () => {
    const app = await open("./App.tsx", DESKTOP);
    await app.waitFor("id:chat-composer");
    await app.type("id:chat-composer", "hello world");

    await app.rightClick("id:chat-composer");
    await app.waitFor("id:input-context-menu");
    expect((app.viewStyle("id:input-context-menu")?.backgroundColor ?? "").toLowerCase()).toContain(
      "#faf8f3",
    );
    expect(app.enabled("id:input-ctx-cut")).toBe(false);
    expect(app.enabled("id:input-ctx-copy")).toBe(false);
    expect(app.enabled("id:input-ctx-select-all")).toBe(true);
    expect(app.enabled("id:input-ctx-clear")).toBe(true);

    // Select All -> Copy
    await app.press("id:input-ctx-select-all");
    await app.waitFor("id:input-context-menu", { state: "gone" });
    await app.rightClick("id:chat-composer");
    await app.waitFor("id:input-context-menu");
    expect(app.enabled("id:input-ctx-copy")).toBe(true);
    expect(app.enabled("id:input-ctx-cut")).toBe(true);
    await app.press("id:input-ctx-copy");
    await app.waitUntil(() => app.clipboard() === "hello world", { timeout: 5000 });

    // Clear
    await app.rightClick("id:chat-composer");
    await app.waitFor("id:input-context-menu");
    await app.press("id:input-ctx-clear");
    await app.waitUntil(() => app.value("id:chat-composer") === "", { timeout: 5000 });

    // Paste
    await app.rightClick("id:chat-composer");
    await app.waitFor("id:input-context-menu");
    expect(app.enabled("id:input-ctx-paste")).toBe(true);
    await app.press("id:input-ctx-paste");
    await app.waitUntil(() => app.value("id:chat-composer") === "hello world", { timeout: 5000 });

    // Dark mode token check + Escape dismissal
    await app.setColorScheme("dark");
    await app.rightClick("id:chat-composer");
    await app.waitFor("id:input-context-menu");
    await app.waitUntil(
      () =>
        (app.viewStyle("id:input-context-menu")?.backgroundColor ?? "").toLowerCase().includes(
          "#222019",
        ),
      { timeout: 5000 },
    );
    await app.keyboard.press("escape");
    await app.waitFor("id:input-context-menu", { state: "gone" });
  });
});
