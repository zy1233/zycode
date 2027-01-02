// Test harness for AvatarStudio.test.tsx: mounts ChatWorkspace + AvatarStudioDialog
// over a deterministic ADE store with controllable snapshots, connection state, and local media import.

import { host, mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { AvatarStudioDialog } from "./AvatarStudio";
import {
  type AvatarConfig,
  type AvatarFaceManifest,
  type AvatarMood,
  type AvatarStateSnapshot,
  DEFAULT_AVATAR_CONFIG,
} from "./avatarModel";
import { ChatWorkspace } from "./ChatWorkspace";
import { type AvatarEnvBridge, createAdeStore } from "./store";
import type { SessionStateSnapshot } from "./types";

const SAMPLE_PNG_URL =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

export interface AvatarHarnessParams {
  initialHome?: string;
  useRealEnv?: boolean;
  /** Start with the shipped defaults (companion off), not with the companion turned on. */
  shippedDefaults?: boolean;
  /** The file that the file picker gives (default: a PNG). */
  pickedFile?: string;
  /** There is a Gemini key of the chat model. */
  chatKey?: boolean;
  /** What the request for a clip ends with, in place of a clip. */
  clipError?: string;
  /** The request for a clip goes on until the user stops it. */
  clipWaits?: boolean;
}

function makeSnapshot(
  overrides: Partial<SessionStateSnapshot> & {
    status?: "idle" | "busy" | "aborting";
    last_error?: string | null;
    last_stop_reason?: string | null;
  },
): SessionStateSnapshot {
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
  const recordedCalls = signal<string[]>([]);
  const note = (entry: string) => recordedCalls.update((prev) => [...prev, entry]);

  let memConfig: AvatarConfig = {
    ...DEFAULT_AVATAR_CONFIG,
    enabled: !params.shippedDefaults,
  };
  let memFaces: AvatarFaceManifest[] = [];
  let seq = 1;

  const currentState = (): AvatarStateSnapshot => ({
    config: { ...memConfig },
    faces: memFaces.map((f) => ({ ...f, moods: { ...f.moods } })),
  });

  const mockAvatarEnv: Partial<AvatarEnvBridge> = {
    avatarState: () => JSON.stringify(currentState()),
    updateAvatarConfig: (json) => {
      memConfig = { ...memConfig, ...(JSON.parse(json) as Partial<AvatarConfig>) };
      note(
        `save:${memConfig.active_id}:${memConfig.name}:${memConfig.enabled}:persona=${memConfig.persona_enabled ? "1" : "0"}`,
      );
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
        file_url:
          asset.media_kind === "image"
            ? SAMPLE_PNG_URL
            : `file:///tmp/avatars/${faceId}/${asset.file_name}`,
        ...(asset.still ? { still_url: SAMPLE_PNG_URL } : {}),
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
    importAvatarMedia: (path, targetFaceId, mood, displayName) => {
      const targetMood = (mood || "idle") as AvatarMood;
      const id = targetFaceId || `imported-${memFaces.length + 1}`;
      let existing = memFaces.find((f) => f.id === id);
      if (!existing) {
        existing = {
          version: 1,
          id,
          name: displayName?.trim() || "Imported Mascot",
          description: path,
          style: "imported",
          source: "imported",
          created_at_ms: Date.now(),
          moods: {},
        };
        memFaces = [existing, ...memFaces];
      } else if (displayName?.trim()) {
        existing.name = displayName.trim();
      }
      const video = path.endsWith(".mp4");
      existing.moods[targetMood] = {
        file_name: `${targetMood}.${video ? "mp4" : "png"}`,
        mime_type: video ? "video/mp4" : "image/png",
        media_kind: video ? "video" : "image",
        byte_size: 68,
      };
      note(`import:${existing.id}:${targetMood}:${path}`);
      return JSON.stringify({ face: existing, state: currentState() });
    },
    pickAvatarMedia: async () => params.pickedFile ?? "/tmp/picked-mascot.png",
  };

  const clipOptions = () =>
    JSON.stringify({
      key: { chosen: memConfig.clip_key, chat_available: Boolean(params.chatKey) },
      provider: "Google",
      model: "test-model",
      seconds: 3,
      qualities: [
        { id: "360p", usd: 0.07 },
        { id: "720p", usd: 0.21 },
      ],
    });
  let stopClip: (() => void) | null = null;
  Object.assign(mockAvatarEnv, {
    avatarClipOptions: async () => clipOptions(),
    setAvatarClipKey: async (choice, value) => {
      memConfig = { ...memConfig, clip_key: choice };
      note(`key:${choice || "none"}:${value?.length ?? 0}`);
      return clipOptions();
    },
    generateAvatarClip: async (faceId, mood, quality) => {
      note(`clip:${faceId}:${mood}:${quality}`);
      if (params.clipWaits) {
        await new Promise<void>((resolve) => {
          stopClip = resolve;
        });
        throw new Error("clip:cancelled: stopped");
      }
      if (params.clipError) throw new Error(params.clipError);
      const face = memFaces.find((f) => f.id === faceId)!;
      const old = face.moods[mood];
      face.moods[mood] = {
        file_name: `${mood}.mp4`,
        mime_type: "video/mp4",
        media_kind: "video",
        byte_size: 68,
        still: old?.media_kind === "image" ? old : old?.still,
      };
    },
    cancelAvatarClip: () => stopClip?.(),
    removeAvatarClip: (faceId, mood) => {
      const face = memFaces.find((f) => f.id === faceId)!;
      const still = face.moods[mood]?.still;
      if (still) face.moods[mood] = { ...still, media_kind: "image", byte_size: 68 };
      else delete face.moods[mood];
      note(`remove-clip:${faceId}:${mood}`);
      return JSON.stringify(currentState());
    },
  } satisfies Partial<AvatarEnvBridge>);

  const store = createAdeStore({
    homeOverride: params.initialHome,
    avatarEnv: params.useRealEnv ? undefined : mockAvatarEnv,
    native: {
      prompt: async (_sessionId: string, text: string) => {
        note(`prompt:${text}`);
        return "end_turn";
      },
    },
  });

  store.refreshAvatarState();
  store.connected.set(true);
  store.activeSessionId.set("sess-avatar");
  store.ingestSnapshot("sess-avatar", makeSnapshot({ snapshot_seq: seq++ }));

  const pushState = (snap: SessionStateSnapshot) => {
    store.connected.set(true);
    store.connecting.set(false);
    store.sessionError.set(null);
    store.ingestSnapshot("sess-avatar", snap);
  };

  return (
    <View class="flex-1 flex-col bg-background">
      <View class="flex-row flex-wrap items-center gap-1 border-b border-border bg-card px-3 py-1.5">
        <Button
          testID="harness-state-offline"
          onPress={() => {
            store.connected.set(false);
            store.connecting.set(false);
          }}
          class="rounded bg-muted px-2 py-0.5"
        >
          <Text class="text-[11px] text-foreground">offline</Text>
        </Button>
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
            store.connected.set(true);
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
