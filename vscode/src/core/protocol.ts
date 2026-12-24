/**
 * The messages between the chat view (webview) and the host, and the shapes the controller keeps.
 * Design: docs/specs/2026-11-04-vscode-extension-design.md, section 6.
 *
 * Both sides import this file. The host checks every message from the webview with
 * `parseWebviewMessage`: a page script can send anything.
 */

import type { SlashCommandInfo } from "./composer.js";
import type { ContextCardView } from "./context-breakdown.js";
import type { AppRef } from "./mcp-app.js";
import {
  MAX_MENTIONS,
  MAX_MENTION_QUERY_CHARS,
  normalizeRelativePath,
  type MentionAttachment,
  type MentionKind,
  type MentionRange,
  type RankedMention,
} from "./mentions.js";
import type { ResultBlockView } from "./tool-blocks.js";
import type { ToolProgressView } from "./tool-progress.js";

export type Status =
  | "stopped"
  | "starting"
  | "ready"
  | "busy"
  | "cancelling"
  | "needs-setup"
  | "error"
  | "no-folder"
  | "untrusted"
  | "unavailable";

/** The values of `zycode.permissionMode`. */
export type PermissionModeName = "ask" | "auto" | "always-approve";

/** Plan mode of the agent: it is on top of a permission mode, and the agent lists it as a mode. */
export const PLAN_MODE = "plan" as const;

/** The modes of the mode menu. */
export type MenuModeName = PermissionModeName | typeof PLAN_MODE;

export function isMenuMode(value: unknown): value is MenuModeName {
  return value === "ask" || value === "auto" || value === "always-approve" || value === PLAN_MODE;
}

/** The modes that the standard `mode` option sets. `always-approve` goes through `pi/yolo_mode_changed`. */
export type StartModeName = "ask" | "auto";

export const ALWAYS_APPROVE = "always-approve" as const;

/** The values of `zycode.chatFont`. */
export type ChatFontName = "zycode" | "editor";

export interface ModeState {
  /** The mode the session is in. It can be `always-approve`, also when `agent.toml` sets it. */
  current: string;
  /** The values the menu offers. Empty when the agent has no `mode` option. `always-approve` is in the list only when it can be chosen. */
  options: { id: string; name: string }[];
}

export interface ModelState {
  current: string;
  options: { id: string; name: string }[];
}

/**
 * The levels of `thinking_level` in agent.toml. An agent knows `max` only from `MAX_LEVEL_SINCE` on
 * (`thinking.ts`): the menu gets the list for the agent that runs, and this type has all of them.
 */
export type ThinkingLevel = "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";

export interface ThinkingLevelOption {
  id: ThinkingLevel;
  name: string;
  description: string;
}

export interface ThinkingState {
  /** The level the running agent uses. Absent when the file cannot be read. */
  current?: ThinkingLevel;
  levels: ThinkingLevelOption[];
  /** Set when the picker is off, with the reason. */
  disabled?: string;
  /** Something the user should know about the file (for example an invalid value). */
  note?: string;
}

/** Why the agent has no model yet, from its `auth_required` answer to `session/new`. */
export type SetupReason = "no-model" | "no-key" | "unknown";

export interface SetupInfo {
  reason: SetupReason;
  /** The variable that has no value (`no-key`). */
  variable?: string;
}

/**
 * What the agent said about the context window, in its ACP `usage_update`
 * (docs/specs/2026-11-13-agent-context-usage.md). The extension counts nothing itself: an agent that
 * sends no `usage_update` leaves this out, and the view then shows no context row.
 */
export interface UsageState {
  /** Tokens that are in the context now. */
  used: number;
  /** Size of the context window in tokens. Absent when the agent did not give a usable size. */
  size?: number;
  /** What the chat has cost, when the agent says so. */
  cost?: { amount: number; currency: string };
}

/** Times that the host measures (the agent sends none). Design: section 7d. */
export interface TurnState {
  /** Milliseconds since the prompt was sent. Present only while a turn runs. */
  elapsedMs?: number;
  /** How long the last turn took. Present when no turn runs and one has ended in this chat. */
  lastMs?: number;
}

export type AvatarRole = "user" | "assistant";

export interface AvatarState {
  user?: string;
  assistant?: string;
}

export interface PendingSteerView {
  id: string;
  text: string;
}

export interface BtwTurnView {
  id: string;
  question: string;
  answer: string;
  thought: string;
  status: "streaming" | "done" | "error" | "cancelled";
  error?: string;
}

export interface BtwState {
  turns: BtwTurnView[];
}

export interface StateMessage {
  type: "state";
  status: Status;
  detail?: string;
  agent?: { version: string; source: "setting" | "bundled" };
  cwd?: string;
  mode?: ModeState;
  model?: string;
  models?: ModelState;
  commands?: SlashCommandInfo[];
  /** The context window, from the agent's `usage_update`. Absent until the agent sends one. */
  usage?: UsageState;
  /** The times of the turn. */
  turn?: TurnState;
  /** The thinking level picker. Absent while the agent is not up. */
  thinking?: ThinkingState;
  /** Set while `status` is `needs-setup`: what is missing. */
  setup?: SetupInfo;
  canRestart: boolean;
  /** `zycode.showThinking`: show the thinking blocks (collapsed). */
  showThinking?: boolean;
  /** `zycode.chatFont`: `zycode` (Inter and OpenMono, the default) or `editor` (the fonts of VS Code). */
  chatFont?: ChatFontName;
  /** Whether the agent advertised `promptCapabilities.image`. Absent before `initialize`. */
  supportsImages?: boolean;
  /** Whether the agent advertised `pi/capabilities.steer`. */
  supportsSteer?: boolean;
  /** Whether the agent advertised `pi/capabilities.btw`. */
  supportsBtw?: boolean;
  /** Whether the agent advertised `pi/capabilities.contextBreakdown` (the detailed usage card). */
  supportsContext?: boolean;
  /** Queued mid-turn steering messages waiting for the next turn boundary. */
  pendingSteers?: PendingSteerView[];
  /** Number of pending permission/trust questions waiting for user input. Omitted when 0. */
  pendingPermissions?: number;
}

export type ToolStatus = "pending" | "in_progress" | "completed" | "failed";

export interface ToolCallView {
  id: string;
  title: string;
  kind: string;
  status: ToolStatus;
  rawInput?: unknown;
  /** The last text block of the latest update. Omitted when live terminal output is present on `terminal`. */
  text?: string;
  terminal?: { output: string; exitCode?: number };
  /** The host can show a diff for this call (`showDiff` with `id`). */
  canDiff?: boolean;
  /** The last progress card of a sub-agent tool (`task`, `swarm`): ACP extension X14. */
  progress?: ToolProgressView;
  /** The last result blocks of the call (`facts`, `table`): ACP extension X15. */
  blocks?: ResultBlockView[];
  /** The call has a page that the user can open: ACP extension X17. */
  app?: AppRef;
}

export interface PermissionOptionView {
  id: string;
  name: string;
  kind: string;
}

export interface PermissionRequestView {
  requestId: string;
  kind: "tool" | "trust";
  toolCallId?: string;
  title: string;
  /** The whole command for `bash`, the path for `read`, `edit` and `write`, else empty. */
  summary: string;
  options: PermissionOptionView[];
  canDiff: boolean;
  /** Why there is no diff, for a `write` or `edit` call that has none. */
  diffNote?: string;
}

export type PermissionOutcome = "selected" | "cancelled";

/** One question of the agent's form question (`ask_user_question`). */
export interface QuestionView {
  /** The key of the answer (`q1`, `q2`, ...). */
  key: string;
  question: string;
  /** A short label of a few words. */
  header: string;
  multiSelect: boolean;
  options: { label: string; description: string }[];
}

export interface QuestionRequestView {
  requestId: string;
  questions: QuestionView[];
}

/** How a form question ended: the user answered or skipped it, or the turn closed it. */
export type QuestionOutcome = "answered" | "skipped" | "cancelled";

export interface QuestionDone {
  outcome: QuestionOutcome;
  /** The answers by key, when the user answered. */
  answers?: Record<string, string[]>;
}

export const MAX_IMAGES = 4;
export const MAX_IMAGE_DATA_CHARS = 7_000_000;
export const ALLOWED_IMAGE_MIMES = ["image/png", "image/jpeg", "image/gif", "image/webp"] as const;
export type ImageMimeType = (typeof ALLOWED_IMAGE_MIMES)[number];

export interface ImageAttachment {
  mimeType: ImageMimeType;
  data: string;
  name?: string;
}

export type NoticeActionId = "runSetup" | "openGuide" | "openAgentConfig" | "openLog" | "saveAll";

export interface NoticeAction {
  id: NoticeActionId;
  label: string;
}

export type TranscriptItem =
  | { type: "user"; id: string; text: string; steered?: boolean }
  | { type: "agent"; id: string; text: string; thought: string; thoughtMs?: number; thoughtActive?: boolean }
  | { type: "tool"; toolCall: ToolCallView }
  | { type: "permission"; request: PermissionRequestView; done?: { outcome: PermissionOutcome; optionId?: string } }
  | { type: "question"; request: QuestionRequestView; done?: QuestionDone }
  | { type: "notice"; level: NoticeLevel; text: string; actions?: NoticeAction[] }
  | { type: "context"; id: string; card: ContextCardView };

export type NoticeLevel = "info" | "warning" | "error";

export type HostMessage =
  | StateMessage
  | { type: "reset"; transcript: TranscriptItem[] }
  | { type: "userMessage"; id: string; text: string; steered?: boolean }
  | { type: "agentText"; messageId: string; text: string }
  | { type: "agentThought"; messageId: string; text: string }
  | { type: "agentThoughtEnd"; messageId: string; durationMs: number }
  | { type: "avatars"; avatars: AvatarState }
  | { type: "toolCall"; toolCall: ToolCallView }
  | { type: "toolCallOutput"; id: string; delta: string; status: ToolStatus }
  | ({ type: "permission" } & PermissionRequestView)
  | { type: "permissionDone"; requestId: string; outcome: PermissionOutcome; optionId?: string }
  | ({ type: "question" } & QuestionRequestView)
  | ({ type: "questionDone"; requestId: string } & QuestionDone)
  | { type: "notice"; level: NoticeLevel; text: string; actions?: NoticeAction[] }
  | { type: "turnEnd"; stopReason: string }
  | { type: "diffState"; toolCallId: string; available: boolean }
  | { type: "mentionResults"; requestId: number; query: string; items: RankedMention[] }
  | { type: "insertMention"; item: MentionAttachment }
  | { type: "restoreDraft"; text: string }
  | { type: "btwState"; btw: BtwState | null }
  | { type: "contextCard"; id: string; card: ContextCardView }
  | { type: "appOpened"; toolCallId: string; url: string; prefersBorder?: boolean }
  | { type: "appClosed"; toolCallId: string; error?: string }
  | { type: "appLinkAnswer"; toolCallId: string; link: number; opened: boolean };

export type WebviewMessage =
  | { type: "ready" }
  | { type: "send"; text: string; mentions?: MentionAttachment[]; images?: ImageAttachment[] }
  | { type: "cancel" }
  | { type: "newChat" }
  | { type: "permissionAnswer"; requestId: string; optionId: string }
  | { type: "questionAnswer"; requestId: string; answers: Record<string, string[]> }
  | { type: "questionSkip"; requestId: string }
  | { type: "showDiff"; toolCallId: string }
  | { type: "setMode"; value: MenuModeName }
  | { type: "setThinking"; value: ThinkingLevel }
  | { type: "setModel"; value: string }
  | { type: "queryMentions"; requestId: number; query: string }
  | { type: "runSetup" }
  | { type: "openGuide" }
  | { type: "openAgentConfig" }
  | { type: "restartAgent" }
  | { type: "openLog" }
  | { type: "saveAll" }
  | { type: "openFile"; path: string; line?: number }
  | { type: "copy"; text: string }
  | { type: "openLink"; url: string }
  | { type: "pickAvatar"; role: AvatarRole }
  | { type: "btwAsk"; text: string }
  | { type: "btwCancel"; btwId: string }
  | { type: "btwClose" }
  | { type: "showContext"; count: "local" | "provider" }
  | { type: "openApp"; toolCallId: string; theme: "light" | "dark" }
  | { type: "closeApp"; toolCallId: string }
  | { type: "appLink"; toolCallId: string; link: number; url: string };

const MAX_PROMPT_CHARS = 200_000;
const MAX_ID_CHARS = 512;
const MAX_URL_CHARS = 4096;
const MAX_IMAGE_NAME_CHARS = 128;
const BASE64_PATTERN = /^[A-Za-z0-9+/=]+$/;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function shortString(value: unknown, max: number): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= max;
}

const MAX_QUESTIONS = 4;
const MAX_ANSWER_VALUES = 8;
const MAX_ANSWER_CHARS = 4000;

/** Answers by question key (`q1`..`q4`): a few short texts each. */
function parseQuestionAnswers(value: unknown): Record<string, string[]> | undefined {
  if (!isRecord(value)) return undefined;
  const entries = Object.entries(value);
  if (entries.length > MAX_QUESTIONS) return undefined;
  const out: Record<string, string[]> = {};
  for (const [key, list] of entries) {
    if (!/^q[1-9]$/.test(key) || !Array.isArray(list) || list.length > MAX_ANSWER_VALUES) return undefined;
    const texts: string[] = [];
    for (const item of list) {
      if (typeof item !== "string" || item.length > MAX_ANSWER_CHARS) return undefined;
      texts.push(item);
    }
    out[key] = texts;
  }
  return out;
}

function parseMentionKind(value: unknown): MentionKind | undefined {
  if (value === "file" || value === "folder" || value === "selection") return value;
  return undefined;
}

function parseMentionRange(value: unknown): MentionRange | undefined {
  if (!isRecord(value)) return undefined;
  const { startLine, endLine } = value;
  if (
    typeof startLine !== "number" ||
    typeof endLine !== "number" ||
    !Number.isSafeInteger(startLine) ||
    !Number.isSafeInteger(endLine) ||
    startLine < 1 ||
    endLine < startLine
  ) {
    return undefined;
  }
  return { startLine, endLine };
}

function parseMentions(value: unknown): MentionAttachment[] | undefined {
  if (!Array.isArray(value) || value.length > MAX_MENTIONS) return undefined;
  const out: MentionAttachment[] = [];
  for (const entry of value) {
    if (!isRecord(entry)) return undefined;
    const kind = parseMentionKind(entry.kind);
    if (!kind || typeof entry.path !== "string") return undefined;
    const path = normalizeRelativePath(entry.path, kind);
    if (!path) return undefined;
    if (kind === "selection") {
      const range = parseMentionRange(entry.range);
      if (!range) return undefined;
      out.push({ kind, path, range });
    } else {
      if (entry.range !== undefined) return undefined;
      out.push({ kind, path });
    }
  }
  return out;
}

function isAllowedImageMime(value: unknown): value is ImageMimeType {
  return typeof value === "string" && (ALLOWED_IMAGE_MIMES as readonly string[]).includes(value);
}

function parseImages(value: unknown): ImageAttachment[] | undefined {
  if (!Array.isArray(value) || value.length > MAX_IMAGES) return undefined;
  const out: ImageAttachment[] = [];
  for (const entry of value) {
    if (!isRecord(entry)) return undefined;
    if (!isAllowedImageMime(entry.mimeType)) return undefined;
    if (
      typeof entry.data !== "string" ||
      entry.data.length === 0 ||
      entry.data.length > MAX_IMAGE_DATA_CHARS ||
      !BASE64_PATTERN.test(entry.data)
    ) {
      return undefined;
    }
    if (entry.name !== undefined) {
      if (!shortString(entry.name, MAX_IMAGE_NAME_CHARS)) return undefined;
      out.push({ mimeType: entry.mimeType, data: entry.data, name: entry.name });
    } else {
      out.push({ mimeType: entry.mimeType, data: entry.data });
    }
  }
  return out;
}

/** The message, if `value` is a well-formed message of the webview. Unknown types give `undefined`. */
export function parseWebviewMessage(value: unknown): WebviewMessage | undefined {
  if (!isRecord(value) || typeof value.type !== "string") return undefined;
  switch (value.type) {
    case "ready":
    case "cancel":
    case "newChat":
    case "runSetup":
    case "openGuide":
    case "openAgentConfig":
    case "restartAgent":
    case "openLog":
    case "saveAll":
      return { type: value.type };
    case "send": {
      if (typeof value.text !== "string" || value.text.length > MAX_PROMPT_CHARS) return undefined;
      let mentions: MentionAttachment[] | undefined;
      if (value.mentions !== undefined) {
        mentions = parseMentions(value.mentions);
        if (!mentions) return undefined;
      }
      let images: ImageAttachment[] | undefined;
      if (value.images !== undefined) {
        images = parseImages(value.images);
        if (!images) return undefined;
      }
      const hasImages = images !== undefined && images.length > 0;
      if (value.text.trim() === "" && !hasImages) return undefined;
      return {
        type: "send",
        text: value.text,
        ...(mentions && mentions.length > 0 ? { mentions } : {}),
        ...(hasImages ? { images } : {}),
      };
    }
    case "permissionAnswer":
      if (!shortString(value.requestId, MAX_ID_CHARS) || !shortString(value.optionId, MAX_ID_CHARS)) {
        return undefined;
      }
      return { type: "permissionAnswer", requestId: value.requestId, optionId: value.optionId };
    case "questionAnswer": {
      if (!shortString(value.requestId, MAX_ID_CHARS)) return undefined;
      const answers = parseQuestionAnswers(value.answers);
      if (!answers) return undefined;
      return { type: "questionAnswer", requestId: value.requestId, answers };
    }
    case "questionSkip":
      if (!shortString(value.requestId, MAX_ID_CHARS)) return undefined;
      return { type: "questionSkip", requestId: value.requestId };
    case "showDiff":
      if (!shortString(value.toolCallId, MAX_ID_CHARS)) return undefined;
      return { type: "showDiff", toolCallId: value.toolCallId };
    case "setMode":
      if (!isMenuMode(value.value)) return undefined;
      return { type: "setMode", value: value.value };
    case "setThinking":
      if (
        value.value !== "off" &&
        value.value !== "minimal" &&
        value.value !== "low" &&
        value.value !== "medium" &&
        value.value !== "high" &&
        value.value !== "xhigh" &&
        value.value !== "max"
      ) {
        return undefined;
      }
      return { type: "setThinking", value: value.value };
    case "setModel":
      if (!shortString(value.value, MAX_ID_CHARS)) return undefined;
      return { type: "setModel", value: value.value };
    case "queryMentions":
      if (
        typeof value.requestId !== "number" ||
        !Number.isSafeInteger(value.requestId) ||
        value.requestId < 0 ||
        typeof value.query !== "string" ||
        value.query.length > MAX_MENTION_QUERY_CHARS
      ) {
        return undefined;
      }
      return { type: "queryMentions", requestId: value.requestId, query: value.query };
    case "openFile": {
      if (typeof value.path !== "string") return undefined;
      const normalized = normalizeRelativePath(value.path, "file");
      if (!normalized) return undefined;
      if (value.line !== undefined) {
        if (typeof value.line !== "number" || !Number.isSafeInteger(value.line) || value.line < 1) {
          return undefined;
        }
        return { type: "openFile", path: normalized, line: value.line };
      }
      return { type: "openFile", path: normalized };
    }
    case "copy":
      if (!shortString(value.text, MAX_PROMPT_CHARS)) return undefined;
      return { type: "copy", text: value.text };
    case "openLink":
      if (!shortString(value.url, MAX_URL_CHARS)) return undefined;
      return { type: "openLink", url: value.url };
    case "pickAvatar":
      if (value.role !== "user" && value.role !== "assistant") return undefined;
      return { type: "pickAvatar", role: value.role };
    case "btwClose":
      return { type: "btwClose" };
    case "btwCancel":
      if (!shortString(value.btwId, MAX_ID_CHARS)) return undefined;
      return { type: "btwCancel", btwId: value.btwId };
    case "btwAsk":
      if (typeof value.text !== "string" || value.text.length > MAX_PROMPT_CHARS || value.text.trim() === "") {
        return undefined;
      }
      return { type: "btwAsk", text: value.text };
    case "showContext":
      if (value.count !== undefined && value.count !== "local" && value.count !== "provider") return undefined;
      return { type: "showContext", count: value.count === "provider" ? "provider" : "local" };
    case "openApp":
      if (!shortString(value.toolCallId, MAX_ID_CHARS)) return undefined;
      return { type: "openApp", toolCallId: value.toolCallId, theme: value.theme === "light" ? "light" : "dark" };
    case "closeApp":
      if (!shortString(value.toolCallId, MAX_ID_CHARS)) return undefined;
      return { type: "closeApp", toolCallId: value.toolCallId };
    case "appLink":
      if (
        !shortString(value.toolCallId, MAX_ID_CHARS) ||
        typeof value.link !== "number" ||
        !Number.isSafeInteger(value.link) ||
        !shortString(value.url, MAX_URL_CHARS)
      ) {
        return undefined;
      }
      return { type: "appLink", toolCallId: value.toolCallId, link: value.link, url: value.url };
    default:
      return undefined;
  }
}

/** A link the host may open for the webview: `http`, `https` or `mailto`, and nothing else. */
export function isSafeLink(url: string): boolean {
  try {
    const parsed = new URL(url);
    return parsed.protocol === "http:" || parsed.protocol === "https:" || parsed.protocol === "mailto:";
  } catch {
    return false;
  }
}
