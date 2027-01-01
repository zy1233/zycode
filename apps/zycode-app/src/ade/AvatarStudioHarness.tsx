// Test harness for AvatarStudio.test.tsx: mounts ChatWorkspace + AvatarStudioDialog
// over a deterministic ADE store with controllable snapshots and mockable BYOK image generation.

import { host, mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { AvatarStudioDialog } from "./AvatarStudio";
import {
  ALL_AVATAR_MOODS,
  type AdoptCandidateRequest,
  type AvatarConfig,
  type AvatarFaceManifest,
  type AvatarMood,
  type AvatarStateSnapshot,
  type CandidateBatchResult,
  DEFAULT_AVATAR_CONFIG,
  type GenerateCandidatesRequest,
  type GenerateMoodPosesRequest,
  type MoodPoseGenerationResult,
} from "./avatarModel";
import { ChatWorkspace } from "./ChatWorkspace";
import { type AvatarEnvBridge, createAdeStore } from "./store";
import type { SessionStateSnapshot } from "./types";

const SAMPLE_PNG_URI =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

export interface AvatarHarnessParams {
  providerConfigured?: boolean;
  initialHome?: string;
  useRealEnv?: boolean;
}

function makeSnapshot(overrides: Partial<SessionStateSnapshot> & {
  status?: "idle" | "busy" | "aborting";
  last_error?: string | null;
  last_stop_reason?: string | null;
}): SessionStateSnapshot {
  return {
    snapshot_seq: overrides.snapshot_seq ?? 1,
    daemon_epoch: "epoch-avatar-test",
    committed_messages: overrides.committed_messages ?? [],
    in_flight_assistant: overrides.in_flight_assistant ?? null,
    running_tools: overrides.running_tools ?? [],
    active_tool_calls: overrides.active_tool_calls ?? [],
    pending_approvals: overrides.pending_approvals ?? [],
    pending_steers: overrides.pending_steers ?? [],
    session_meta: {
      session_id: "sess-avatar",
      cwd: "/tmp/avatar-repo",
      status: overrides.status ?? "idle",
      engine: "rust",
      model: "gpt-test",
      thinking_level: "medium",
      permission_mode: "ask",
      last_error: overrides.last_error ?? null,
      last_stop_reason: overrides.last_stop_reason ?? null,
    },
  };
}

function Harness() {
  const params = (host.params ?? {}) as AvatarHarnessParams;
  const providerConfigured = params.providerConfigured !== false;
  const recordedCalls = signal<string[]>([]);
  const note = (entry: string) => recordedCalls.update((prev) => [...prev, entry]);

  let memConfig: AvatarConfig = { ...DEFAULT_AVATAR_CONFIG };
  let memFaces: AvatarFaceManifest[] = [];
  let seq = 1;

  const currentState = (): AvatarStateSnapshot => ({
    config: { ...memConfig },
    faces: memFaces.map((f) => ({ ...f, moods: { ...f.moods } })),
    provider: {
      configured: providerConfigured,
      provider: "openai",
      model: "gpt-image-1",
      base_url: "https://api.openai.com/v1",
      api_key_env: "OPENAI_API_KEY",
      key_configured: providerConfigured,
      inferred_from_chat_model: false,
      reason: providerConfigured ? null : "OPENAI_API_KEY is not set",
    },
  });

  const mockAvatarEnv: Partial<AvatarEnvBridge> = {
    avatarState: () => JSON.stringify(currentState()),
    saveAvatarConfig: (json) => {
      const next = JSON.parse(json) as AvatarConfig;
      memConfig = { ...DEFAULT_AVATAR_CONFIG, ...next };
      note(`save:${memConfig.active_id}:${memConfig.name}:${memConfig.enabled}`);
      return JSON.stringify(currentState());
    },
    avatarMediaForMood: (faceId, mood) => {
      const face = memFaces.find((f) => f.id === faceId);
      if (!face) return null;
      const requested = mood as AvatarMood;
      const resolved = face.moods[requested] ? requested : "idle";
      const asset = face.moods[resolved];
      if (!asset) return null;
      return JSON.stringify({
        face_id: faceId,
        requested_mood: requested,
        resolved_mood: resolved,
        media_kind: asset.media_kind,
        mime_type: asset.mime_type,
        data_uri: SAMPLE_PNG_URI,
        file_url: `file:///tmp/avatars/${faceId}/${asset.file}`,
      });
    },
    deleteAvatarFace: (faceId) => {
      memFaces = memFaces.filter((f) => f.id !== faceId);
      if (memConfig.active_id === faceId) {
        memConfig = { ...memConfig, active_id: "preset:pipi" };
      }
      note(`delete:${faceId}`);
      return JSON.stringify(currentState());
    },
    importAvatarMedia: (path, targetFaceId, mood, displayName, activate) => {
      const targetMood = (mood || "idle") as AvatarMood;
      const id = targetFaceId || `imported-${memFaces.length + 1}`;
      let existing = memFaces.find((f) => f.id === id);
      if (!existing) {
        existing = {
          id,
          name: displayName?.trim() || "Imported Mascot",
          description: path,
          style: "imported",
          source: "imported",
          created_at_ms: Date.now(),
          moods: {},
        };
        memFaces = [existing, ...memFaces];
      }
      existing.moods[targetMood] = {
        file: `${targetMood}.png`,
        mime_type: "image/png",
        media_kind: "image",
        updated_at_ms: Date.now(),
      };
      if (activate !== false) {
        memConfig = { ...memConfig, active_id: existing.id };
      }
      note(`import:${existing.id}:${targetMood}:${path}`);
      return JSON.stringify({ face: existing, state: currentState() });
    },
    pickAvatarMedia: async () => "/tmp/picked-mascot.png",
    generateAvatarCandidates: async (reqJson) => {
      const req = JSON.parse(reqJson) as GenerateCandidatesRequest;
      note(
        `generate:edit=${req.edit_mode ? "1" : "0"}:ref=${req.reference_face_id ?? ""}:prompt=${req.description}`,
      );
      const batch: CandidateBatchResult = {
        batch_id: "batch-test-01",
        provider: "openai",
        model: "gpt-image-1",
        description: req.description,
        style: req.style || "plush-3d",
        candidates: [0, 1, 2, 3].map((idx) => ({
          index: idx,
          variation_label: `Option ${idx + 1}`,
          mime_type: "image/png",
          file_name: `candidate_${idx}.png`,
          data_uri: SAMPLE_PNG_URI,
        })),
        warnings: [],
      };
      return JSON.stringify(batch);
    },
    adoptAvatarCandidate: (reqJson) => {
      const req = JSON.parse(reqJson) as AdoptCandidateRequest;
      const face: AvatarFaceManifest = {
        id: `face-${memFaces.length + 1}`,
        name: req.name?.trim() || "Studio Shiba",
        description: req.description || "",
        style: req.style || "plush-3d",
        source: "generated",
        created_at_ms: Date.now(),
        provider: req.provider ?? "openai",
        model: req.model ?? "gpt-image-1",
        moods: {
          idle: {
            file: "idle.png",
            mime_type: "image/png",
            media_kind: "image",
            updated_at_ms: Date.now(),
          },
        },
      };
      memFaces = [face, ...memFaces];
      if (req.activate !== false) {
        memConfig = { ...memConfig, active_id: face.id };
      }
      note(`adopt:${face.id}:${req.candidate_index}`);
      return JSON.stringify({ face, state: currentState() });
    },
    generateAvatarMoodPoses: async (reqJson) => {
      const req = JSON.parse(reqJson) as GenerateMoodPosesRequest;
      const face = memFaces.find((f) => f.id === req.face_id);
      if (!face) throw new Error(`missing face ${req.face_id}`);
      const moods = ALL_AVATAR_MOODS.filter((m) => m !== "idle");
      for (const m of moods) {
        face.moods[m] = {
          file: `${m}.png`,
          mime_type: "image/png",
          media_kind: "image",
          updated_at_ms: Date.now(),
        };
      }
      note(`poses:${face.id}:${moods.length}`);
      const result: MoodPoseGenerationResult = {
        manifest: face,
        generated_moods: moods,
        failed_moods: [],
      };
      return JSON.stringify({ result, state: currentState() });
    },
  };

  const store = createAdeStore({
    homeOverride: params.initialHome,
    avatarEnv: params.useRealEnv ? undefined : mockAvatarEnv,
  });

  store.connected.set(true);
  store.activeSessionId.set("sess-avatar");
  store.ingestSnapshot("sess-avatar", makeSnapshot({ snapshot_seq: seq++ }));

  const pushState = (snap: SessionStateSnapshot) => {
    store.sessionError.set(null);
    store.ingestSnapshot("sess-avatar", snap);
  };

  return (
    <View class="flex-1 flex-col bg-background">
      <View class="flex-row flex-wrap items-center gap-1 border-b border-border bg-card px-3 py-1.5">
        <Button
          testID="harness-state-idle"
          onPress={() => pushState(makeSnapshot({ snapshot_seq: seq++, status: "idle" }))}
          class="rounded bg-muted px-2 py-0.5"
        >
          <Text class="text-[11px] text-foreground">idle</Text>
        </Button>
        <Button
          testID="harness-state-thinking"
          onPress={() =>
            pushState(
              makeSnapshot({
                snapshot_seq: seq++,
                status: "busy",
                in_flight_assistant: {
                  text: "",
                  thinking: "Inspecting architecture…",
                  partial_tool_calls: [],
                },
              }),
            )
          }
          class="rounded bg-muted px-2 py-0.5"
        >
          <Text class="text-[11px] text-foreground">thinking</Text>
        </Button>
        <Button
          testID="harness-state-tool"
          onPress={() =>
            pushState(
              makeSnapshot({
                snapshot_seq: seq++,
                status: "busy",
                running_tools: [
                  {
                    tool_call_id: "tc-1",
                    name: "bash",
                    status: "running",
                    output_tail: "cargo test",
                  },
                ],
              }),
            )
          }
          class="rounded bg-muted px-2 py-0.5"
        >
          <Text class="text-[11px] text-foreground">tool</Text>
        </Button>
        <Button
          testID="harness-state-approval"
          onPress={() =>
            pushState(
              makeSnapshot({
                snapshot_seq: seq++,
                status: "busy",
                pending_approvals: [
                  {
                    request_id: "req-1",
                    session_id: "sess-avatar",
                    tool_name: "bash",
                    summary: "rm -rf build",
                    payload: {},
                    requested_at_ms: Date.now(),
                    seq: 1,
                  },
                ],
              }),
            )
          }
          class="rounded bg-muted px-2 py-0.5"
        >
          <Text class="text-[11px] text-foreground">approval</Text>
        </Button>
        <Button
          testID="harness-state-done"
          onPress={() =>
            pushState(
              makeSnapshot({
                snapshot_seq: seq++,
                status: "idle",
                last_stop_reason: "end_turn",
              }),
            )
          }
          class="rounded bg-muted px-2 py-0.5"
        >
          <Text class="text-[11px] text-foreground">done</Text>
        </Button>
        <Button
          testID="harness-state-error"
          onPress={() => {
            store.ingestSnapshot(
              "sess-avatar",
              makeSnapshot({
                snapshot_seq: seq++,
                status: "idle",
                last_error: "upstream timeout",
                last_stop_reason: "error",
              }),
            );
          }}
          class="rounded bg-muted px-2 py-0.5"
        >
          <Text class="text-[11px] text-foreground">error</Text>
        </Button>
        <Text testID="harness-calls" class="text-[10px] text-muted-foreground">
          {`calls:${recordedCalls().join("|")}`}
        </Text>
      </View>

      <View class="flex-1 min-h-0">
        <ChatWorkspace store={store} />
      </View>
      <AvatarStudioDialog store={store} />
    </View>
  );
}

mount(() => <Harness />);
