// Agent Avatar & Companion domain model, built-in Paper & Ink SVG mascots,
// live mood derivation via `zycode-client` (`ZycodeEnv.deriveCompanionState`),
// and `/avatar` slash command parser.

import type { TranslationKey } from "nsh/i18n";
import { ZycodeEnv } from "zycode-nshm";
import type { SwarmRunView } from "./swarmModel";
import type { SessionStateSnapshot } from "./types";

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
};

export type AvatarMediaKind = "image" | "video";

export interface AvatarMoodAsset {
  file_name: string;
  mime_type: string;
  media_kind: AvatarMediaKind;
  byte_size: number;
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
}

export interface AvatarStateSnapshot {
  config: AvatarConfig;
  faces: AvatarFaceManifest[];
}

export type AvatarStudioTab = "presets" | "import";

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

/**
 * Delegates companion mood & activity calculation to the single authoritative
 * Rust state machine in `zycode-client` (`derive_companion_state`) shared with mobile.
 */
export function deriveCompanionState(input: CompanionDerivationInput): CompanionState {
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
  const payload = {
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

  return JSON.parse(ZycodeEnv.deriveCompanionState(JSON.stringify(payload))) as CompanionState;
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
  if (option === "import") return { tab: "import" };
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

// ---------------------------------------------------------------------------
// Handcrafted 6-mood Paper & Ink SVG Mascot Presets (Pipi, Mochi, Kuro)
// ---------------------------------------------------------------------------

function moodOverlaySvg(mood: AvatarMood): string {
  switch (mood) {
    case "thinking":
      return (
        '<circle cx="72" cy="24" r="3.5" fill="#7CA5D8"/>' +
        '<circle cx="80" cy="17" r="5" fill="#9BBCE6"/>' +
        '<circle cx="87" cy="11" r="3.2" fill="#BFD5F2"/>'
      );
    case "working":
      return (
        '<path d="M22 44 C22 20 74 20 74 44" fill="none" stroke="#2D2A26" stroke-width="4" stroke-linecap="round"/>' +
        '<rect x="16" y="40" width="8" height="16" rx="4" fill="#D97757" stroke="#2D2A26" stroke-width="2"/>' +
        '<rect x="72" y="40" width="8" height="16" rx="4" fill="#D97757" stroke="#2D2A26" stroke-width="2"/>' +
        '<rect x="58" y="64" width="28" height="20" rx="4" fill="#232220" stroke="#F4EFE6" stroke-width="2"/>' +
        '<path d="M64 72 L69 75 L64 78 M72 78 L79 78" fill="none" stroke="#7ED6A5" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>'
      );
    case "waiting_approval":
      return (
        '<circle cx="78" cy="20" r="13" fill="#F2B84B" stroke="#2D2A26" stroke-width="2.2"/>' +
        '<line x1="78" y1="13" x2="78" y2="21" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>' +
        '<circle cx="78" cy="26" r="1.8" fill="#2D2A26"/>'
      );
    case "done":
      return (
        '<path d="M79 9 L81.8 16.2 L89 19 L81.8 21.8 L79 29 L76.2 21.8 L69 19 L76.2 16.2 Z" fill="#F2C14E" stroke="#2D2A26" stroke-width="1.5" stroke-linejoin="round"/>' +
        '<circle cx="19" cy="22" r="3" fill="#5CB88A"/>' +
        '<circle cx="24" cy="14" r="2" fill="#D97757"/>'
      );
    case "error":
      return (
        '<path d="M76 16 C76 16 83 25 83 29 A7 7 0 0 1 69 29 C69 25 76 16 76 16 Z" fill="#6BA8E5" stroke="#2D2A26" stroke-width="1.8"/>' +
        '<circle cx="77" cy="74" r="11" fill="#D9534F" stroke="#F4EFE6" stroke-width="2"/>' +
        '<path d="M73 70 L81 78 M81 70 L73 78" stroke="#FFFDF8" stroke-width="2.5" stroke-linecap="round"/>'
      );
    default:
      return '<circle cx="79" cy="18" r="3" fill="#E8A96B" opacity="0.85"/>';
  }
}

function pipiSvg(mood: AvatarMood): string {
  const bg =
    mood === "waiting_approval"
      ? "#FBF1DC"
      : mood === "done"
        ? "#EDF6EE"
        : mood === "error"
          ? "#FCECEB"
          : "#F6EFE6";
  const eyes =
    mood === "done"
      ? '<path d="M34 50 Q39 43 44 50" fill="none" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/><path d="M52 50 Q57 43 62 50" fill="none" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>'
      : mood === "error"
        ? '<path d="M35 45 L43 53 M43 45 L35 53 M53 45 L61 53 M61 45 L53 53" stroke="#2D2A26" stroke-width="2.8" stroke-linecap="round"/>'
        : mood === "thinking"
          ? '<circle cx="40" cy="46" r="4" fill="#2D2A26"/><circle cx="58" cy="46" r="4" fill="#2D2A26"/><circle cx="41.5" cy="44.5" r="1.4" fill="#FFF"/><circle cx="59.5" cy="44.5" r="1.4" fill="#FFF"/>'
          : '<circle cx="39" cy="49" r="4.2" fill="#2D2A26"/><circle cx="57" cy="49" r="4.2" fill="#2D2A26"/><circle cx="40.5" cy="47.4" r="1.5" fill="#FFF"/><circle cx="58.5" cy="47.4" r="1.5" fill="#FFF"/>';
  const mouth =
    mood === "error"
      ? '<path d="M43 62 Q48 57 53 62" fill="none" stroke="#2D2A26" stroke-width="2.6" stroke-linecap="round"/>'
      : mood === "thinking"
        ? '<circle cx="50" cy="60" r="2.6" fill="#2D2A26"/>'
        : mood === "waiting_approval"
          ? '<ellipse cx="48" cy="60" rx="3.4" ry="4" fill="#2D2A26"/>'
          : '<path d="M42 58 Q48 64 54 58" fill="none" stroke="#2D2A26" stroke-width="2.6" stroke-linecap="round"/>';
  const paw =
    mood === "waiting_approval"
      ? '<ellipse cx="22" cy="58" rx="6.5" ry="9" transform="rotate(-22 22 58)" fill="#E07D5A" stroke="#2D2A26" stroke-width="2.2"/>'
      : "";

  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 96 96">` +
    `<rect width="96" height="96" rx="22" fill="${bg}"/>` +
    `<line x1="48" y1="22" x2="48" y2="12" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>` +
    `<circle cx="48" cy="11" r="4.5" fill="#F2B84B" stroke="#2D2A26" stroke-width="2"/>` +
    `<circle cx="48" cy="53" r="28" fill="#D97757" stroke="#2D2A26" stroke-width="2.5"/>` +
    `<ellipse cx="48" cy="54" rx="21" ry="18" fill="#FFF9F0"/>` +
    `<ellipse cx="32" cy="55" rx="3.8" ry="2.4" fill="#F2A48B" opacity="0.75"/>` +
    `<ellipse cx="64" cy="55" rx="3.8" ry="2.4" fill="#F2A48B" opacity="0.75"/>` +
    eyes +
    mouth +
    paw +
    moodOverlaySvg(mood) +
    `</svg>`
  );
}

function mochiSvg(mood: AvatarMood): string {
  const bg =
    mood === "waiting_approval"
      ? "#FBF2DC"
      : mood === "done"
        ? "#E8F5EC"
        : mood === "error"
          ? "#FCECEB"
          : "#EFF5EE";
  const sprout =
    mood === "error"
      ? '<path d="M48 29 Q47 21 38 22" fill="none" stroke="#4F8A6B" stroke-width="3" stroke-linecap="round"/><ellipse cx="35" cy="23" rx="6" ry="3.4" transform="rotate(-18 35 23)" fill="#7EB08E" stroke="#2D2A26" stroke-width="1.8"/>'
      : '<line x1="48" y1="29" x2="48" y2="17" stroke="#3F785A" stroke-width="3" stroke-linecap="round"/>' +
        '<ellipse cx="40" cy="18" rx="7.5" ry="4.2" transform="rotate(-24 40 18)" fill="#5EA27C" stroke="#2D2A26" stroke-width="1.8"/>' +
        '<ellipse cx="56" cy="18" rx="7.5" ry="4.2" transform="rotate(24 56 18)" fill="#7CC198" stroke="#2D2A26" stroke-width="1.8"/>';
  const eyes =
    mood === "done"
      ? '<path d="M34 52 Q39 46 44 52" fill="none" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/><path d="M52 52 Q57 46 62 52" fill="none" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>'
      : mood === "error"
        ? '<path d="M35 49 Q39 45 43 49 M53 49 Q57 45 61 49" fill="none" stroke="#2D2A26" stroke-width="2.8" stroke-linecap="round"/><circle cx="39" cy="54" r="2.2" fill="#2D2A26"/><circle cx="57" cy="54" r="2.2" fill="#2D2A26"/>'
        : mood === "thinking"
          ? '<circle cx="40" cy="49" r="3.6" fill="#2D2A26"/><circle cx="58" cy="49" r="3.6" fill="#2D2A26"/><circle cx="41" cy="48" r="1.2" fill="#FFF"/><circle cx="59" cy="48" r="1.2" fill="#FFF"/>'
          : '<circle cx="38.5" cy="52" r="3.9" fill="#2D2A26"/><circle cx="57.5" cy="52" r="3.9" fill="#2D2A26"/><circle cx="39.8" cy="50.6" r="1.3" fill="#FFF"/><circle cx="58.8" cy="50.6" r="1.3" fill="#FFF"/>';
  const mouth =
    mood === "error"
      ? '<path d="M44 63 Q48 59 52 63" fill="none" stroke="#2D2A26" stroke-width="2.4" stroke-linecap="round"/>'
      : mood === "thinking"
        ? '<path d="M45 61 L51 61" stroke="#2D2A26" stroke-width="2.4" stroke-linecap="round"/>'
        : '<path d="M43 60 Q48 65 53 60" fill="none" stroke="#2D2A26" stroke-width="2.5" stroke-linecap="round"/>';

  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 96 96">` +
    `<rect width="96" height="96" rx="22" fill="${bg}"/>` +
    sprout +
    `<path d="M21 62 C20 40 31 28 48 28 C65 28 76 40 75 62 C74 75 64 81 48 81 C32 81 22 75 21 62 Z" fill="#FFFDF7" stroke="#2D2A26" stroke-width="2.5"/>` +
    `<path d="M26 70 Q48 77 70 70" fill="none" stroke="#5EA27C" stroke-width="5.5" stroke-linecap="round"/>` +
    `<ellipse cx="31" cy="58" rx="4" ry="2.4" fill="#F4B6B0" opacity="0.8"/>` +
    `<ellipse cx="65" cy="58" rx="4" ry="2.4" fill="#F4B6B0" opacity="0.8"/>` +
    eyes +
    mouth +
    moodOverlaySvg(mood) +
    `</svg>`
  );
}

function kuroSvg(mood: AvatarMood): string {
  const bg =
    mood === "waiting_approval"
      ? "#FBF1DC"
      : mood === "done"
        ? "#ECF6EE"
        : mood === "error"
          ? "#FCECEB"
          : "#F2EFEA";
  const eyes =
    mood === "done"
      ? '<path d="M33 52 Q38 46 43 52" fill="none" stroke="#F8E2A8" stroke-width="2.8" stroke-linecap="round"/><path d="M53 52 Q58 46 63 52" fill="none" stroke="#F8E2A8" stroke-width="2.8" stroke-linecap="round"/>'
      : mood === "error"
        ? '<path d="M34 48 L42 56 M42 48 L34 56 M54 48 L62 56 M62 48 L54 56" stroke="#F8E2A8" stroke-width="2.6" stroke-linecap="round"/>'
        : mood === "thinking"
          ? '<circle cx="39" cy="50" r="3.4" fill="#F8E2A8"/><circle cx="59" cy="50" r="3.4" fill="#F8E2A8"/><circle cx="40" cy="49" r="1.2" fill="#2D2A26"/><circle cx="60" cy="49" r="1.2" fill="#2D2A26"/>'
          : '<circle cx="38" cy="52" r="3.8" fill="#F8E2A8"/><circle cx="58" cy="52" r="3.8" fill="#F8E2A8"/><circle cx="39" cy="51" r="1.4" fill="#2D2A26"/><circle cx="59" cy="51" r="1.4" fill="#2D2A26"/>';
  const glasses =
    '<circle cx="38" cy="52" r="8.5" fill="none" stroke="#E5A952" stroke-width="2.3"/>' +
    '<circle cx="58" cy="52" r="8.5" fill="none" stroke="#E5A952" stroke-width="2.3"/>' +
    '<line x1="46.5" y1="52" x2="49.5" y2="52" stroke="#E5A952" stroke-width="2.3"/>';
  const mouth =
    mood === "error"
      ? '<path d="M44 65 Q48 61 52 65" fill="none" stroke="#F4EFE6" stroke-width="2.2" stroke-linecap="round"/>'
      : '<path d="M43 63 Q46 66 48 63 Q50 66 53 63" fill="none" stroke="#F4EFE6" stroke-width="2.2" stroke-linecap="round"/>';

  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 96 96">` +
    `<rect width="96" height="96" rx="22" fill="${bg}"/>` +
    `<polygon points="24,42 29,18 44,32" fill="#2E323A" stroke="#1E2026" stroke-width="2.2" stroke-linejoin="round"/>` +
    `<polygon points="72,42 67,18 52,32" fill="#2E323A" stroke="#1E2026" stroke-width="2.2" stroke-linejoin="round"/>` +
    `<polygon points="28,37 31,24 40,33" fill="#D98B72"/>` +
    `<polygon points="68,37 65,24 56,33" fill="#D98B72"/>` +
    `<ellipse cx="48" cy="56" rx="27" ry="24" fill="#2E323A" stroke="#1E2026" stroke-width="2.4"/>` +
    `<polygon points="46,59 50,59 48,61.5" fill="#E69A83"/>` +
    `<line x1="20" y1="56" x2="29" y2="57" stroke="#6E7480" stroke-width="1.8" stroke-linecap="round"/>` +
    `<line x1="20" y1="62" x2="29" y2="61" stroke="#6E7480" stroke-width="1.8" stroke-linecap="round"/>` +
    `<line x1="67" y1="57" x2="76" y2="56" stroke="#6E7480" stroke-width="1.8" stroke-linecap="round"/>` +
    `<line x1="67" y1="61" x2="76" y2="62" stroke="#6E7480" stroke-width="1.8" stroke-linecap="round"/>` +
    eyes +
    glasses +
    mouth +
    moodOverlaySvg(mood) +
    `</svg>`
  );
}

const presetSvgCache = new Map<string, string>();

export function presetSvgUri(presetId: AvatarPresetId, mood: AvatarMood): string {
  const key = `${presetId}:${mood}`;
  const cached = presetSvgCache.get(key);
  if (cached) return cached;
  const svg =
    presetId === "mochi"
      ? mochiSvg(mood)
      : presetId === "kuro"
        ? kuroSvg(mood)
        : pipiSvg(mood);
  const uri = `data:image/svg+xml,${encodeURIComponent(svg)}`;
  presetSvgCache.set(key, uri);
  return uri;
}
