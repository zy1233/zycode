// Tests for Agent Companion Avatar state derivation, chat intent parsing,
// native ZycodeEnv config persistence, and headless Avatar Studio UI flows.

import { describe, expect, open, test } from "nsh/test";
import { ZycodeEnv } from "zycode-nshm";
import {
  ALL_AVATAR_MOODS,
  BUILTIN_AVATAR_PRESETS,
  deriveCompanionState,
  parseChatAvatarIntent,
  presetSvgUri,
} from "./src/ade/avatarModel";
import type { AvatarHarnessParams } from "./src/ade/AvatarStudioHarness";
import type { SwarmRunView } from "./src/ade/swarmModel";
import type { SessionStateSnapshot } from "./src/ade/types";

function stubSnap(overrides: Partial<SessionStateSnapshot> & {
  status?: "idle" | "busy" | "aborting";
  last_error?: string | null;
  last_stop_reason?: string | null;
}): SessionStateSnapshot {
  return {
    snapshot_seq: 1,
    daemon_epoch: "epoch-1",
    committed_messages: [],
    in_flight_assistant: overrides.in_flight_assistant ?? null,
    running_tools: overrides.running_tools ?? [],
    active_tool_calls: overrides.active_tool_calls ?? [],
    pending_approvals: overrides.pending_approvals ?? [],
    pending_steers: [],
    session_meta: {
      session_id: "s1",
      cwd: "/tmp/repo",
      status: overrides.status ?? "idle",
      engine: "rust",
      thinking_level: "off",
      permission_mode: "ask",
      last_error: overrides.last_error ?? null,
      last_stop_reason: overrides.last_stop_reason ?? null,
    },
  };
}

function stubSwarm(done: number, total: number): SwarmRunView {
  return {
    id: "sw-1",
    sessionId: "s1",
    sessionLabel: "s1",
    workspaceLabel: "repo",
    isActiveSession: true,
    toolCallId: "tc-sw",
    title: "Swarm",
    goal: "Fix tests",
    status: "running",
    startedAtMs: 1,
    finishedAtMs: null,
    plannedWorkers: 2,
    tasks: [],
    counts: { todo: total - done, doing: 1, done, failed: 0, skipped: 0, total },
    more: 0,
    workers: [],
    verifier: {
      state: "NONE",
      rounds: null,
      instructions: null,
      lastAction: null,
      answer: null,
      droppedFindings: [],
      liveTokens: null,
      liveCost: null,
    },
    notes: [],
    activity: [],
    subagentEvents: [],
    subagentEventsDropped: 0,
    totalTokens: null,
    totalCost: null,
    refusal: null,
    rawOutput: null,
  };
}

async function openHarness(params: AvatarHarnessParams = {}) {
  const app = await open("./src/ade/AvatarStudioHarness.tsx", {
    width: 1180,
    height: 860,
    platform: "linux" as const,
    host: { params: params as unknown as Record<string, unknown> },
  });
  const shows = (part: string) => app.texts().some((text) => text.includes(part));
  const until = (part: string) => app.waitUntil(() => shows(part), { timeout: 5000 });
  return { app, shows, until };
}

describe("avatarModel pure logic", () => {
  test("derives all 6 moods with correct priority order", () => {
    expect(
      deriveCompanionState({
        connected: false,
        snapshot: null,
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "idle", activityKind: "offline" });

    expect(
      deriveCompanionState({
        connected: true,
        snapshot: stubSnap({
          status: "busy",
          in_flight_assistant: { text: "", thinking: "planning", partial_tool_calls: [] },
        }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "thinking", activityKind: "thinking" });

    expect(
      deriveCompanionState({
        connected: true,
        snapshot: stubSnap({
          status: "busy",
          running_tools: [{ tool_call_id: "t1", name: "edit", status: "running", output_tail: "" }],
        }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "working", activityKind: "tool", toolName: "edit" });

    expect(
      deriveCompanionState({
        connected: true,
        snapshot: stubSnap({ status: "busy" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [stubSwarm(2, 5)],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "working", activityKind: "swarm", swarmDone: 2, swarmTotal: 5 });

    // Approval beats busy/Swarm
    expect(
      deriveCompanionState({
        connected: true,
        snapshot: stubSnap({ status: "busy" }),
        pendingApprovalsCount: 2,
        pendingQuestionsCount: 0,
        runningSwarms: [stubSwarm(1, 3)],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "waiting_approval", activityKind: "approval", waitingCount: 2 });

    // Question alone sets question activity
    expect(
      deriveCompanionState({
        connected: true,
        snapshot: stubSnap({ status: "busy" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 1,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "waiting_approval", activityKind: "question", waitingCount: 1 });

    // Clean completion triggers done; cancelled suppresses done
    expect(
      deriveCompanionState({
        connected: true,
        snapshot: stubSnap({ status: "idle", last_stop_reason: "end_turn" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: true,
      }),
    ).toEqual({ mood: "done", activityKind: "done" });

    expect(
      deriveCompanionState({
        connected: true,
        snapshot: stubSnap({ status: "idle", last_stop_reason: "cancelled" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: true,
      }),
    ).toEqual({ mood: "idle", activityKind: "idle" });

    expect(
      deriveCompanionState({
        connected: true,
        snapshot: stubSnap({ status: "idle", last_error: "500 error" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: true,
      }),
    ).toEqual({ mood: "error", activityKind: "error" });
  });

  test("parses /avatar and explicit CN/EN chat triggers without matching ordinary coding prompts", () => {
    expect(parseChatAvatarIntent("/avatar")).toEqual({
      tab: "presets",
      prompt: "",
      editMode: false,
      autoGenerate: false,
    });
    expect(parseChatAvatarIntent("/avatar cozy red panda")).toEqual({
      tab: "generate",
      prompt: "cozy red panda",
      editMode: false,
      autoGenerate: true,
    });
    expect(parseChatAvatarIntent("/avatar dress neon jacket")).toEqual({
      tab: "generate",
      prompt: "neon jacket",
      editMode: true,
      autoGenerate: true,
    });
    expect(parseChatAvatarIntent("换个形象：穿卫衣的橘猫")).toEqual({
      tab: "generate",
      prompt: "穿卫衣的橘猫",
      editMode: false,
      autoGenerate: true,
    });
    expect(parseChatAvatarIntent("换装：赛博护目镜")).toEqual({
      tab: "generate",
      prompt: "赛博护目镜",
      editMode: true,
      autoGenerate: true,
    });
    expect(parseChatAvatarIntent("change avatar: scholarly owl")).toEqual({
      tab: "generate",
      prompt: "scholarly owl",
      editMode: false,
      autoGenerate: true,
    });
    expect(parseChatAvatarIntent("dress up avatar: cozy cardigan")).toEqual({
      tab: "generate",
      prompt: "cozy cardigan",
      editMode: true,
      autoGenerate: true,
    });
    // Ordinary coding prompts must NOT open Avatar Studio
    expect(parseChatAvatarIntent("create avatar component in React")).toBeNull();
    expect(parseChatAvatarIntent("fix the user avatar border radius in CSS")).toBeNull();
    expect(parseChatAvatarIntent("change avatar size prop to 48")).toBeNull();
  });

  test("built-in presets generate distinct valid SVG URIs across all 6 moods", () => {
    const seen = new Set<string>();
    for (const preset of BUILTIN_AVATAR_PRESETS) {
      for (const mood of ALL_AVATAR_MOODS) {
        const uri = presetSvgUri(preset.id, mood);
        expect(uri.startsWith("data:image/svg+xml,")).toBe(true);
        seen.add(uri);
      }
    }
    expect(seen.size).toBe(BUILTIN_AVATAR_PRESETS.length * ALL_AVATAR_MOODS.length);
  });
});

describe("ZycodeEnv native avatar persistence", () => {
  test("saves and reloads [avatar] config in a real sandbox home", () => {
    const sandbox = JSON.parse(ZycodeEnv.createE2eSandbox("avatar-persist")) as {
      home: string;
      repo_path: string;
    };
    const initial = JSON.parse(ZycodeEnv.avatarState(sandbox.home));
    expect(initial.config.active_id).toBe("preset:pipi");
    expect(initial.config.enabled).toBe(true);

    const saved = JSON.parse(
      ZycodeEnv.saveAvatarConfig(
        JSON.stringify({
          enabled: true,
          name: "Kuro",
          persona: "Speak crisply like a senior Rust reviewer.",
          active_id: "preset:kuro",
          image_provider: "gemini",
          image_model: "gemini-2.5-flash-image",
          image_api_key_env: "GEMINI_API_KEY",
        }),
        sandbox.home,
      ),
    );
    expect(saved.config.name).toBe("Kuro");
    expect(saved.config.active_id).toBe("preset:kuro");
    expect(saved.config.persona).toBe("Speak crisply like a senior Rust reviewer.");
    expect(saved.provider.provider).toBe("gemini");

    const reloaded = JSON.parse(ZycodeEnv.avatarState(sandbox.home));
    expect(reloaded.config.name).toBe("Kuro");
    expect(reloaded.config.active_id).toBe("preset:kuro");
  });
});

describe("Avatar Companion & Studio headless UI", () => {
  test("header companion reacts live to thinking, tool, approval, done, and error states", async () => {
    const { app, until } = await openHarness();
    await until("Pipi · Ready");

    await app.press("id:harness-state-thinking");
    await until("Pipi · Thinking");

    await app.press("id:harness-state-tool");
    await until("Pipi · Working");

    await app.press("id:chat-avatar-btn");
    await until("Running bash");
    await app.press("id:chat-avatar-btn");

    await app.press("id:harness-state-approval");
    await until("Pipi · Waiting on you");

    await app.press("id:harness-state-done");
    await until("Pipi · All done");

    await app.press("id:harness-state-error");
    await until("Pipi · Hit a snag");
  });

  test("switching presets, saving name/persona, and hiding avatar in chat work end to end", async () => {
    const { app, until, shows } = await openHarness();
    await until("Pipi · Ready");

    await app.press("id:chat-avatar-btn");
    await app.waitFor("id:chat-avatar-open-studio-btn");
    await app.press("id:chat-avatar-open-studio-btn");
    await app.waitFor("id:avatar-studio-dialog");

    await app.press("id:avatar-preset-card-mochi");
    await until("Mochi · Ready");

    await app.type("id:avatar-studio-name-input", "Boba");
    await app.press("id:avatar-studio-save-name-btn");
    await until("Boba · Ready");

    await app.type("id:avatar-studio-persona-input", "Warm pair-programming partner.");
    await app.press("id:avatar-studio-save-persona-btn");
    await until("Assistant persona saved.");

    await app.press("id:avatar-studio-enabled-toggle");
    await until("Hidden in Chat");
    await app.press("id:avatar-studio-close-btn");
    await app.waitUntil(() => !shows("Boba · Ready"), { timeout: 4000 });
  });

  test("Chinese chat trigger opens Studio, draws 4 candidates, adopts one, and generates 5 mood poses", async () => {
    const { app, until } = await openHarness({ providerConfigured: true });
    await until("Pipi · Ready");

    await app.type("id:chat-composer", "换个形象：穿卫衣的柴犬");
    await app.press("id:chat-send-btn");

    await app.waitFor("id:avatar-studio-dialog");
    await app.waitFor("id:avatar-candidate-grid");
    await until("Generated 4 candidates");

    await app.press("id:avatar-candidate-adopt-1");
    await app.waitFor("id:avatar-adopted-poses-banner");
    await until("adopt:face-1:1");

    await app.press("id:avatar-generate-poses-btn");
    await until("Generated 5 mood poses.");
    await until("poses:face-1:5");
  });

  test("/avatar dress triggers edit mode referencing active custom face, and local import activates face", async () => {
    const { app, until } = await openHarness({ providerConfigured: true });
    await until("Pipi · Ready");

    // Import a local mascot first so active_id is a custom face
    await app.press("id:chat-empty-customize-avatar-btn");
    await app.waitFor("id:avatar-studio-dialog");
    await app.press("id:avatar-studio-tab-import");
    await app.type("id:avatar-import-name-input", "Pixel Cat");
    await app.press("id:avatar-import-pick-btn");
    await app.press("id:avatar-import-submit-btn");
    await until("Imported avatar Pixel Cat.");
    await app.press("id:avatar-studio-close-btn");

    // Trigger dress-up via slash command in composer
    await app.type("id:chat-composer", "/avatar dress cyberpunk visor");
    await app.press("id:chat-send-btn");
    await app.waitFor("id:avatar-candidate-grid");
    await until("generate:edit=1:ref=imported-1:prompt=cyberpunk visor");
  });
});
