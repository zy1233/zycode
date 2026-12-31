// Standalone test harness for SwarmBoard.test.tsx exercising SwarmBoard and chat-to-board links
// without spawning zycode-daemon.

import { host, mount, Text, View } from "nsh";
import { Button } from "nsh/base";
import { ChatWorkspace, ToolCallCard } from "./ChatWorkspace";
import { createAdeStore } from "./store";
import { SwarmBoard } from "./SwarmBoard";
import type { SessionStateSnapshot, ToolCallRecord } from "./types";

function makeLiveSwarmRecord(): ToolCallRecord {
  return {
    tool_call_id: "swarm-live-1",
    tool_name: "swarm",
    title: "swarm Build authentication module",
    status: "running",
    started_at_ms: 1_000,
    raw_input: {
      goal: "Build authentication module with tests and verifier check",
      verify: "pytest tests/auth -q",
      workers: 3,
      tasks: [
        {
          id: "t1",
          title: "Design auth types",
          prompt: "Create auth type definitions in src/auth/types.py",
        },
        {
          id: "t2",
          title: "Implement token service",
          prompt: "Implement JWT helpers in src/auth/tokens.py",
          depends_on: ["t1"],
        },
        {
          id: "t3",
          title: "Add auth tests",
          prompt: "Write unit tests covering sign and verify",
          depends_on: ["t1", "t2"],
        },
        {
          id: "t4",
          title: "Migrate legacy config",
          prompt: "Update legacy auth config loader",
        },
        {
          id: "t5",
          title: "Drop deprecated shim",
          prompt: "Remove deprecated auth shim after migration",
          depends_on: ["t4"],
        },
      ],
    },
    progress: {
      kind: "swarm",
      goal: "Build authentication module with tests and verifier check",
      counts: { done: 1, doing: 1, todo: 2, failed: 1, skipped: 1 },
      tasks: [
        { id: "t1", title: "Design auth types", status: "done", worker: "w1" },
        { id: "t2", title: "Implement token service", status: "doing", worker: "w2" },
        { id: "t3", title: "Add auth tests", status: "todo" },
        { id: "t4", title: "Migrate legacy config", status: "failed", worker: "w3" },
        { id: "t5", title: "Drop deprecated shim", status: "skipped" },
        { id: "a1", title: "Document token expiry", status: "todo" },
        { id: "fix1-1", title: "Fix edge-case clock skew", status: "doing", worker: "w1" },
      ],
    },
    progress_lines: [
      "w1 start t1: Design auth types",
      "w1 note: I own src/auth/types.py; do not edit it",
      "w1 done t1",
      "w2 start t2: Implement token service",
      "w2 added a1: Document token expiry",
      "w2 bash pytest tests/auth/test_tokens.py -q",
      "w3 start t4: Migrate legacy config",
      "w3 failed t4",
      "verifier start (round 0)",
      "verifier bash pytest tests/auth -q",
    ],
    subagent_events: [
      { seq: 1, actor: "w1", taskId: "t1", kind: "status", state: "started", detail: "Design auth types" },
      { seq: 2, actor: "w1", taskId: "t1", kind: "thought_delta", text: "Need typed TokenPayload and Claims." },
      { seq: 3, actor: "w1", taskId: "t1", kind: "text_delta", text: "Created auth type definitions." },
      { seq: 4, actor: "w1", taskId: "t1", kind: "usage", input: 400, output: 100, totalTokens: 500, costTotal: 0.0012 },
      { seq: 5, actor: "w1", taskId: "t1", kind: "status", state: "done" },
      { seq: 6, actor: "w2", taskId: "t2", kind: "status", state: "started", detail: "Implement token service" },
      { seq: 7, actor: "w2", taskId: "t2", kind: "thought_delta", text: "Checking expiry skew handling." },
      { seq: 8, actor: "w2", taskId: "t2", kind: "tool_start", toolCallId: "tc-w2-1", toolName: "bash", summary: "bash pytest tests/auth/test_tokens.py -q" },
      { seq: 9, actor: "w2", taskId: "t2", kind: "tool_end", toolCallId: "tc-w2-1", toolName: "bash", isError: false, output: "12 passed in 0.4s" },
      { seq: 10, actor: "w2", taskId: "t2", kind: "text_delta", text: "Implementing JWT helpers now." },
      { seq: 11, actor: "w2", taskId: "t2", kind: "usage", input: 1200, output: 300, totalTokens: 1500, costTotal: 0.0042 },
      { seq: 12, actor: "verifier", kind: "status", state: "verifier_start", detail: "round 0" },
      { seq: 13, actor: "verifier", kind: "thought_delta", text: "Verifying auth test suite." },
      { seq: 14, actor: "verifier", kind: "tool_start", toolCallId: "tc-v-1", toolName: "bash", summary: "bash pytest tests/auth -q" },
      { seq: 15, actor: "verifier", kind: "usage", input: 250, output: 50, totalTokens: 300, costTotal: 0.0008 },
      { seq: 16, actor: "w1", taskId: "t1", kind: "status", state: "note", detail: "I own src/auth/types.py; do not edit it" },
      { seq: 17, actor: "w2", taskId: "t2", kind: "status", state: "task_added", detail: "a1: Document token expiry" },
      { seq: 18, actor: "w3", taskId: "t4", kind: "status", state: "started", detail: "Migrate legacy config" },
      { seq: 19, actor: "w3", taskId: "t4", kind: "status", state: "failed" },
    ],
  };
}

function makeCompletedSwarmRecord(): ToolCallRecord {
  return {
    tool_call_id: "swarm-done-1",
    tool_name: "swarm",
    title: "swarm Refactor parser module",
    status: "completed",
    started_at_ms: 100,
    finished_at_ms: 12_600,
    raw_input: {
      goal: "Refactor parser module",
      verify: "cargo test -p parser",
      workers: 2,
      tasks: [
        { id: "p1", title: "Split lexer", prompt: "Extract lexer into lexer.rs" },
        {
          id: "p2",
          title: "Update parser tests",
          prompt: "Run and extend parser tests",
          depends_on: ["p1"],
        },
      ],
    },
    blocks: [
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
          ["p1 Split lexer", "done", "w1", "5.2s", "1200"],
          ["p2 Update parser tests", "done", "w2", "7.3s", "850"],
        ],
      },
    ],
    output: [
      "Swarm finished. Verifier: PASS (after 1 check(s)).",
      "",
      "Board:",
      "- [done] p1: Split lexer [w1] -> Extracted lexer cleanly",
      "- [done] p2: Update parser tests (after p1) [w2] -> All 18 tests pass",
      "Notes:",
      "- w1: lexer.rs exposes Token and lex()",
      "",
      "Result of p1 (w1):",
      "Extracted lexer cleanly into src/lexer.rs.",
      "",
      "Result of p2 (w2):",
      "All 18 tests pass.",
      "",
      "Last verifier answer:",
      "PASS",
      "All checks succeeded.",
    ].join("\n"),
  };
}

function makeSnapshot(liveRecord: ToolCallRecord, doneRecord?: ToolCallRecord): SessionStateSnapshot {
  return {
    snapshot_seq: 10,
    daemon_epoch: "epoch-1",
    committed_messages: doneRecord
      ? [
          {
            id: "u1",
            role: "user",
            text: "Refactor the parser and build auth",
            timestamp_ms: 50,
          },
          {
            id: "a1",
            role: "assistant",
            text: "Completed parser swarm.",
            timestamp_ms: 13_000,
            tool_calls: [doneRecord],
          },
        ]
      : [
          {
            id: "u1",
            role: "user",
            text: "Build auth",
            timestamp_ms: 50,
          },
        ],
    in_flight_assistant: null,
    running_tools: [],
    active_tool_calls: [liveRecord],
    pending_approvals:
      liveRecord.status === "running"
        ? [
            {
              request_id: "req-swarm-1",
              session_id: "sess-live",
              tool_name: "bash",
              summary: "Run pytest tests/auth -q",
              payload: { command: "pytest tests/auth -q" },
              requested_at_ms: 1_500,
              seq: 9,
              origin: {
                kind: "subagent",
                actor: "w2",
                taskId: "t2",
                parentToolCallId: liveRecord.tool_call_id,
              },
            },
          ]
        : [],
    pending_steers: [],
    session_meta: {
      session_id: "sess-live",
      cwd: "/work/zycode",
      workspace_root: "/work/zycode",
      status: liveRecord.status === "running" ? "busy" : "idle",
      engine: "mock",
      thinking_level: "off",
      permission_mode: "ask",
    },
  };
}

function makeAdvancedSwarmRecord(): ToolCallRecord {
  return {
    ...makeLiveSwarmRecord(),
    status: "completed",
    finished_at_ms: 21_000,
    progress: {
      kind: "swarm",
      goal: "Build authentication module with tests and verifier check",
      counts: { done: 5, doing: 0, todo: 0, failed: 0, skipped: 0 },
      tasks: [
        { id: "t1", title: "Design auth types", status: "done", worker: "w1" },
        { id: "t2", title: "Implement token service", status: "done", worker: "w2" },
        { id: "t3", title: "Add auth tests", status: "done", worker: "w1" },
        { id: "t4", title: "Migrate legacy config", status: "done", worker: "w3" },
        { id: "t5", title: "Drop deprecated shim", status: "done", worker: "w2" },
      ],
    },
    blocks: [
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
          ["t1 Design auth types", "done", "w1", "2.0s", "500"],
          ["t2 Implement token service", "done", "w2", "6.0s", "900"],
          ["t3 Add auth tests", "done", "w1", "4.0s", "600"],
          ["t4 Migrate legacy config", "done", "w3", "3.0s", "400"],
          ["t5 Drop deprecated shim", "done", "w2", "1.5s", "300"],
        ],
      },
    ],
    output: [
      "Swarm finished. Verifier: PASS (after 2 check(s)).",
      "",
      "Board:",
      "- [done] t1: Design auth types [w1] -> Types added",
      "- [done] t2: Implement token service (after t1) [w2] -> Token service ready",
      "- [done] t3: Add auth tests (after t1, t2) [w1] -> Tests passing",
      "- [done] t4: Migrate legacy config [w3] -> Config migrated",
      "- [done] t5: Drop deprecated shim (after t4) [w2] -> Shim removed",
      "",
      "Last verifier answer:",
      "PASS",
    ].join("\n"),
  };
}

function Harness() {
  const params = host.params as {
    mode?:
      | "board"
      | "chat-link"
      | "narrow"
      | "launcher-refresh"
      | "chat-split"
      | "live-clock"
      | "live-stream-chat"
      | "live-stream-board";
  };
  const store = createAdeStore();
  store.activeSessionId.set("sess-live");

  if (params.mode === "live-stream-chat" || params.mode === "live-stream-board") {
    const doneRecord = makeCompletedSwarmRecord();
    const baseLive = makeLiveSwarmRecord();
    baseLive.started_at_ms = Date.now() - 8_000;
    // Seed an earlier `w1` text_delta followed by a trailing `w2` tool_start so the interval
    // exercises `apply_subagent_events`-style in-place delta merging on `w1` while `w2` remains
    // the last event in `subagent_events`, routed through `store.ingestSnapshot` (flushSnapshots).
    let w1Text = "w1-init";
    let w2Text = "w2-init";
    let seq = 100;
    let snapSeq = 20;
    const buildLiveRecord = (): ToolCallRecord => ({
      ...baseLive,
      subagent_events: [
        ...(baseLive.subagent_events ?? []),
        {
          seq: 90,
          endSeq: seq,
          actor: "w1",
          taskId: "t1",
          kind: "text_delta",
          text: w1Text,
        },
        {
          seq: 95,
          endSeq: seq,
          actor: "w2",
          taskId: "t2",
          kind: "text_delta",
          text: w2Text,
        },
        {
          seq: 99,
          actor: "w2",
          taskId: "t2",
          kind: "tool_start",
          toolCallId: "tc-long-bash",
          toolName: "bash",
          summary: "bash cargo test",
        },
      ],
    });
    const baseSnap = makeSnapshot(buildLiveRecord(), doneRecord);
    store.connected.set(true);
    store.ingestSnapshot("sess-live", baseSnap);

    setInterval(() => {
      seq += 1;
      snapSeq += 1;
      w1Text += ` w1-chunk-${seq}`;
      w2Text += ` chunk-${seq}`;
      store.ingestSnapshot("sess-live", {
        ...baseSnap,
        snapshot_seq: snapSeq,
        active_tool_calls: [buildLiveRecord()],
      });
    }, 60);

    if (params.mode === "live-stream-chat") {
      return (
        <View class="flex-1 bg-background overflow-hidden">
          <ChatWorkspace store={store} />
        </View>
      );
    }
    return (
      <View class="flex-1 bg-background overflow-hidden">
        <SwarmBoard store={store} />
      </View>
    );
  }

  if (params.mode === "chat-split") {
    const live = makeLiveSwarmRecord();
    live.started_at_ms = Date.now() - 12_000;
    store.connected.set(true);
    store.snapshots.set({
      "sess-live": makeSnapshot(live, makeCompletedSwarmRecord()),
    });
    return (
      <View class="flex-1 bg-background overflow-hidden">
        <View class="flex-row gap-3 border-b border-border bg-card px-4 py-1">
          <Text testID="harness-active-tab">{store.activeTab()}</Text>
          <Text testID="harness-selected-run">{store.selectedSwarmRunId() ?? ""}</Text>
        </View>
        <ChatWorkspace store={store} />
      </View>
    );
  }

  if (params.mode === "live-clock") {
    const live = makeLiveSwarmRecord();
    live.started_at_ms = Date.now() - 5_000;
    const snap = makeSnapshot(live, makeCompletedSwarmRecord());
    snap.session_meta.status = "idle";
    store.connected.set(true);
    store.snapshots.set({ "sess-live": snap });
    return (
      <View class="flex-1 bg-background overflow-hidden">
        <SwarmBoard store={store} />
      </View>
    );
  }

  if (params.mode === "launcher-refresh") {
    let tick = 0;
    const makeIdleSnap = () => {
      tick += 1;
      const done = makeCompletedSwarmRecord();
      done.output = `${done.output}\n<!-- refresh-${tick} -->`;
      return {
        snapshot_seq: tick,
        daemon_epoch: "epoch-1",
        committed_messages: [
          {
            id: "u1",
            role: "user",
            text: "Refactor the parser",
            timestamp_ms: 50,
          },
          {
            id: "a1",
            role: "assistant",
            text: "Completed parser swarm.",
            timestamp_ms: 13_000,
            tool_calls: [done],
          },
        ],
        in_flight_assistant: null,
        running_tools: [],
        active_tool_calls: [],
        pending_approvals: [],
        pending_steers: [],
        session_meta: {
          session_id: "sess-live",
          cwd: "/work/zycode",
          workspace_root: "/work/zycode",
          status: "idle" as const,
          engine: "mock",
          thinking_level: "off",
          permission_mode: "ask",
        },
      };
    };
    store.connected.set(true);
    store.snapshots.set({ "sess-live": makeIdleSnap() });
    setInterval(() => store.snapshots.set({ "sess-live": makeIdleSnap() }), 500);
    return (
      <View class="flex-1 bg-background">
        <SwarmBoard store={store} />
      </View>
    );
  }

  if (params.mode === "chat-link") {
    const tc: ToolCallRecord = {
      tool_call_id: "swarm-1",
      tool_name: "swarm",
      title: "swarm Fix parser",
      status: "running",
      started_at_ms: 100,
      progress: {
        kind: "swarm",
        goal: "Fix parser",
        counts: { done: 1, doing: 1 },
        tasks: [
          { id: "t1", title: "Read", status: "done", worker: "w1" },
          { id: "t2", title: "Fix", status: "doing", worker: "w2" },
        ],
      },
    };
    return (
      <View class="flex-1 bg-background p-4 gap-3">
        <ToolCallCard
          tc={tc}
          onOpenSwarmBoard={(toolCallId) => store.openSwarmBoard("sess-live", toolCallId)}
        />
        <Text testID="harness-active-tab">{store.activeTab()}</Text>
        <Text testID="harness-selected-run">{store.selectedSwarmRunId() ?? ""}</Text>
      </View>
    );
  }

  if (params.mode === "narrow") {
    const longToken = "x".repeat(160);
    const narrowRec: ToolCallRecord = {
      ...makeLiveSwarmRecord(),
      tool_call_id: "swarm-narrow",
      title: `swarm ${longToken}`,
      raw_input: {
        goal: `LongGoal_${longToken}`,
        verify: `verify_${longToken}`,
        workers: 3,
        tasks: [
          { id: "n1", title: `TaskOne_${longToken}`, prompt: "p" },
          { id: "n2", title: `TaskTwo_${longToken}`, prompt: "p" },
          { id: "n3", title: `TaskThree_${longToken}`, prompt: "p" },
          { id: "n4", title: `TaskFour_${longToken}`, prompt: "p" },
        ],
      },
      progress: {
        kind: "swarm",
        goal: `LongGoal_${longToken}`,
        counts: { todo: 1, doing: 1, done: 1, failed: 1 },
        tasks: [
          { id: "n1", title: `TaskOne_${longToken}`, status: "todo" },
          { id: "n2", title: `TaskTwo_${longToken}`, status: "doing", worker: "w1" },
          { id: "n3", title: `TaskThree_${longToken}`, status: "done", worker: "w2" },
          { id: "n4", title: `TaskFour_${longToken}`, status: "failed", worker: "w3" },
        ],
      },
    };
    store.snapshots.set({ "sess-live": makeSnapshot(narrowRec) });
    return (
      <View class="flex-1 min-w-0 bg-background overflow-hidden">
        <SwarmBoard store={store} />
      </View>
    );
  }

  store.snapshots.set({
    "sess-live": makeSnapshot(makeLiveSwarmRecord(), makeCompletedSwarmRecord()),
  });

  return (
    <View class="flex-1 bg-background">
      <View class="flex-row gap-2 border-b border-border bg-card px-4 py-1.5">
        <Button
          testID="harness-advance-swarm"
          onPress={() => {
            store.snapshots.set({
              "sess-live": makeSnapshot(makeAdvancedSwarmRecord(), makeCompletedSwarmRecord()),
            });
          }}
          class="rounded border border-border bg-background px-2.5 py-1"
        >
          <Text class="text-xs text-foreground">Advance Swarm</Text>
        </Button>
      </View>
      <SwarmBoard store={store} />
    </View>
  );
}

mount(() => <Harness />);
