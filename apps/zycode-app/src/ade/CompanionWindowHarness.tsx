// Test harness for CompanionWindow.test.tsx: the companion window over two sessions. The main
// window shows what the companion asked of it.

import { host, mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { Window } from "nsh/desktop";
import { type AvatarConfig, DEFAULT_AVATAR_CONFIG } from "./avatarModel";
import { CompanionWindow } from "./CompanionWindow";
import { createAdeStore } from "./store";
import type { PendingApproval, RunningTool, SessionStateSnapshot, SessionStatus } from "./types";

export interface CompanionHarnessParams {
  /** The session whose chat is on the screen (default: none). */
  watched?: string;
}

interface Turn {
  status: SessionStatus;
  tool?: string;
  approval?: boolean;
  stop?: string;
  error?: string;
}

function snapshotOf(id: string, seq: number, turn: Turn): SessionStateSnapshot {
  const tools: RunningTool[] = turn.tool
    ? [{ tool_call_id: "tc", name: turn.tool, status: "running", output_tail: "SECRET OUTPUT" }]
    : [];
  const approvals: PendingApproval[] = turn.approval
    ? [
        {
          request_id: `req-${id}`,
          session_id: id,
          tool_name: "bash",
          summary: "SECRET COMMAND",
          payload: {},
          requested_at_ms: 1,
          seq: 1,
        },
      ]
    : [];
  return {
    snapshot_seq: seq,
    daemon_epoch: "epoch-companion-test",
    committed_messages: [],
    in_flight_assistant: null,
    running_tools: tools,
    active_tool_calls: [],
    pending_approvals: approvals,
    pending_steers: [],
    session_meta: {
      session_id: id,
      cwd: `/home/me/${id}-folder`,
      status: turn.status,
      engine: "rust",
      thinking_level: "off",
      permission_mode: "ask",
      last_error: turn.error ?? null,
      last_stop_reason: turn.stop ?? null,
    },
  };
}

const TURNS: Record<string, [string, Turn]> = {
  "a-tool": ["api", { status: "busy", tool: "bash" }],
  "a-done": ["api", { status: "idle", stop: "end_turn" }],
  "a-cancelled": ["api", { status: "idle", stop: "cancelled" }],
  "b-tool": ["web", { status: "busy", tool: "edit" }],
  "b-approval": ["web", { status: "busy", approval: true }],
  "b-error": ["web", { status: "idle", stop: "error", error: "SECRET ERROR" }],
};

function Harness() {
  const params = (host.params ?? {}) as CompanionHarnessParams;
  let config: AvatarConfig = { ...DEFAULT_AVATAR_CONFIG, window: true };
  const store = createAdeStore({
    avatarEnv: {
      avatarState: () => JSON.stringify({ config, faces: [] }),
      updateAvatarConfig: (json) => {
        config = { ...config, ...(JSON.parse(json) as Partial<AvatarConfig>) };
        return JSON.stringify({ config, faces: [] });
      },
    },
  });
  store.refreshAvatarState();
  store.connected.set(true);
  let seq = 1;
  store.ingestSnapshot("api", snapshotOf("api", seq++, { status: "idle" }));
  store.ingestSnapshot("web", snapshotOf("web", seq++, { status: "idle" }));
  const shown = signal(0);

  return (
    <>
      <Window id="main" defaultSize={{ width: 600, height: 300 }}>
        <View class="flex-1 flex-row flex-wrap gap-1 bg-background p-2">
          {Object.entries(TURNS).map(([name, [id, turn]]) => (
            <Button
              testID={`turn-${name}`}
              onPress={() => store.ingestSnapshot(id, snapshotOf(id, seq++, turn))}
            >
              <Text>{name}</Text>
            </Button>
          ))}
          <Button testID="turn-offline" onPress={() => store.connected.set(false)}>
            <Text>offline</Text>
          </Button>
          <Text testID="harness-main">
            {`shown=${shown()} tab=${store.activeTab()} session=${store.activeSessionId()} window=${store.avatarConfig().window}`}
          </Text>
        </View>
      </Window>
      {store.avatarConfig().window ? (
        <CompanionWindow
          store={store}
          watched={() => params.watched ?? null}
          showMainWindow={() => shown.update((n) => n + 1)}
        />
      ) : null}
    </>
  );
}

mount(() => <Harness />);
