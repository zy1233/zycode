// Standalone test harness for AgentExperience.test.tsx covering Composer pickers (Model,
// Thinking, Mode + Shift+Tab), Slash keyboard nav, docked approval command preview,
// Command Palette section grouping + keyboard nav, and Split Diff Workbench layout.

import { host, mount, View } from "nsh";
import { ChatWorkspace } from "./ChatWorkspace";
import { CommandPalette, DesktopTitleBar } from "./DesktopChrome";
import { DiffWorkbench } from "./DiffWorkbench";
import { createAdeStore } from "./store";
import type { SessionStateSnapshot } from "./types";

function makeStore(opts: { trusted?: boolean; withApproval?: boolean } = {}) {
  const store = createAdeStore();
  const trusted = opts.trusted ?? false;
  store.connected.set(true);
  store.workspaces.set([
    { path: "/work/zycode", trusted, registered_at_ms: 1 },
  ]);
  store.activeWorkspacePath.set("/work/zycode");

  const snap: SessionStateSnapshot = {
    snapshot_seq: 1,
    daemon_epoch: "ux-test-epoch",
    session_meta: {
      session_id: "sess-ux-1",
      cwd: "/work/zycode",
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
                rawInput: { command: "nsh test apps/zycode-app -v" },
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

  store.sessions.set([snap.session_meta]);
  store.activeSessionId.set("sess-ux-1");
  store.snapshots.set({ "sess-ux-1": snap });

  // Override RPC mutators locally so headless UX harness verifies state updates without daemon.
  const updateMeta = (patch: Partial<SessionStateSnapshot["session_meta"]>) => {
    const cur = store.snapshots()["sess-ux-1"];
    if (!cur) return;
    const nextMeta = { ...cur.session_meta, ...patch };
    store.snapshots.set({
      ...store.snapshots(),
      "sess-ux-1": { ...cur, session_meta: nextMeta },
    });
    store.sessions.set([nextMeta]);
  };
  store.setActiveModel = async (modelId: string) => {
    updateMeta({ model: modelId });
  };
  store.setActiveThinkingLevel = async (level: string) => {
    updateMeta({ thinking_level: level });
  };
  store.setActivePermissionMode = async (mode: string) => {
    if (mode === "always-approve" && !store.activeSessionWorkspaceTrusted()) return;
    updateMeta({ permission_mode: mode });
  };
  store.listWorkspaceFiles = async (q?: string) => {
    const all = ["apps/zycode-app/App.tsx", "apps/zycode-app/src/ade/ChatWorkspace.tsx", "README.md"];
    const lower = (q ?? "").toLowerCase();
    return all.filter((f) => f.toLowerCase().includes(lower));
  };

  return store;
}

function Harness() {
  const params = host.params as {
    mode?: "chat" | "chat-approval" | "palette" | "diff";
    trusted?: boolean;
  };

  if (params.mode === "diff") {
    const store = makeStore({ trusted: true });
    store.gitStatus.set({
      branch: "feat/ux-polish",
      staged: ["apps/zycode-app/App.tsx"],
      modified: ["apps/zycode-app/src/ade/ChatWorkspace.tsx"],
      untracked: ["apps/zycode-app/src/ade/uiStyles.ts"],
    });
    store.gitDiff.set(
      [
        "diff --git a/apps/zycode-app/src/ade/ChatWorkspace.tsx b/apps/zycode-app/src/ade/ChatWorkspace.tsx",
        "index 1111111..2222222 100644",
        "--- a/apps/zycode-app/src/ade/ChatWorkspace.tsx",
        "+++ b/apps/zycode-app/src/ade/ChatWorkspace.tsx",
        "@@ -1,2 +1,3 @@",
        " import { View } from \"nsh\";",
        "-const oldStyle = true;",
        "+const newStyle = true;",
        "+const sleek = true;",
      ].join("\n"),
    );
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
  });

  return (
    <View class="flex-1 bg-background">
      <ChatWorkspace store={store} />
    </View>
  );
}

mount(() => <Harness />);
