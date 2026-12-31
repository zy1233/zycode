// Standalone test harness for AgentExperience.test.tsx covering Composer pickers (Model,
// Thinking, Mode + Shift+Tab), Slash keyboard nav, docked approval command preview,
// Command Palette section grouping + keyboard nav, and Split Diff Workbench layout.

import { host, mount, View } from "nsh";
import { ChatWorkspace } from "./ChatWorkspace";
import { CommandPalette, DesktopTitleBar } from "./DesktopChrome";
import { DiffWorkbench } from "./DiffWorkbench";
import { createAdeStore } from "./store";
import type { SessionStateSnapshot } from "./types";

function makeStore(
  opts: {
    trusted?: boolean;
    withApproval?: boolean;
    longApproval?: boolean;
    cwd?: string;
    delayModeMs?: number;
  } = {},
) {
  const trusted = opts.trusted ?? false;
  const sessionCwd = opts.cwd ?? "/work/zycode";

  const longCommand = [
    "set -euo pipefail",
    "echo line-1",
    "echo line-2",
    "echo line-3",
    "echo line-4",
    "echo line-5",
    "echo line-6-visible-when-scrollable",
  ].join("\n");

  let serverSnap: SessionStateSnapshot = {
    snapshot_seq: 1,
    daemon_epoch: "ux-test-epoch",
    session_meta: {
      session_id: "sess-ux-1",
      cwd: sessionCwd,
      workspace_root: "/work/zycode",
      engine: "rust",
      status: opts.withApproval ? "busy" : "idle",
      permission_mode: "ask",
      model: "openai/gpt-4.1",
      models: [
        { id: "openai/gpt-4.1", name: "GPT-4.1" },
        { id: "anthropic/claude-sonnet-4-5", name: "Claude Sonnet 4.5" },
      ],
      thinking_level: "medium",
      thinking_levels: ["off", "low", "medium", "high"],
      commands: [
        { name: "review", description: "Review staged and unstaged git changes" },
        { name: "plan", description: "Draft an implementation plan before editing" },
      ],
    },
    committed_messages: [
      {
        id: "u1",
        role: "user",
        text: "Refactor the composer to match Codex and Claude Code",
        timestamp_ms: 1000,
      },
      {
        id: "a1",
        role: "assistant",
        thinking: "Checking current layout and identifying border clutter.",
        text: "I updated the composer layout and added inline pickers.\n\n```ts\nexport const ready = true;\n```",
        tool_calls: [
          {
            tool_call_id: "tc-edit-1",
            tool_name: "edit",
            title: "Update ChatWorkspace.tsx",
            status: "completed",
            diffs: [
              {
                path: "apps/zycode-app/src/ade/ChatWorkspace.tsx",
                old_text: "const oldLine = 1;\nconst keep = 2;\n",
                new_text: "const newLineA = 1;\nconst newLineB = 2;\nconst keep = 2;\n",
              },
            ],
            started_at_ms: 1100,
            finished_at_ms: 2300,
          },
        ],
        timestamp_ms: 2400,
      },
    ],
    in_flight_assistant: null,
    active_tool_calls: [],
    running_tools: [],
    pending_approvals: opts.withApproval
      ? [
          {
            request_id: "ap-bash-1",
            session_id: "sess-ux-1",
            tool_name: "bash",
            summary: "Run desktop test suite",
            payload: {
              toolCall: {
                rawInput: {
                  command: opts.longApproval ? longCommand : "nsh test apps/zycode-app -v",
                },
              },
            },
            requested_at_ms: 2500,
            seq: 2,
            options: [
              { option_id: "once", name: "Allow Once", kind: "allow_once" },
              { option_id: "always", name: "Allow Always", kind: "allow_always" },
              { option_id: "reject", name: "Reject", kind: "reject_once" },
            ],
          },
        ]
      : [],
    pending_steers: [],
    has_more_history: false,
  };

  const patchServerMeta = (patch: Partial<SessionStateSnapshot["session_meta"]>) => {
    serverSnap = {
      ...serverSnap,
      snapshot_seq: serverSnap.snapshot_seq + 1,
      session_meta: { ...serverSnap.session_meta, ...patch },
    };
  };

  // Inject a fake native RPC client so the REAL store.setActivePermissionMode (including
  // pendingPermissionMode, token ordering, and reattachSession) runs end-to-end without a daemon.
  const store = createAdeStore({
    native: {
      setPermissionMode: async (_sid: string, mode: string) => {
        if (opts.delayModeMs && opts.delayModeMs > 0) {
          await new Promise((resolve) => setTimeout(resolve, opts.delayModeMs));
        }
        patchServerMeta({ permission_mode: mode });
        return mode;
      },
      setThinkingLevel: async (_sid: string, level: string) => {
        patchServerMeta({ thinking_level: level });
        return level;
      },
      setModel: async (_sid: string, modelId: string) => {
        patchServerMeta({ model: modelId });
        return modelId;
      },
      attachSession: async () => JSON.stringify({ snapshot: serverSnap }),
      listSessions: async () => JSON.stringify([serverSnap.session_meta]),
      listQuestions: async () => "[]",
      workspaceListFiles: async (_path: string, q?: string | null) => {
        const all = [
          "apps/zycode-app/App.tsx",
          "apps/zycode-app/src/ade/ChatWorkspace.tsx",
          "README.md",
        ];
        const lower = (q ?? "").toLowerCase();
        return JSON.stringify(all.filter((f) => f.toLowerCase().includes(lower)));
      },
    },
  });

  store.connected.set(true);
  store.workspaces.set([
    { path: "/work/zycode", trusted, registered_at_ms: 1 },
    { path: "/work/plain-notes", trusted: true, registered_at_ms: 2 },
  ]);
  store.activeWorkspacePath.set("/work/zycode");
  store.sessions.set([serverSnap.session_meta]);
  store.activeSessionId.set("sess-ux-1");
  store.snapshots.set({ "sess-ux-1": serverSnap });

  store.setDiffStaged = async (staged: boolean) => {
    store.diffStaged.set(staged);
  };
  store.refreshGitState = async (pathOverride?: string) => {
    const target = pathOverride ?? store.activeWorkspacePath();
    if (target === "/work/plain-notes") {
      // Simulate non-git trusted folder error: stale gitStatus MUST be cleared.
      store.gitStatus.set(null);
      store.gitDiff.set("");
      store.diffError.set("not a git repository");
    }
  };

  return store;
}

function Harness() {
  const params = host.params as {
    mode?: "chat" | "chat-approval" | "palette" | "diff";
    trusted?: boolean;
    cwd?: string;
    delayModeMs?: number;
    longApproval?: boolean;
  };

  const UNSTAGED_PATCH = [
    "diff --git a/apps/zycode-app/src/ade/ChatWorkspace.tsx b/apps/zycode-app/src/ade/ChatWorkspace.tsx",
    "index 1111111..2222222 100644",
    "--- a/apps/zycode-app/src/ade/ChatWorkspace.tsx",
    "+++ b/apps/zycode-app/src/ade/ChatWorkspace.tsx",
    "@@ -1,2 +1,3 @@",
    " import { View } from \"nsh\";",
    "-const oldStyle = true;",
    "+const newStyle = true;",
    "+const sleek = true;",
  ].join("\n");

  const STAGED_PATCH = [
    "diff --git a/apps/zycode-app/App.tsx b/apps/zycode-app/App.tsx",
    "index 3333333..4444444 100644",
    "--- a/apps/zycode-app/App.tsx",
    "+++ b/apps/zycode-app/App.tsx",
    "@@ -1,2 +1,2 @@",
    " import { View } from \"nsh\";",
    "-const header = \"old\";",
    "+const header = \"slim\";",
  ].join("\n");

  if (params.mode === "diff") {
    const store = makeStore({ trusted: true });
    store.gitStatus.set({
      branch: "feat/ux-polish",
      staged: ["apps/zycode-app/App.tsx"],
      modified: ["apps/zycode-app/src/ade/ChatWorkspace.tsx"],
      untracked: ["apps/zycode-app/src/ade/uiStyles.ts"],
    });
    store.gitDiff.set(UNSTAGED_PATCH);
    store.setDiffStaged = async (staged: boolean) => {
      store.diffStaged.set(staged);
      store.gitDiff.set(staged ? STAGED_PATCH : UNSTAGED_PATCH);
    };
    return (
      <View class="flex-1 bg-background">
        <DiffWorkbench store={store} />
      </View>
    );
  }

  if (params.mode === "palette") {
    const store = makeStore({ trusted: true });
    const actions = {
      showMainWindow: () => {},
      hideMainWindow: () => {},
      toggleSidebar: () => store.toggleSidebar(),
      quitApp: () => {},
    };
    return (
      <View class="flex-1 flex-col bg-background">
        <DesktopTitleBar store={store} actions={actions} />
        <View class="flex-1 min-w-0">
          <ChatWorkspace store={store} />
        </View>
        <CommandPalette store={store} actions={actions} />
      </View>
    );
  }

  const store = makeStore({
    trusted: params.trusted ?? false,
    withApproval: params.mode === "chat-approval",
    longApproval: params.longApproval,
    cwd: params.cwd,
    delayModeMs: params.delayModeMs,
  });

  return (
    <View class="flex-1 bg-background">
      <ChatWorkspace store={store} />
    </View>
  );
}

mount(() => <Harness />);
