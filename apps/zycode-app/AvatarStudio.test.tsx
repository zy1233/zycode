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
  DEFAULT_AVATAR_CONFIG,
  nameForLook,
  parseChatAvatarIntent,
} from "./src/ade/avatarModel";
import { rigFor } from "./src/ade/avatarMotion";
import { presetParts, presetSvgUri } from "./src/ade/avatarPresets";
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

/** A step of a test waits for the motions, so only the test of the motions has them. */
async function openHarness(params: AvatarHarnessParams = {}, height = 860, reducedMotion = true) {
  const app = await open("./src/ade/AvatarStudioHarness.tsx", {
    width: 1180,
    height,
    reducedMotion,
    platform: "linux" as const,
    host: { params: params as unknown as Record<string, unknown> },
  });
  const shows = (part: string) => app.texts().some((text) => text.includes(part));
  const until = (part: string) => app.waitUntil(() => shows(part), { timeout: 5000 });
  return { app, shows, until };
}

type HarnessApp = Awaited<ReturnType<typeof openHarness>>["app"];

async function importPicture(
  app: HarnessApp,
  until: (part: string) => Promise<unknown>,
  name: string,
) {
  await app.press("id:chat-empty-customize-avatar-btn");
  await app.waitFor("id:avatar-studio-dialog");
  await app.press("id:avatar-studio-tab-import");
  await app.type("id:avatar-import-name-input", name);
  await app.press("id:avatar-import-pick-btn");
  await app.press("id:avatar-import-submit-btn");
  await until(`Imported avatar ${name}.`);
}

type LayoutNodes = ReturnType<HarnessApp["layoutTree"]>;

/** The view types inside the view `testID`. */
function typesInside(nodes: LayoutNodes, testID: string): string[] | null {
  for (const node of nodes) {
    const children = (node.children ?? []) as LayoutNodes;
    if (node.testID === testID) return children.map((child) => child.type);
    const found = typesInside(children, testID);
    if (found) return found;
  }
  return null;
}

/** The frame of the innermost scroll view around the view `testID`. */
function scrollAround(
  nodes: LayoutNodes,
  testID: string,
  around: LayoutNodes[number]["frame"] | null = null,
): LayoutNodes[number]["frame"] | null {
  for (const node of nodes) {
    if (node.testID === testID) return around;
    const inner = node.type === "scroll" ? node.frame : around;
    const found = scrollAround((node.children ?? []) as LayoutNodes, testID, inner);
    if (found) return found;
  }
  return null;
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

    // Other text after the command is not dropped in silence: the Studio shows it.
    expect(parseChatAvatarIntent("/avatar 一只狐狸")).toEqual({
      tab: "presets",
      unknownArgument: "一只狐狸",
    });

    // Ordinary chat prompts — including Chinese/English avatar & dress-up phrasing — must pass through.
    expect(parseChatAvatarIntent("换装系统的数据库表怎么设计？")).toBeNull();
    expect(parseChatAvatarIntent("换个形象：穿卫衣的橘猫")).toBeNull();
    expect(parseChatAvatarIntent("换装：赛博护目镜")).toBeNull();
    expect(parseChatAvatarIntent("change avatar: scholarly owl")).toBeNull();
    expect(parseChatAvatarIntent("dress up avatar: cozy cardigan")).toBeNull();
    expect(parseChatAvatarIntent("create avatar component in React")).toBeNull();
    expect(parseChatAvatarIntent("/avatar-helper")).toBeNull();
  });

  test("the name follows the look until the user gives one", () => {
    const cat = {
      version: 1,
      id: "custom-1",
      name: "Pixel Cat",
      description: "",
      style: "",
      source: "imported",
      created_at_ms: 1,
      moods: {},
    };
    const at = (active_id: string, name: string) => ({
      ...DEFAULT_AVATAR_CONFIG,
      active_id,
      name,
    });
    expect(nameForLook(at("preset:pipi", "Pipi"), "preset:kuro", [cat])).toBe("Kuro");
    expect(nameForLook(at("preset:pipi", "Pipi"), "custom-1", [cat])).toBe("Pixel Cat");
    expect(nameForLook(at("custom-1", "Pixel Cat"), "preset:kuro", [cat])).toBe("Kuro");
    expect(nameForLook(at("custom-1", "Boba"), "preset:kuro", [cat])).toBe("Boba");
    expect(nameForLook(at("preset:pipi", "Boba"), "custom-1", [cat])).toBe("Boba");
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

describe("how a companion moves", () => {
  test("only a turn that runs moves without a pause, and an offline one stands still", () => {
    for (const mood of ALL_AVATAR_MOODS) {
      expect(rigFor(mood, "offline", 56)).toBe(null);
      const rig = rigFor(mood, "idle", 56);
      const loops = Object.values(rig?.motions ?? {}).map((m) => m.iterations === "infinite");
      const runs = mood === "thinking" || mood === "working";
      expect(loops.length > 0 && loops.every((loop) => loop === runs)).toBe(true);
      // The rest of a motion that plays once is longer than the motion.
      expect(runs ? rig?.everyMs === null : (rig?.everyMs ?? 0) >= 3000).toBe(true);
    }
  });

  test("the parts of a built-in companion make the whole picture", () => {
    for (const preset of BUILTIN_AVATAR_PRESETS) {
      for (const mood of ALL_AVATAR_MOODS) {
        const roles = presetParts(preset.id, mood).map((part) => part.role);
        expect(roles).toContain("body");
        expect(roles).toContain("eyes");
        const whole = decodeURIComponent(presetSvgUri(preset.id, mood));
        for (const part of presetParts(preset.id, mood)) {
          expect(whole.includes(part.svg)).toBe(true);
        }
      }
    }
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
      ZycodeEnv.updateAvatarConfig(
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

  test("no clip is asked for before the user chose a key", async () => {
    const sandbox = JSON.parse(ZycodeEnv.createE2eSandbox("avatar-clips")) as { home: string };
    const options = JSON.parse(await ZycodeEnv.avatarClipOptions(sandbox.home));
    expect(options.key.chosen).toBe("");
    expect(options.qualities[0]).toEqual({ id: "360p", usd: 0.07 });
    let error = "";
    await ZycodeEnv.generateAvatarClip("custom-cat", "idle", "360p", sandbox.home).catch(
      (err: unknown) => {
        error = String(err);
      },
    );
    expect(error.includes("clip:no_key")).toBe(true);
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

  test("the custom avatar gives its name on import, and a preset takes it back", async () => {
    const { app, until } = await openHarness();
    await importPicture(app, until, "Pixel Cat");
    await until("Pixel Cat · Ready");

    await app.press("id:avatar-studio-tab-presets");
    await app.press("id:avatar-preset-card-kuro");
    await until("Kuro · Ready");
  });

  test("a persona that is typed but not saved stays when another setting changes", async () => {
    const sandbox = JSON.parse(ZycodeEnv.createE2eSandbox("avatar-draft")) as { home: string };
    const { app, until } = await openHarness({ useRealEnv: true, initialHome: sandbox.home });
    await app.type("id:chat-composer", "/avatar");
    await app.press("id:chat-send-btn");
    await app.waitFor("id:avatar-studio-dialog");
    await app.type("id:avatar-studio-persona-input", "Short answers.");

    await app.press("id:avatar-studio-enabled-toggle");
    await until("Shown in Chat");
    await app.press("id:avatar-preset-card-mochi");
    await until("Mochi · Ready");
    await app.press("id:avatar-studio-persona-enabled-toggle");
    await until("System Prompt: On");

    const { config } = JSON.parse(ZycodeEnv.avatarState(sandbox.home));
    expect(config.persona).toBe("Short answers.");
    expect(config.persona_enabled).toBe(true);
  });

  test("the persona switch stays off while there is no persona", async () => {
    const { app, until, shows } = await openHarness();
    await app.press("id:chat-empty-customize-avatar-btn");
    await app.press("id:avatar-studio-persona-enabled-toggle");
    await until("Write the persona first.");
    expect(shows("System Prompt: On")).toBe(false);
  });

  test("a name typed for a new avatar does not rename the one that gets a mood", async () => {
    const { app, until } = await openHarness();
    await importPicture(app, until, "Pixel Cat");
    await app.type("id:avatar-import-name-input", "Another Cat");
    await app.press("id:avatar-import-target-slot");
    await app.press("id:avatar-import-mood-done");
    await app.press("id:avatar-import-pick-btn");
    await app.press("id:avatar-import-submit-btn");
    await until("import:imported-1:done");
    await until("Imported avatar Pixel Cat.");
  });

  test("a custom avatar goes only after a second press", async () => {
    const { app, until, shows } = await openHarness();
    await importPicture(app, until, "Pixel Cat");
    await app.press("id:avatar-studio-tab-presets");
    await app.press("id:avatar-face-delete-imported-1");
    await app.press("id:avatar-face-delete-cancel-imported-1");
    await app.press("id:avatar-face-delete-imported-1");
    expect(shows("delete:imported-1")).toBe(false);
    await app.press("id:avatar-face-delete-confirm-imported-1");
    await until("delete:imported-1");
  });

  test("a clip is the portrait in the chat header too, not the built-in mascot", async () => {
    const { app, until } = await openHarness({ pickedFile: "/tmp/fox.mp4" });
    await importPicture(app, until, "Fox");
    await app.press("id:avatar-studio-close-btn");
    const inside = () => typesInside(app.layoutTree(), "chat-avatar-portrait");
    await app.waitUntil(() => inside() !== null, { timeout: 5000 });
    expect(inside()).toContain("video");
  });

  /** Opens the page for clips with an avatar of the user. */
  async function openClips(params: AvatarHarnessParams = {}) {
    const harness = await openHarness(params);
    const { app, until } = harness;
    await importPicture(app, until, "Pixel Cat");
    await app.press("id:avatar-studio-tab-clips");
    await app.waitFor("id:avatar-clip-key-input");
    return harness;
  }

  async function saveKey(app: HarnessApp) {
    await app.type("id:avatar-clip-key-input", "secret-key");
    await app.press("id:avatar-clip-key-save");
    await app.waitFor("id:avatar-clip-key-forget");
  }

  test("a clip goes out only after the price was shown, one request for one press", async () => {
    const { app, until, shows } = await openClips();
    expect(app.layout("id:avatar-clip-make")).toBe(null);
    expect(shows("Set a key first.")).toBe(true);
    await saveKey(app);
    expect(shows("key:own:10")).toBe(true);
    expect(shows("secret-key")).toBe(false);

    await app.press("id:avatar-studio-mood-working");
    await app.press("id:avatar-clip-quality-720p");
    await app.press("id:avatar-clip-make");
    await until("1 request to Google, model test-model: 3 seconds, 720p. About $0.21");
    expect(shows("Google gets this picture and a fixed text")).toBe(true);
    expect(shows("|clip:")).toBe(false);

    // Another size has another price, so the question has to be asked again.
    await app.press("id:avatar-clip-quality-360p");
    expect(app.layout("id:avatar-clip-question")).toBe(null);
    await app.press("id:avatar-clip-make");
    await until("About $0.07");
    await app.press("id:avatar-clip-confirm");
    await until("The clip for “Working” is ready.");
    const calls = app.texts().find((text) => text.startsWith("calls:"))!;
    expect(calls.split("|").filter((call) => call.startsWith("clip:"))).toEqual([
      "clip:imported-1:working:360p",
    ]);

    await app.press("id:avatar-clip-remove");
    await until("The clip is removed.");
    expect(app.layout("id:avatar-clip-remove")).toBe(null);
  });

  test("the key of the chat pays for clips only after the user allows it", async () => {
    const { app, until, shows } = await openClips({ chatKey: true });
    expect(shows("It pays for clips only if you allow it here.")).toBe(true);
    expect(app.layout("id:avatar-clip-make")).toBe(null);
    await app.press("id:avatar-clip-key-chat");
    await until("The Gemini key of your chat model pays for clips.");
    expect(shows("key:chat:0")).toBe(true);
    await app.press("id:avatar-clip-key-forget");
    await until("No key for clips yet.");
    expect(app.layout("id:avatar-clip-make")).toBe(null);
  });

  test("an error of the provider is shown with its text, and the picture stays", async () => {
    const clipError = "clip:quota: HTTP 429 quota_exceeded: Daily quota.";
    const { app, until } = await openClips({ clipError });
    await saveKey(app);
    await app.press("id:avatar-clip-make");
    await app.press("id:avatar-clip-confirm");
    await until(
      "The limit of your Google project is reached. Try again later. (HTTP 429 quota_exceeded: Daily quota.)",
    );
    expect(app.layout("id:avatar-clip-make")).not.toBe(null);
    expect(app.layout("id:avatar-clip-remove")).toBe(null);
  });

  test("a clip on its way can be stopped, also after the Studio was closed", async () => {
    const { app, until } = await openClips({ clipWaits: true });
    await saveKey(app);
    await app.press("id:avatar-clip-make");
    await app.press("id:avatar-clip-confirm");
    await app.waitFor("id:avatar-clip-working");
    expect(app.layout("id:avatar-clip-make")).toBe(null);
    await app.press("id:avatar-studio-close-btn");
    await app.type("id:chat-composer", "/avatar clips");
    await app.press("id:chat-send-btn");
    await app.waitFor("id:avatar-clip-working");
    await app.press("id:avatar-clip-stop");
    await until("You stopped it. Google can still charge for the clip.");
  });

  test("a clip needs a still picture of the user", async () => {
    const { app, until } = await openHarness({ pickedFile: "/tmp/cat.mp4" });
    await app.press("id:chat-empty-customize-avatar-btn");
    await app.press("id:avatar-studio-tab-clips");
    await until("A clip starts from a picture of yours.");
    await app.press("id:avatar-studio-close-btn");
    await importPicture(app, until, "Moving Cat");
    await app.press("id:avatar-studio-tab-clips");
    await app.waitFor("id:avatar-clip-key-input");
    await saveKey(app);
    expect(app.layout("id:avatar-clip-make")).toBe(null);
    await until("There is no still picture for this mood.");
  });

  test("text after /avatar that is no option is shown, and only the Studio opens", async () => {
    const { app, until, shows } = await openHarness();
    await app.type("id:chat-composer", "/avatar 一只狐狸");
    await app.press("id:chat-send-btn");
    await until("has no option “一只狐狸”");
    expect(shows("prompt:")).toBe(false);
  });

  test("the approval button is there for an approval", async () => {
    const { app, until } = await openHarness();
    await app.press("id:harness-state-approval");
    await until("Pipi · Waiting on you");
    await app.press("id:chat-avatar-btn");
    await app.waitFor("id:chat-avatar-jump-approvals");
  });

  test("the portrait has moving parts, and one still picture when motion is off", async () => {
    const images = (app: HarnessApp) => {
      const count = (nodes: LayoutNodes): number =>
        nodes.reduce(
          (sum, node) =>
            sum + (node.type === "image" ? 1 : 0) + count((node.children ?? []) as LayoutNodes),
          0,
        );
      const find = (nodes: LayoutNodes): LayoutNodes | null => {
        for (const node of nodes) {
          const children = (node.children ?? []) as LayoutNodes;
          if (node.testID === "chat-avatar-portrait") return children;
          const found = find(children);
          if (found) return found;
        }
        return null;
      };
      return count(find(app.layoutTree()) ?? []);
    };
    const { app } = await openHarness({}, 860, false);
    await app.waitFor("id:chat-avatar-portrait");
    expect(images(app) > 2).toBe(true);
    await app.press("id:chat-empty-customize-avatar-btn");
    await app.press("id:avatar-studio-motion-toggle");
    await app.press("id:avatar-studio-close-btn");
    await app.waitUntil(() => images(app) === 1, { timeout: 5000 });
  });

  test("the switch of the companion window is off at first and says what Linux needs", async () => {
    const { app, until, shows } = await openHarness();
    await app.press("id:chat-empty-customize-avatar-btn");
    await until("Own Window: Off");
    expect(shows("Always on top")).toBe(false);
    await app.press("id:avatar-studio-window-toggle");
    await until("Own Window: On");
    await until("Always on top");
  });

  // The body had no height: the dialog ended below its tabs, and no avatar could be picked.
  for (const height of [1000, 600]) {
    test(`the page below the tabs is visible in a window of ${height} points`, async () => {
      const { app } = await openHarness({}, height);
      await app.press("id:chat-empty-customize-avatar-btn");
      await app.waitFor("id:avatar-studio-dialog");
      expect(app.layout("id:avatar-preset-card-pipi")?.clipped).toBe(false);
      const page = scrollAround(app.layoutTree(), "avatar-preset-card-pipi");
      expect(page && page.height >= 120 && page.y + page.height <= height).toBe(true);
    });
  }
});
