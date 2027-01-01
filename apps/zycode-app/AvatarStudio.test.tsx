// Tests for Agent Companion Avatar state derivation (via zycode-client), /avatar-only parsing,
// native ZycodeEnv config persistence, and headless Avatar Studio UI flows.

import { describe, expect, open, test } from "nsh/test";
import { ZycodeEnv } from "zycode-nshm";
import {
  ALL_AVATAR_MOODS,
  BUILTIN_AVATAR_PRESETS,
  deriveCompanionState,
  moodDotClass,
  moodRingClass,
  parseChatAvatarIntent,
  presetSvgUri,
} from "./src/ade/avatarModel";
import type { AvatarHarnessParams } from "./src/ade/AvatarStudioHarness";
import type { SwarmRunView } from "./src/ade/swarmModel";
import type { SessionStateSnapshot } from "./src/ade/types";

function stubSnap(
  overrides: Partial<SessionStateSnapshot> & {
    status?: "idle" | "busy" | "aborting";
    last_error?: string | null;
    last_stop_reason?: string | null;
  },
): SessionStateSnapshot {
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

describe("avatarModel & zycode-client companion state", () => {
  test("derives offline, connecting, and all 6 online moods via zycode-client", () => {
    expect(
      deriveCompanionState({
        link: "offline",
        snapshot: stubSnap({ status: "busy", last_error: "stale" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "idle", activity: "offline" });

    // Offline indicator uses neutral muted styling, never green online idle or red error.
    expect(moodDotClass("idle", "offline")).toBe("bg-muted-foreground/50");
    expect(moodRingClass("idle", "offline")).toBe("border-border/70 bg-muted/40");
    expect(moodDotClass("idle", "idle")).toBe("bg-ok/80");

    expect(
      deriveCompanionState({
        link: "connecting",
        snapshot: null,
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "thinking", activity: "connecting" });

    expect(
      deriveCompanionState({
        link: "online",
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
    ).toEqual({ mood: "thinking", activity: "thinking" });

    expect(
      deriveCompanionState({
        link: "online",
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
    ).toEqual({ mood: "working", activity: "tool", tool_name: "edit" });

    expect(
      deriveCompanionState({
        link: "online",
        snapshot: stubSnap({ status: "busy" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [stubSwarm(2, 5)],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "working", activity: "swarm", swarm_done: 2, swarm_total: 5 });

    // Approval beats busy/Swarm
    expect(
      deriveCompanionState({
        link: "online",
        snapshot: stubSnap({ status: "busy" }),
        pendingApprovalsCount: 2,
        pendingQuestionsCount: 0,
        runningSwarms: [stubSwarm(1, 3)],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "waiting_approval", activity: "approval", waiting_count: 2 });

    // Question alone sets question activity
    expect(
      deriveCompanionState({
        link: "online",
        snapshot: stubSnap({ status: "busy" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 1,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: false,
      }),
    ).toEqual({ mood: "waiting_approval", activity: "question", waiting_count: 1 });

    // Clean completion triggers done; cancelled suppresses done
    expect(
      deriveCompanionState({
        link: "online",
        snapshot: stubSnap({ status: "idle", last_stop_reason: "end_turn" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: true,
      }),
    ).toEqual({ mood: "done", activity: "done" });

    expect(
      deriveCompanionState({
        link: "online",
        snapshot: stubSnap({ status: "idle", last_stop_reason: "cancelled" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: true,
      }),
    ).toEqual({ mood: "idle", activity: "idle" });

    expect(
      deriveCompanionState({
        link: "online",
        snapshot: stubSnap({ status: "idle", last_error: "500 error" }),
        pendingApprovalsCount: 0,
        pendingQuestionsCount: 0,
        runningSwarms: [],
        sessionError: null,
        recentlyCompleted: true,
      }),
    ).toEqual({ mood: "error", activity: "error" });
  });

  test("only /avatar triggers Avatar Studio; ordinary Chinese/English prompts never match", () => {
    expect(parseChatAvatarIntent("/avatar")).toEqual({ tab: "presets" });
    expect(parseChatAvatarIntent("/avatar import")).toEqual({ tab: "import" });
    expect(parseChatAvatarIntent("/avatar presets")).toEqual({ tab: "presets" });

    // Ordinary chat prompts — including Chinese/English avatar & dress-up phrasing — must pass through.
    expect(parseChatAvatarIntent("换装系统的数据库表怎么设计？")).toBeNull();
    expect(parseChatAvatarIntent("换个形象：穿卫衣的橘猫")).toBeNull();
    expect(parseChatAvatarIntent("换装：赛博护目镜")).toBeNull();
    expect(parseChatAvatarIntent("change avatar: scholarly owl")).toBeNull();
    expect(parseChatAvatarIntent("dress up avatar: cozy cardigan")).toBeNull();
    expect(parseChatAvatarIntent("create avatar component in React")).toBeNull();
    expect(parseChatAvatarIntent("/avatar-helper")).toBeNull();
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
  test("saves and reloads [avatar] config with separate opt-in persona_enabled flag", () => {
    const sandbox = JSON.parse(ZycodeEnv.createE2eSandbox("avatar-persist")) as {
      home: string;
      repo_path: string;
    };
    const initial = JSON.parse(ZycodeEnv.avatarState(sandbox.home));
    expect(initial.config.active_id).toBe("preset:pipi");
    expect(initial.config.enabled).toBe(false);
    expect(initial.config.persona_enabled).toBe(false);

    const saved = JSON.parse(
      ZycodeEnv.saveAvatarConfig(
        JSON.stringify({
          enabled: true,
          name: "Kuro",
          persona_enabled: true,
          persona: "Speak crisply like a senior Rust reviewer.",
          active_id: "preset:kuro",
        }),
        sandbox.home,
      ),
    );
    expect(saved.config.enabled).toBe(true);
    expect(saved.config.name).toBe("Kuro");
    expect(saved.config.active_id).toBe("preset:kuro");
    expect(saved.config.persona_enabled).toBe(true);
    expect(saved.config.persona).toBe("Speak crisply like a senior Rust reviewer.");

    const reloaded = JSON.parse(ZycodeEnv.avatarState(sandbox.home));
    expect(reloaded.config.name).toBe("Kuro");
    expect(reloaded.config.active_id).toBe("preset:kuro");
    expect(reloaded.config.persona_enabled).toBe(true);
  });
});

describe("Avatar Companion & Studio headless UI", () => {
  test("the companion is off by default, and the switch in Avatar Studio shows it", async () => {
    const { app, until, shows } = await openHarness({ shippedDefaults: true });
    await app.waitFor("id:chat-composer");
    expect(shows("Pipi")).toBe(false);

    await app.type("id:chat-composer", "/avatar");
    await app.press("id:chat-send-btn");
    await app.waitFor("id:avatar-studio-dialog");
    await until("Hidden in Chat");

    await app.press("id:avatar-studio-enabled-toggle");
    await until("save:preset:pipi:Pipi:true:persona=0");
    await until("Pipi · Ready");
  });

  test("header companion reacts live to offline, thinking, tool, approval, done, and error states", async () => {
    const { app, until } = await openHarness();
    await until("Pipi · Ready");

    await app.press("id:harness-state-offline");
    await until("Pipi · Offline");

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

  test("switching presets, saving display name, opt-in persona switch, and hiding avatar work end to end", async () => {
    const { app, until, shows } = await openHarness();
    await until("Pipi · Ready");

    await app.press("id:chat-avatar-btn");
    await app.waitFor("id:chat-avatar-open-studio-btn");
    await app.press("id:chat-avatar-open-studio-btn");
    await app.waitFor("id:avatar-studio-dialog");

    await app.press("id:avatar-preset-card-mochi");
    await until("Mochi · Ready");
    await until("save:preset:mochi:Mochi:true:persona=0");

    await app.type("id:avatar-studio-name-input", "Boba");
    await app.press("id:avatar-studio-save-name-btn");
    await until("Boba · Ready");

    await app.type("id:avatar-studio-persona-input", "Warm pair-programming partner.");
    await app.press("id:avatar-studio-persona-enabled-toggle");
    await until("persona=1");

    await app.press("id:avatar-studio-enabled-toggle");
    await until("Hidden in Chat");
    await app.press("id:avatar-studio-close-btn");
    await app.waitUntil(() => !shows("Boba · Ready"), { timeout: 4000 });
  });

  test("ordinary Chinese chat prompt is sent to agent without opening Avatar Studio, while /avatar opens it", async () => {
    const { app, until, shows } = await openHarness();
    await until("Pipi · Ready");

    await app.type("id:chat-composer", "换装系统的数据库表怎么设计？");
    await app.press("id:chat-send-btn");
    await until("prompt:换装系统的数据库表怎么设计？");
    expect(shows("Avatar Studio")).toBe(false);

    await app.type("id:chat-composer", "/avatar");
    await app.press("id:chat-send-btn");
    await app.waitFor("id:avatar-studio-dialog");
  });

  test("local media import activates custom face and survives close", async () => {
    const { app, until } = await openHarness();
    await until("Pipi · Ready");

    await app.press("id:chat-empty-customize-avatar-btn");
    await app.waitFor("id:avatar-studio-dialog");
    await app.press("id:avatar-studio-tab-import");
    await app.type("id:avatar-import-name-input", "Pixel Cat");
    await app.press("id:avatar-import-pick-btn");
    await app.press("id:avatar-import-submit-btn");
    await until("Imported avatar Pixel Cat.");
    await until("import:imported-1:idle:/tmp/picked-mascot.png");
    await app.press("id:avatar-studio-close-btn");
  });
});
