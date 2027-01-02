// Agent Avatar & Companion domain model, live mood derivation via `zycode-client` (`ZycodeEnv.deriveCompanionState`),
// and `/avatar` slash command parser.

import type { TranslationKey } from "nsh/i18n";
import { ZycodeEnv } from "zycode-nshm";
import type { SwarmRunView } from "./swarmModel";
import type { SessionStateSnapshot, SessionStatus } from "./types";

export type AvatarMood =
  | "idle"
  | "thinking"
  | "working"
  | "waiting_approval"
  | "done"
  | "error";

export const ALL_AVATAR_MOODS: readonly AvatarMood[] = [
  "idle",
  "thinking",
  "working",
  "waiting_approval",
  "done",
  "error",
] as const;

export type AvatarPresetId = "pipi" | "mochi" | "kuro";

export interface BuiltinAvatarPreset {
  id: AvatarPresetId;
  activeId: string;
  defaultName: string;
  accentHex: string;
  nameKey: TranslationKey;
  taglineKey: TranslationKey;
}

export const BUILTIN_AVATAR_PRESETS: readonly BuiltinAvatarPreset[] = [
  {
    id: "pipi",
    activeId: "preset:pipi",
    defaultName: "Pipi",
    accentHex: "#D97757",
    nameKey: "avatar.presets.pipi.name",
    taglineKey: "avatar.presets.pipi.tagline",
  },
  {
    id: "mochi",
    activeId: "preset:mochi",
    defaultName: "Mochi",
    accentHex: "#4F8A6B",
    nameKey: "avatar.presets.mochi.name",
    taglineKey: "avatar.presets.mochi.tagline",
  },
  {
    id: "kuro",
    activeId: "preset:kuro",
    defaultName: "Kuro",
    accentHex: "#2F3640",
    nameKey: "avatar.presets.kuro.name",
    taglineKey: "avatar.presets.kuro.tagline",
  },
] as const;

export interface AvatarConfig {
  enabled: boolean;
  /** Display-only companion name (never injected into agent system prompt). */
  name: string;
  /** Explicit opt-in switch controlling whether `persona` is appended to the system prompt. */
  persona_enabled: boolean;
  persona: string;
  active_id: string;
  /** The pictures move (never while the system asks for less motion). */
  motion: boolean;
  /** The small window above the others that shows all sessions. */
  window: boolean;
  /** The daemon writes `companion.json` for the bar of the desktop (Omarchy). */
  status_file: boolean;
  /** The key that may pay for clips of a provider: "own", "chat", or "" for none. */
  clip_key: string;
}

/** The fields to change; the others stay as `agent.toml` has them. */
export type AvatarConfigPatch = Partial<AvatarConfig>;

/** The companion is off until the user turns it on (the same default as in Rust). */
export const DEFAULT_AVATAR_CONFIG: AvatarConfig = {
  enabled: false,
  name: "Pipi",
  persona_enabled: false,
  persona: "",
  active_id: "preset:pipi",
  motion: true,
  window: false,
  status_file: false,
  clip_key: "",
};

export type AvatarMediaKind = "image" | "video";

export interface AvatarMoodAsset {
  file_name: string;
  mime_type: string;
  media_kind: AvatarMediaKind;
  byte_size: number;
  /** The picture that this clip took the place of. */
  still?: { file_name: string; mime_type: string };
}

export interface AvatarFaceManifest {
  version: number;
  id: string;
  name: string;
  description: string;
  style: string;
  source: string;
  created_at_ms: number;
  moods: Record<string, AvatarMoodAsset>;
}

export interface AvatarResolvedMedia {
  face_id: string;
  requested_mood: AvatarMood;
  resolved_mood: AvatarMood;
  media_kind: AvatarMediaKind;
  mime_type: string;
  file_url: string;
  /** The picture beside a clip, for where the clip cannot play. */
  still_url?: string;
}

export interface AvatarStateSnapshot {
  config: AvatarConfig;
  faces: AvatarFaceManifest[];
}

/** What one clip of the provider costs, and which key pays. Never the value of a key. */
export interface AvatarClipOptions {
  key: { chosen: "own" | "chat" | ""; chat_available: boolean };
  provider: string;
  model: string;
  seconds: number;
  qualities: { id: string; usd: number }[];
}

/** A clip of `mood` can start from a picture: its own one, or the one of "idle". A GIF moves already. */
export function hasClipSource(face: AvatarFaceManifest, mood: AvatarMood): boolean {
  return [mood, "idle"].some((slot) => {
    const asset = face.moods[slot];
    const picture = asset?.media_kind === "video" ? asset.still : asset;
    return Boolean(picture) && picture!.mime_type !== "image/gif";
  });
}

export type AvatarStudioTab = "presets" | "import" | "clips";

export interface AvatarStudioLaunchOptions {
  tab?: AvatarStudioTab;
  /** Text after `/avatar` that is not one of its options. */
  unknownArgument?: string;
}

export function presetIdFromActiveId(activeId: string): AvatarPresetId | null {
  const trimmed = activeId.trim();
  if (!trimmed.startsWith("preset:")) return null;
  const slug = trimmed.slice("preset:".length);
  if (slug === "pipi" || slug === "mochi" || slug === "kuro") return slug;
  return null;
}

export function isCustomFaceId(activeId: string): boolean {
  const trimmed = activeId.trim();
  return trimmed.length > 0 && !trimmed.startsWith("preset:");
}

export type CompanionLinkState = "offline" | "connecting" | "online";

export type CompanionActivity =
  | "idle"
  | "offline"
  | "connecting"
  | "thinking"
  | "responding"
  | "tool"
  | "swarm"
  | "approval"
  | "question"
  | "done"
  | "error";

export interface CompanionState {
  mood: AvatarMood;
  activity: CompanionActivity;
  tool_name?: string;
  swarm_done?: number;
  swarm_total?: number;
  waiting_count?: number;
}

export interface CompanionDerivationInput {
  link: CompanionLinkState;
  snapshot: SessionStateSnapshot | null;
  pendingApprovalsCount: number;
  pendingQuestionsCount: number;
  runningSwarms: readonly SwarmRunView[];
  sessionError: string | null;
  recentlyCompleted: boolean;
}

/** The signals of one session, in the form that Rust reads (`CompanionInput`). */
export interface CompanionInputFields {
  link: CompanionLinkState;
  session_status: SessionStatus | null;
  pending_approvals_count: number;
  pending_questions_count: number;
  running_swarm_done: number | null;
  running_swarm_total: number | null;
  active_tool_name: string | null;
  has_in_flight_thinking: boolean;
  has_in_flight_text: boolean;
  session_error: string | null;
  last_stop_reason: string | null;
  recently_completed: boolean;
}

/** One of all sessions (`CompanionSession` in Rust). */
export interface CompanionSessionInput extends CompanionInputFields {
  session_id: string;
  label: string;
  /** Its last turn ended and the user has not looked at it since. */
  ended_unseen: boolean;
}

/** What all sessions together do (`CompanionOverview` in Rust). */
export interface CompanionOverview {
  state: CompanionState;
  session_id?: string;
  label?: string;
  busy: number;
  waiting: number;
}

export function companionInput(input: CompanionDerivationInput): CompanionInputFields {
  const snap = input.snapshot;
  const leadSwarm = input.runningSwarms[0];
  const runningTool = snap?.running_tools?.[0];
  const activeTool = (snap?.active_tool_calls ?? []).find(
    (tc) => tc.status === "running" || tc.status === "in_progress" || tc.status === "pending",
  );
  const activeToolName =
    runningTool?.name?.trim() ||
    activeTool?.tool_name?.trim() ||
    activeTool?.title?.trim() ||
    null;

  const inFlight = snap?.in_flight_assistant;
  return {
    link: input.link,
    session_status: snap?.session_meta.status ?? null,
    pending_approvals_count: input.pendingApprovalsCount,
    pending_questions_count: input.pendingQuestionsCount,
    running_swarm_done: leadSwarm ? leadSwarm.counts.done : null,
    running_swarm_total: leadSwarm
      ? Math.max(leadSwarm.counts.total, leadSwarm.tasks.length)
      : null,
    active_tool_name: activeToolName,
    has_in_flight_thinking: Boolean(inFlight && inFlight.thinking.trim().length > 0),
    has_in_flight_text: Boolean(inFlight && inFlight.text.trim().length > 0),
    session_error: input.sessionError?.trim() || snap?.session_meta.last_error?.trim() || null,
    last_stop_reason: snap?.session_meta.last_stop_reason ?? null,
    recently_completed: input.recentlyCompleted,
  };
}

/**
 * Delegates companion mood & activity calculation to the single authoritative
 * Rust state machine (`zycode_protocol::companion`) shared with mobile.
 */
export function deriveCompanionState(input: CompanionDerivationInput): CompanionState {
  return JSON.parse(
    ZycodeEnv.deriveCompanionState(JSON.stringify(companionInput(input))),
  ) as CompanionState;
}

/** The one state to show for all sessions: the most urgent one. */
export function deriveCompanionOverview(
  link: CompanionLinkState,
  sessions: readonly CompanionSessionInput[],
): CompanionOverview {
  return JSON.parse(
    ZycodeEnv.deriveCompanionOverview(link, JSON.stringify(sessions)),
  ) as CompanionOverview;
}

/**
 * The display name after a change of look. The name follows the look until the user gives the
 * companion a name of their own.
 */
export function nameForLook(
  config: AvatarConfig,
  nextActiveId: string,
  faces: readonly AvatarFaceManifest[],
): string {
  const faceName = (id: string) => faces.find((f) => f.id === id)?.name.trim() || null;
  const current = config.name.trim();
  const follows =
    !current ||
    BUILTIN_AVATAR_PRESETS.some((p) => p.defaultName === current) ||
    current === faceName(config.active_id);
  if (!follows) return current;
  const preset = presetIdFromActiveId(nextActiveId);
  const next = preset
    ? BUILTIN_AVATAR_PRESETS.find((p) => p.id === preset)?.defaultName
    : faceName(nextActiveId);
  return next || current || DEFAULT_AVATAR_CONFIG.name;
}

/**
 * Parses ONLY the explicit `/avatar` slash command (`/avatar`, `/avatar presets`,
 * `/avatar import`). Ordinary chat text is never intercepted.
 */
export function parseChatAvatarIntent(rawText: string): AvatarStudioLaunchOptions | null {
  const trimmed = rawText.trim();
  if (!trimmed) return null;

  const slashMatch = /^\/avatar(?:\s+([\s\S]*))?$/i.exec(trimmed);
  if (!slashMatch) return null;

  const arg = (slashMatch[1] ?? "").trim();
  const option = arg.toLowerCase();
  if (option === "import" || option === "clips") return { tab: option };
  if (!option || option === "presets") return { tab: "presets" };
  return { tab: "presets", unknownArgument: arg };
}

/** Semantic Tailwind border ring class matching each mood & connection activity. */
export function moodRingClass(mood: AvatarMood, activity?: CompanionActivity): string {
  if (activity === "offline") {
    return "border-border/70 bg-muted/40";
  }
  switch (mood) {
    case "thinking":
      return "border-primary/55 bg-accent";
    case "working":
      return "border-primary/80 bg-primary/10";
    case "waiting_approval":
      return "border-warn bg-warn/15";
    case "done":
      return "border-ok/80 bg-ok/12";
    case "error":
      return "border-destructive bg-destructive/12";
    default:
      return "border-border/80 bg-card";
  }
}

/** Semantic dot background class matching each mood & connection activity. */
export function moodDotClass(mood: AvatarMood, activity?: CompanionActivity): string {
  if (activity === "offline") {
    return "bg-muted-foreground/50";
  }
  switch (mood) {
    case "thinking":
      return "bg-primary/75";
    case "working":
      return "bg-primary";
    case "waiting_approval":
      return "bg-warn";
    case "done":
      return "bg-ok";
    case "error":
      return "bg-destructive";
    default:
      return "bg-ok/80";
  }
}
