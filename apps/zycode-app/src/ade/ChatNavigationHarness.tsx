// Standalone test harness for ChatNavigation.test.tsx covering ChatWorkspace key-content anchors
// (user, swarm, error, diff, code, tools, notice) and masked ThemedInput context menus.

import { mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { ChatWorkspace } from "./ChatWorkspace";
import { createAdeStore } from "./store";
import { ThemedInput } from "./ThemedInput";
import type { CommittedMessage, SessionStateSnapshot } from "./types";

function sampleMessages(): CommittedMessage[] {
  const filler = "Details line about the implementation step and verification output. ".repeat(6);
  return [
    {
      id: "m1",
      role: "user",
      text: "Analyze repository layout and plan the fix",
      timestamp_ms: 1000,
    },
    {
      id: "m2",
      role: "assistant",
      text: `Sure, I inspected the workspace.\n${filler}`,
      timestamp_ms: 2000,
    },
    {
      id: "m3",
      role: "assistant",
      text: `## Architecture Notes\n\n\`\`\`ts\nexport const ok = true;\n\`\`\`\n${filler}`,
      timestamp_ms: 3000,
    },
    {
      id: "m4",
      role: "user",
      text: "Run swarm workers to patch all modules",
      steered: true,
      timestamp_ms: 4000,
    },
    {
      id: "m5",
      role: "assistant",
      text: `Swarm started.\n${filler}`,
      tool_calls: [
        {
          tool_call_id: "tc-swarm",
          tool_name: "swarm",
          title: "Launch parallel workers",
          status: "completed",
          started_at_ms: 4100,
        },
      ],
      timestamp_ms: 5000,
    },
    {
      id: "m6",
      role: "assistant",
      text: `Updated files.\n${filler}`,
      tool_calls: [
        {
          tool_call_id: "tc-diff",
          tool_name: "edit",
          title: "Patch scrollbar",
          status: "completed",
          diffs: [{ path: "apps/zycode-app/App.tsx", old_text: "a", new_text: "b" }],
          started_at_ms: 5200,
        },
      ],
      timestamp_ms: 6000,
    },
    {
      id: "m7",
      role: "assistant",
      text: `Check failed once.\n${filler}`,
      tool_calls: [
        {
          tool_call_id: "tc-err",
          tool_name: "bash",
          title: "Run cargo test",
          status: "failed",
          exit_code: 1,
          started_at_ms: 6200,
        },
      ],
      timestamp_ms: 7000,
    },
    {
      id: "m8",
      role: "system",
      text: "Compacted earlier history",
      timestamp_ms: 8000,
    },
    {
      id: "m9",
      role: "user",
      text: "Verify everything and summarize",
      timestamp_ms: 9000,
    },
  ];
}

function Harness() {
  const store = createAdeStore();
  const maskedVal = signal("super-secret");
  const snap: SessionStateSnapshot = {
    snapshot_seq: 1,
    daemon_epoch: "test-epoch",
    session_meta: {
      session_id: "sess-nav-test",
      cwd: "/tmp/demo",
      engine: "mock",
      status: "idle",
      permission_mode: "ask",
      model: "gpt-4.1",
      models: [],
      thinking_level: "off",
      thinking_levels: [],
      commands: [],
    },
    committed_messages: sampleMessages(),
    in_flight_assistant: null,
    active_tool_calls: [],
    running_tools: [],
    pending_approvals: [],
    pending_steers: [],
    has_more_history: false,
  };
  store.connected.set(true);
  store.activeSessionId.set("sess-nav-test");
  store.sessions.set([snap.session_meta]);
  store.snapshots.set({ "sess-nav-test": snap });

  let thinkingChunk = 0;
  const pushThinkingDelta = () => {
    thinkingChunk += 1;
    const prev = store.snapshots()["sess-nav-test"] ?? snap;
    const prevThinking = prev.in_flight_assistant?.thinking ?? "";
    const nextThinking = prevThinking
      ? `${prevThinking}\nstep-${thinkingChunk} reasoning line`
      : `step-${thinkingChunk} reasoning line`;
    store.snapshots.set({
      "sess-nav-test": {
        ...prev,
        snapshot_seq: prev.snapshot_seq + 1,
        session_meta: { ...prev.session_meta, status: "busy" },
        in_flight_assistant: {
          text: prev.in_flight_assistant?.text ?? "",
          thinking: nextThinking,
          partial_tool_calls: [],
        },
      },
    });
  };

  // One turn with tool calls, step by step: a tool call before any text, then more calls than the
  // window can show and the reply, then the end of the turn.
  let turnStep = 0;
  const nextTurnStep = () => {
    turnStep += 1;
    const prev = store.snapshots()["sess-nav-test"] ?? snap;
    const calls = Array.from({ length: turnStep === 1 ? 1 : 14 }, (_, i) => ({
      tool_call_id: `tc-live-${i + 1}`,
      tool_name: "bash",
      title: `Live step ${i + 1}`,
      status: turnStep === 1 ? "running" : "completed",
      started_at_ms: 9100 + i,
    }));
    const reply = { text: "The live reply.", thinking: "The live thought." };
    const done = turnStep === 3;
    store.snapshots.set({
      "sess-nav-test": {
        ...prev,
        snapshot_seq: prev.snapshot_seq + 1,
        session_meta: { ...prev.session_meta, status: done ? "idle" : "busy" },
        committed_messages: done
          ? [
              ...prev.committed_messages,
              { id: "m10", role: "assistant", ...reply, tool_calls: calls, timestamp_ms: 9900 },
              { id: "m11", role: "assistant", text: "", tool_calls: [calls[0]], timestamp_ms: 9950 },
            ]
          : prev.committed_messages,
        in_flight_assistant: turnStep === 2 ? { ...reply, partial_tool_calls: [] } : null,
        active_tool_calls: done ? [] : calls,
      },
    });
  };

  return (
    <View class="flex-1 bg-background">
      <View class="flex-row items-center gap-2 border-b border-border bg-card px-3 py-2">
        <ThemedInput
          testID="harness-masked-input"
          masked
          value={maskedVal()}
          onChange={({ value }) => maskedVal.set(value)}
          class="flex-1 rounded border border-input bg-background px-2 py-1 text-xs text-foreground"
        />
        <Button
          testID="harness-stream-thinking-btn"
          onPress={pushThinkingDelta}
          class="rounded border border-border bg-background px-2 py-1"
        >
          <Text class="text-xs text-foreground">Stream Thinking</Text>
        </Button>
        <Button
          testID="harness-turn-step-btn"
          onPress={nextTurnStep}
          class="rounded border border-border bg-background px-2 py-1"
        >
          <Text class="text-xs text-foreground">Next Turn Step</Text>
        </Button>
      </View>
      <View class="flex-1 min-h-0">
        <ChatWorkspace store={store} />
      </View>
    </View>
  );
}

mount(() => <Harness />);
