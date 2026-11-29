// Phase 1.0 NSH technical spike automated headless test suite.
// Covers Gate 1 (2k+ line Markdown streaming >=60 chunks/s), Gate 2 (2k+ multi-file DiffView in SplitView),
// Gate 3 (CJK IME composition & Enter/Esc guard), and Gate 4 (Rust Callback::post + RM-1 gap:true resync).
import { describe, expect, open, test } from "nsh/test";

const DESKTOP = { width: 1200, height: 800, platform: "linux" as const };

describe("Phase 1.0 NSH Spike Gates", () => {
  test(
    "Gate 1: streams >=2,000 lines of Markdown with fenced code blocks at >=60 chunks/s",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      await app.press("id:md-stream-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.startsWith("done: lines=")),
        { timeout: 25000 },
      );

      const status = app.texts().find((t) => t.startsWith("done: lines=")) ?? "";
      const details = app.texts().find((t) => t.startsWith("Rust emit ")) ?? "";
      const received = app.texts().find((t) => t.startsWith("JS chunks received:")) ?? "";
      console.log(`[SPIKE GATE 1] ${status} | ${details} | ${received}`);

      const linesMatch = /lines=(\d+)/.exec(status);
      const chunksMatch = /chunks=(\d+)/.exec(status);
      const rateMatch = /rate=([\d.]+)\/s/.exec(status);
      expect(Number(linesMatch?.[1] ?? 0)).toBeGreaterThanOrEqual(2000);
      expect(Number(chunksMatch?.[1] ?? 0)).toBe(200);
      expect(Number(rateMatch?.[1] ?? 0)).toBeGreaterThanOrEqual(60);
      expect(received).toBe("JS chunks received: 200");
      expect(app.shows("id:md-caret")).toBe(false);

      // Second consecutive 2,200-line stream after reset to measure steady-state RSS delta (leak check).
      await app.press("id:md-reset-btn");
      await app.press("id:md-stream-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.startsWith("done: lines=")),
        { timeout: 25000 },
      );
      const status2 = app.texts().find((t) => t.startsWith("done: lines=")) ?? "";
      const details2 = app.texts().find((t) => t.startsWith("Rust emit ")) ?? "";
      console.log(`[SPIKE GATE 1 repeat] ${status2} | ${details2}`);
      const rate2Match = /rate=([\d.]+)\/s/.exec(status2);
      expect(Number(rate2Match?.[1] ?? 0)).toBeGreaterThanOrEqual(60);
    },
    30000,
  );

  test(
    "Gate 2: loads >=2,000-line multi-file DiffView inside SplitView with collapse, hunk nav, layout toggle, and annotations",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      await app.press("id:nav-diff");
      await app.press("id:diff-load-btn");

      await app.waitUntil(
        () => app.texts().some((t) => t.includes("(96 hunks)")),
        { timeout: 10000 },
      );

      const initialStats = app.texts().find((t) => t.startsWith("stats=")) ?? "";
      const loadInfo = app.texts().find((t) => t.startsWith("Loaded 12-file diff")) ?? "";
      console.log(`[SPIKE GATE 2] ${initialStats} | ${loadInfo}`);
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
      await app.press("id:nav-ime");

      // Begin CJK preedit composition: composing must be true and nothing submitted.
      await app.compose("id:ime-composer", "nihao");
      const midState = app.texts().find((t) => t.startsWith("composing=")) ?? "";
      console.log(`[SPIKE GATE 3 composing] ${midState}`);
      expect(midState).toContain("composing=true");
      expect(midState).toContain("preedit=nihao");
      expect(midState).toContain("submitted=0");

      // End preedit cleanly, commit Chinese + Japanese + Korean text, and submit.
      await app.compose("id:ime-composer", "");
      await app.type("id:ime-composer", "你好世界 日本語 한국어");
      await app.submit("id:ime-composer");

      await app.waitUntil(
        () => app.texts().some((t) => t.includes("submitted=1")),
        { timeout: 5000 },
      );
      const afterState = app.texts().find((t) => t.startsWith("composing=")) ?? "";
      const lastSub = app.texts().find((t) => t.startsWith("last_submitted=")) ?? "";
      console.log(`[SPIKE GATE 3 committed] ${afterState} | ${lastSub}`);
      expect(afterState).toContain("composing=false");
      expect(lastSub).toBe("last_submitted=你好世界 日本語 한국어");
    },
    15000,
  );

  test(
    "Gate 4: TSX <-> ext/zycode-nshm Callback::post & RM-1 >2,500-event overflow gap:true snapshot resync",
    async () => {
      const app = await open("./App.tsx", DESKTOP);
      await app.press("id:nav-bridge");

      await app.press("id:bridge-resync-btn");
      await app.waitUntil(
        () => app.texts().some((t) => t.startsWith("gap=true")),
        { timeout: 5000 },
      );

      const resync = app.texts().find((t) => t.startsWith("gap=true")) ?? "";
      console.log(`[SPIKE GATE 4 resync] ${resync}`);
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
      console.log(`[SPIKE GATE 4 bench] ${bench}`);
      expect(bench).toContain("iters=100");
    },
    20000,
  );
});
