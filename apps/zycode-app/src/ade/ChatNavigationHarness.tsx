// Standalone test harness for ChatNavigation.test.tsx covering ChatWorkspace key-content anchors
// (user, swarm, error, diff, code, tools, notice) and masked ThemedInput context menus.

import { mount, signal, View } from "nsh";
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

  return (
    <View class="flex-1 bg-background">
      <View class="border-b border-border bg-card px-3 py-2">
        <ThemedInput
          testID="harness-masked-input"
          masked
          value={maskedVal()}
          onChange={({ value }) => maskedVal.set(value)}
          class="rounded border border-input bg-background px-2 py-1 text-xs text-foreground"
        />
      </View>
      <View class="flex-1 min-h-0">
        <ChatWorkspace store={store} />
      </View>
    </View>
  );
}

mount(() => <Harness />);
