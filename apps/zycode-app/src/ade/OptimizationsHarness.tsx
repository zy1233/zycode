// Standalone test harness for Optimizations.test.tsx covering real Sidebar history grouping and
// ToolCallCard narrow-viewport overflow behavior without launching zycode-daemon.

import { host, mount, View } from "nsh";
import { ToolCallCard } from "./ChatWorkspace";
import { Sidebar } from "./Sidebar";
import { createAdeStore } from "./store";
import type { ToolCallRecord } from "./types";

function Harness() {
  const params = host.params as { mode?: "sidebar" | "tool-overflow" };
  if (params.mode === "tool-overflow") {
    const longToken = "a".repeat(240);
    const tc: ToolCallRecord = {
      tool_call_id: "tc-long",
      tool_name: "bash",
      title: `curl -sS https://example.com/${longToken}`,
      raw_input: {
        command: `curl -sS https://example.com/${longToken}\necho \`\`\`inside-backticks\`\`\``,
      },
      status: "completed",
      exit_code: 0,
      output: `OUTPUT_${"x".repeat(240)}`,
      started_at_ms: 1,
      finished_at_ms: 2,
    };
    return (
      <View class="flex-1 min-w-0 bg-background p-4 overflow-hidden">
        <View class="w-full min-w-0 overflow-hidden">
          <ToolCallCard tc={tc} />
        </View>
      </View>
    );
  }

  const store = createAdeStore();
  store.workspaces.set([
    { path: "/work/alpha/repo", trusted: true, registered_at_ms: 1 },
    { path: "/work/beta/repo", trusted: false, registered_at_ms: 2 },
  ]);
  store.activeWorkspacePath.set("/work/beta/repo");
  store.historySessions.set([
    {
      session_id: "h-beta-1",
      cwd: "/work/beta/repo",
      title: "Beta Main Session",
      created_at: "2026-12-18T00:00:00Z",
      updated_at_ms: 1000,
    },
    {
      session_id: "h-alpha-1",
      cwd: "/work/alpha/repo",
      title: "Alpha Main Session",
      created_at: "2026-12-18T00:01:00Z",
      updated_at_ms: 3000,
    },
    {
      session_id: "h-alpha-wt",
      cwd: "/work/alpha/repo/wt-feat",
      title: "Alpha Worktree Session",
      created_at: "2026-12-18T00:02:00Z",
      updated_at_ms: 2000,
    },
    {
      session_id: "h-other-1",
      cwd: "/tmp/scratch",
      title: "Scratch Session",
      created_at: "2026-12-18T00:03:00Z",
      updated_at_ms: 4000,
    },
  ]);

  return (
    <View class="flex-1 flex-row bg-background">
      <View class="w-64 h-full">
        <Sidebar store={store} />
      </View>
      <View class="flex-1" />
    </View>
  );
}

mount(() => <Harness />);
