// Agent Avatar & Companion domain model, built-in Paper & Ink SVG mascots,
// live mood derivation from zycode session/tool/Swarm/approval state, and
// chat intent parser for `/avatar` and natural-language triggers.

import type { TranslationKey } from "nsh/i18n";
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

export type AvatarStyleId =
  | "plush-3d"
  | "studio-anime"
  | "pixel-craft"
  | "watercolor"
  | "minimal-flat"
  | "photoreal";

export const AVATAR_STYLES: readonly { id: AvatarStyleId; labelKey: TranslationKey }[] = [
  { id: "plush-3d", labelKey: "avatar.styles.plush3d" },
  { id: "studio-anime", labelKey: "avatar.styles.studioAnime" },
  { id: "pixel-craft", labelKey: "avatar.styles.pixelCraft" },
  { id: "watercolor", labelKey: "avatar.styles.watercolor" },
  { id: "minimal-flat", labelKey: "avatar.styles.minimalFlat" },
  { id: "photoreal", labelKey: "avatar.styles.photoreal" },
] as const;

export const AVATAR_INSPIRATION_KEYS: readonly {
  id: string;
  labelKey: TranslationKey;
  promptKey: TranslationKey;
}[] = [
  {
    id: "shiba",
    labelKey: "avatar.inspirations.shiba.label",
    promptKey: "avatar.inspirations.shiba.prompt",
  },
  {
    id: "cat",
    labelKey: "avatar.inspirations.cat.label",
    promptKey: "avatar.inspirations.cat.prompt",
  },
  {
    id: "bot",
    labelKey: "avatar.inspirations.bot.label",
    promptKey: "avatar.inspirations.bot.prompt",
  },
  {
    id: "owl",
    labelKey: "avatar.inspirations.owl.label",
    promptKey: "avatar.inspirations.owl.prompt",
  },
] as const;

export interface AvatarConfig {
  enabled: boolean;
  name: string;
  persona: string;
  active_id: string;
  image_provider?: string | null;
  image_model?: string | null;
  image_base_url?: string | null;
  image_api_key_env?: string | null;
}

export const DEFAULT_AVATAR_CONFIG: AvatarConfig = {
  enabled: true,
  name: "Pipi",
  persona: "",
  active_id: "preset:pipi",
  image_provider: null,
  image_model: null,
  image_base_url: null,
  image_api_key_env: null,
};

export type AvatarMediaKind = "image" | "video";

export interface AvatarMoodAsset {
  file: string;
  mime_type: string;
  media_kind: AvatarMediaKind;
  updated_at_ms: number;
}

export interface AvatarFaceManifest {
  id: string;
  name: string;
  description: string;
  style: string;
  source: string;
  created_at_ms: number;
  provider?: string | null;
  model?: string | null;
  moods: Record<string, AvatarMoodAsset>;
}

export interface AvatarResolvedMedia {
  face_id: string;
  requested_mood: AvatarMood;
  resolved_mood: AvatarMood;
  media_kind: AvatarMediaKind;
  mime_type: string;
  data_uri?: string | null;
  file_url: string;
}

export interface ResolvedImageProvider {
  configured: boolean;
  provider: string;
  model: string;
  base_url: string;
  api_key_env: string;
  key_configured: boolean;
  inferred_from_chat_model: boolean;
  reason?: string | null;
}

export interface AvatarStateSnapshot {
  config: AvatarConfig;
  faces: AvatarFaceManifest[];
  provider: ResolvedImageProvider;
}

export interface ImageProviderOverride {
  image_provider?: string | null;
  image_model?: string | null;
  image_base_url?: string | null;
  image_api_key_env?: string | null;
}

export interface GenerateCandidatesRequest {
  description: string;
  style?: string | null;
  count?: number;
  reference_image_path?: string | null;
  reference_face_id?: string | null;
  edit_mode?: boolean;
  provider_override?: ImageProviderOverride | null;
}

export interface AvatarCandidate {
  index: number;
  variation_label: string;
  mime_type: string;
  file_name: string;
  data_uri: string;
}

export interface CandidateBatchResult {
  batch_id: string;
  provider: string;
  model: string;
  description: string;
  style: string;
  candidates: AvatarCandidate[];
  warnings: string[];
}

export interface AdoptCandidateRequest {
  batch_id: string;
  candidate_index: number;
  name?: string | null;
  description?: string;
  style?: string;
  provider?: string | null;
  model?: string | null;
  activate?: boolean;
}

export interface GenerateMoodPosesRequest {
  face_id: string;
  moods?: AvatarMood[] | null;
  provider_override?: ImageProviderOverride | null;
}

export interface FailedMoodPose {
  mood: AvatarMood;
  error: string;
}

export interface MoodPoseGenerationResult {
  manifest: AvatarFaceManifest;
  generated_moods: AvatarMood[];
  failed_moods: FailedMoodPose[];
}

export type AvatarStudioTab = "presets" | "generate" | "import";

export interface AvatarStudioLaunchOptions {
  tab?: AvatarStudioTab;
  prompt?: string;
  editMode?: boolean;
  autoGenerate?: boolean;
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

export type CompanionActivityKind =
  | "offline"
  | "idle"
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
  activityKind: CompanionActivityKind;
  toolName?: string;
  swarmDone?: number;
  swarmTotal?: number;
  waitingCount?: number;
}

export interface CompanionDerivationInput {
  connected: boolean;
  snapshot: SessionStateSnapshot | null;
  pendingApprovalsCount: number;
  pendingQuestionsCount: number;
  runningSwarms: readonly SwarmRunView[];
  sessionError: string | null;
  recentlyCompleted: boolean;
}

/**
 * Pure state-machine projection mapping zycode's live session, tools, Swarm runs,
 * pending approvals/questions, and errors into the companion's canonical 6-mood state.
 */
export function deriveCompanionState(input: CompanionDerivationInput): CompanionState {
  const waitingTotal = input.pendingApprovalsCount + input.pendingQuestionsCount;
  if (waitingTotal > 0) {
    return {
      mood: "waiting_approval",
      activityKind:
        input.pendingQuestionsCount > 0 && input.pendingApprovalsCount === 0
          ? "question"
          : "approval",
      waitingCount: waitingTotal,
    };
  }

  const snap = input.snapshot;
  const status = snap?.session_meta.status ?? "idle";
  const isBusy = status === "busy" || status === "aborting";

  if (isBusy) {
    if (input.runningSwarms.length > 0) {
      const lead = input.runningSwarms[0];
      return {
        mood: "working",
        activityKind: "swarm",
        swarmDone: lead.counts.done,
        swarmTotal: Math.max(lead.counts.total, lead.tasks.length),
      };
    }

    const runningTool = snap?.running_tools?.[0];
    if (runningTool) {
      return {
        mood: "working",
        activityKind: "tool",
        toolName: runningTool.name,
      };
    }

    const activeTool = (snap?.active_tool_calls ?? []).find(
      (tc) => tc.status === "running" || tc.status === "in_progress" || tc.status === "pending",
    );
    if (activeTool) {
      return {
        mood: "working",
        activityKind: "tool",
        toolName: activeTool.tool_name || activeTool.title,
      };
    }

    const inFlight = snap?.in_flight_assistant;
    if (inFlight && inFlight.thinking.trim().length > 0 && inFlight.text.trim().length === 0) {
      return { mood: "thinking", activityKind: "thinking" };
    }
    if (inFlight && inFlight.text.trim().length > 0) {
      return { mood: "working", activityKind: "responding" };
    }
    return { mood: "thinking", activityKind: "thinking" };
  }

  const hasError =
    Boolean(input.sessionError?.trim()) ||
    Boolean(snap?.session_meta.last_error?.trim()) ||
    snap?.session_meta.last_stop_reason === "error";
  if (hasError) {
    return { mood: "error", activityKind: "error" };
  }

  if (input.recentlyCompleted && snap?.session_meta.last_stop_reason !== "cancelled") {
    return { mood: "done", activityKind: "done" };
  }

  if (!input.connected) {
    return { mood: "idle", activityKind: "offline" };
  }

  return { mood: "idle", activityKind: "idle" };
}

/**
 * Parses `/avatar` slash commands and explicit Chinese/English chat requests for
 * avatar customization or dress-up, returning null for ordinary chat prompts.
 */
export function parseChatAvatarIntent(rawText: string): AvatarStudioLaunchOptions | null {
  const trimmed = rawText.trim();
  if (!trimmed) return null;

  // Slash command: `/avatar`, `/avatar dress <desc>`, `/avatar <desc>`
  const slashMatch = /^\/avatar(?:\s+([\s\S]*))?$/i.exec(trimmed);
  if (slashMatch) {
    const rest = (slashMatch[1] ?? "").trim();
    if (!rest) {
      return { tab: "presets", prompt: "", editMode: false, autoGenerate: false };
    }
    const dressSub = /^(?:dress(?:-up)?|outfit|换装)(?:\s*[:：]\s*|\s+)?([\s\S]*)$/i.exec(rest);
    if (dressSub) {
      const prompt = (dressSub[1] ?? "").trim();
      return { tab: "generate", prompt, editMode: true, autoGenerate: prompt.length > 0 };
    }
    return { tab: "generate", prompt: rest, editMode: false, autoGenerate: true };
  }

  // Chinese dress-up triggers
  const zhDress =
    /^(?:给(?:形象|助手|头像)换装|换装|换身衣服|换套衣服)(?:\s*[:：]\s*|\s+)?([\s\S]*)$/.exec(
      trimmed,
    );
  if (zhDress) {
    const prompt = (zhDress[1] ?? "").trim();
    return { tab: "generate", prompt, editMode: true, autoGenerate: prompt.length > 0 };
  }

  // Chinese new-character triggers
  const zhCreate =
    /^(?:换个形象|更换形象|换一个形象|换形象|生成形象|新形象|定制形象)(?:\s*[:：]\s*|\s+)?([\s\S]*)$/.exec(
      trimmed,
    );
  if (zhCreate) {
    const prompt = (zhCreate[1] ?? "").trim();
    return {
      tab: prompt.length > 0 ? "generate" : "presets",
      prompt,
      editMode: false,
      autoGenerate: prompt.length > 0,
    };
  }

  // English triggers: require exact phrase or explicit colon to avoid false positives on code prompts
  const enDress = /^(?:change outfit|dress up avatar|dress-up avatar)(?:\s*[:：]\s*([\s\S]*))?$/i.exec(
    trimmed,
  );
  if (enDress) {
    const prompt = (enDress[1] ?? "").trim();
    return { tab: "generate", prompt, editMode: true, autoGenerate: prompt.length > 0 };
  }

  const enCreate =
    /^(?:change avatar|new avatar|create avatar|customize avatar)(?:\s*[:：]\s*([\s\S]*))?$/i.exec(
      trimmed,
    );
  if (enCreate) {
    const prompt = (enCreate[1] ?? "").trim();
    return {
      tab: prompt.length > 0 ? "generate" : "presets",
      prompt,
      editMode: false,
      autoGenerate: prompt.length > 0,
    };
  }

  return null;
}

/** Semantic Tailwind border ring class matching each mood in Paper & Ink theme. */
export function moodRingClass(mood: AvatarMood): string {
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

/** Semantic dot background class matching each mood. */
export function moodDotClass(mood: AvatarMood): string {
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
        // Studio headphone band + ear cups + mini glowing laptop badge
        '<path d="M22 44 C22 20 74 20 74 44" fill="none" stroke="#2D2A26" stroke-width="4" stroke-linecap="round"/>' +
        '<rect x="16" y="40" width="8" height="16" rx="4" fill="#D97757" stroke="#2D2A26" stroke-width="2"/>' +
        '<rect x="72" y="40" width="8" height="16" rx="4" fill="#D97757" stroke="#2D2A26" stroke-width="2"/>' +
        '<rect x="58" y="64" width="28" height="20" rx="4" fill="#232220" stroke="#F4EFE6" stroke-width="2"/>' +
        '<path d="M64 72 L69 75 L64 78 M72 78 L79 78" fill="none" stroke="#7ED6A5" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>'
      );
    case "waiting_approval":
      return (
        // Amber attention badge with exclamation mark
        '<circle cx="78" cy="20" r="13" fill="#F2B84B" stroke="#2D2A26" stroke-width="2.2"/>' +
        '<line x1="78" y1="13" x2="78" y2="21" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>' +
        '<circle cx="78" cy="26" r="1.8" fill="#2D2A26"/>'
      );
    case "done":
      return (
        // Golden 4-point star + cheerful confetti dots
        '<path d="M79 9 L81.8 16.2 L89 19 L81.8 21.8 L79 29 L76.2 21.8 L69 19 L76.2 16.2 Z" fill="#F2C14E" stroke="#2D2A26" stroke-width="1.5" stroke-linejoin="round"/>' +
        '<circle cx="19" cy="22" r="3" fill="#5CB88A"/>' +
        '<circle cx="24" cy="14" r="2" fill="#D97757"/>'
      );
    case "error":
      return (
        // Blue sweat drop + small wrench/warning badge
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
    // Antenna / studio spark
    `<line x1="48" y1="22" x2="48" y2="12" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>` +
    `<circle cx="48" cy="11" r="4.5" fill="#F2B84B" stroke="#2D2A26" stroke-width="2"/>` +
    // Round terracotta hood / body
    `<circle cx="48" cy="53" r="28" fill="#D97757" stroke="#2D2A26" stroke-width="2.5"/>` +
    // Cream face inset
    `<ellipse cx="48" cy="54" rx="21" ry="18" fill="#FFF9F0"/>` +
    // Rosy cheeks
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
    // Soft mochi cushion silhouette
    `<path d="M21 62 C20 40 31 28 48 28 C65 28 76 40 75 62 C74 75 64 81 48 81 C32 81 22 75 21 62 Z" fill="#FFFDF7" stroke="#2D2A26" stroke-width="2.5"/>` +
    // Subtle sage scarf
    `<path d="M26 70 Q48 77 70 70" fill="none" stroke="#5EA27C" stroke-width="5.5" stroke-linecap="round"/>` +
    // Cheeks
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
    // Pointed cat ears
    `<polygon points="24,42 29,18 44,32" fill="#2E323A" stroke="#1E2026" stroke-width="2.2" stroke-linejoin="round"/>` +
    `<polygon points="72,42 67,18 52,32" fill="#2E323A" stroke="#1E2026" stroke-width="2.2" stroke-linejoin="round"/>` +
    `<polygon points="28,37 31,24 40,33" fill="#D98B72"/>` +
    `<polygon points="68,37 65,24 56,33" fill="#D98B72"/>` +
    // Cat head
    `<ellipse cx="48" cy="56" rx="27" ry="24" fill="#2E323A" stroke="#1E2026" stroke-width="2.4"/>` +
    // Nose
    `<polygon points="46,59 50,59 48,61.5" fill="#E69A83"/>` +
    // Whiskers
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
