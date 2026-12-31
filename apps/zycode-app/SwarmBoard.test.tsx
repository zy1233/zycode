// Unit tests for src/ade/swarmModel.ts and headless UI tests for the standalone Swarm Board view.
import { describe, expect, open, test } from "nsh/test";
import {
  actorToneIndex,
  buildActorTranscript,
  buildSwarmFeed,
  buildSwarmRunView,
  buildWorkerDetail,
  collectSwarmRuns,
  computeDependencyChain,
  filterSwarmFeed,
  formatCostUsd,
  formatDurationMs,
  formatLiveElapsedMs,
  isSwarmToolCall,
  matchSwarmApprovals,
  mergeStableActiveToolCalls,
  parseBoardTableBlock,
  parseSwarmActivity,
  parseSwarmActivityFromEvents,
  parseSwarmOutput,
  sameSwarmRunList,
  sameToolCallRecord,
  type SwarmRunViewCache,
  taskDependencyRole,
} from "./src/ade/swarmModel";
import type { PendingApproval, SessionStateSnapshot, ToolCallRecord } from "./src/ade/types";

const DESKTOP = { width: 1280, height: 860, platform: "linux" as const };
const HARNESS = "./src/ade/SwarmBoardHarness.tsx";

describe("swarmBoard pure helpers", () => {
  test("isSwarmToolCall matches tool_name=swarm or progress.kind=swarm only", () => {
    const base: ToolCallRecord = {
      tool_call_id: "c1",
      title: "bash ls",
      tool_name: "bash",
      status: "completed",
      started_at_ms: 1,
    };
    expect(isSwarmToolCall(base)).toBe(false);
    expect(isSwarmToolCall({ ...base, tool_name: "task", progress: { kind: "task", toolCalls: 2 } })).toBe(false);
    expect(isSwarmToolCall({ ...base, tool_name: "swarm" })).toBe(true);
    expect(isSwarmToolCall({ ...base, tool_name: null, progress: { kind: "swarm", counts: { todo: 1 } } })).toBe(true);
  });

  test("formats elapsed duration cleanly", () => {
    expect(formatDurationMs(100, null)).toBeNull();
    expect(formatDurationMs(500, 100)).toBeNull();
    expect(formatDurationMs(100, 850)).toBe("750ms");
    expect(formatDurationMs(1_000, 13_400)).toBe("12.4s");
    expect(formatDurationMs(0, 125_000)).toBe("2m 5s");
  });

  test("initial swarm right after ToolStart populates todo tasks from raw_input", () => {
    const tc: ToolCallRecord = {
      tool_call_id: "s-init",
      tool_name: "swarm",
      title: "swarm Build CLI",
      status: "running",
      started_at_ms: 100,
      raw_input: {
        goal: "Build CLI commands",
        verify: "pytest -q",
        workers: 2,
        tasks: [
          { id: "t1", title: "Add parser", prompt: "Write parser.py" },
          { id: "t2", title: "Add tests", prompt: "Write test_parser.py", depends_on: ["t1"] },
        ],
      },
    };
    const view = buildSwarmRunView({
      sessionId: "sess-1",
      sessionLabel: "CLI",
      workspaceLabel: "zycode",
      isActiveSession: true,
      record: tc,
    });
    expect(view.status).toBe("running");
    expect(view.goal).toBe("Build CLI commands");
    expect(view.counts).toEqual({ todo: 2, doing: 0, done: 0, failed: 0, skipped: 0, total: 2 });
    expect(view.tasks.map((t) => `${t.id}:${t.status}:${t.dependsOn.join(",")}`)).toEqual([
      "t1:todo:",
      "t2:todo:t1",
    ]);
    expect(view.tasks[0].prompt).toBe("Write parser.py");
    expect(view.workers.map((w) => w.name)).toEqual(["w1", "w2"]);
    expect(view.verifier.state).toBe("pending");
    expect(view.verifier.instructions).toBe("pytest -q");
  });

  test("merges live X14 progress, raw_input, and progress_lines", () => {
    const tc: ToolCallRecord = {
      tool_call_id: "s-live",
      tool_name: "swarm",
      title: "swarm Fix auth",
      status: "running",
      started_at_ms: 1_000,
      raw_input: {
        goal: "Fix auth",
        verify: "cargo test",
        workers: 3,
        tasks: [
          { id: "t1", title: "Types", prompt: "Edit types.rs" },
          { id: "t2", title: "Tokens", prompt: "Edit tokens.rs", depends_on: ["t1"] },
        ],
      },
      progress: {
        kind: "swarm",
        goal: "Fix auth",
        counts: { done: 1, doing: 2, todo: 1 },
        tasks: [
          { id: "t1", title: "Types", status: "done", worker: "w1" },
          { id: "t2", title: "Tokens", status: "doing", worker: "w2" },
          { id: "a1", title: "Update docs", status: "todo" },
          { id: "fix1-1", title: "Handle empty header", status: "doing", worker: "w1" },
        ],
      },
      progress_lines: [
        "[2 earlier lines]",
        "w1 start t1: Types",
        "w1 note: I changed types.rs",
        "w1 done t1",
        "w2 start t2: Tokens",
        "w2 added a1: Update docs",
        "w2 bash cargo test tokens",
        "verifier start (round 0)",
        "verifier bash cargo test",
      ],
    };
    const view = buildSwarmRunView({
      sessionId: "s1",
      sessionLabel: "Auth",
      workspaceLabel: "repo",
      isActiveSession: true,
      record: tc,
    });
    expect(view.tasks.find((t) => t.id === "t2")?.dependsOn).toEqual(["t1"]);
    expect(view.tasks.find((t) => t.id === "t2")?.lastAction).toBe("bash cargo test tokens");
    expect(view.tasks.find((t) => t.id === "a1")?.origin).toBe("worker");
    expect(view.tasks.find((t) => t.id === "fix1-1")?.origin).toBe("verifier");
    expect(view.notes).toEqual([{ author: "w1", text: "I changed types.rs" }]);
    expect(view.verifier.state).toBe("running");
    expect(view.verifier.rounds).toBe(1);
    expect(view.verifier.lastAction).toBe("bash cargo test");
    expect(view.workers.find((w) => w.name === "w2")?.state).toBe("working");
    expect(view.workers.find((w) => w.name === "w2")?.lastAction).toBe("bash cargo test tokens");
  });

  test("parses completed swarm output, X15 table block, and ignores appended result lines in activity", () => {
    const output = [
      "Swarm finished. Verifier: FAIL (after 2 check(s)).",
      "",
      "Board:",
      "- [done] t1: Write lexer [w1] -> Added lexer.rs",
      "- [done] t2: Write parser (after t1) [w2] -> Added parser.rs",
      "Notes:",
      "- w1: lexer exposes Token",
      "",
      "Result of t1 (w1):",
      "Added lexer.rs with unit tests.",
      "",
      "Result of t2 (w2):",
      "Added parser.rs.",
      "",
      "Last verifier answer:",
      "FAIL",
      "- Fix edge case in empty input",
      "",
      "Findings that did not fit on the board:",
      "- Extra doc comment missing",
    ].join("\n");

    const parsedOut = parseSwarmOutput(output);
    expect(parsedOut.verdict).toBe("FAIL");
    expect(parsedOut.rounds).toBe(2);
    expect(parsedOut.boardTasks[1]).toEqual({
      id: "t2",
      title: "Write parser",
      status: "done",
      worker: "w2",
      dependsOn: ["t1"],
      summary: "Added parser.rs",
    });
    expect(parsedOut.notes).toEqual([{ author: "w1", text: "lexer exposes Token" }]);
    expect(parsedOut.taskResults.t1).toBe("Added lexer.rs with unit tests.");
    expect(parsedOut.verifierAnswer).toContain("Fix edge case in empty input");
    expect(parsedOut.droppedFindings).toEqual(["Extra doc comment missing"]);

    // Simulate ToolEnd appending result_text() lines to progress_lines.
    const activity = parseSwarmActivity([
      "w1 start t1: Write lexer",
      "w1 done t1",
      "verifier PASS",
      ...output.split("\n"),
    ]);
    expect(activity.entries.map((e) => `${e.actor}:${e.kind}`)).toEqual([
      "w1:start",
      "w1:done",
      "verifier:verifier",
    ]);

    const table = parseBoardTableBlock([
      {
        kind: "table",
        title: "Board",
        columns: [
          { name: "Task" },
          { name: "Status" },
          { name: "Worker" },
          { name: "Time", align: "right" },
          { name: "Tokens", align: "right" },
        ],
        rows: [
          ["t1 Write lexer", "done", "w1", "3.1s", "1000"],
          ["t2 Write parser", "done", "-", "4.5s", "2500"],
        ],
        more: 1,
      },
    ]);
    expect(table?.more).toBe(1);
    expect(table?.rows[1]).toEqual({
      id: "t2",
      title: "Write parser",
      status: "done",
      worker: null,
      durationText: "4.5s",
      tokens: 2500,
    });

    const view = buildSwarmRunView({
      sessionId: "s-hist",
      sessionLabel: "Hist",
      workspaceLabel: "repo",
      isActiveSession: false,
      record: {
        tool_call_id: "hist-1",
        tool_name: "swarm",
        title: "swarm Lexer",
        status: "completed",
        started_at_ms: 0,
        finished_at_ms: 8_000,
        progress_lines: [],
        blocks: [
          {
            kind: "table",
            title: "Board",
            columns: [{ name: "Task" }, { name: "Status" }, { name: "Worker" }, { name: "Time" }, { name: "Tokens" }],
            rows: [
              ["t1 Write lexer", "done", "w1", "3.1s", "1000"],
              ["t2 Write parser", "done", "w2", "4.5s", "2500"],
            ],
          },
        ],
        output,
      },
    });
    expect(view.totalTokens).toBe(3500);
    expect(view.more).toBe(0);
    expect(view.verifier.state).toBe("FAIL");
    expect(view.tasks[1].dependsOn).toEqual(["t1"]);
    expect(view.notes).toEqual([{ author: "w1", text: "lexer exposes Token" }]);
    expect(view.tasks[0].resultText).toBe("Added lexer.rs with unit tests.");
  });

  test("classifies refused and cancelled swarm calls cleanly", () => {
    const refused = buildSwarmRunView({
      sessionId: "s",
      sessionLabel: "S",
      workspaceLabel: "w",
      isActiveSession: true,
      record: {
        tool_call_id: "ref-1",
        tool_name: "swarm",
        title: "swarm Bad plan",
        status: "completed",
        started_at_ms: 1,
        output: "The swarm was not run: these task ids are used more than once: t1.",
      },
    });
    expect(refused.status).toBe("failed");
    expect(refused.refusal).toContain("used more than once");

    const cancelled = buildSwarmRunView({
      sessionId: "s",
      sessionLabel: "S",
      workspaceLabel: "w",
      isActiveSession: true,
      record: {
        tool_call_id: "can-1",
        tool_name: "swarm",
        title: "swarm Cancelled",
        status: "completed",
        started_at_ms: 1,
        output: "The swarm was cancelled; every worker stopped.",
      },
    });
    expect(cancelled.status).toBe("cancelled");
  });

  test("collectSwarmRuns deduplicates active vs committed and sorts running first", () => {
    const makeSnap = (
      sid: string,
      active: ToolCallRecord[],
      committed: ToolCallRecord[],
    ): SessionStateSnapshot => ({
      snapshot_seq: 1,
      daemon_epoch: "e",
      committed_messages: committed.length
        ? [{ id: `m-${sid}`, role: "assistant", text: "", timestamp_ms: 1, tool_calls: committed }]
        : [],
      in_flight_assistant: null,
      running_tools: [],
      active_tool_calls: active,
      pending_approvals: [],
      pending_steers: [],
      session_meta: {
        session_id: sid,
        cwd: `/work/${sid}`,
        status: "idle",
        engine: "mock",
        thinking_level: "off",
        permission_mode: "ask",
      },
    });

    const dupOld: ToolCallRecord = {
      tool_call_id: "dup",
      tool_name: "swarm",
      title: "swarm old",
      status: "completed",
      started_at_ms: 10,
      finished_at_ms: 20,
    };
    const dupActive: ToolCallRecord = {
      ...dupOld,
      title: "swarm live",
      status: "running",
      finished_at_ms: null,
    };
    const finishedNew: ToolCallRecord = {
      tool_call_id: "fin-new",
      tool_name: "swarm",
      title: "swarm newer done",
      status: "completed",
      started_at_ms: 50,
      finished_at_ms: 90,
    };
    const finishedOld: ToolCallRecord = {
      tool_call_id: "fin-old",
      tool_name: "swarm",
      title: "swarm older done",
      status: "completed",
      started_at_ms: 5,
      finished_at_ms: 15,
    };

    const runs = collectSwarmRuns(
      {
        "sess-a": makeSnap("sess-a", [dupActive], [dupOld, finishedOld]),
        "sess-b": makeSnap("sess-b", [], [finishedNew]),
      },
      {},
      [],
      [],
      "sess-a",
    );
    expect(runs.map((r) => `${r.toolCallId}:${r.title}`)).toEqual([
      "dup:swarm live",
      "fin-new:swarm newer done",
      "fin-old:swarm older done",
    ]);
  });
});

describe("SwarmBoard UI", () => {
  test("renders sidebar entry and localized empty state in en and zh-CN", async () => {
    const enApp = await open("./App.tsx", DESKTOP);
    await enApp.waitFor("id:nav-ade-swarm");
    const icon = enApp.layout("id:icon-nav-swarm");
    expect(icon).not.toBeNull();
    expect(icon!.width).toBeGreaterThan(0);
    await enApp.press("id:nav-ade-swarm");
    await enApp.waitFor("id:swarm-empty-state");
    expect(enApp.texts().some((t) => t === "Swarm Board")).toBe(true);
    expect(enApp.shows("id:swarm-connect-btn")).toBe(true);

    const zhApp = await open("./App.tsx", { ...DESKTOP, locale: "zh-CN" });
    await zhApp.waitFor("id:nav-ade-swarm");
    await zhApp.press("id:nav-ade-swarm");
    await zhApp.waitFor("id:swarm-empty-state");
    expect(zhApp.texts().some((t) => t === "蜂群看板")).toBe(true);
  });

  test("renders live board, inspector, tabs, run switcher, and reactive completion", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "board" } },
    });
    await app.waitFor("id:swarm-board-root");
    expect(app.shows("id:swarm-col-todo")).toBe(true);
    expect(app.shows("id:swarm-col-doing")).toBe(true);
    expect(app.shows("id:swarm-col-done")).toBe(true);
    expect(app.shows("id:swarm-col-issues")).toBe(true);
    expect(app.shows("id:swarm-approval-banner")).toBe(true);
    expect(app.shows("id:swarm-worker-w1")).toBe(true);
    expect(app.shows("id:swarm-worker-verifier")).toBe(true);

    // Inspect task t2 and jump to dependency t1 via chip.
    await app.press("id:swarm-task-card-t2");
    await app.waitFor("id:swarm-task-inspector");
    expect(app.texts().some((t) => t.includes("Implement JWT helpers"))).toBe(true);
    await app.press("id:swarm-dep-chip-t1");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Create auth type definitions")),
      { timeout: 5000 },
    );
    await app.press("id:swarm-inspector-close-btn");
    await app.waitUntil(() => !app.shows("id:swarm-task-inspector"), { timeout: 5000 });

    // Switch detail tabs: Notes, Verifier, Activity with worker filter.
    await app.press("id:swarm-tab-notes");
    await app.waitFor("id:swarm-notes-list");
    expect(app.texts().some((t) => t.includes("I own src/auth/types.py"))).toBe(true);

    await app.press("id:swarm-tab-verifier");
    await app.waitFor("id:swarm-verifier-panel");
    expect(app.texts().some((t) => t.includes("pytest tests/auth -q"))).toBe(true);

    await app.press("id:swarm-tab-activity");
    await app.waitFor("id:swarm-activity-list");
    await app.press("id:swarm-activity-filter-w2");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("bash pytest tests/auth/test_tokens.py -q")),
      { timeout: 5000 },
    );

    // Switch to historical completed swarm (0 issues -> issues column hidden).
    await app.press("id:swarm-run-tab-swarm-done-1");
    await app.waitUntil(
      () => app.texts().some((t) => t === "Refactor parser module"),
      { timeout: 5000 },
    );
    expect(app.shows("id:swarm-col-issues")).toBe(false);
    expect(app.texts().some((t) => t.includes("PASS"))).toBe(true);
    expect(app.texts().some((t) => t.includes("2,050") || t.includes("2050"))).toBe(true);

    // Switch back to live swarm and advance it to completed state reactively.
    await app.press("id:swarm-run-tab-swarm-live-1");
    await app.waitFor("id:swarm-col-issues");
    await app.press("id:harness-advance-swarm");
    await app.waitUntil(() => !app.shows("id:swarm-col-issues"), { timeout: 5000 });
    expect(app.shows("id:swarm-approval-banner")).toBe(false);
    expect(app.texts().some((t) => t.includes("5/5 done"))).toBe(true);
  });

  test("chat ToolCallCard Open Board button switches tab and selects run", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat-link" } },
    });
    await app.waitFor("id:chat-tool-swarm-1-open-board");
    await app.press("id:chat-tool-swarm-1-open-board");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "swarm") &&
        app.texts().some((t) => t === "sess-live:swarm-1"),
      { timeout: 5000 },
    );
  });

  test("keeps Kanban columns and task cards within narrow viewport bounds", async () => {
    const narrow = { width: 900, height: 600, platform: "linux" as const };
    const app = await open(HARNESS, {
      ...narrow,
      host: { params: { mode: "narrow" } },
    });
    await app.waitFor("id:swarm-kanban-columns");
    for (const id of [
      "swarm-col-todo",
      "swarm-col-doing",
      "swarm-col-done",
      "swarm-col-issues",
      "swarm-task-card-n1",
      "swarm-task-card-n2",
      "swarm-task-card-n3",
      "swarm-task-card-n4",
    ]) {
      const rect = app.layout(`id:${id}`);
      expect(rect).not.toBeNull();
      expect(rect!.x + rect!.width).toBeLessThanOrEqual(narrow.width + 1);
    }
  });

  test("keeps focus and text in the New Swarm input while snapshots refresh", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "launcher-refresh" } },
      clock: {},
    });
    await app.waitFor("id:swarm-new-toggle-btn");
    await app.press("id:swarm-new-toggle-btn");
    await app.waitFor("id:swarm-launch-input");
    await app.type("id:swarm-launch-input", "ab");
    await app.clock!.runFor(1000);
    await app.keyboard.press("c");
    expect(app.value("id:swarm-launch-input")).toBe("abc");
  });

  test("master-detail drawer, dependency badges, worker/verifier inspectors, feed, and filters", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "board" } },
    });
    await app.waitFor("id:swarm-board-root");

    // Default bottom tab is unified Board Feed.
    await app.waitFor("id:swarm-feed-list");
    expect(app.texts().some((t) => t === "@coordinator")).toBe(true);
    await app.press("id:swarm-feed-filter-notes");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("I own src/auth/types.py")),
      { timeout: 5000 },
    );
    await app.press("id:swarm-feed-filter-milestones");
    await app.waitUntil(
      () => app.shows("id:swarm-feed-task-t2"),
      { timeout: 5000 },
    );
    // Jump directly from feed task chip into docked right Task Inspector.
    await app.press("id:swarm-feed-task-t2");
    await app.waitFor("id:swarm-task-inspector");

    // Verify Master-Detail side-by-side placement at 1280x860.
    const kanbanRect = app.layout("id:swarm-kanban-columns");
    const inspectorRect = app.layout("id:swarm-task-inspector");
    expect(kanbanRect).not.toBeNull();
    expect(inspectorRect).not.toBeNull();
    expect(inspectorRect!.x).toBeGreaterThan(kanbanRect!.x + 200);
    expect(inspectorRect!.x + inspectorRect!.width).toBeLessThanOrEqual(DESKTOP.width + 1);

    // Dependency chain badges on upstream t1 and downstream t3.
    expect(app.shows("id:swarm-dep-badge-t1")).toBe(true);
    expect(app.shows("id:swarm-dep-badge-t3")).toBe(true);
    expect(app.shows("id:swarm-dep-chain-hint")).toBe(true);

    // Jump downstream to t3 via chip.
    await app.press("id:swarm-downstream-chip-t3");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Write unit tests covering sign and verify")),
      { timeout: 5000 },
    );

    // Open Worker Inspector for w1 and Verifier Inspector.
    await app.press("id:swarm-worker-w1");
    await app.waitFor("id:swarm-worker-inspector");
    expect(app.shows("id:swarm-worker-task-t1")).toBe(true);
    expect(app.shows("id:swarm-worker-active-task-btn")).toBe(true);

    await app.press("id:swarm-worker-verifier");
    await app.waitFor("id:swarm-verifier-inspector");
    expect(app.texts().some((t) => t.includes("pytest tests/auth -q"))).toBe(true);

    await app.press("id:swarm-inspector-close-btn");
    await app.waitUntil(() => !app.shows("id:swarm-verifier-inspector"), { timeout: 5000 });

    // Kanban worker quick filter bar.
    await app.press("id:swarm-filter-worker-w2");
    await app.waitUntil(() => !app.shows("id:swarm-task-card-t1"), { timeout: 5000 });
    expect(app.shows("id:swarm-task-card-t2")).toBe(true);
    await app.press("id:swarm-filter-all");
    await app.waitFor("id:swarm-task-card-t1");
  });

  test("live elapsed timer ticks forward while New Swarm input retains focus", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "live-clock" } },
      clock: {},
    });
    await app.waitFor("id:swarm-elapsed-text");
    const elapsedSeconds = () => {
      const hit = app.texts().find((t) => /^\d+s$/.test(t));
      return hit ? Number.parseInt(hit.slice(0, -1), 10) : null;
    };
    const first = elapsedSeconds();
    expect(first).not.toBeNull();
    await app.press("id:swarm-new-toggle-btn");
    await app.waitFor("id:swarm-launch-input");
    await app.type("id:swarm-launch-input", "xy");
    await app.clock!.runFor(3000);
    const later = elapsedSeconds();
    expect(later).not.toBeNull();
    expect(later!).toBeGreaterThan(first!);
    await app.keyboard.press("z");
    expect(app.value("id:swarm-launch-input")).toBe("xyz");
  });

  test("Chat + Live Swarm split panel toggles, stays within bounds, excludes /btw, and expands", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat-split" } },
    });
    await app.waitFor("id:chat-swarm-toggle-btn");
    expect(app.shows("id:chat-swarm-panel")).toBe(false);

    // Open side panel from Chat header toggle.
    await app.press("id:chat-swarm-toggle-btn");
    await app.waitFor("id:chat-swarm-panel");
    const panelRect = app.layout("id:chat-swarm-panel");
    const inputRect = app.layout("id:chat-composer");
    expect(panelRect).not.toBeNull();
    expect(inputRect).not.toBeNull();
    expect(panelRect!.x).toBeGreaterThan(inputRect!.x);
    expect(panelRect!.x + panelRect!.width).toBeLessThanOrEqual(DESKTOP.width + 1);

    // Switch between Tasks and Feed tabs inside the side panel.
    await app.waitFor("id:chat-swarm-tasks-list");
    await app.press("id:chat-swarm-tab-feed");
    await app.waitFor("id:chat-swarm-feed-list");
    await app.press("id:chat-swarm-tab-tasks");
    await app.waitFor("id:chat-swarm-tasks-list");

    // Chat composer stays interactive while Swarm side panel is open.
    await app.type("id:chat-composer", "status check");
    expect(app.value("id:chat-composer")).toBe("status check");

    // Opening /btw closes the Swarm side panel (mutual exclusion).
    await app.press("id:btw-toggle-btn");
    await app.waitFor("id:btw-drawer");
    expect(app.shows("id:chat-swarm-panel")).toBe(false);

    // Opening Swarm side panel closes /btw.
    await app.press("id:chat-swarm-toggle-btn");
    await app.waitFor("id:chat-swarm-panel");
    expect(app.shows("id:btw-drawer")).toBe(false);

    // Expand to full Swarm Board.
    await app.press("id:chat-swarm-expand-btn");
    await app.waitUntil(
      () =>
        app.texts().some((t) => t === "swarm") &&
        app.texts().some((t) => t === "sess-live:swarm-live-1"),
      { timeout: 5000 },
    );
  });
});

describe("swarmBoard Option A pure helpers", () => {
  test("computeDependencyChain handles transitive links and cycles safely", () => {
    const view = buildSwarmRunView({
      sessionId: "s",
      sessionLabel: "S",
      workspaceLabel: "w",
      isActiveSession: true,
      record: {
        tool_call_id: "dep-1",
        tool_name: "swarm",
        title: "swarm deps",
        status: "running",
        started_at_ms: 1,
        raw_input: {
          goal: "Check deps",
          tasks: [
            { id: "a", title: "A", depends_on: ["c"] },
            { id: "b", title: "B", depends_on: ["a"] },
            { id: "c", title: "C", depends_on: ["b"] },
            { id: "d", title: "D" },
          ],
        },
      },
    });

    const chain = computeDependencyChain(view.tasks, "b");
    expect(chain).not.toBeNull();
    expect(chain!.directUpstream).toEqual(["a"]);
    expect(chain!.directDownstream).toEqual(["c"]);
    expect(Array.from(chain!.upstream).sort()).toEqual(["a", "c"]);
    expect(Array.from(chain!.downstream).sort()).toEqual(["a", "c"]);
    expect(taskDependencyRole(chain, "b")).toBe("selected");
    expect(taskDependencyRole(chain, "a")).toBe("upstream");
    expect(taskDependencyRole(chain, "c")).toBe("downstream");
    expect(taskDependencyRole(chain, "d")).toBe("unrelated");
    expect(taskDependencyRole(null, "a")).toBe("none");
  });

  test("buildSwarmFeed and filterSwarmFeed unify plan, notes, activity, and verifier verdict", () => {
    const view = buildSwarmRunView({
      sessionId: "s",
      sessionLabel: "S",
      workspaceLabel: "w",
      isActiveSession: true,
      record: {
        tool_call_id: "feed-1",
        tool_name: "swarm",
        title: "swarm feed",
        status: "completed",
        started_at_ms: 0,
        finished_at_ms: 5_000,
        raw_input: {
          goal: "Ship feature",
          tasks: [{ id: "t1", title: "Code" }],
        },
        progress_lines: [
          "w1 start t1: Code",
          "w1 note: Edited core.ts",
          "w1 bash pytest -q",
          "w1 done t1",
        ],
        output: [
          "Swarm finished. Verifier: PASS (after 1 check(s)).",
          "",
          "Board:",
          "- [done] t1: Code [w1] -> Done",
          "Notes:",
          "- w1: Edited core.ts",
          "- w2: Historical note",
          "",
          "Last verifier answer:",
          "PASS",
          "All green.",
        ].join("\n"),
      },
    });

    const feed = buildSwarmFeed(view);
    expect(feed[0].actor).toBe("coordinator");
    expect(feed[0].kind).toBe("plan");
    expect(feed.filter((i) => i.kind === "note").map((i) => `${i.actor}:${i.text}`)).toEqual([
      "w1:Edited core.ts",
      "w2:Historical note",
    ]);
    expect(feed.find((i) => i.kind === "start")?.taskId).toBe("t1");
    expect(feed[feed.length - 1].actor).toBe("verifier");
    expect(feed[feed.length - 1].detail).toContain("All green.");

    expect(filterSwarmFeed(feed, "notes").length).toBe(2);
    expect(filterSwarmFeed(feed, "milestones").some((i) => i.kind === "tool")).toBe(false);
    expect(filterSwarmFeed(feed, "w1").every((i) => i.actor === "w1")).toBe(true);
  });

  test("formatLiveElapsedMs, buildWorkerDetail, and actorToneIndex behave deterministically", () => {
    expect(formatLiveElapsedMs(1_000, 3_500, 99_000)).toBe("2.5s");
    expect(formatLiveElapsedMs(1_000, null, 6_400)).toBe("5s");
    expect(formatLiveElapsedMs(0, null, 64_900)).toBe("1m 04s");
    expect(formatLiveElapsedMs(5_000, null, 1_000)).toBeNull();

    const view = buildSwarmRunView({
      sessionId: "s",
      sessionLabel: "S",
      workspaceLabel: "w",
      isActiveSession: true,
      record: {
        tool_call_id: "wd-1",
        tool_name: "swarm",
        title: "swarm wd",
        status: "running",
        started_at_ms: 0,
        progress: {
          kind: "swarm",
          goal: "Worker test",
          tasks: [
            { id: "t1", title: "First", status: "done", worker: "w1" },
            { id: "t2", title: "Second", status: "doing", worker: "w1" },
          ],
        },
        blocks: [
          {
            kind: "table",
            title: "Board",
            columns: [{ name: "Task" }, { name: "Status" }, { name: "Worker" }, { name: "Time" }, { name: "Tokens" }],
            rows: [
              ["t1 First", "done", "w1", "2.0s", "100"],
              ["t2 Second", "doing", "w1", "1.0s", "250"],
            ],
          },
        ],
        progress_lines: ["w1 note: Heads up", "w1 bash ls"],
      },
    });
    const detail = buildWorkerDetail(view, "w1");
    expect(detail).not.toBeNull();
    expect(detail!.tasks.map((t) => t.id)).toEqual(["t2", "t1"]);
    expect(detail!.totalTokens).toBe(350);
    expect(detail!.notes).toEqual([{ author: "w1", text: "Heads up" }]);
    expect(buildWorkerDetail(view, "missing")).toBeNull();

    expect(actorToneIndex("w1")).toBe(0);
    expect(actorToneIndex("w2")).toBe(1);
    expect(actorToneIndex("w7")).toBe(0);
    expect(actorToneIndex("verifier")).toBeGreaterThanOrEqual(0);
    expect(actorToneIndex("verifier")).toBeLessThan(6);
  });
});

describe("swarmBoard Tier B (ACP X16) helpers and UI", () => {
  test("buildActorTranscript coalesces deltas, pairs tool start/end, and filters by taskId", () => {
    const view = buildSwarmRunView({
      sessionId: "s",
      sessionLabel: "S",
      workspaceLabel: "w",
      isActiveSession: true,
      record: {
        tool_call_id: "x16-1",
        tool_name: "swarm",
        title: "swarm X16",
        status: "running",
        started_at_ms: 0,
        raw_input: {
          goal: "Stream live",
          tasks: [
            { id: "t1", title: "First" },
            { id: "t2", title: "Second" },
          ],
        },
        progress: {
          kind: "swarm",
          goal: "Stream live",
          counts: { doing: 2 },
          tasks: [
            { id: "t1", title: "First", status: "doing", worker: "w1" },
            { id: "t2", title: "Second", status: "doing", worker: "w1" },
          ],
        },
        subagent_events: [
          { seq: 1, actor: "w1", taskId: "t1", kind: "thought_delta", text: "Think " },
          { seq: 2, actor: "w1", taskId: "t1", kind: "thought_delta", text: "more." },
          { seq: 3, actor: "w1", taskId: "t1", kind: "tool_start", toolCallId: "c1", toolName: "bash", summary: "bash ls" },
          { seq: 4, actor: "w1", taskId: "t1", kind: "tool_end", toolCallId: "c1", toolName: "bash", isError: false, output: "a.rs\nb.rs" },
          { seq: 5, actor: "w1", taskId: "t1", kind: "text_delta", text: "Found " },
          { seq: 6, actor: "w1", taskId: "t1", kind: "text_delta", text: "2 files." },
          { seq: 7, actor: "w1", taskId: "t1", kind: "usage", input: 100, output: 25, totalTokens: 125, costTotal: 0.002 },
          { seq: 8, actor: "w1", taskId: "t2", kind: "text_delta", text: "Other task." },
          { seq: 9, actor: "w1", taskId: "t2", kind: "usage", input: 200, output: 50, totalTokens: 250, costTotal: 0.005 },
          { seq: 10, actor: "verifier", kind: "usage", input: 50, output: 10, totalTokens: 60 },
        ],
      },
    });

    const t1Blocks = buildActorTranscript(view.subagentEvents, "w1", "t1");
    expect(t1Blocks.map((b) => b.kind)).toEqual(["thought", "tool", "text"]);
    expect(t1Blocks[0].kind === "thought" ? t1Blocks[0].text : "").toBe("Think more.");
    expect(t1Blocks[1].kind === "tool" ? `${t1Blocks[1].done}:${t1Blocks[1].output}` : "").toBe("true:a.rs\nb.rs");
    expect(t1Blocks[2].kind === "text" ? t1Blocks[2].text : "").toBe("Found 2 files.");

    expect(view.totalTokens).toBe(435);
    expect(formatCostUsd(view.totalCost)).toBe("$0.0070");
    expect(view.workers.find((w) => w.name === "w1")?.liveTokens).toBe(375);
    expect(view.tasks.find((t) => t.id === "t1")?.tokens).toBe(125);
    expect(view.verifier.liveTokens).toBe(60);
    expect(formatCostUsd(null)).toBeNull();
    expect(formatCostUsd(1.234)).toBe("$1.23");
  });

  test("matchSwarmApprovals filters by parentToolCallId and restricts no-origin approvals to running runs", () => {
    const mkRun = (status: ToolCallRecord["status"]) =>
      buildSwarmRunView({
        sessionId: "s",
        sessionLabel: "S",
        workspaceLabel: "w",
        isActiveSession: true,
        record: {
          tool_call_id: "swarm-1",
          tool_name: "swarm",
          title: "swarm One",
          status,
          started_at_ms: 1,
        },
      });
    const base: Omit<PendingApproval, "request_id" | "origin"> = {
      session_id: "s",
      tool_name: "bash",
      summary: "run",
      payload: {},
      requested_at_ms: 1,
      seq: 1,
    };
    const approvals: PendingApproval[] = [
      { ...base, request_id: "a1", origin: { kind: "subagent", actor: "w2", taskId: "t2", parentToolCallId: "swarm-1" } },
      { ...base, request_id: "a2", origin: { kind: "subagent", actor: "w1", taskId: "t1", parentToolCallId: "other-swarm" } },
      { ...base, request_id: "a3", origin: undefined },
    ];
    const running = matchSwarmApprovals(approvals, mkRun("running"));
    expect(running.relevant.map((a) => a.request_id)).toEqual(["a1", "a3"]);
    expect(running.byActor.w2?.map((a) => a.request_id)).toEqual(["a1"]);
    expect(running.byTaskId.t2?.map((a) => a.request_id)).toEqual(["a1"]);
    expect(running.unattributed.map((a) => a.request_id)).toEqual(["a3"]);

    const completed = matchSwarmApprovals(approvals, mkRun("completed"));
    expect(completed.relevant.map((a) => a.request_id)).toEqual(["a1"]);
    expect(completed.unattributed).toEqual([]);

    const cancelled = matchSwarmApprovals(approvals, mkRun("cancelled"));
    expect(cancelled.relevant.map((a) => a.request_id)).toEqual(["a1"]);
    expect(cancelled.unattributed).toEqual([]);
  });

  test("H1: empty progress_lines still populates activity, notes, added tasks, and feed from X16 events", () => {
    const view = buildSwarmRunView({
      sessionId: "s",
      sessionLabel: "S",
      workspaceLabel: "w",
      isActiveSession: true,
      record: {
        tool_call_id: "h1-1",
        tool_name: "swarm",
        title: "swarm H1",
        status: "running",
        started_at_ms: 1,
        progress_lines: [],
        raw_input: { goal: "Build feature", tasks: [{ id: "t1", title: "Part 1" }] },
        progress: {
          kind: "swarm",
          goal: "Build feature",
          counts: { done: 1, doing: 1 },
          tasks: [
            { id: "t1", title: "Part 1", status: "done", worker: "w1" },
            { id: "a1", title: "Follow up", status: "doing", worker: "w1" },
          ],
        },
        subagent_events: [
          { seq: 1, actor: "w1", taskId: "t1", kind: "status", state: "started", detail: "Part 1" },
          { seq: 2, actor: "w1", taskId: "t1", kind: "tool_start", toolCallId: "tc1", toolName: "bash", summary: "bash pytest" },
          { seq: 3, actor: "w1", taskId: "t1", kind: "status", state: "note", detail: "API is stable" },
          { seq: 4, actor: "w1", taskId: "t1", kind: "status", state: "task_added", detail: "a1: Follow up" },
          { seq: 5, actor: "w1", taskId: "t1", kind: "status", state: "done", detail: "finished" },
          { seq: 6, actor: "verifier", kind: "status", state: "verifier_start", detail: "round 0" },
          { seq: 7, actor: "verifier", kind: "status", state: "verifier_done", detail: "PASS" },
        ],
      },
    });
    const parsed = parseSwarmActivityFromEvents(view.subagentEvents);
    expect(parsed.workerNotes).toEqual([{ author: "w1", text: "API is stable" }]);
    expect(parsed.addedByWorker.has("a1")).toBe(true);
    expect(parsed.verifierVerdict).toBe("PASS");
    expect(view.notes).toEqual([{ author: "w1", text: "API is stable" }]);
    expect(view.tasks.find((tk) => tk.id === "a1")?.origin).toBe("worker");
    const feed = buildSwarmFeed(view);
    expect(feed.some((item) => item.kind === "note" && item.text === "API is stable")).toBe(true);
    expect(feed.some((item) => item.kind === "add" && item.taskId === "a1")).toBe(true);
    expect(feed.some((item) => item.kind === "verifier" && item.text === "PASS")).toBe(true);
  });

  test("H2: cumulative usage takes per-(actor, taskId) max and keeps subagent_usage and dropped count", () => {
    const view = buildSwarmRunView({
      sessionId: "s",
      sessionLabel: "S",
      workspaceLabel: "w",
      isActiveSession: true,
      record: {
        tool_call_id: "h2-1",
        tool_name: "swarm",
        title: "swarm H2",
        status: "running",
        started_at_ms: 1,
        subagent_events_dropped: 12,
        subagent_usage: [
          { actor: "w1", taskId: "t1", input: 100, output: 20, totalTokens: 120, costTotal: 0.002 },
          { actor: "w2", taskId: "t2", input: 50, output: 10, totalTokens: 60, costTotal: 0.001 },
        ],
        subagent_events: [
          { seq: 1, actor: "w1", taskId: "t1", kind: "usage", input: 150, output: 40, totalTokens: 190, costTotal: 0.004 },
          { seq: 2, actor: "w1", taskId: "t1", kind: "usage", input: 120, output: 30, totalTokens: 150, costTotal: 0.003 },
        ],
      },
    });
    expect(view.subagentEventsDropped).toBe(12);
    expect(view.totalTokens).toBe(250);
    expect(formatCostUsd(view.totalCost)).toBe("$0.0050");
    expect(view.workers.find((w) => w.name === "w1")?.liveTokens).toBe(190);
    expect(view.workers.find((w) => w.name === "w2")?.liveTokens).toBe(60);
  });

  test("M2 and interrupted tools: coalesced thinking keeps seq key and cancelled run marks unfinished tools interrupted", () => {
    const initial = buildActorTranscript(
      [{ seq: 1, actor: "w1", taskId: "t1", kind: "thought_delta", text: "Think " }],
      "w1",
      "t1",
      "running",
    );
    const coalesced = buildActorTranscript(
      [
        { seq: 1, endSeq: 2, actor: "w1", taskId: "t1", kind: "thought_delta", text: "Think more." },
        { seq: 3, actor: "w1", taskId: "t1", kind: "tool_start", toolCallId: "tc-open", toolName: "bash", summary: "sleep 10" },
      ],
      "w1",
      "t1",
      "cancelled",
    );
    expect(initial[0].key).toBe("t-1");
    expect(coalesced[0].key).toBe("t-1");
    const tool = coalesced[1];
    expect(tool.kind).toBe("tool");
    if (tool.kind === "tool") {
      expect(tool.done).toBe(true);
      expect(tool.interrupted).toBe(true);
    }
  });

  test("SwarmBoard renders live transcripts, thinking/tool toggles, live tokens, and attributed approvals", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "board" } },
    });
    await app.waitFor("id:swarm-board-root");

    // Live tokens + formatted cost on overview card and approval badges on w2 / t2.
    expect(app.shows("id:swarm-total-tokens")).toBe(true);
    expect(app.texts().some((t) => t.includes("2,300") || t.includes("2300"))).toBe(true);
    expect(app.shows("id:swarm-total-cost")).toBe(true);
    expect(app.shows("id:swarm-approval-origin-actor")).toBe(true);
    expect(app.shows("id:swarm-approval-origin-task")).toBe(true);
    expect(app.shows("id:swarm-worker-approval-w2")).toBe(true);
    expect(app.shows("id:swarm-task-approval-t2")).toBe(true);

    // Jump from banner origin chip straight to Worker Inspector for w2.
    await app.press("id:swarm-approval-origin-actor");
    await app.waitFor("id:swarm-worker-inspector");
    expect(app.shows("id:swarm-worker-inline-approval-req-swarm-1")).toBe(true);
    await app.waitFor("id:swarm-worker-transcript");
    expect(app.texts().some((t) => t.includes("Implementing JWT helpers now."))).toBe(true);

    // Expand thinking block and tool output inside worker transcript.
    await app.press("id:swarm-worker-transcript-thought-t-7");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Checking expiry skew handling.")),
      { timeout: 5000 },
    );
    await app.press("id:swarm-worker-transcript-tool-tc-w2-1");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("12 passed in 0.4s")),
      { timeout: 5000 },
    );

    // Inspect task t2 and verify inline approval + task transcript.
    await app.press("id:swarm-task-card-t2");
    await app.waitFor("id:swarm-task-inspector");
    expect(app.shows("id:swarm-task-inline-approval-req-swarm-1")).toBe(true);
    expect(app.shows("id:swarm-task-transcript")).toBe(true);

    // Inspect verifier and verify verifier transcript.
    await app.press("id:swarm-worker-verifier");
    await app.waitFor("id:swarm-verifier-inspector");
    expect(app.shows("id:swarm-verifier-transcript")).toBe(true);
    await app.press("id:swarm-verifier-transcript-thought-t-13");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Verifying auth test suite.")),
      { timeout: 5000 },
    );
  });

  test("ChatSwarmPanel Transcript tab shows live events, actor switcher, and approval badges", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "chat-split" } },
    });
    await app.waitFor("id:chat-swarm-toggle-btn");
    await app.press("id:chat-swarm-toggle-btn");
    await app.waitFor("id:chat-swarm-panel");

    expect(app.shows("id:chat-swarm-total-tokens")).toBe(true);
    expect(app.shows("id:chat-swarm-worker-approval-w2")).toBe(true);
    expect(app.shows("id:chat-swarm-task-approval-t2")).toBe(true);
    expect(app.shows("id:chat-swarm-approval-origin-actor")).toBe(true);

    await app.press("id:chat-swarm-tab-transcript");
    await app.waitFor("id:chat-swarm-transcript");
    await app.press("id:chat-swarm-transcript-actor-w2");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Implementing JWT helpers now.")),
      { timeout: 5000 },
    );
    await app.press("id:chat-swarm-transcript-actor-w1");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Created auth type definitions.")),
      { timeout: 5000 },
    );
  });

  test("collectSwarmRuns reuses cached views and sorts equal-timestamp runs deterministically", () => {
    const tcA: ToolCallRecord = {
      tool_call_id: "swarm-a",
      tool_name: "swarm",
      title: "swarm A",
      status: "completed",
      started_at_ms: 100,
      finished_at_ms: 500,
    };
    const tcB: ToolCallRecord = {
      tool_call_id: "swarm-b",
      tool_name: "swarm",
      title: "swarm B",
      status: "completed",
      started_at_ms: 100,
      finished_at_ms: 500,
    };
    const snap: SessionStateSnapshot = {
      snapshot_seq: 1,
      daemon_epoch: "e1",
      committed_messages: [
        { id: "m1", role: "assistant", text: "", timestamp_ms: 500, tool_calls: [tcB, tcA] },
      ],
      in_flight_assistant: null,
      running_tools: [],
      active_tool_calls: [],
      pending_approvals: [],
      pending_steers: [],
      session_meta: {
        session_id: "sess-1",
        cwd: "/work/repo",
        status: "idle",
        engine: "rust",
        thinking_level: "off",
        permission_mode: "ask",
      },
    };
    const cache: SwarmRunViewCache = new WeakMap();
    const first = collectSwarmRuns({ "sess-1": snap }, {}, [], [], "sess-1", cache);
    const second = collectSwarmRuns({ "sess-1": snap }, {}, [], [], "sess-1", cache);
    expect(first.map((r) => r.toolCallId)).toEqual(["swarm-a", "swarm-b"]);
    expect(sameSwarmRunList(first, second)).toBe(true);
    expect(first[0]).toBe(second[0]);
    expect(first[1]).toBe(second[1]);
  });

  test("sameToolCallRecord detects earlier merged worker deltas and evicted tool_end outputs", () => {
    const base: ToolCallRecord = {
      tool_call_id: "swarm-live",
      tool_name: "swarm",
      title: "swarm audit",
      status: "running",
      started_at_ms: 100,
      subagent_events: [
        { seq: 1, endSeq: 1, actor: "w1", taskId: "t1", kind: "text_delta", text: "Hello" },
        {
          seq: 2,
          actor: "w1",
          taskId: "t1",
          kind: "tool_end",
          toolCallId: "tc-1",
          toolName: "read",
          output: "full file content",
        },
        {
          seq: 3,
          actor: "w2",
          taskId: "t2",
          kind: "tool_start",
          toolCallId: "tc-2",
          toolName: "bash",
          summary: "bash cargo test",
        },
      ],
    };

    // Unchanged clone reuses prior reference.
    const unchanged = JSON.parse(JSON.stringify(base)) as ToolCallRecord;
    expect(sameToolCallRecord(base, unchanged)).toBe(true);
    const stableMerged = mergeStableActiveToolCalls([base], [unchanged]);
    expect(stableMerged?.[0]).toBe(base);

    // Merged w1 text_delta while w2 still holds the trailing tool_start must NOT be treated as equal.
    const mergedW1 = JSON.parse(JSON.stringify(base)) as ToolCallRecord;
    mergedW1.subagent_events![0] = {
      seq: 1,
      endSeq: 4,
      actor: "w1",
      taskId: "t1",
      kind: "text_delta",
      text: "Hello world, this is the full answer.",
    };
    expect(sameToolCallRecord(base, mergedW1)).toBe(false);
    const updatedMerged = mergeStableActiveToolCalls([base], [mergedW1]);
    expect(updatedMerged?.[0]).toBe(mergedW1);

    // Evicted older tool_end output while trailing event is unchanged must NOT be treated as equal.
    const evictedOutput = JSON.parse(JSON.stringify(base)) as ToolCallRecord;
    evictedOutput.subagent_events![1] = {
      seq: 2,
      actor: "w1",
      taskId: "t1",
      kind: "tool_end",
      toolCallId: "tc-1",
      toolName: "read",
      output: "",
    };
    expect(sameToolCallRecord(base, evictedOutput)).toBe(false);
  });

  test("buildSwarmRunView keeps all 32 running tasks as doing when progress carries 32 tasks", () => {
    const tasks = Array.from({ length: 32 }, (_, idx) => ({
      id: `t${idx + 1}`,
      title: `Task ${idx + 1}`,
      prompt: `Do ${idx + 1}`,
    }));
    const tc: ToolCallRecord = {
      tool_call_id: "swarm-32",
      tool_name: "swarm",
      title: "swarm 32",
      status: "running",
      started_at_ms: 100,
      raw_input: { goal: "Run 32 workers", tasks, workers: 32, verify: "ok" },
      progress: {
        kind: "swarm",
        goal: "Run 32 workers",
        counts: { doing: 32 },
        tasks: tasks.map((t, idx) => ({
          id: t.id,
          title: t.title,
          status: "doing" as const,
          worker: `w${idx + 1}`,
        })),
      },
    };
    const view = buildSwarmRunView({
      sessionId: "sess-1",
      sessionLabel: "s",
      workspaceLabel: "w",
      isActiveSession: true,
      record: tc,
    });
    expect(view.counts.doing).toBe(32);
    expect(view.counts.todo).toBe(0);
    expect(view.tasks.filter((t) => t.status === "doing").length).toBe(32);
  });

  test("ChatSwarmPanel keeps run tabs, worker filters, and transcript disclosures stable during rapid streaming", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "live-stream-chat" } },
      clock: {},
    });
    await app.waitFor("id:chat-swarm-toggle-btn");
    await app.press("id:chat-swarm-toggle-btn");
    await app.waitFor("id:chat-swarm-panel");

    // Expand a thought block in Transcript tab and verify it stays open while live deltas stream in.
    await app.press("id:chat-swarm-tab-transcript");
    await app.waitFor("id:chat-swarm-transcript");
    await app.press("id:chat-swarm-transcript-actor-w2");
    await app.waitFor("id:chat-swarm-transcript-thought-t-7");
    await app.press("id:chat-swarm-transcript-thought-t-7");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Checking expiry skew handling.")),
      { timeout: 5000 },
    );

    await app.clock!.runFor(350);
    // Disclosure must still be open and live merged deltas must have arrived through flushSnapshots.
    expect(app.texts().some((t) => t.includes("Checking expiry skew handling."))).toBe(true);
    expect(app.texts().some((t) => t.includes("chunk-10"))).toBe(true);

    // Earlier w1 text_delta must also stay unfrozen while w2 holds the trailing tool_start.
    await app.press("id:chat-swarm-transcript-actor-w1");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("w1-chunk-10")),
      { timeout: 5000 },
    );

    // Switching to another run tab during live updates sticks without jumping back.
    await app.press("id:chat-swarm-run-swarm-done-1");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Refactor parser module")),
      { timeout: 5000 },
    );
    await app.clock!.runFor(300);
    expect(app.texts().some((t) => t.includes("Refactor parser module"))).toBe(true);
  });

  test("SwarmBoard inspector preserves expanded transcript disclosures during rapid streaming", async () => {
    const app = await open(HARNESS, {
      ...DESKTOP,
      host: { params: { mode: "live-stream-board" } },
      clock: {},
    });
    await app.waitFor("id:swarm-board-root");
    await app.press("id:swarm-worker-w2");
    await app.waitFor("id:swarm-worker-inspector");
    await app.press("id:swarm-worker-transcript-thought-t-7");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Checking expiry skew handling.")),
      { timeout: 5000 },
    );

    await app.clock!.runFor(350);
    expect(app.texts().some((t) => t.includes("Checking expiry skew handling."))).toBe(true);
    expect(app.texts().some((t) => t.includes("chunk-10"))).toBe(true);
  });
});
