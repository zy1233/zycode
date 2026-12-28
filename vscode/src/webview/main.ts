import {
  buildCommandCatalog,
  canRunClientCommandInStatus,
  detectComposerTrigger,
  mentionReplaceEnd,
  rankCommands,
  resolveClientSlashCommand,
  slashArgOptions,
  type ComposerCommand,
  type ComposerTrigger,
  type SlashArgCommand,
  type SlashArgOption,
} from "../core/composer.js";
import { CONTEXT_GRID_COLUMNS, contextCellTooltip, type ContextCardView } from "../core/context-breakdown.js";
import { toolCopyText } from "../core/copy.js";
import { parseMarkdown } from "../core/markdown.js";
import { MarkdownStream } from "../core/markdownStream.js";
import {
  MAX_MENTIONS,
  containsMentionToken,
  formatMentionToken,
  mentionKey,
  mentionLabel,
  normalizeRelativePath,
  removeMentionToken,
  type MentionAttachment,
  type RankedMention,
} from "../core/mentions.js";
import {
  isMenuMode,
  ALLOWED_IMAGE_MIMES,
  MAX_IMAGES,
  MAX_IMAGE_DATA_CHARS,
  type AvatarState,
  type BtwState,
  type BtwTurnView,
  type HostMessage,
  type ImageAttachment,
  type ImageMimeType,
  type NoticeAction,
  type PermissionRequestView,
  type QuestionDone,
  type QuestionRequestView,
  type StateMessage,
  type ToolCallView,
  type ToolStatus,
  type TranscriptItem,
  type WebviewMessage,
} from "../core/protocol.js";
import { autoModeNoticeTitle, describeContext, folderName, formatCost, formatDuration } from "../core/status-row.js";
import { throttle, type Scheduler, type Throttled } from "../core/throttle.js";
import { replaceIuiBlocksWithSnapshots } from "../core/intelligent-ui.js";
import { pageKey, parsePageMessage } from "../core/mcp-app.js";
import { checklistMark, type ResultBlockView } from "../core/tool-blocks.js";
import { progressRows, progressSummary } from "../core/tool-progress.js";
import { copyButton, el, highlightedText, patchBlocks, renderBlocks } from "./dom.js";
import { createIntelligentUiStore, type IntelligentUiStore } from "./intelligent-ui-dom.js";

interface PersistedWebviewState {
  draft: string;
  attachments: MentionAttachment[];
  images?: ImageAttachment[];
  followTail: boolean;
  scrollTop: number;
  openDetails: Record<string, boolean>;
}

declare function acquireVsCodeApi(): {
  postMessage(message: WebviewMessage): void;
  getState?(): unknown;
  setState?(state: PersistedWebviewState): void;
};

const vscode = acquireVsCodeApi();
const send = (message: WebviewMessage) => vscode.postMessage(message);

const STATUS_TEXT: Record<StateMessage["status"], string> = {
  stopped: "Stopped",
  starting: "Starting the agent",
  ready: "Ready",
  busy: "Working",
  cancelling: "Stopping",
  "needs-setup": "Needs setup",
  error: "Error",
  "no-folder": "No folder open",
  untrusted: "Restricted Mode",
  unavailable: "No agent",
};

const root = document.getElementById("root") as HTMLElement;
const header = el("header", { class: "header" });
const banner = el("section", { class: "banner" });
const transcript = el("main", { class: "transcript", dataset: { testid: "transcript" } });
const copyStatus = el("span", { class: "sr-only", role: "status" });
const inputLabel = el("label", { class: "sr-only", for: "chat-input", text: "Message to zycode" });
const DEFAULT_PLACEHOLDER =
  "Ask zycode (@ to mention, / for commands, or use the @ and / buttons with an input method; Enter to send, Shift+Enter for a new line)";
const input = el("textarea", {
  id: "chat-input",
  class: "input",
  ariaAutocomplete: "list",
});
input.placeholder = DEFAULT_PLACEHOLDER;
input.rows = 3;
const popover = el("div", {
  id: "composer-menu",
  class: "composer-popover",
  hidden: true,
});
popover.tabIndex = -1;
const popoverStatus = el("span", { class: "sr-only", role: "status" });
const pendingSteerBar = el("div", {
  class: "pending-steers",
  role: "status",
  ariaLabel: "Queued steering instructions",
  dataset: { testid: "pending-steers" },
  hidden: true,
});
const chipsBar = el("div", {
  class: "composer-chips",
  role: "list",
  ariaLabel: "References and images",
  hidden: true,
});
const btwCloseButton = el("button", {
  class: "btw-close secondary",
  type: "button",
  text: "×",
  ariaLabel: "Close BTW side chat",
  title: "Close BTW side chat (Esc)",
});
const btwHeader = el(
  "div",
  { class: "btw-head" },
  el(
    "div",
    { class: "btw-title-wrap" },
    el("strong", { class: "btw-title", text: "BTW · Side chat" }),
    el("span", { class: "btw-subtitle", text: "not saved to main chat" }),
  ),
  btwCloseButton,
);
const btwTurnsEl = el("div", { class: "btw-turns" });
const btwInput = el("input", {
  class: "btw-input",
  type: "text",
  ariaLabel: "BTW follow-up question",
});
btwInput.placeholder = "Ask a follow-up in BTW… (Enter to ask, Esc to close)";
const btwAskButton = el("button", {
  class: "secondary btw-ask-btn",
  type: "button",
  text: "Ask",
});
const btwFooter = el("div", { class: "btw-footer" }, btwInput, btwAskButton);
const btwPanel = el(
  "section",
  {
    class: "btw-panel",
    role: "region",
    ariaLabel: "BTW side chat",
    dataset: { testid: "btw-panel" },
    hidden: true,
  },
  btwHeader,
  btwTurnsEl,
  btwFooter,
);
const mentionTriggerButton = el("button", {
  class: "trigger-btn secondary",
  type: "button",
  text: "@",
  ariaLabel: "Mention file, folder, or selection",
  title: "Mention file, folder, or selection (@)",
});
const slashTriggerButton = el("button", {
  class: "trigger-btn secondary",
  type: "button",
  text: "/",
  ariaLabel: "Slash commands",
  title: "Slash commands (/)",
});
const sendButton = el("button", { class: "primary", text: "Send", type: "button" });
const stopButton = el("button", { class: "secondary", text: "Stop", type: "button" });
const jumpBottomButton = el("button", {
  class: "jump-bottom secondary",
  type: "button",
  ariaLabel: "Jump to latest",
  title: "Jump to latest",
  dataset: { label: "↓ Latest" },
});
jumpBottomButton.hidden = true;
const composerBar = el(
  "div",
  { class: "composer-bar" },
  el("div", { class: "composer-triggers" }, mentionTriggerButton, slashTriggerButton),
  el("div", { class: "actions" }, stopButton, sendButton),
);
const composer = el(
  "footer",
  { class: "composer" },
  jumpBottomButton,
  popover,
  popoverStatus,
  pendingSteerBar,
  chipsBar,
  inputLabel,
  input,
  composerBar,
);
const contextTooltipSwatch = el("span", { class: "context-swatch", ariaHidden: true });
const contextTooltipText = el("span", { class: "context-tooltip-text" });
const contextTooltip = el(
  "div",
  {
    id: "context-cell-tooltip",
    class: "context-tooltip",
    role: "tooltip",
    dataset: { testid: "context-tooltip" },
  },
  contextTooltipSwatch,
  contextTooltipText,
);
contextTooltip.setAttribute("popover", "hint");
root.append(header, banner, transcript, btwPanel, composer, contextTooltip);

/**
 * The text of an answer is drawn at most once in this time. A draw reads the whole text again and makes
 * the whole message again, so it costs more as the answer gets longer, and the model sends a new piece
 * many times in a second. The first piece is drawn at once; the pieces after it join into one draw.
 */
const DRAW_INTERVAL_MS = 80;
const scheduler: Scheduler = {
  now: () => performance.now(),
  setTimeout: (callback, ms) => window.setTimeout(callback, ms),
  clearTimeout: (handle) => window.clearTimeout(handle as number),
};

type MessageEntry = {
  id: string;
  root: HTMLElement;
  text: HTMLElement;
  thoughtWrap: HTMLElement;
  thoughtDetails: HTMLDetailsElement;
  thought: HTMLElement;
  thoughtDurationEl: HTMLElement;
  copyBtn: HTMLButtonElement;
  raw: { text: string; thought: string };
  /** The text that `text` shows now. */
  drawn: string;
  /** Keeps the start of `raw.text` that can not change, so that a draw builds only the tail again. */
  stream: MarkdownStream;
  /** The number of child nodes of `text` that show the frozen blocks of `stream`. */
  frozenNodes: number;
  /** The number of `iui` fences inside frozen blocks (keying blocks by fence ordinal, spec Section 6). */
  frozenIuiCount: number;
  /** True once the assistant message has ended (stop, turnEnd, or replay). */
  closed: boolean;
  /** The `closed` value that was last drawn into `text`. */
  drawnClosed: boolean;
  /** Preserves Intelligent UI runtime state and root DOM elements across streaming tail updates. */
  iuiStore: IntelligentUiStore;
  /** The thought text that `thought` shows now. */
  drawnThought: string;
  /** Draws `raw.text` into `text`. */
  draw: Throttled;
  /** Draws `raw.thought` into `thought`. */
  drawThought: Throttled;
  expectedThoughtOpen: boolean;
  thoughtUserToggled: boolean;
  thoughtStreaming: boolean;
  thoughtStartedAt: number | undefined;
  thoughtMs: number | undefined;
  autoNoticeDetails: HTMLDetailsElement | undefined;
  autoNoticeSummary: HTMLElement | undefined;
  expectedAutoNoticeOpen: boolean;
};

type ToolEntry = {
  id: string;
  root: HTMLElement;
  headerLine: HTMLElement;
  badge: HTMLElement;
  titleEl: HTMLElement;
  copyBtn: HTMLButtonElement;
  outputDetails: HTMLDetailsElement;
  outputSummary: HTMLElement;
  outputBody: HTMLElement;
  outputPre: HTMLPreElement;
  outputCopyBtn: HTMLButtonElement;
  diffWrap: HTMLElement;
  diffBtn: HTMLButtonElement;
  openBtn: HTMLButtonElement;
  openFilePath: string | undefined;
  call: ToolCallView;
  /** The card of a sub-agent tool (X14), above the output; only in the page while there is one. */
  progressEl: HTMLElement;
  /** The page of an MCP tool (X17), under the output; only in the page while the call has one. */
  appEl: HTMLElement;
  appBtn: HTMLButtonElement;
  appError: HTMLElement;
  appFrame: HTMLIFrameElement | undefined;
  drawnProgress: string;
  drawnOutput: string;
  drawOutput: Throttled;
  userToggled: boolean;
  expectedOpen: boolean;
};

const MAX_PERSISTED_OPEN_DETAILS = 500;

let state: StateMessage = { type: "state", status: "stopped", canRestart: true };
let btwState: BtwState | null = null;
let avatars: AvatarState = {};
let thoughtClockTimer: number | undefined;
const messageEls = new Map<string, MessageEntry>();
const toolEntries = new Map<string, ToolEntry>();
const permissionEls = new Map<string, HTMLElement>();
const permissionViews = new Map<string, PermissionRequestView>();
const questionEls = new Map<string, HTMLElement>();
const questionViews = new Map<string, QuestionRequestView>();
/** The answers that the user is putting together on an open question card, by request and key. */
const questionDrafts = new Map<string, Record<string, { picked: string[]; other: string }>>();
let followTail = true;
let awaitingInitialReset = true;
const openDetails = new Map<string, boolean>();
let pendingScrollRestore: { followTail: boolean; scrollTop: number } | undefined;

type MenuItem =
  | { kind: "slash"; command: ComposerCommand; nameMatches?: number[] }
  | { kind: "slash-arg"; command: SlashArgCommand; option: SlashArgOption; labelMatches?: number[] }
  | { kind: "mention"; item: RankedMention };

const MENTION_LOADING_TIMEOUT_MS = 1000;

let activeTrigger: ComposerTrigger | undefined;
let menuItems: MenuItem[] = [];
let activeIndex = 0;
let menuOpen = false;
let mentionLoading = false;
let dismissedKey: string | undefined;
let mentionSeq = 0;
let mentionTimer: number | undefined;
let mentionLoadingTimer: number | undefined;
let attachments: MentionAttachment[] = [];
let imageAttachments: ImageAttachment[] = [];

const MAX_HISTORY = 50;
const sentHistory: string[] = [];
let historyIndex = -1;
let historyDraft: { text: string; attachments: MentionAttachment[] } | undefined;
let historyEdited = false;

function cloneAttachments(items: readonly MentionAttachment[]): MentionAttachment[] {
  return items.map((item) => (item.range ? { ...item, range: { ...item.range } } : { ...item }));
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function sanitizeAttachments(raw: unknown): MentionAttachment[] {
  if (!Array.isArray(raw)) return [];
  const out: MentionAttachment[] = [];
  const seen = new Set<string>();
  for (const entry of raw) {
    if (!isPlainRecord(entry)) continue;
    const kind = entry.kind;
    if (kind !== "file" && kind !== "folder" && kind !== "selection") continue;
    if (typeof entry.path !== "string") continue;
    const normalized = normalizeRelativePath(entry.path, kind);
    if (!normalized) continue;
    let attachment: MentionAttachment;
    if (kind === "selection") {
      if (!isPlainRecord(entry.range)) continue;
      const { startLine, endLine } = entry.range;
      if (
        typeof startLine !== "number" ||
        typeof endLine !== "number" ||
        !Number.isSafeInteger(startLine) ||
        !Number.isSafeInteger(endLine) ||
        startLine < 1 ||
        endLine < startLine
      ) {
        continue;
      }
      attachment = { kind, path: normalized, range: { startLine, endLine } };
    } else {
      attachment = { kind, path: normalized };
    }
    const key = mentionKey(attachment);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(attachment);
    if (out.length >= MAX_MENTIONS) break;
  }
  return out;
}

function sanitizeImages(raw: unknown): ImageAttachment[] {
  if (!Array.isArray(raw)) return [];
  const out: ImageAttachment[] = [];
  for (const entry of raw) {
    if (!isPlainRecord(entry)) continue;
    if (typeof entry.mimeType !== "string" || !(ALLOWED_IMAGE_MIMES as readonly string[]).includes(entry.mimeType)) {
      continue;
    }
    if (
      typeof entry.data !== "string" ||
      entry.data === "" ||
      entry.data.length > MAX_IMAGE_DATA_CHARS ||
      !/^[A-Za-z0-9+/=]+$/.test(entry.data)
    ) {
      continue;
    }
    const cleanName = typeof entry.name === "string" && entry.name.trim() !== "" ? entry.name.trim().slice(0, 128) : undefined;
    out.push({
      mimeType: entry.mimeType as ImageMimeType,
      data: entry.data,
      ...(cleanName ? { name: cleanName } : {}),
    });
    if (out.length >= MAX_IMAGES) break;
  }
  return out;
}

function loadPersistedState(): PersistedWebviewState | undefined {
  let raw: unknown;
  try {
    raw = vscode.getState?.();
  } catch {
    return undefined;
  }
  if (!isPlainRecord(raw)) return undefined;
  const draft = typeof raw.draft === "string" ? raw.draft.slice(0, 200_000) : "";
  const restoredAttachments = sanitizeAttachments(raw.attachments);
  const restoredImages = sanitizeImages(raw.images);
  const follow = typeof raw.followTail === "boolean" ? raw.followTail : true;
  const scrollTop =
    typeof raw.scrollTop === "number" && Number.isFinite(raw.scrollTop) && raw.scrollTop >= 0 ? raw.scrollTop : 0;
  const details: Record<string, boolean> = {};
  if (isPlainRecord(raw.openDetails)) {
    let count = 0;
    for (const [key, value] of Object.entries(raw.openDetails)) {
      if (typeof value === "boolean") {
        details[key] = value;
        count++;
        if (count >= MAX_PERSISTED_OPEN_DETAILS) break;
      }
    }
  }
  return {
    draft,
    attachments: restoredAttachments,
    images: restoredImages,
    followTail: follow,
    scrollTop,
    openDetails: details,
  };
}

/**
 * `setState` serializes the whole state at each call, and the throttled call runs while the user types.
 * Images beyond this total are not kept, so that a key press costs a few milliseconds at most (4 images of
 * 7,000,000 characters cost 20 to 160 ms).
 */
const IMAGE_STATE_MAX_CHARS = 2_000_000;

function imagesForState(): ImageAttachment[] {
  const kept: ImageAttachment[] = [];
  let total = 0;
  for (const img of imageAttachments) {
    if (total + img.data.length > IMAGE_STATE_MAX_CHARS) continue;
    total += img.data.length;
    kept.push({ ...img });
  }
  return kept;
}

function saveWebviewState(): void {
  try {
    vscode.setState?.({
      draft: input.value,
      attachments: cloneAttachments(attachments),
      images: imagesForState(),
      followTail,
      scrollTop: Math.max(0, transcript.scrollTop),
      openDetails: Object.fromEntries(openDetails),
    });
  } catch {
    // Ignore storage failures in constrained webview environments.
  }
}

const saveStateThrottled = throttle(saveWebviewState, 120, scheduler);

function triggerKey(trigger: ComposerTrigger): string {
  return trigger.kind === "slash-arg"
    ? `${trigger.kind}:${trigger.command}:${trigger.range.start}:${trigger.query}`
    : `${trigger.kind}:${trigger.range.start}:${trigger.query}`;
}

function syncJumpBottom(): void {
  jumpBottomButton.hidden = followTail || menuOpen;
}

transcript.addEventListener("scroll", () => {
  followTail = transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight < 40;
  syncJumpBottom();
  if (!pendingScrollRestore) saveStateThrottled.request();
});

function scrollToEnd(): void {
  if (followTail) transcript.scrollTop = transcript.scrollHeight;
}

jumpBottomButton.addEventListener("click", () => {
  followTail = true;
  syncJumpBottom();
  transcript.scrollTop = transcript.scrollHeight;
  saveWebviewState();
});

const copyTimers = new WeakMap<HTMLElement, number>();
let lastCopyAnnouncement = "";

function legacyCopy(text: string): boolean {
  const field = el("textarea");
  field.value = text;
  field.setAttribute("readonly", "");
  field.style.cssText = "position:fixed;inset-block-start:0;opacity:0";
  document.body.append(field);
  field.select();
  try {
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    field.remove();
  }
}

async function writeClipboard(text: string): Promise<boolean> {
  (window as unknown as { __copied?: string }).__copied = text;
  if (text !== "") send({ type: "copy", text });
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return legacyCopy(text);
  }
}

function reportCopy(target: HTMLElement, ok: boolean): void {
  const prev = copyTimers.get(target);
  if (prev !== undefined) window.clearTimeout(prev);
  target.removeAttribute("data-copied");
  target.removeAttribute("data-failed");
  void target.offsetWidth;
  target.setAttribute(ok ? "data-copied" : "data-failed", "");
  if (target.dataset.label !== undefined && (target.dataset.label !== "" || target.classList.contains("line-copy"))) {
    target.dataset.origLabel ??= target.dataset.label;
    target.dataset.label = ok ? "Copied" : "Copy failed";
  }
  let message = ok ? "Copied" : "Copy failed";
  if (message === lastCopyAnnouncement) message += "\u00A0";
  lastCopyAnnouncement = message;
  copyStatus.textContent = "";
  window.requestAnimationFrame(() => {
    copyStatus.textContent = message;
  });
  const timer = window.setTimeout(() => {
    target.removeAttribute("data-copied");
    target.removeAttribute("data-failed");
    if (target.dataset.origLabel !== undefined) {
      target.dataset.label = target.dataset.origLabel;
      delete target.dataset.origLabel;
    }
    copyStatus.textContent = "";
    copyTimers.delete(target);
  }, 2000);
  copyTimers.set(target, timer);
}

function button(label: string, onClick: () => void, className = "secondary"): HTMLButtonElement {
  const b = el("button", { class: className, text: label, type: "button" });
  b.addEventListener("click", onClick);
  return b;
}

/**
 * The clock of the turn (design section 7d). The host says how long the turn has run each time it sends
 * the state; between two messages this page counts with its own clock. Only this one element changes
 * each time, so a menu that is open stays open.
 */
let clockEl: HTMLElement | undefined;
let clockBase: { ms: number; at: number } | undefined;
let clockTimer: number | undefined;

function tickClock(): void {
  if (!clockEl || !clockBase) return;
  const text = formatDuration(clockBase.ms + (performance.now() - clockBase.at));
  if (clockEl.textContent !== text) clockEl.textContent = text;
}

function stopClock(): void {
  clockEl = undefined;
  clockBase = undefined;
  if (clockTimer !== undefined) {
    window.clearInterval(clockTimer);
    clockTimer = undefined;
  }
}

/** The time of the turn: the clock that runs while the agent works, the time it took when it has ended. */
function renderClock(): HTMLElement | null {
  const turn = state.turn;
  if (turn?.elapsedMs !== undefined) {
    clockBase = { ms: turn.elapsedMs, at: performance.now() };
    clockEl = el("span", { class: "clock", title: "Time since you sent the message", text: formatDuration(turn.elapsedMs) });
    clockTimer ??= window.setInterval(tickClock, 500);
    return clockEl;
  }
  stopClock();
  if (turn?.lastMs !== undefined) {
    return el("span", { class: "clock", title: "How long the last turn took", text: `last turn ${formatDuration(turn.lastMs, true)}` });
  }
  return null;
}

/**
 * The context window, as the agent says it (`usage_update`). There is no row when the agent sends none: the
 * page does not count tokens and does not guess a size.
 */
function renderUsage(): HTMLElement | null {
  const usage = state.usage;
  if (!usage) return null;
  const view = describeContext(usage);
  const row = el("div", { class: `usage ${view.level ?? "plain"}`, title: view.title, dataset: { testid: "usage" } }, el("span", { class: "usage-label", text: "Context" }));
  if (usage.size !== undefined) {
    const meter = el("meter", { class: "usage-meter" });
    meter.min = 0;
    meter.max = usage.size;
    meter.value = Math.min(usage.used, usage.size);
    meter.setAttribute("aria-label", "Context used");
    row.append(meter);
  }
  row.append(el("span", { class: "usage-text", text: [view.short, view.count].filter((part) => part !== "").join(" · ") }));
  if (usage.cost) row.append(el("span", { class: "usage-cost", title: "What this chat has cost, as the agent says", text: formatCost(usage.cost) }));
  if (state.supportsContext) {
    // A click shows the detailed usage card (`pi/session/context`), as `/context` does.
    row.classList.add("clickable");
    row.setAttribute("role", "button");
    row.tabIndex = 0;
    row.title = `${view.title} Click to see the context, part by part.`;
    const open = () => {
      if (canRunClientCommandInStatus({ type: "showContext", count: "local" }, state.status)) {
        send({ type: "showContext", count: "local" });
      }
    };
    row.addEventListener("click", open);
    row.addEventListener("keydown", (event) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        open();
      }
    });
  }
  return row;
}

function renderHeader(): void {
  header.replaceChildren();
  const title = el("div", { class: "title" });
  title.append(el("span", { class: `dot ${state.status}` }), el("strong", { text: "zycode" }), el("span", { class: "status", text: STATUS_TEXT[state.status] }));
  const clock = renderClock();
  if (clock) title.append(clock);
  const alwaysApprove = state.mode?.current === "always-approve";
  root.classList.toggle("always-approve", alwaysApprove);
  document.body.classList.toggle("editor-fonts", state.chatFont === "editor");
  if (alwaysApprove) {
    title.append(
      el("span", {
        class: "warn-chip",
        text: "Always approve: no questions",
        title: "Every tool call runs with no question, bash too. Choose Ask or Auto in the mode menu to turn it off.",
      }),
    );
  }
  const facts: string[] = [];
  if (state.agent) facts.push(`agent ${state.agent.version}${state.agent.source === "setting" ? " (your program)" : ""}`);
  if (state.model) facts.push(state.model);
  if (state.cwd) facts.push(`folder ${folderName(state.cwd)}`);
  const meta = el("div", { class: "meta", text: facts.join(" · "), title: state.cwd ?? "" });
  const controls = el("div", { class: "controls" });
  const mode = state.mode;
  if (mode && mode.options.length > 1) {
    const select = el("select", { title: "Permission mode" });
    for (const option of mode.options) {
      const o = el("option", { text: option.name });
      o.value = option.id;
      select.append(o);
    }
    if (!mode.options.some((o) => o.id === mode.current)) {
      const o = el("option", { text: mode.current });
      o.value = mode.current;
      select.append(o);
    }
    select.value = mode.current;
    select.addEventListener("change", () => {
      const value: unknown = select.value;
      if (isMenuMode(value)) {
        send({ type: "setMode", value });
      }
    });
    controls.append(el("label", { class: "mode" }, "Mode ", select));
  } else if (mode) {
    controls.append(el("span", { class: "mode", text: `Mode: ${mode.current}` }));
  } else if (state.status === "ready" || state.status === "busy") {
    controls.append(el("span", { class: "mode", text: "Mode: set by the agent" }));
  }
  const models = state.models;
  if (models && models.options.length > 1) {
    const select = el("select", { title: "Model", ariaLabel: "Model" });
    for (const option of models.options) {
      const o = el("option", { text: option.name });
      o.value = option.id;
      select.append(o);
    }
    if (!models.options.some((o) => o.id === models.current)) {
      const o = el("option", { text: models.current });
      o.value = models.current;
      select.append(o);
    }
    select.value = models.current;
    select.disabled = state.status !== "ready";
    select.addEventListener("change", () => {
      if (select.value !== "") {
        send({ type: "setModel", value: select.value });
      }
    });
    controls.append(el("label", { class: "mode model-picker" }, "Model ", select));
  }
  const thinking = state.thinking;
  if (thinking) {
    const select = el("select", { title: thinking.disabled ?? "Thinking level" });
    select.setAttribute("aria-label", "Thinking level");
    for (const option of thinking.levels) {
      const o = el("option", { text: option.name, title: option.description });
      o.value = option.id;
      select.append(o);
    }
    if (thinking.current === undefined) {
      const o = el("option", { text: "unknown" });
      o.value = "";
      select.append(o);
      select.value = "";
    } else {
      select.value = thinking.current;
    }
    select.disabled = thinking.disabled !== undefined;
    select.addEventListener("change", () => {
      const value = select.value;
      if (value === "off" || value === "minimal" || value === "low" || value === "medium" || value === "high" || value === "xhigh" || value === "max") {
        send({ type: "setThinking", value });
      }
    });
    const label = el("label", { class: "mode thinking", title: thinking.note ?? thinking.disabled ?? "" }, "Thinking ", select);
    controls.append(label);
  }
  controls.append(
    button("New chat", () => send({ type: "newChat" })),
    button("Restart", () => send({ type: "restartAgent" })),
  );
  header.append(title, meta);
  const usageRow = renderUsage();
  if (usageRow) header.append(usageRow);
  header.append(controls, copyStatus);
}

function renderBanner(): void {
  banner.replaceChildren();
  const status = state.status;
  banner.hidden = status === "ready" || status === "busy" || status === "cancelling" || status === "starting" || status === "stopped";
  if (banner.hidden) return;
  banner.className = `banner ${status === "error" ? "error" : "info"}`;
  if (status === "needs-setup") {
    banner.append(
      el("p", { class: "lead", text: state.detail ?? "zycode needs a model and an API key. Run the setup in a terminal." }),
      el(
        "ol",
        { class: "steps" },
        el("li", { text: "Run the setup. A terminal opens and asks for a provider, a model id and an API key." }),
        el("li", {
          text: "Type the key in that terminal only. It is hidden there and saved in the agent's own folder (local.env, readable by your user only). Never type it in this chat or in the VS Code settings.",
        }),
        el("li", { text: "When the terminal closes, zycode restarts the agent. Then say hello." }),
      ),
      el(
        "div",
        { class: "actions left" },
        button("Run setup", () => send({ type: "runSetup" }), "primary"),
        button("Open the guide", () => send({ type: "openGuide" })),
      ),
    );
  } else if (status === "error") {
    banner.append(
      el("pre", { class: "detail", text: state.detail ?? "The agent stopped." }),
      el("div", { class: "actions" }, button("Restart agent", () => send({ type: "restartAgent" }), "primary"), button("Show log", () => send({ type: "openLog" }))),
    );
  } else {
    banner.append(el("p", { text: state.detail ?? STATUS_TEXT[status] }));
    if (status === "unavailable") banner.append(button("Show log", () => send({ type: "openLog" })));
  }
}

const BTW_INPUT_RE = /^\s*\/btw(?:\s|$)/i;

function isBtwInput(text: string): boolean {
  return BTW_INPUT_RE.test(text);
}

function canSubmitNow(): boolean {
  if (state.status === "ready") return true;
  if (state.status === "busy") {
    return state.supportsSteer === true || isBtwInput(input.value);
  }
  return false;
}

function syncSendButton(): void {
  const busy = state.status === "busy";
  const btw = isBtwInput(input.value);
  sendButton.disabled = !canSubmitNow();
  if (busy && state.supportsSteer === true && !btw) {
    sendButton.textContent = "Steer";
    sendButton.title = "Queue a steering instruction for the next turn boundary";
  } else {
    sendButton.textContent = "Send";
    sendButton.title = "";
  }
}

function renderPendingSteers(): void {
  const items = state.pendingSteers ?? [];
  pendingSteerBar.replaceChildren();
  pendingSteerBar.hidden = items.length === 0;
  if (items.length === 0) return;
  pendingSteerBar.append(
    el("span", { class: "pending-steer-label", text: items.length === 1 ? "Queued steer" : `Queued steers (${items.length})` }),
  );
  const list = el("div", { class: "pending-steer-list" });
  for (const item of items) {
    list.append(el("div", { class: "pending-steer-item", text: item.text, title: item.text }));
  }
  pendingSteerBar.append(list);
}

interface BtwTurnDom {
  article: HTMLElement;
  stopBtn: HTMLButtonElement;
  copyBtn: HTMLButtonElement;
  thoughtDetails: HTMLElement;
  thoughtBody: HTMLElement;
  answerEl: HTMLElement;
  errorEl: HTMLElement;
  renderedAnswer: string;
  renderedThought: string;
  renderedStatus: BtwTurnView["status"] | "";
  renderedError: string;
  renderedShowThinking: boolean;
}

const btwTurnNodes = new Map<string, BtwTurnDom>();

function createBtwTurnDom(turn: BtwTurnView): BtwTurnDom {
  const stopBtn = button("Stop", () => send({ type: "btwCancel", btwId: turn.id }), "secondary btw-stop-btn");
  const copyBtn = copyButton(turn.answer, "Copy BTW answer", "btw-copy", "Copy");
  const headActions = el("div", { class: "btw-turn-actions" }, stopBtn, copyBtn);
  const qRow = el("div", { class: "btw-q-row" }, el("div", { class: "btw-q", text: turn.question }), headActions);
  const thoughtBody = el("div", { class: "thought-body" });
  const thoughtDetails = el("details", { class: "thought btw-thought" }, el("summary", { text: "Thinking" }), thoughtBody);
  const answerEl = el("div", { class: "btw-a body" });
  answerEl.setAttribute("aria-live", "polite");
  const errorEl = el("div", { class: "btw-error" });
  const article = el(
    "article",
    { class: `btw-turn ${turn.status}`, dataset: { btwId: turn.id } },
    qRow,
    thoughtDetails,
    answerEl,
    errorEl,
  );
  return {
    article,
    stopBtn,
    copyBtn,
    thoughtDetails,
    thoughtBody,
    answerEl,
    errorEl,
    renderedAnswer: "\0",
    renderedThought: "\0",
    renderedStatus: "",
    renderedError: "\0",
    renderedShowThinking: true,
  };
}

function patchBtwTurnDom(dom: BtwTurnDom, turn: BtwTurnView): void {
  const showThinking = state.showThinking !== false;
  if (dom.renderedStatus !== turn.status) {
    dom.article.className = `btw-turn ${turn.status}`;
    dom.stopBtn.hidden = turn.status !== "streaming";
  }
  const hasAnswer = turn.answer !== "";
  dom.copyBtn.hidden = !hasAnswer;
  if (dom.renderedAnswer !== turn.answer) {
    dom.copyBtn.dataset.copy = turn.answer;
  }
  if (dom.renderedThought !== turn.thought || dom.renderedShowThinking !== showThinking) {
    const showThoughtBox = turn.thought !== "" && showThinking;
    dom.thoughtDetails.hidden = !showThoughtBox;
    if (showThoughtBox && dom.renderedThought !== turn.thought) {
      dom.thoughtBody.textContent = turn.thought;
    }
    dom.renderedThought = turn.thought;
    dom.renderedShowThinking = showThinking;
  }
  if (dom.renderedAnswer !== turn.answer || dom.renderedStatus !== turn.status) {
    if (hasAnswer) {
      fill(dom.answerEl, turn.answer);
    } else if (turn.status === "streaming") {
      dom.answerEl.replaceChildren(el("span", { class: "btw-status-text", text: "Thinking…" }));
    } else if (turn.status === "cancelled") {
      dom.answerEl.replaceChildren(el("span", { class: "btw-status-text", text: "Cancelled." }));
    } else {
      dom.answerEl.replaceChildren();
    }
    dom.renderedAnswer = turn.answer;
  }
  const errText = turn.status === "error" && turn.error ? turn.error : "";
  if (dom.renderedError !== errText) {
    dom.errorEl.hidden = errText === "";
    dom.errorEl.textContent = errText;
    dom.renderedError = errText;
  }
  dom.renderedStatus = turn.status;
}

function renderBtwPanel(): void {
  const open = btwState !== null && btwState.turns.length > 0;
  const wasHidden = btwPanel.hidden;
  const wasNearBottom = wasHidden || btwTurnsEl.scrollHeight - btwTurnsEl.scrollTop - btwTurnsEl.clientHeight <= 40;
  btwPanel.hidden = !open;
  if (!open || !btwState) {
    if (btwTurnNodes.size > 0) {
      btwTurnNodes.clear();
      btwTurnsEl.replaceChildren();
    }
    return;
  }
  const activeIds = new Set(btwState.turns.map((turn) => turn.id));
  for (const [id, dom] of btwTurnNodes) {
    if (!activeIds.has(id)) {
      dom.article.remove();
      btwTurnNodes.delete(id);
    }
  }
  let addedNewTurn = false;
  for (const turn of btwState.turns) {
    let dom = btwTurnNodes.get(turn.id);
    if (!dom) {
      dom = createBtwTurnDom(turn);
      btwTurnNodes.set(turn.id, dom);
      btwTurnsEl.append(dom.article);
      addedNewTurn = true;
    }
    patchBtwTurnDom(dom, turn);
  }
  const canAsk = state.status === "ready" || state.status === "busy";
  btwInput.disabled = !canAsk;
  btwAskButton.disabled = !canAsk;
  if (wasNearBottom || addedNewTurn) {
    btwTurnsEl.scrollTop = btwTurnsEl.scrollHeight;
  }
}

function renderComposer(): void {
  const canType = state.status === "ready" || state.status === "busy";
  input.disabled = !canType;
  mentionTriggerButton.disabled = !canType;
  slashTriggerButton.disabled = !canType;
  if (state.status === "busy") {
    if (state.supportsSteer && state.supportsBtw) {
      input.placeholder = "Steer the agent, or type /btw <question> for a side chat (Enter to send)";
    } else if (state.supportsSteer) {
      input.placeholder = "Steer the agent at the next turn boundary (Enter to send)";
    } else if (state.supportsBtw) {
      input.placeholder = "Type /btw <question> for a side chat while the agent works";
    } else {
      input.placeholder = DEFAULT_PLACEHOLDER;
    }
  } else {
    input.placeholder = DEFAULT_PLACEHOLDER;
  }
  syncSendButton();
  renderPendingSteers();
  stopButton.hidden = state.status !== "busy" && state.status !== "cancelling";
  stopButton.disabled = state.status === "cancelling";
  if (!canType) closePopover();
}

function fillAvatarSlot(slot: HTMLElement, role: "user" | "assistant"): void {
  const src = role === "user" ? avatars.user : avatars.assistant;
  if (src) {
    const img = el("img", { class: "avatar" });
    img.alt = "";
    img.setAttribute("aria-hidden", "true");
    img.addEventListener("error", () => {
      slot.replaceChildren(el("span", { class: `avatar-fallback avatar-fallback-${role}`, ariaHidden: true }));
    });
    img.src = src;
    slot.replaceChildren(img);
  } else {
    slot.replaceChildren(el("span", { class: `avatar-fallback avatar-fallback-${role}`, ariaHidden: true }));
  }
}

function createAvatarEl(role: "user" | "assistant"): HTMLElement {
  const label = role === "user" ? "Change your avatar" : "Change zycode avatar";
  const slot = el("button", {
    class: "avatar-slot",
    type: "button",
    title: label,
    ariaLabel: label,
    dataset: { role },
  });
  // Out of the Tab order: a long chat has one such button on every message. The mouse and the
  // commands "zycode: Choose user avatar" and "zycode: Choose zycode avatar" still change an avatar.
  slot.tabIndex = -1;
  fillAvatarSlot(slot, role);
  return slot;
}

function applyAvatars(next: AvatarState): void {
  avatars = next;
  for (const slot of Array.from(transcript.querySelectorAll<HTMLElement>(".avatar-slot[data-role]"))) {
    const role = slot.dataset.role;
    if (role === "user" || role === "assistant") fillAvatarSlot(slot, role);
  }
}

function setThoughtOpen(entry: MessageEntry, open: boolean): void {
  entry.expectedThoughtOpen = open;
  entry.thoughtDetails.open = open;
}

function syncThoughtVisibilityAndDuration(entry: MessageEntry): void {
  const hideThought = entry.raw.thought === "" || state.showThinking === false;
  entry.thoughtWrap.hidden = hideThought;
  entry.thoughtDetails.hidden = hideThought;
  entry.thoughtDetails.classList.toggle("streaming", entry.thoughtStreaming);
  if (entry.thoughtStreaming && entry.thoughtStartedAt !== undefined) {
    const elapsed = Math.max(0, performance.now() - entry.thoughtStartedAt);
    entry.thoughtMs = elapsed;
    entry.thoughtDurationEl.textContent = `Thinking · ${formatDuration(elapsed)}`;
    entry.thoughtDurationEl.hidden = hideThought;
  } else if (entry.thoughtMs !== undefined) {
    entry.thoughtDurationEl.textContent = `Thought for ${formatDuration(entry.thoughtMs, true)}`;
    entry.thoughtDurationEl.hidden = hideThought;
  } else {
    entry.thoughtDurationEl.textContent = "";
    entry.thoughtDurationEl.hidden = true;
  }
}

function stopThoughtClock(): void {
  if (thoughtClockTimer !== undefined) {
    window.clearInterval(thoughtClockTimer);
    thoughtClockTimer = undefined;
  }
}

function tickThoughtClocks(): void {
  let anyStreaming = false;
  for (const entry of messageEls.values()) {
    if (entry.thoughtStreaming) {
      anyStreaming = true;
      syncThoughtVisibilityAndDuration(entry);
    }
  }
  if (!anyStreaming) stopThoughtClock();
}

function startThoughtStream(entry: MessageEntry, initialElapsedMs = 0): void {
  if (entry.thoughtStreaming) return;
  entry.thoughtStreaming = true;
  entry.thoughtStartedAt = performance.now() - initialElapsedMs;
  entry.thoughtMs = initialElapsedMs;
  if (!entry.thoughtUserToggled) setThoughtOpen(entry, true);
  thoughtClockTimer ??= window.setInterval(tickThoughtClocks, 500);
  syncThoughtVisibilityAndDuration(entry);
}

function finishThoughtStream(entry: MessageEntry, durationMs?: number): void {
  if (!entry.thoughtStreaming && durationMs === undefined) return;
  const finalMs =
    durationMs ??
    (entry.thoughtStartedAt !== undefined ? Math.max(0, performance.now() - entry.thoughtStartedAt) : entry.thoughtMs);
  entry.thoughtStreaming = false;
  entry.thoughtStartedAt = undefined;
  if (finalMs !== undefined) entry.thoughtMs = finalMs;
  if (!entry.thoughtUserToggled) setThoughtOpen(entry, false);
  syncThoughtVisibilityAndDuration(entry);
  if (![...messageEls.values()].some((e) => e.thoughtStreaming)) {
    stopThoughtClock();
  }
}

function finishAllStreamingThoughts(): void {
  for (const entry of messageEls.values()) {
    if (entry.thoughtStreaming) finishThoughtStream(entry);
  }
}

function applyState(next: StateMessage): void {
  state = next;
  if (next.status !== "busy" && next.status !== "cancelling") {
    finishAllStreamingThoughts();
  }
  for (const entry of messageEls.values()) {
    syncThoughtVisibilityAndDuration(entry);
  }
  renderHeader();
  renderBanner();
  renderComposer();
  if (btwState) renderBtwPanel();
  if (menuOpen && (activeTrigger?.kind === "slash" || activeTrigger?.kind === "slash-arg")) {
    refreshOpenMenu();
  }
}

function fill(node: HTMLElement, text: string): void {
  node.replaceChildren(...renderBlocks(parseMarkdown(text)));
}

function addUser(id: string, text: string, steered?: boolean): void {
  const authorParts: Node[] = [createAvatarEl("user"), el("div", { class: "who", text: "You" })];
  if (steered) {
    authorParts.push(el("span", { class: "badge steered", text: "Steered" }));
  }
  const author = el("div", { class: "msg-author" }, ...authorParts);
  const head = el("div", { class: "msg-head" }, author, copyButton(text, "Copy message", "msg-copy", "Copy"));
  transcript.append(el("article", { class: steered ? "msg user steered" : "msg user" }, head, el("div", { class: "body", text })));
  messageEls.delete(id);
}

function syncMessageCopyText(entry: MessageEntry): void {
  const text = entry.raw.text;
  entry.copyBtn.hidden = text === "";
  if (text === "") {
    entry.copyBtn.dataset.copy = "";
    return;
  }
  entry.copyBtn.dataset.copy =
    entry.iuiStore.entries.size > 0
      ? replaceIuiBlocksWithSnapshots(text, (ord) => entry.iuiStore.entries.get(ord)?.runtime.snapshot())
      : text;
}

function drawText(entry: MessageEntry): void {
  if (entry.drawn === entry.raw.text && entry.drawnClosed === entry.closed) return;
  entry.drawn = entry.raw.text;
  entry.drawnClosed = entry.closed;
  // chat.css wraps the last blocks of a growing answer without looking ahead.
  entry.text.classList.toggle("streaming", !entry.closed);
  // Only the tail is built again. Frozen nodes stay, and Intelligent UI root elements stay in place
  // in the document so a dragged slider is never detached while text streams in (spec Section 8.2.2).
  const update = entry.stream.update(entry.raw.text);
  if (update.reset) {
    entry.frozenNodes = 0;
    entry.frozenIuiCount = 0;
  }
  const ordinal = { count: entry.frozenIuiCount };
  const { prefixNodes, prefixIuiCount } = patchBlocks(
    entry.text,
    entry.frozenNodes,
    [...update.frozen, ...update.tail],
    {
      iuiStore: entry.iuiStore,
      iuiOrdinal: ordinal,
      messageClosed: entry.closed,
    },
    update.frozen.length,
  );
  entry.frozenNodes += prefixNodes;
  entry.frozenIuiCount = prefixIuiCount;
  syncMessageCopyText(entry);
  // A draw that waited changed the height after the message that asked for it was handled.
  scrollToEnd();
}

function drawThoughtText(entry: MessageEntry): void {
  if (entry.drawnThought === entry.raw.thought) return;
  entry.drawnThought = entry.raw.thought;
  entry.thought.textContent = entry.raw.thought;
  scrollToEnd();
}

function agentMessage(id: string): MessageEntry {
  let entry = messageEls.get(id);
  if (!entry) {
    const thought = el("details", { class: "thought" }, el("summary", { text: "Thinking" }));
    const savedOpen = openDetails.get(`thought:${id}`);
    const initialOpen = savedOpen ?? false;
    if (initialOpen) thought.open = true;
    const thoughtBody = el("div", { class: "thought-body" });
    thought.append(thoughtBody);
    thought.hidden = true;
    const thoughtDurationEl = el("div", { class: "thought-duration", hidden: true });
    const thoughtWrap = el("div", { class: "thought-wrap", hidden: true }, thought, thoughtDurationEl);
    const text = el("div", { class: "body" });
    const copyBtn = copyButton("", "Copy message", "msg-copy", "Copy");
    copyBtn.hidden = true;
    const author = el("div", { class: "msg-author" }, createAvatarEl("assistant"), el("div", { class: "who", text: "zycode" }));
    const head = el("div", { class: "msg-head" }, author, copyBtn);
    const rootEl = el("article", { class: "msg agent" }, head, thoughtWrap, text);
    transcript.append(rootEl);
    const created: MessageEntry = {
      id,
      root: rootEl,
      text,
      thoughtWrap,
      thoughtDetails: thought,
      thought: thoughtBody,
      thoughtDurationEl,
      copyBtn,
      raw: { text: "", thought: "" },
      drawn: "",
      stream: new MarkdownStream(),
      frozenNodes: 0,
      frozenIuiCount: 0,
      closed: false,
      drawnClosed: false,
      iuiStore: createIntelligentUiStore(
        () => syncMessageCopyText(created),
        (line) => insertLineIntoComposer(line),
      ),
      drawnThought: "",
      draw: throttle(() => drawText(created), DRAW_INTERVAL_MS, scheduler),
      drawThought: throttle(() => drawThoughtText(created), DRAW_INTERVAL_MS, scheduler),
      expectedThoughtOpen: initialOpen,
      thoughtUserToggled: savedOpen !== undefined,
      thoughtStreaming: false,
      thoughtStartedAt: undefined,
      thoughtMs: undefined,
      autoNoticeDetails: undefined,
      autoNoticeSummary: undefined,
      expectedAutoNoticeOpen: false,
    };
    thought.addEventListener("toggle", () => {
      if (thought.open === created.expectedThoughtOpen) return;
      created.expectedThoughtOpen = thought.open;
      created.thoughtUserToggled = true;
      openDetails.set(`thought:${id}`, thought.open);
      saveWebviewState();
    });
    entry = created;
    messageEls.set(id, entry);
  }
  return entry;
}

function setAgentText(id: string, text: string, thought: string): void {
  const entry = agentMessage(id);
  entry.raw.text = text;
  entry.raw.thought = thought;
  syncMessageCopyText(entry);
  const noticeTitle = thought === "" ? autoModeNoticeTitle(text) : undefined;
  if (noticeTitle !== undefined) {
    entry.root.classList.add("auto-notice-msg");
    if (!entry.autoNoticeDetails) {
      const summary = el("summary", { text: noticeTitle });
      const details = el("details", { class: "auto-notice" }, summary, entry.text);
      const savedOpen = openDetails.get(`auto:${id}`) === true;
      details.open = savedOpen;
      entry.expectedAutoNoticeOpen = savedOpen;
      details.addEventListener("toggle", () => {
        if (details.open === entry.expectedAutoNoticeOpen) return;
        entry.expectedAutoNoticeOpen = details.open;
        openDetails.set(`auto:${id}`, details.open);
        saveWebviewState();
      });
      entry.autoNoticeDetails = details;
      entry.autoNoticeSummary = summary;
      entry.root.append(details);
    } else if (entry.autoNoticeSummary && entry.autoNoticeSummary.textContent !== noticeTitle) {
      entry.autoNoticeSummary.textContent = noticeTitle;
    }
  } else if (entry.autoNoticeDetails) {
    entry.root.classList.remove("auto-notice-msg");
    entry.root.append(entry.text);
    entry.autoNoticeDetails.remove();
    entry.autoNoticeDetails = undefined;
    entry.autoNoticeSummary = undefined;
    entry.expectedAutoNoticeOpen = false;
  }
  entry.draw.request();
  syncThoughtVisibilityAndDuration(entry);
  if (text !== "" && entry.drawnThought !== thought) {
    entry.drawThought.cancel();
    drawThoughtText(entry);
  } else {
    entry.drawThought.request();
  }
}

/**
 * Draws the card of a sub-agent tool (`task`, `swarm`; ACP extension X14) under the title: one
 * summary line, then the task rows of a swarm or the last step of a task. When the call has result
 * blocks (X15), they show in place of the card (see `resultBlockElement`).
 * Text only, through `textContent`. A call with neither has no element.
 */
function drawToolProgress(entry: ToolEntry): void {
  const blocks = entry.call.blocks ?? [];
  const progress = entry.call.progress;
  const lines = progress ? [progressSummary(progress), ...progressRows(progress)] : [];
  const key = blocks.length > 0 ? JSON.stringify(blocks) : lines.join("\n");
  if (entry.drawnProgress === key) return;
  entry.drawnProgress = key;
  if (blocks.length > 0) {
    entry.progressEl.replaceChildren(...blocks.map(resultBlockElement));
  } else if (lines.length > 0) {
    const [summary, ...rows] = lines;
    entry.progressEl.replaceChildren(
      el("div", { class: "tool-progress-summary", text: summary }),
      ...rows.map((row) => el("div", { class: "tool-progress-row", text: row })),
    );
  } else {
    entry.progressEl.remove();
    return;
  }
  if (!entry.progressEl.isConnected) entry.headerLine.after(entry.progressEl);
}

/** One result block (X15) as elements, with `textContent` only: facts as label/value rows, a
 * table as a `<table>`, files as path rows with the line and the count, a checklist as marked
 * rows. */
function resultBlockElement(block: ResultBlockView): HTMLElement {
  const box = el("div", { class: `tool-block tool-block-${block.kind}` });
  if (block.title !== "") box.append(el("div", { class: "tool-progress-summary", text: block.title }));
  if (block.kind === "facts") {
    for (const item of block.items) {
      box.append(
        el(
          "div",
          { class: "tool-fact" },
          el("span", { class: "tool-fact-label", text: item.label }),
          el("span", { class: "tool-fact-value", text: item.value }),
        ),
      );
    }
    return box;
  }
  if (block.kind === "files") {
    for (const item of block.items) {
      const row = el("div", { class: "tool-file" }, el("span", { class: "tool-file-path", text: item.path }));
      if (item.line !== undefined) row.append(el("span", { class: "tool-file-line", text: `:${item.line}` }));
      if (item.count !== undefined) row.append(el("span", { class: "tool-file-count", text: String(item.count) }));
      box.append(row);
    }
    if (block.more > 0) box.append(el("div", { class: "tool-progress-row", text: `+${block.more} more files` }));
    return box;
  }
  if (block.kind === "checklist") {
    for (const item of block.items) {
      box.append(
        el(
          "div",
          { class: `tool-check tool-check-${item.status || "todo"}` },
          el("span", { class: "tool-check-mark", text: checklistMark(item.status) }),
          el("span", { class: "tool-check-text", text: item.text }),
        ),
      );
    }
    return box;
  }
  const cell = (tag: "th" | "td", text: string, right: boolean) =>
    el(tag, { class: right ? "tool-cell-right" : undefined, text });
  const head = el("tr", {}, ...block.columns.map((c) => cell("th", c.name, c.right)));
  const body = block.rows.map((row) =>
    el("tr", {}, ...block.columns.map((c, i) => cell("td", row[i] ?? "", c.right))),
  );
  box.append(el("table", { class: "tool-table" }, el("thead", {}, head), el("tbody", {}, ...body)));
  if (block.more > 0) box.append(el("div", { class: "tool-progress-row", text: `+${block.more} more rows` }));
  return box;
}

function terminalText(call: ToolCallView): string {
  return call.terminal?.output ?? call.text ?? "";
}

function drawToolOutput(entry: ToolEntry): void {
  const body = terminalText(entry.call);
  if (entry.drawnOutput === body) return;
  entry.drawnOutput = body;
  entry.outputPre.textContent = body;
  entry.outputCopyBtn.dataset.copy = body;
  if (body !== "") {
    if (!entry.outputCopyBtn.isConnected) entry.outputBody.append(entry.outputCopyBtn);
  } else if (entry.outputCopyBtn.isConnected) {
    entry.outputCopyBtn.remove();
  }
  scrollToEnd();
}

function toolFilePath(call: ToolCallView): string | undefined {
  if (!isPlainRecord(call.rawInput) || typeof call.rawInput.path !== "string") return undefined;
  const rawPath = call.rawInput.path;
  const isAbs = rawPath.startsWith("/") || /^[A-Za-z]:[\\/]/.test(rawPath);
  if (isAbs) {
    if (!state.cwd) return undefined;
    const cwdNorm = state.cwd.replace(/\\/g, "/").replace(/\/+/g, "/").replace(/\/+$/, "");
    const pathNorm = rawPath.replace(/\\/g, "/").replace(/\/+/g, "/");
    const prefix = `${cwdNorm}/`;
    const isWinDrive = /^[A-Za-z]:\//.test(prefix);
    const matchesPrefix = isWinDrive
      ? pathNorm.length > prefix.length &&
        pathNorm.slice(0, prefix.length).toLowerCase() === prefix.toLowerCase()
      : pathNorm.startsWith(prefix);
    if (!matchesPrefix) return undefined;
    return normalizeRelativePath(pathNorm.slice(prefix.length), "file");
  }
  return normalizeRelativePath(rawPath, "file");
}

function createToolEntry(call: ToolCallView): ToolEntry {
  const badge = el("span", { class: `badge ${call.status}`, text: call.status.replace("_", " ") });
  const titleEl = el("span", { class: "tool-title", text: call.title });
  const copyBtn = copyButton("", "Copy", "tool-copy", "Copy");
  const headerLine = el("div", { class: "tool-head" }, badge, titleEl);
  const outputSummary = el("summary", { text: "Output" });
  const outputPre = el("pre");
  const outputCopyBtn = copyButton("", "Copy output", "output-copy", "Copy");
  const outputBody = el("div", { class: "tool-output-body" }, outputPre);
  const outputDetails = el("details", { class: "tool-output" }, outputSummary, outputBody);
  const diffBtn = button("Show diff", () => send({ type: "showDiff", toolCallId: call.id }));
  const openBtn = button(
    "Open",
    () => {
      if (entry.openFilePath !== undefined) send({ type: "openFile", path: entry.openFilePath });
    },
    "secondary tool-open-btn",
  );
  const diffWrap = el("div", { class: "actions" });
  const rootEl = el("article", { class: "tool" }, headerLine);

  const savedOpen = openDetails.get(`tool:${call.id}`);
  const expectedOpen = savedOpen ?? false;
  if (savedOpen !== undefined) outputDetails.open = savedOpen;

  const entry: ToolEntry = {
    id: call.id,
    root: rootEl,
    headerLine,
    badge,
    titleEl,
    copyBtn,
    outputDetails,
    outputSummary,
    outputBody,
    outputPre,
    outputCopyBtn,
    diffWrap,
    diffBtn,
    openBtn,
    openFilePath: undefined,
    call,
    progressEl: el("div", { class: "tool-progress" }),
    appEl: el("div", { class: "tool-app" }),
    appBtn: button("Open page", () => toggleApp(entry), "secondary"),
    appError: el("div", { class: "tool-app-error" }),
    appFrame: undefined,
    drawnProgress: "",
    drawnOutput: "",
    drawOutput: throttle(() => drawToolOutput(entry), DRAW_INTERVAL_MS, scheduler),
    userToggled: savedOpen !== undefined,
    expectedOpen,
  };

  outputDetails.addEventListener("toggle", () => {
    if (outputDetails.open === entry.expectedOpen) return;
    entry.expectedOpen = outputDetails.open;
    entry.userToggled = true;
    openDetails.set(`tool:${entry.id}`, outputDetails.open);
    saveWebviewState();
  });

  return entry;
}

// ----- the pages of MCP tools (X17). The frame shows the agent's page on 127.0.0.1, which frames the
// page of the MCP server. Only the agent's page is heard: its origin and its key are checked.

/** `light` or `dark`, from the class that VS Code gives the body. */
function pageTheme(): "light" | "dark" {
  const classes = document.body.classList;
  return classes.contains("vscode-light") || classes.contains("vscode-high-contrast-light") ? "light" : "dark";
}

function toggleApp(entry: ToolEntry): void {
  entry.appError.remove();
  if (entry.appFrame) {
    closeAppFrame(entry);
    send({ type: "closeApp", toolCallId: entry.id });
    return;
  }
  entry.appBtn.disabled = true;
  send({ type: "openApp", toolCallId: entry.id, theme: pageTheme() });
}

function openAppFrame(entry: ToolEntry, url: string, border: boolean): void {
  entry.appBtn.disabled = false;
  if (pageKey(url) === undefined) return;
  closeAppFrame(entry);
  const frame = document.createElement("iframe");
  frame.className = border ? "tool-app-frame bordered" : "tool-app-frame";
  frame.title = `Page of ${entry.call.app?.tool ?? entry.call.title}`;
  // The agent's page has its own policy and puts the page of the server in a sandbox of its own.
  // This one takes away what neither needs: windows, downloads and the address of the view.
  frame.setAttribute("sandbox", "allow-scripts allow-same-origin allow-forms");
  frame.setAttribute("referrerpolicy", "no-referrer");
  frame.src = url;
  entry.appFrame = frame;
  entry.appEl.append(frame);
  entry.appBtn.textContent = "Close page";
  scrollToEnd();
}

function closeAppFrame(entry: ToolEntry, error?: string): void {
  entry.appBtn.disabled = false;
  entry.appFrame?.remove();
  entry.appFrame = undefined;
  entry.appBtn.textContent = "Open page";
  if (error !== undefined) {
    entry.appError.textContent = error;
    entry.appEl.append(entry.appError);
  }
}

/** Tells the agent's page something. The key shows it that this view is the one that opened it. */
function tellPage(entry: ToolEntry, message: Record<string, unknown>): void {
  const url = entry.appFrame?.src ?? "";
  const key = pageKey(url);
  if (key === undefined) return;
  entry.appFrame?.contentWindow?.postMessage({ key, ...message }, new URL(url).origin);
}

/** A message from inside a frame of this view. A page that is not the agent's own is not heard. */
function onFrameMessage(event: MessageEvent<unknown>): void {
  for (const entry of toolEntries.values()) {
    const frame = entry.appFrame;
    if (!frame || event.source !== frame.contentWindow || event.origin !== new URL(frame.src).origin) continue;
    const message = parsePageMessage(event.data, pageKey(frame.src) ?? "");
    if (message?.type === "size") {
      frame.style.height = `${message.height}px`;
      scrollToEnd();
    } else if (message?.type === "open-link") {
      send({ type: "appLink", toolCallId: entry.id, link: message.link, url: message.url });
    }
    return;
  }
}

let shownTheme = pageTheme();
new MutationObserver(() => {
  const theme = pageTheme();
  if (theme === shownTheme) return;
  shownTheme = theme;
  for (const entry of toolEntries.values()) tellPage(entry, { type: "theme", theme });
}).observe(document.body, { attributes: true, attributeFilter: ["class"] });

function syncToolOutputState(entry: ToolEntry, body: string, hasOutput: boolean): void {
  if (hasOutput) {
    const summaryText =
      entry.call.terminal?.exitCode !== undefined ? `Output (exit code ${entry.call.terminal.exitCode})` : "Output";
    if (entry.outputSummary.textContent !== summaryText) entry.outputSummary.textContent = summaryText;
    if (!entry.outputDetails.isConnected) {
      if (entry.diffWrap.isConnected) entry.root.insertBefore(entry.outputDetails, entry.diffWrap);
      else entry.root.append(entry.outputDetails);
    }
    if (!entry.userToggled) {
      const nextOpen = entry.call.status === "failed" || body.length < 400;
      if (entry.outputDetails.open !== nextOpen) {
        entry.expectedOpen = nextOpen;
        entry.outputDetails.open = nextOpen;
      }
    }
  } else if (entry.outputDetails.isConnected) {
    entry.outputDetails.remove();
  }
}

function upsertTool(call: ToolCallView): void {
  let entry = toolEntries.get(call.id);
  if (!entry) {
    entry = createToolEntry(call);
    toolEntries.set(call.id, entry);
    transcript.append(entry.root);
  } else {
    entry.call = call;
  }
  entry.root.dataset.status = call.status;
  entry.root.dataset.kind = call.kind;
  entry.badge.className = `badge ${call.status}`;
  entry.badge.textContent = call.status.replace("_", " ");
  entry.titleEl.textContent = call.title;

  const copyInfo = toolCopyText(call);
  if (copyInfo.text !== "") {
    entry.copyBtn.dataset.copy = copyInfo.text;
    entry.copyBtn.setAttribute("aria-label", copyInfo.label);
    entry.copyBtn.title = copyInfo.label;
    if (!entry.copyBtn.isConnected) entry.headerLine.append(entry.copyBtn);
  } else if (entry.copyBtn.isConnected) {
    entry.copyBtn.remove();
  }

  drawToolProgress(entry);
  const body = terminalText(call);
  const hasOutput = body !== "" || call.terminal?.exitCode !== undefined;
  syncToolOutputState(entry, body, hasOutput);

  const filePath = toolFilePath(call);
  entry.openFilePath = filePath;
  if (filePath !== undefined) {
    entry.openBtn.title = `Open ${filePath}`;
    entry.openBtn.setAttribute("aria-label", `Open ${filePath}`);
    if (!entry.openBtn.isConnected) {
      if (entry.diffBtn.isConnected) entry.diffWrap.insertBefore(entry.openBtn, entry.diffBtn);
      else entry.diffWrap.append(entry.openBtn);
    }
  } else if (entry.openBtn.isConnected) {
    entry.openBtn.remove();
  }
  if (call.canDiff) {
    if (!entry.diffBtn.isConnected) entry.diffWrap.append(entry.diffBtn);
  } else if (entry.diffBtn.isConnected) {
    entry.diffBtn.remove();
  }
  if (call.canDiff || filePath !== undefined) {
    if (!entry.diffWrap.isConnected) entry.root.append(entry.diffWrap);
  } else if (entry.diffWrap.isConnected) {
    entry.diffWrap.remove();
  }

  if (call.app && !entry.appEl.isConnected) {
    entry.appBtn.title = `Page of ${call.app.tool}, from the MCP server ${call.app.server}`;
    entry.appEl.append(entry.appBtn);
    entry.root.append(entry.appEl);
  }

  if (call.status === "completed" || call.status === "failed") {
    entry.drawOutput.cancel();
    drawToolOutput(entry);
  } else {
    entry.drawOutput.request();
  }
}

function appendToolOutput(id: string, delta: string, status: ToolStatus): void {
  const entry = toolEntries.get(id);
  if (!entry) return;
  const nextOutput = (entry.call.terminal?.output ?? entry.call.text ?? "") + delta;
  const nextTerminal = entry.call.terminal
    ? { ...entry.call.terminal, output: nextOutput }
    : { output: nextOutput };
  const nextCall: ToolCallView = {
    ...entry.call,
    status,
    terminal: nextTerminal,
  };
  delete nextCall.text;
  entry.call = nextCall;
  if (entry.root.dataset.status !== status) {
    entry.root.dataset.status = status;
    entry.badge.className = `badge ${status}`;
    entry.badge.textContent = status.replace("_", " ");
  }
  syncToolOutputState(entry, nextOutput, true);
  entry.drawOutput.request();
}

function describeAnswer(done: { outcome: string; optionId?: string }, request: PermissionRequestView): string {
  if (done.outcome !== "selected") return "Cancelled";
  const option = request.options.find((o) => o.id === done.optionId);
  return option ? option.name : (done.optionId ?? "Answered");
}

function renderPermission(request: PermissionRequestView, done?: { outcome: string; optionId?: string }): void {
  permissionViews.set(request.requestId, request);
  const card = permissionEls.get(request.requestId) ?? el("article", { class: "permission" });
  if (!permissionEls.has(request.requestId)) {
    permissionEls.set(request.requestId, card);
    transcript.append(card);
  }
  card.className = `permission ${request.kind}`;
  const parts: Node[] = [el("div", { class: "perm-title", text: request.kind === "trust" ? `Project trust: ${request.title}` : `Allow: ${request.title}` })];
  if (request.kind === "trust") parts.push(el("p", { class: "perm-note", text: request.summary }));
  else if (request.summary !== "") {
    parts.push(
      el("pre", {
        class: "perm-summary",
        text: request.summary,
        title: "Click to copy",
        dataset: { copy: request.summary, label: "Click to copy" },
      }),
    );
  }
  if (request.canDiff && request.toolCallId !== undefined) {
    const toolCallId = request.toolCallId;
    parts.push(el("div", { class: "actions left" }, button("Show diff", () => send({ type: "showDiff", toolCallId }))));
  } else if (request.diffNote) {
    parts.push(el("div", { class: "perm-note", text: request.diffNote }));
  }
  if (done) {
    parts.push(el("div", { class: "perm-done", text: describeAnswer(done, request) }));
  } else {
    const actions = el("div", { class: "actions" });
    for (const option of request.options) {
      const className = option.kind.startsWith("allow") ? "primary" : "secondary";
      actions.append(button(option.name, () => send({ type: "permissionAnswer", requestId: request.requestId, optionId: option.id }), className));
    }
    parts.push(actions);
  }
  card.replaceChildren(...parts);
}

function questionAnswers(request: QuestionRequestView): Record<string, string[]> {
  const draft = questionDrafts.get(request.requestId) ?? {};
  const out: Record<string, string[]> = {};
  for (const q of request.questions) {
    const entry = draft[q.key] ?? { picked: [], other: "" };
    const typed = entry.other.trim();
    // A single choice takes the typed text in place of the option.
    out[q.key] = q.multiSelect ? [...entry.picked, ...(typed ? [typed] : [])] : typed ? [typed] : entry.picked.slice(0, 1);
  }
  return out;
}

function describeQuestionDone(done: QuestionDone, request: QuestionRequestView): string {
  if (done.outcome === "skipped") return "Skipped";
  if (done.outcome === "cancelled") return "Not answered";
  return request.questions
    .map((q) => `${q.header || q.question}: ${(done.answers?.[q.key] ?? []).join(", ") || "-"}`)
    .join(" · ");
}

/** The agent's form question (`ask_user_question`): options to pick, a field for an own answer, Send and Skip. */
function renderQuestion(request: QuestionRequestView, done?: QuestionDone): void {
  questionViews.set(request.requestId, request);
  const card = questionEls.get(request.requestId) ?? el("article", { class: "permission question" });
  if (!questionEls.has(request.requestId)) {
    questionEls.set(request.requestId, card);
    transcript.append(card);
  }
  const parts: Node[] = [el("div", { class: "perm-title", text: "The agent asks" })];
  if (done) {
    questionDrafts.delete(request.requestId);
    for (const q of request.questions) parts.push(el("p", { class: "perm-note", text: q.question }));
    parts.push(el("div", { class: "perm-done", text: describeQuestionDone(done, request) }));
    card.replaceChildren(...parts);
    return;
  }
  const draft = questionDrafts.get(request.requestId) ?? {};
  questionDrafts.set(request.requestId, draft);
  const send_ = button("Send answer", () => send({ type: "questionAnswer", requestId: request.requestId, answers: questionAnswers(request) }), "primary");
  const refresh = (): void => {
    const answers = questionAnswers(request);
    send_.disabled = request.questions.some((q) => (answers[q.key] ?? []).length === 0);
  };
  for (const q of request.questions) {
    const entry = (draft[q.key] ??= { picked: [], other: "" });
    const block = el("div", { class: "question-item" });
    if (q.header) block.append(el("div", { class: "question-header", text: q.header }));
    block.append(el("div", { class: "question-text", text: q.question }));
    if (q.multiSelect) block.append(el("div", { class: "perm-note", text: "Pick one or more." }));
    const options = el("div", { class: "actions left", role: "group", ariaLabel: q.question });
    const optionButtons: HTMLButtonElement[] = [];
    const paint = (): void => {
      optionButtons.forEach((b, i) => {
        const label = q.options[i]?.label ?? "";
        const on = entry.picked.includes(label);
        b.className = on ? "primary" : "secondary";
        b.setAttribute("aria-pressed", on ? "true" : "false");
      });
    };
    for (const option of q.options) {
      const b = button(option.label, () => {
        if (q.multiSelect) {
          entry.picked = entry.picked.includes(option.label)
            ? entry.picked.filter((p) => p !== option.label)
            : [...entry.picked, option.label];
        } else {
          entry.picked = entry.picked[0] === option.label ? [] : [option.label];
          entry.other = "";
          other.value = "";
        }
        paint();
        refresh();
      });
      if (option.description) b.title = option.description;
      optionButtons.push(b);
      options.append(b);
    }
    const other = el("input", { class: "question-other", type: "text", ariaLabel: `Your own answer: ${q.question}` });
    other.placeholder = "Or type your own answer";
    other.value = entry.other;
    other.addEventListener("input", () => {
      entry.other = other.value;
      if (!q.multiSelect && other.value.trim() !== "") entry.picked = [];
      paint();
      refresh();
    });
    paint();
    block.append(options, other);
    parts.push(block);
  }
  refresh();
  parts.push(
    el(
      "div",
      { class: "actions" },
      send_,
      button("Skip", () => send({ type: "questionSkip", requestId: request.requestId })),
    ),
  );
  card.replaceChildren(...parts);
}

const NOTICE_MESSAGE: Record<NoticeAction["id"], WebviewMessage> = {
  runSetup: { type: "runSetup" },
  openGuide: { type: "openGuide" },
  openAgentConfig: { type: "openAgentConfig" },
  openLog: { type: "openLog" },
  saveAll: { type: "saveAll" },
};

function addNotice(level: string, text: string, actions?: NoticeAction[]): HTMLElement {
  const node = el("div", { class: `notice ${level}` }, el("span", { text }));
  if (actions && actions.length > 0) {
    node.append(
      el(
        "div",
        { class: "actions left" },
        ...actions.map((action) => button(action.label, () => send(NOTICE_MESSAGE[action.id]))),
      ),
    );
  }
  transcript.append(node);
  return node;
}

let activeContextCell: HTMLElement | null = null;
let activeContextGrid: HTMLElement | null = null;
let activeContextScrollTop = 0;
let contextTooltipHideTimer: number | undefined;

function cancelContextTooltipHide(): void {
  if (contextTooltipHideTimer !== undefined) {
    window.clearTimeout(contextTooltipHideTimer);
    contextTooltipHideTimer = undefined;
  }
}

function isContextTooltipOpen(): boolean {
  try {
    if (contextTooltip.matches(":popover-open")) return true;
  } catch {
    // Older engines that lack `:popover-open` rely on `.visible`.
  }
  return contextTooltip.classList.contains("visible");
}

function clearContextGridHighlight(): void {
  if (!activeContextGrid) return;
  activeContextGrid.classList.remove("is-hovered-group");
  for (const matched of Array.from(activeContextGrid.querySelectorAll(".context-cell.is-match"))) {
    matched.classList.remove("is-match");
  }
  activeContextGrid = null;
}

function hideContextTooltip(): void {
  cancelContextTooltipHide();
  if (activeContextCell) {
    activeContextCell.removeAttribute("aria-describedby");
    activeContextCell = null;
  }
  clearContextGridHighlight();
  const popoverEl = contextTooltip as HTMLElement & { hidePopover?: () => void };
  if (typeof popoverEl.hidePopover === "function") {
    try {
      if (isContextTooltipOpen()) popoverEl.hidePopover();
    } catch {
      // Ignore if already closed.
    }
  }
  contextTooltip.classList.remove("visible");
  delete contextTooltip.dataset.open;
  delete contextTooltip.dataset.placement;
}

function scheduleHideContextTooltip(): void {
  cancelContextTooltipHide();
  contextTooltipHideTimer = window.setTimeout(() => {
    contextTooltipHideTimer = undefined;
    hideContextTooltip();
  }, 80);
}

function showContextTooltip(cell: HTMLElement): void {
  cancelContextTooltipHide();
  const text = cell.dataset.tooltip;
  if (!text) {
    hideContextTooltip();
    return;
  }
  const kind = cell.dataset.kind ?? "free";
  if (activeContextCell && activeContextCell !== cell) {
    activeContextCell.removeAttribute("aria-describedby");
  }
  activeContextCell = cell;
  activeContextScrollTop = transcript.scrollTop;
  cell.setAttribute("aria-describedby", contextTooltip.id);

  const grid = cell.closest<HTMLElement>(".context-grid");
  if (activeContextGrid && activeContextGrid !== grid) clearContextGridHighlight();
  if (grid) {
    activeContextGrid = grid;
    for (const prev of Array.from(grid.querySelectorAll(".context-cell.is-match"))) prev.classList.remove("is-match");
    if (kind !== "free") {
      grid.classList.add("is-hovered-group");
      for (const sibling of Array.from(grid.querySelectorAll<HTMLElement>(".context-cell"))) {
        if (sibling.dataset.kind === kind) sibling.classList.add("is-match");
      }
    } else {
      grid.classList.remove("is-hovered-group");
    }
  }

  contextTooltipSwatch.className = kind === "free" ? "context-swatch free" : `context-swatch part-${kind}`;
  contextTooltipText.textContent = text;

  const popoverEl = contextTooltip as HTMLElement & { showPopover?: () => void };
  contextTooltip.classList.add("visible");
  contextTooltip.dataset.open = "true";
  if (typeof popoverEl.showPopover === "function") {
    try {
      if (!contextTooltip.matches(":popover-open")) popoverEl.showPopover();
    } catch {
      // Fall back to fixed `.visible` overlay when top-layer popover cannot open.
    }
  }

  const cellRect = cell.getBoundingClientRect();
  const gridRect = grid ? grid.getBoundingClientRect() : cellRect;
  const tipRect = contextTooltip.getBoundingClientRect();
  const pad = 8;
  const gap = 6;
  const vw = window.innerWidth || document.documentElement.clientWidth;
  const vh = window.innerHeight || document.documentElement.clientHeight;
  let left = cellRect.left + cellRect.width / 2 - tipRect.width / 2;
  left = Math.max(pad, Math.min(left, Math.max(pad, vw - tipRect.width - pad)));
  let top = gridRect.top - tipRect.height - gap;
  let placement: "top" | "bottom" = "top";
  if (top < pad) {
    const below = gridRect.bottom + gap;
    if (below + tipRect.height <= vh - pad || vh - below >= gridRect.top) {
      top = below;
      placement = "bottom";
    } else {
      top = pad;
    }
  }
  contextTooltip.style.left = `${Math.round(left)}px`;
  contextTooltip.style.top = `${Math.round(top)}px`;
  contextTooltip.dataset.placement = placement;
}

function contextGridColumns(grid: HTMLElement): number {
  const cols = window.getComputedStyle(grid).gridTemplateColumns.trim().split(/\s+/).filter(Boolean).length;
  return cols > 0 ? cols : CONTEXT_GRID_COLUMNS;
}

transcript.addEventListener("mouseover", (event) => {
  const target = event.target instanceof HTMLElement ? event.target.closest<HTMLElement>(".context-cell") : null;
  if (target) showContextTooltip(target);
});

transcript.addEventListener("mouseout", (event) => {
  const target = event.target instanceof HTMLElement ? event.target.closest<HTMLElement>(".context-cell") : null;
  if (!target) return;
  const related = event.relatedTarget instanceof Node ? event.relatedTarget : null;
  if (related instanceof HTMLElement && related.closest(".context-cell")) return;
  if (related && contextTooltip.contains(related)) return;
  scheduleHideContextTooltip();
});

transcript.addEventListener("focusin", (event) => {
  const target = event.target instanceof HTMLElement ? event.target.closest<HTMLElement>(".context-cell") : null;
  if (target) showContextTooltip(target);
});

transcript.addEventListener("focusout", (event) => {
  const target = event.target instanceof HTMLElement ? event.target.closest<HTMLElement>(".context-cell") : null;
  if (!target) return;
  const related = event.relatedTarget instanceof HTMLElement ? event.relatedTarget.closest<HTMLElement>(".context-cell") : null;
  if (related) return;
  hideContextTooltip();
});

transcript.addEventListener("keydown", (event) => {
  const cell = event.target instanceof HTMLElement ? event.target.closest<HTMLButtonElement>(".context-cell") : null;
  if (!cell) return;
  if (event.key === "Escape") {
    if (isContextTooltipOpen()) {
      event.preventDefault();
      hideContextTooltip();
    }
    return;
  }
  const grid = cell.closest<HTMLElement>(".context-grid");
  if (!grid) return;
  const cells = Array.from(grid.querySelectorAll<HTMLButtonElement>(".context-cell"));
  const current = cells.indexOf(cell);
  if (current < 0) return;
  const cols = contextGridColumns(grid);
  let next = current;
  switch (event.key) {
    case "ArrowRight":
      next = Math.min(cells.length - 1, current + 1);
      break;
    case "ArrowLeft":
      next = Math.max(0, current - 1);
      break;
    case "ArrowDown":
      next = Math.min(cells.length - 1, current + cols);
      break;
    case "ArrowUp":
      next = Math.max(0, current - cols);
      break;
    case "Home":
      next = 0;
      break;
    case "End":
      next = cells.length - 1;
      break;
    default:
      return;
  }
  event.preventDefault();
  if (next === current) return;
  cell.tabIndex = -1;
  const nextCell = cells[next]!;
  nextCell.tabIndex = 0;
  nextCell.focus();
});

transcript.addEventListener("scroll", () => {
  if (activeContextCell && transcript.scrollTop !== activeContextScrollTop) hideContextTooltip();
});

contextTooltip.addEventListener("pointerenter", cancelContextTooltipHide);
contextTooltip.addEventListener("pointerleave", scheduleHideContextTooltip);

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && activeContextCell) hideContextTooltip();
});

/**
 * The detailed usage card (`/context`): a grid of 100 cells, one cell is 1% of the window, coloured by
 * part; a legend row for each part; the stable prefix; how the parts were counted. The host builds the
 * card (`core/context-breakdown.ts`); the page only draws it.
 */
function addContextCard(id: string, card: ContextCardView): HTMLElement {
  const title = card.count === "provider" ? "Context (the provider's count)" : "Context";
  const filled = card.cells.filter((cell) => cell !== null).length;
  const grid = el("div", {
    class: "context-grid",
    role: "group",
    ariaLabel: `${filled} of ${card.cells.length} cells used`,
  });
  const tooltipByKind = new Map<string | null, string>();
  const tooltipFor = (kind: string | null): string => {
    const cached = tooltipByKind.get(kind);
    if (cached !== undefined) return cached;
    const computed = contextCellTooltip(card, kind);
    tooltipByKind.set(kind, computed);
    return computed;
  };
  card.cells.forEach((cell, idx) => {
    const tip = tooltipFor(cell);
    const button = el("button", {
      type: "button",
      class: cell === null ? "context-cell free" : `context-cell part-${cell}`,
      ariaLabel: tip,
      dataset: {
        kind: cell ?? "free",
        tooltip: tip,
        index: String(idx),
      },
    });
    button.tabIndex = idx === 0 ? 0 : -1;
    grid.append(button);
  });
  const legend = el("div", { class: "context-legend", role: "table" });
  for (const row of card.rows) {
    legend.append(
      el(
        "div",
        { class: "context-row", role: "row" },
        el("span", { class: row.kind === "free" ? "context-swatch free" : `context-swatch part-${row.kind}`, ariaHidden: true }),
        el("span", { class: "context-label", role: "cell", text: row.label }),
        el("span", { class: "context-tokens", role: "cell", text: `${row.tokens} tokens` }),
        el("span", { class: "context-share", role: "cell", text: row.share !== undefined ? `(${row.share})` : "" }),
        el("span", { class: "context-detail", role: "cell", text: row.detail ?? "" }),
      ),
    );
  }
  const node = el(
    "div",
    { class: "context-card", dataset: { testid: "context-card", id } },
    el("div", { class: "context-title", text: title }),
    el("div", { class: "context-header", text: card.header }),
    grid,
    legend,
  );
  if (card.files !== undefined && card.files.length > 0) {
    node.append(el("div", { class: "context-note", text: "Project files:" }));
    for (const line of card.files) node.append(el("div", { class: "context-note context-file", text: line }));
    if (card.filesHint) node.append(el("div", { class: "context-note context-files-hint", text: card.filesHint }));
  }
  if (card.prefix) node.append(el("div", { class: "context-note", text: card.prefix }));
  node.append(el("div", { class: "context-note", text: card.counter }));
  transcript.append(node);
  return node;
}

function renderItem(item: TranscriptItem): void {
  switch (item.type) {
    case "user":
      addUser(item.id, item.text, item.steered);
      return;
    case "agent": {
      setAgentText(item.id, item.text, item.thought);
      const entry = messageEls.get(item.id);
      if (entry) {
        if (item.thoughtActive) {
          startThoughtStream(entry, item.thoughtMs ?? 0);
        } else if (item.thoughtMs !== undefined) {
          entry.thoughtMs = item.thoughtMs;
          syncThoughtVisibilityAndDuration(entry);
        }
      }
      return;
    }
    case "tool":
      upsertTool(item.toolCall);
      return;
    case "permission":
      renderPermission(item.request, item.done);
      return;
    case "question":
      renderQuestion(item.request, item.done);
      return;
    case "notice":
      addNotice(item.level, item.text, item.actions);
      return;
    case "context":
      addContextCard(item.id, item.card);
      return;
  }
}

function resetTranscript(items: TranscriptItem[]): void {
  const isInitial = awaitingInitialReset;
  awaitingInitialReset = false;
  stopThoughtClock();
  hideContextTooltip();
  transcript.replaceChildren();
  for (const entry of messageEls.values()) {
    entry.draw.cancel();
    entry.drawThought.cancel();
  }
  for (const tool of toolEntries.values()) tool.drawOutput.cancel();
  messageEls.clear();
  toolEntries.clear();
  permissionEls.clear();
  permissionViews.clear();
  questionEls.clear();
  questionViews.clear();
  questionDrafts.clear();
  closePopover();
  if (!isInitial) {
    attachments = [];
    imageAttachments = [];
    imageStateNotice = undefined;
    renderChips();
    openDetails.clear();
    pendingScrollRestore = undefined;
    followTail = true;
  } else {
    const validDetailKeys = new Set<string>();
    for (const item of items) {
      if (item.type === "agent") {
        validDetailKeys.add(`thought:${item.id}`);
        validDetailKeys.add(`auto:${item.id}`);
      } else if (item.type === "tool") {
        validDetailKeys.add(`tool:${item.toolCall.id}`);
      }
    }
    for (const key of [...openDetails.keys()]) {
      if (!validDetailKeys.has(key)) openDetails.delete(key);
    }
  }
  let lastAgentId: string | undefined;
  for (const item of items) {
    if (item.type === "agent") lastAgentId = item.id;
  }
  for (const item of items) renderItem(item);
  for (const entry of messageEls.values()) {
    if (state.status !== "busy" || entry.id !== lastAgentId) {
      entry.closed = true;
      entry.draw.cancel();
      drawText(entry);
    }
  }
  if (isInitial && pendingScrollRestore) {
    const restore = pendingScrollRestore;
    pendingScrollRestore = undefined;
    if (!restore.followTail && items.length > 0) {
      followTail = false;
      transcript.scrollTop = restore.scrollTop;
    } else {
      followTail = true;
    }
    syncJumpBottom();
    if (followTail) scrollToEnd();
  } else {
    followTail = true;
    syncJumpBottom();
    scrollToEnd();
  }
  saveWebviewState();
}

function onHostMessage(message: HostMessage): void {
  switch (message.type) {
    case "state":
      applyState(message);
      return;
    case "reset":
      resetTranscript(message.transcript);
      return;
    case "userMessage":
      addUser(message.id, message.text, message.steered);
      break;
    case "agentText":
    case "agentThought": {
      const entry = agentMessage(message.messageId);
      if (message.type === "agentText") entry.closed = false;
      const text = message.type === "agentText" ? entry.raw.text + message.text : entry.raw.text;
      const thought = message.type === "agentThought" ? entry.raw.thought + message.text : entry.raw.thought;
      if (message.type === "agentText" && entry.thoughtStreaming) {
        finishThoughtStream(entry);
      }
      setAgentText(message.messageId, text, thought);
      if (message.type === "agentThought" && state.status === "busy" && entry.raw.text === "") {
        startThoughtStream(entry, 0);
      }
      break;
    }
    case "agentThoughtEnd": {
      const entry = messageEls.get(message.messageId);
      if (entry) finishThoughtStream(entry, message.durationMs);
      break;
    }
    case "avatars":
      applyAvatars(message.avatars);
      return;
    case "toolCall":
      finishAllStreamingThoughts();
      upsertTool(message.toolCall);
      break;
    case "toolCallOutput":
      appendToolOutput(message.id, message.delta, message.status);
      break;
    case "permission":
      renderPermission(message);
      break;
    case "question":
      renderQuestion(message);
      break;
    case "questionDone": {
      const request = questionViews.get(message.requestId);
      if (request) {
        renderQuestion(request, message.answers === undefined ? { outcome: message.outcome } : { outcome: message.outcome, answers: message.answers });
      }
      break;
    }
    case "permissionDone": {
      const request = permissionViews.get(message.requestId);
      if (request) {
        renderPermission(request, message.optionId === undefined ? { outcome: message.outcome } : { outcome: message.outcome, optionId: message.optionId });
      }
      break;
    }
    case "notice":
      addNotice(message.level, message.text, message.actions);
      break;
    case "contextCard":
      addContextCard(message.id, message.card);
      break;
    case "appOpened": {
      const entry = toolEntries.get(message.toolCallId);
      if (entry) openAppFrame(entry, message.url, message.prefersBorder !== false);
      return;
    }
    case "appClosed": {
      const entry = toolEntries.get(message.toolCallId);
      if (entry) closeAppFrame(entry, message.error);
      return;
    }
    case "appLinkAnswer": {
      const entry = toolEntries.get(message.toolCallId);
      if (entry) tellPage(entry, { type: "link-answer", link: message.link, opened: message.opened });
      return;
    }
    case "turnEnd":
      finishAllStreamingThoughts();
      for (const entry of messageEls.values()) {
        entry.closed = true;
        entry.draw.cancel();
        drawText(entry);
        entry.drawThought.cancel();
        drawThoughtText(entry);
      }
      for (const tool of toolEntries.values()) {
        tool.drawOutput.cancel();
        drawToolOutput(tool);
      }
      return;
    case "diffState":
      return;
    case "mentionResults":
      if (message.requestId !== mentionSeq || activeTrigger?.kind !== "mention") return;
      if (message.query !== activeTrigger.query) return;
      clearMentionLoadingTimer();
      mentionLoading = false;
      menuItems = message.items.map((item) => ({ kind: "mention", item }));
      activeIndex = 0;
      renderPopover();
      return;
    case "insertMention": {
      const item = message.item;
      const token = formatMentionToken(item);
      const cursor = input.selectionStart ?? input.value.length;
      const before = input.value.slice(0, cursor);
      const after = input.value.slice(cursor);
      const leadSpace = before.length > 0 && !/\s$/.test(before) ? " " : "";
      const trailSpace = after.startsWith(" ") ? "" : " ";
      const inserted = `${leadSpace}${token}${trailSpace}`;
      input.value = before + inserted + after;
      const nextPos = before.length + inserted.length;
      input.setSelectionRange(nextPos, nextPos);
      addAttachment(item);
      syncSendButton();
      saveWebviewState();
      input.focus();
      return;
    }
    case "restoreDraft": {
      if (message.text.trim() !== "") {
        input.value = input.value.trim() === "" ? message.text : `${message.text}\n${input.value}`;
        input.setSelectionRange(input.value.length, input.value.length);
        syncSendButton();
        saveWebviewState();
      }
      return;
    }
    case "btwState":
      btwState = message.btw;
      renderBtwPanel();
      return;
  }
  scrollToEnd();
}

function clearMentionTimer(): void {
  if (mentionTimer !== undefined) {
    window.clearTimeout(mentionTimer);
    mentionTimer = undefined;
  }
}

function clearMentionLoadingTimer(): void {
  if (mentionLoadingTimer !== undefined) {
    window.clearTimeout(mentionLoadingTimer);
    mentionLoadingTimer = undefined;
  }
}

function startMentionLoading(): void {
  mentionLoading = true;
  clearMentionLoadingTimer();
  mentionLoadingTimer = window.setTimeout(() => {
    mentionLoadingTimer = undefined;
    if (mentionLoading) {
      mentionLoading = false;
      menuItems = [];
      renderPopover();
    }
  }, MENTION_LOADING_TIMEOUT_MS);
}

function syncComboboxAria(): void {
  if (menuOpen && menuItems.length > 0 && activeIndex >= 0 && activeIndex < menuItems.length) {
    input.setAttribute("aria-controls", "composer-listbox");
    input.setAttribute("aria-activedescendant", `composer-opt-${activeIndex}`);
  } else {
    input.removeAttribute("aria-controls");
    input.removeAttribute("aria-activedescendant");
  }
}

function closePopover(): void {
  clearMentionTimer();
  clearMentionLoadingTimer();
  mentionLoading = false;
  activeTrigger = undefined;
  menuItems = [];
  activeIndex = 0;
  menuOpen = false;
  popover.hidden = true;
  popover.replaceChildren();
  popoverStatus.textContent = "";
  syncComboboxAria();
  syncJumpBottom();
}

function syncActiveOption(): void {
  const options = popover.querySelectorAll<HTMLElement>("[role='option']");
  options.forEach((node, index) => {
    const isActive = index === activeIndex;
    node.classList.toggle("active", isActive);
    node.setAttribute("aria-selected", isActive ? "true" : "false");
    if (isActive) {
      node.scrollIntoView?.({ block: "nearest" });
    }
  });
  syncComboboxAria();
}

function renderPopover(): void {
  if (!activeTrigger) {
    closePopover();
    return;
  }
  menuOpen = true;
  popover.hidden = false;
  const stale = activeTrigger.kind === "mention" && mentionLoading && menuItems.length > 0;
  popover.classList.toggle("stale", stale);
  syncJumpBottom();

  const headerText =
    activeTrigger.kind === "slash"
      ? "Commands"
      : activeTrigger.kind === "slash-arg"
        ? `/${activeTrigger.command} options`
        : "References · files, folders, selection";
  const nodes: Node[] = [el("div", { class: "popover-head", ariaHidden: true, text: headerText })];

  if (menuItems.length === 0) {
    const emptyText =
      activeTrigger.kind === "mention"
        ? mentionLoading
          ? "Searching workspace…"
          : "No matching files or folders"
        : activeTrigger.kind === "slash-arg"
          ? `No matching options for /${activeTrigger.command}`
          : "No matching commands";
    nodes.push(el("div", { class: "popover-empty", text: emptyText }));
    popover.replaceChildren(...nodes);
    popoverStatus.textContent = emptyText;
    syncComboboxAria();
    return;
  }

  if (activeIndex >= menuItems.length) activeIndex = menuItems.length - 1;
  if (activeIndex < 0) activeIndex = 0;

  const list = el("div", { id: "composer-listbox", role: "listbox", ariaLabel: headerText });
  if (stale) list.setAttribute("aria-busy", "true");
  menuItems.forEach((entry, index) => {
    const active = index === activeIndex;
    const row = el("div", {
      id: `composer-opt-${index}`,
      class: active ? "popover-item active" : "popover-item",
      role: "option",
      ariaSelected: active ? "true" : "false",
      dataset: { index: String(index) },
    });

    if (entry.kind === "slash") {
      const top = el("div", { class: "popover-main" });
      const title = el("span", { class: "popover-title" }, document.createTextNode("/"), ...highlightedText(entry.command.name, entry.nameMatches));
      top.append(title);
      if (entry.command.argHint) {
        top.append(el("span", { class: "popover-hint", text: entry.command.argHint }));
      }
      top.append(el("span", { class: `popover-badge ${entry.command.source}`, text: entry.command.source === "agent" ? "agent" : "zycode" }));
      row.append(top);
      if (entry.command.description !== "") {
        row.append(el("div", { class: "popover-detail", text: entry.command.description }));
      }
    } else if (entry.kind === "slash-arg") {
      const top = el("div", { class: "popover-main" });
      top.append(el("span", { class: "popover-title" }, ...highlightedText(entry.option.label, entry.labelMatches)));
      if (entry.option.current) {
        top.append(el("span", { class: "popover-badge current", text: "current" }));
      }
      row.append(top);
      if (entry.option.description) {
        row.append(el("div", { class: "popover-detail", text: entry.option.description }));
      }
    } else {
      const item = entry.item;
      const top = el("div", { class: "popover-main" });
      top.append(
        el("span", { class: `mention-icon ${item.kind}`, ariaHidden: true }),
        el("span", { class: "popover-title" }, ...highlightedText(item.label, item.labelMatches)),
      );
      if (item.badge) {
        top.append(
          el("span", {
            class: `popover-badge ${item.badge}`,
            text: item.badge === "secret" ? "may hold secrets" : item.badge,
          }),
        );
      }
      row.append(top);
      if (item.detail !== "") {
        row.append(el("div", { class: "popover-detail" }, ...highlightedText(item.detail, item.detailMatches)));
      }
    }
    list.append(row);
  });
  nodes.push(list);

  popover.replaceChildren(...nodes);
  popoverStatus.textContent = stale
    ? "Searching workspace…"
    : `${menuItems.length} ${menuItems.length === 1 ? "suggestion" : "suggestions"}`;
  syncComboboxAria();
}

function renderChips(): void {
  chipsBar.replaceChildren();
  chipsBar.hidden = attachments.length === 0 && imageAttachments.length === 0;
  for (const att of attachments) {
    const label = mentionLabel(att);
    const title =
      att.kind === "selection" && att.range
        ? `${att.path} (lines ${att.range.startLine}-${att.range.endLine})`
        : att.path;
    const removeBtn = el("button", {
      class: "chip-remove",
      type: "button",
      text: "×",
      ariaLabel: `Remove ${label}`,
      title: `Remove ${label}`,
    });
    removeBtn.addEventListener("click", () => removeAttachment(att));
    const canOpen = att.kind === "file" || att.kind === "selection";
    const labelEl = el("span", {
      class: canOpen ? "chip-label clickable" : "chip-label",
      text: label,
      ...(canOpen ? { role: "button", title: `Open ${title}` } : {}),
    });
    if (canOpen) {
      labelEl.tabIndex = 0;
      const open = () =>
        send({
          type: "openFile",
          path: att.path,
          ...(att.range ? { line: att.range.startLine } : {}),
        });
      labelEl.addEventListener("click", open);
      labelEl.addEventListener("keydown", (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          open();
        }
      });
    }
    chipsBar.append(
      el(
        "div",
        { class: "chip", role: "listitem", title },
        el("span", { class: `mention-icon ${att.kind}`, ariaHidden: true }),
        labelEl,
        removeBtn,
      ),
    );
  }
  imageAttachments.forEach((img, index) => {
    const label = `[Image: ${img.name ?? img.mimeType}]`;
    const removeBtn = el("button", {
      class: "chip-remove",
      type: "button",
      text: "×",
      ariaLabel: `Remove ${label}`,
      title: `Remove ${label}`,
    });
    removeBtn.addEventListener("click", () => {
      imageAttachments.splice(index, 1);
      renderChips();
      saveWebviewState();
      syncImageStateNotice(false);
      input.focus();
    });
    chipsBar.append(
      el(
        "div",
        { class: "chip image-chip", role: "listitem", title: label },
        el("span", { class: "chip-label", text: label }),
        removeBtn,
      ),
    );
  });
}

function addImageAttachment(mimeType: string, base64Data: string, name?: string): void {
  if (input.disabled) return;
  if (state.supportsImages === false) {
    addNotice("warning", "This agent does not support image attachments.");
    scrollToEnd();
    return;
  }
  if (!(ALLOWED_IMAGE_MIMES as readonly string[]).includes(mimeType)) return;
  if (imageAttachments.length >= MAX_IMAGES) {
    addNotice("warning", `At most ${MAX_IMAGES} images can be attached to a message.`);
    scrollToEnd();
    return;
  }
  if (base64Data === "" || base64Data.length > MAX_IMAGE_DATA_CHARS || !/^[A-Za-z0-9+/=]+$/.test(base64Data)) {
    addNotice("warning", "Image is empty or too large (limit 5 MB).");
    scrollToEnd();
    return;
  }
  const cleanName = name && name.trim() !== "" ? name.trim().slice(0, 128) : undefined;
  imageAttachments.push({
    mimeType: mimeType as ImageMimeType,
    data: base64Data,
    ...(cleanName ? { name: cleanName } : {}),
  });
  renderChips();
  saveWebviewState();
  syncImageStateNotice(true);
}

let imageStateNotice: HTMLElement | undefined;

function syncImageStateNotice(announce: boolean): void {
  const allKept = imagesForState().length === imageAttachments.length;
  if (allKept || announce) {
    imageStateNotice?.remove();
    imageStateNotice = undefined;
  }
  if (allKept || !announce) return;
  imageStateNotice = addNotice(
    "info",
    "Large images are not kept when this view reloads. Send the message first, or attach the image again after a reload.",
  );
  scrollToEnd();
}

function readImageFile(file: File): void {
  if (!(ALLOWED_IMAGE_MIMES as readonly string[]).includes(file.type)) return;
  const reader = new FileReader();
  reader.addEventListener("load", () => {
    if (typeof reader.result !== "string") return;
    const comma = reader.result.indexOf(",");
    if (comma < 0) return;
    addImageAttachment(file.type, reader.result.slice(comma + 1), file.name);
  });
  reader.readAsDataURL(file);
}

function addAttachment(attachment: MentionAttachment): void {
  const key = mentionKey(attachment);
  if (attachments.some((item) => mentionKey(item) === key)) return;
  if (attachments.length >= MAX_MENTIONS) return;
  attachments.push(attachment);
  renderChips();
  saveWebviewState();
}

function removeAttachment(target: MentionAttachment): void {
  const key = mentionKey(target);
  attachments = attachments.filter((item) => mentionKey(item) !== key);
  input.value = removeMentionToken(input.value, target);
  renderChips();
  saveWebviewState();
  updateTrigger();
  input.focus();
}

function syncAttachmentsWithInput(): void {
  if (attachments.length === 0) return;
  const next = attachments.filter((item) => containsMentionToken(input.value, item));
  if (next.length !== attachments.length) {
    attachments = next;
    renderChips();
  }
}

function dispatchClientCommand(text: string): "dispatched-new" | "dispatched" | "notice" | "none" {
  const resolved = resolveClientSlashCommand(text, state);
  if (!resolved) return "none";
  if (resolved.kind === "message") {
    if (!canRunClientCommandInStatus(resolved.message, state.status)) {
      addNotice("info", "Wait until the current action finishes before running this command.");
      scrollToEnd();
      return "notice";
    }
    send(resolved.message);
    return resolved.message.type === "newChat" ? "dispatched-new" : "dispatched";
  }
  addNotice(resolved.level, resolved.text);
  scrollToEnd();
  return "notice";
}

function requestMentions(query: string): void {
  clearMentionTimer();
  const requestId = ++mentionSeq;
  startMentionLoading();
  send({ type: "queryMentions", requestId, query });
}

function refreshOpenMenu(): void {
  if (!activeTrigger) return;
  if (activeTrigger.kind === "slash") {
    const ranked = rankCommands(buildCommandCatalog(state), activeTrigger.query);
    menuItems = ranked.map((entry) => ({
      kind: "slash",
      command: entry.command,
      ...(entry.nameMatches ? { nameMatches: entry.nameMatches } : {}),
    }));
    renderPopover();
    return;
  }
  if (activeTrigger.kind === "slash-arg") {
    const command = activeTrigger.command;
    const opts = slashArgOptions(command, state, activeTrigger.query);
    menuItems = opts.map((entry) => ({
      kind: "slash-arg",
      command,
      option: entry.option,
      ...(entry.labelMatches ? { labelMatches: entry.labelMatches } : {}),
    }));
    renderPopover();
  }
}

function updateTrigger(force = false): void {
  if (input.disabled) {
    closePopover();
    return;
  }
  const cursor = input.selectionStart ?? input.value.length;
  const trigger = detectComposerTrigger(input.value, cursor);
  if (!trigger) {
    dismissedKey = undefined;
    closePopover();
    return;
  }
  const key = triggerKey(trigger);
  if (!force && dismissedKey === key) {
    return;
  }
  if (dismissedKey !== undefined && dismissedKey !== key) {
    dismissedKey = undefined;
  }

  const prev = activeTrigger;
  const sameKindAndStart = prev !== undefined && prev.kind === trigger.kind && prev.range.start === trigger.range.start;
  const wasMentionOpen = menuOpen && prev?.kind === "mention";
  activeTrigger = trigger;
  if (!sameKindAndStart) {
    activeIndex = 0;
  }

  if (trigger.kind === "slash" || trigger.kind === "slash-arg") {
    clearMentionTimer();
    clearMentionLoadingTimer();
    mentionLoading = false;
    refreshOpenMenu();
    return;
  }

  if (wasMentionOpen && prev.kind === "mention" && prev.query === trigger.query && !force) {
    return;
  }

  if (!wasMentionOpen) menuItems = [];
  activeIndex = 0;

  if (!wasMentionOpen || trigger.query === "" || force) {
    requestMentions(trigger.query);
    renderPopover();
  } else {
    clearMentionTimer();
    startMentionLoading();
    renderPopover();
    const query = trigger.query;
    mentionTimer = window.setTimeout(() => {
      if (activeTrigger?.kind === "mention" && activeTrigger.query === query) {
        requestMentions(query);
      }
    }, 40);
  }
}

function replaceTriggerRange(trigger: ComposerTrigger, inserted: string): void {
  const val = input.value;
  const prefix = val.slice(0, trigger.range.start);
  const suffix = val.slice(trigger.range.end);
  const cleanedSuffix = inserted.endsWith(" ") && suffix.startsWith(" ") ? suffix.slice(1) : suffix;
  input.value = prefix + inserted + cleanedSuffix;
  const nextCursor = prefix.length + inserted.length;
  input.setSelectionRange(nextCursor, nextCursor);
}

function acceptMenuItem(index: number, mode: "enter" | "tab"): void {
  if (!activeTrigger || index < 0 || index >= menuItems.length) return;
  if (activeTrigger.kind === "mention" && mentionLoading) return;
  const selected = menuItems[index];
  if (!selected) return;

  const trigger = activeTrigger;
  const val = input.value;
  const prefix = val.slice(0, trigger.range.start);
  const suffix = val.slice(trigger.range.end);

  if (selected.kind === "slash") {
    const cmd = selected.command;
    const openedViaButtonOnDraft = trigger.range.start === 0 && trigger.range.end === 0 && suffix.trim() !== "";
    if (
      !cmd.takesArgs &&
      mode === "enter" &&
      cmd.source === "client" &&
      ((prefix.trim() === "" && suffix.trim() === "") || openedViaButtonOnDraft)
    ) {
      const resolved = resolveClientSlashCommand(`/${cmd.name}`, state);
      if (resolved?.kind === "message" && canRunClientCommandInStatus(resolved.message, state.status)) {
        closePopover();
        if (!openedViaButtonOnDraft) {
          input.value = "";
          attachments = [];
          if (cmd.name === "new") imageAttachments = [];
          renderChips();
          syncImageStateNotice(false);
        }
        saveWebviewState();
        dispatchClientCommand(`/${cmd.name}`);
      } else {
        if (!openedViaButtonOnDraft) {
          replaceTriggerRange(trigger, `/${cmd.name}`);
        }
        closePopover();
        saveWebviewState();
        if (openedViaButtonOnDraft) {
          dispatchClientCommand(`/${cmd.name}`);
        }
      }
      return;
    }
    replaceTriggerRange(trigger, `/${cmd.name} `);
    closePopover();
    saveWebviewState();
    if (cmd.takesArgs) updateTrigger(true);
    return;
  }

  if (selected.kind === "slash-arg") {
    const argId = selected.option.id;
    if (mode === "enter" && state.status === "ready" && suffix.trim() === "") {
      const fullText = prefix + argId;
      closePopover();
      input.value = "";
      attachments = [];
      renderChips();
      saveWebviewState();
      dispatchClientCommand(fullText);
      return;
    }
    replaceTriggerRange(trigger, mode === "tab" ? `${argId} ` : argId);
    closePopover();
    saveWebviewState();
    return;
  }

  const item = selected.item;
  const replaced =
    item.kind === "selection"
      ? trigger
      : { ...trigger, range: { ...trigger.range, end: mentionReplaceEnd(val, trigger, item.path) } };
  if (item.kind === "folder" && mode === "tab") {
    replaceTriggerRange(replaced, `@${item.path}`);
    dismissedKey = undefined;
    saveWebviewState();
    updateTrigger(true);
    return;
  }

  const attachment: MentionAttachment =
    item.kind === "selection" && item.range
      ? { kind: "selection", path: item.path, range: item.range }
      : { kind: item.kind, path: item.path };
  const token = formatMentionToken(attachment);
  replaceTriggerRange(replaced, `${token} `);
  addAttachment(attachment);
  closePopover();
}

function recordHistory(text: string): void {
  historyIndex = -1;
  historyEdited = false;
  historyDraft = undefined;
  if (text.trim() === "") return;
  if (sentHistory.at(-1) !== text) {
    sentHistory.push(text);
    if (sentHistory.length > MAX_HISTORY) sentHistory.shift();
  }
}

function restoreHistoryDraft(): void {
  input.value = historyDraft?.text ?? "";
  attachments = historyDraft ? cloneAttachments(historyDraft.attachments) : [];
  historyIndex = -1;
  historyEdited = false;
  historyDraft = undefined;
  input.setSelectionRange(input.value.length, input.value.length);
  renderChips();
  syncSendButton();
  saveStateThrottled.request();
}

function submit(): void {
  syncAttachmentsWithInput();
  const text = input.value;
  if (text.trim() === "" && imageAttachments.length === 0) return;
  if (text.trim() !== "") {
    const outcome = dispatchClientCommand(text);
    if (outcome !== "none") {
      closePopover();
      if (outcome === "dispatched" || outcome === "dispatched-new") {
        recordHistory(text);
        input.value = "";
        attachments = [];
        if (outcome === "dispatched-new") {
          imageAttachments = [];
        }
        renderChips();
        syncImageStateNotice(false);
        syncSendButton();
        saveWebviewState();
      }
      return;
    }
  }
  if (!canSubmitNow()) return;
  if (imageAttachments.length > 0 && state.supportsImages === false) {
    addNotice("warning", "This agent does not support image attachments.");
    scrollToEnd();
    return;
  }
  closePopover();
  followTail = true;
  syncJumpBottom();
  recordHistory(text);
  const payload: WebviewMessage = {
    type: "send",
    text,
    ...(attachments.length > 0 ? { mentions: [...attachments] } : {}),
    ...(imageAttachments.length > 0 ? { images: [...imageAttachments] } : {}),
  };
  send(payload);
  input.value = "";
  attachments = [];
  imageAttachments = [];
  renderChips();
  syncImageStateNotice(false);
  syncSendButton();
  saveWebviewState();
}

function submitBtwFollowUp(): void {
  const question = btwInput.value.trim();
  if (question === "") return;
  btwInput.value = "";
  send({ type: "btwAsk", text: question });
}

sendButton.addEventListener("click", submit);
stopButton.addEventListener("click", () => send({ type: "cancel" }));
btwCloseButton.addEventListener("click", () => {
  send({ type: "btwClose" });
  input.focus();
});
btwAskButton.addEventListener("click", submitBtwFollowUp);
btwPanel.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || event.isComposing || event.keyCode === 229) return;
  event.preventDefault();
  send({ type: "btwClose" });
  input.focus();
});
btwInput.addEventListener("keydown", (event) => {
  const composing = event.isComposing || event.keyCode === 229;
  if (composing) return;
  if (event.key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    submitBtwFollowUp();
  }
});

input.addEventListener("paste", (event) => {
  if (input.disabled) return;
  const items = event.clipboardData?.items;
  if (!items) return;
  let handledImage = false;
  for (const item of Array.from(items)) {
    if ((ALLOWED_IMAGE_MIMES as readonly string[]).includes(item.type)) {
      const file = item.getAsFile();
      if (file) {
        if (state.supportsImages === false) {
          event.preventDefault();
          addNotice("warning", "This agent does not support image attachments.");
          scrollToEnd();
          return;
        }
        handledImage = true;
        readImageFile(file);
      }
    }
  }
  if (handledImage) event.preventDefault();
});

composer.addEventListener("dragover", (event) => {
  if (input.disabled) return;
  if (event.dataTransfer?.types.includes("Files")) {
    event.preventDefault();
  }
});

composer.addEventListener("drop", (event) => {
  if (input.disabled) return;
  const files = event.dataTransfer?.files;
  if (!files || files.length === 0) return;
  let hasImage = false;
  for (const file of Array.from(files)) {
    if ((ALLOWED_IMAGE_MIMES as readonly string[]).includes(file.type)) {
      if (state.supportsImages === false) {
        event.preventDefault();
        addNotice("warning", "This agent does not support image attachments.");
        scrollToEnd();
        return;
      }
      hasImage = true;
      readImageFile(file);
    }
  }
  if (hasImage) event.preventDefault();
});

mentionTriggerButton.addEventListener("click", () => {
  if (input.disabled) return;
  input.focus();
  const cursor = input.selectionStart ?? input.value.length;
  const current = detectComposerTrigger(input.value, cursor);
  if (current?.kind === "mention") {
    dismissedKey = undefined;
    updateTrigger(true);
    return;
  }
  const before = input.value.slice(0, cursor);
  const after = input.value.slice(cursor);
  const needSpace = before.length > 0 && !/[\s(]$/.test(before);
  const insert = needSpace ? " @" : "@";
  input.value = before + insert + after;
  const nextPos = before.length + insert.length;
  input.setSelectionRange(nextPos, nextPos);
  dismissedKey = undefined;
  saveStateThrottled.request();
  updateTrigger(true);
});

slashTriggerButton.addEventListener("click", () => {
  if (input.disabled) return;
  input.focus();
  const cursor = input.selectionStart ?? input.value.length;
  const current = detectComposerTrigger(input.value, cursor);
  if (current && (current.kind === "slash" || current.kind === "slash-arg")) {
    dismissedKey = undefined;
    updateTrigger(true);
    return;
  }
  if (input.value.trim() === "") {
    input.value = "/";
    input.setSelectionRange(1, 1);
  } else if (!/^[ \t]*\//.test(input.value)) {
    activeTrigger = { kind: "slash", query: "", range: { start: 0, end: 0 } };
    activeIndex = 0;
    dismissedKey = undefined;
    clearMentionTimer();
    clearMentionLoadingTimer();
    mentionLoading = false;
    refreshOpenMenu();
    return;
  } else {
    const firstSpace = input.value.search(/\s/);
    const pos = firstSpace >= 0 ? firstSpace : input.value.length;
    input.setSelectionRange(pos, pos);
  }
  dismissedKey = undefined;
  saveStateThrottled.request();
  updateTrigger(true);
});

popover.addEventListener("mousedown", (event) => {
  event.preventDefault();
});

popover.addEventListener("mouseover", (event) => {
  const target = event.target;
  if (!(target instanceof Element)) return;
  const option = target.closest<HTMLElement>("[role='option'][data-index]");
  if (!option) return;
  const idx = Number(option.dataset.index);
  if (Number.isInteger(idx) && idx >= 0 && idx < menuItems.length && idx !== activeIndex) {
    activeIndex = idx;
    syncActiveOption();
  }
});

popover.addEventListener("click", (event) => {
  const target = event.target;
  if (!(target instanceof Element)) return;
  const option = target.closest<HTMLElement>("[role='option'][data-index]");
  if (!option) return;
  const idx = Number(option.dataset.index);
  if (Number.isInteger(idx)) {
    acceptMenuItem(idx, "enter");
    input.focus();
  }
});

document.addEventListener("mousedown", (event) => {
  if (!menuOpen) return;
  const target = event.target;
  if (target instanceof Node && composer.contains(target)) return;
  closePopover();
});

function insertLineIntoComposer(line: string): void {
  const existing = input.value;
  const next = existing.trim().length === 0 ? line : `${existing.replace(/\n+$/, "")}\n${line}`;
  input.value = next;
  input.setSelectionRange(next.length, next.length);
  if (historyIndex >= 0) {
    historyEdited = true;
  }
  syncAttachmentsWithInput();
  syncSendButton();
  saveStateThrottled.request();
  updateTrigger();
  input.focus();
}

input.addEventListener("input", () => {
  if (historyIndex >= 0) {
    historyEdited = true;
  }
  syncAttachmentsWithInput();
  syncSendButton();
  saveStateThrottled.request();
  updateTrigger();
});
input.addEventListener("click", () => updateTrigger());
input.addEventListener("keyup", (event) => {
  if (event.key === "ArrowLeft" || event.key === "ArrowRight" || event.key === "Home" || event.key === "End") {
    updateTrigger();
  }
});

input.addEventListener("keydown", (event) => {
  const composing = event.isComposing || event.keyCode === 229;
  if (composing) {
    if (
      event.key === "Enter" ||
      event.key === "Tab" ||
      event.key === "ArrowUp" ||
      event.key === "ArrowDown" ||
      event.key === "Escape"
    ) {
      return;
    }
  }

  if (menuOpen) {
    if (event.key === "Escape") {
      event.preventDefault();
      dismissedKey = activeTrigger ? triggerKey(activeTrigger) : undefined;
      closePopover();
      return;
    }
    if (activeTrigger?.kind === "mention" && mentionLoading) {
      if ((event.key === "Tab" && !event.shiftKey) || (event.key === "Enter" && !event.shiftKey)) {
        event.preventDefault();
        return;
      }
    }
    if (menuItems.length > 0) {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        activeIndex = (activeIndex + 1) % menuItems.length;
        syncActiveOption();
        return;
      }
      if (event.key === "ArrowUp") {
        event.preventDefault();
        activeIndex = (activeIndex - 1 + menuItems.length) % menuItems.length;
        syncActiveOption();
        return;
      }
      if (event.key === "Tab" && !event.shiftKey) {
        event.preventDefault();
        acceptMenuItem(activeIndex, "tab");
        return;
      }
      if (event.key === "Enter" && !event.shiftKey) {
        event.preventDefault();
        acceptMenuItem(activeIndex, "enter");
        return;
      }
    }
  }

  if (event.key === "Escape" && state.status === "busy") {
    event.preventDefault();
    send({ type: "cancel" });
    return;
  }

  if (event.key === "Escape" && btwState !== null && btwState.turns.length > 0) {
    event.preventDefault();
    send({ type: "btwClose" });
    return;
  }

  if (event.key === "Escape" && !menuOpen && state.status !== "busy" && historyIndex >= 0 && historyDraft !== undefined) {
    event.preventDefault();
    restoreHistoryDraft();
    return;
  }

  const noModifiers = !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey;
  if (event.key === "ArrowUp" && !menuOpen && noModifiers && sentHistory.length > 0) {
    const cursor = input.selectionStart ?? 0;
    const selectionEnd = input.selectionEnd ?? cursor;
    const onFirstLine = !input.value.slice(0, cursor).includes("\n");
    if (historyIndex === -1) {
      if (input.value === "" || (cursor === 0 && selectionEnd === 0)) {
        event.preventDefault();
        historyDraft = { text: input.value, attachments: cloneAttachments(attachments) };
        historyIndex = sentHistory.length - 1;
        historyEdited = false;
        input.value = sentHistory[historyIndex]!;
        input.setSelectionRange(input.value.length, input.value.length);
        syncAttachmentsWithInput();
        syncSendButton();
        saveStateThrottled.request();
        return;
      }
    } else if (!historyEdited && onFirstLine) {
      event.preventDefault();
      if (historyIndex > 0) {
        historyIndex--;
      }
      input.value = sentHistory[historyIndex]!;
      input.setSelectionRange(input.value.length, input.value.length);
      syncAttachmentsWithInput();
      syncSendButton();
      saveStateThrottled.request();
      return;
    }
  }

  if (event.key === "ArrowDown" && !menuOpen && noModifiers && historyIndex >= 0 && !historyEdited) {
    const cursor = input.selectionEnd ?? input.value.length;
    const onLastLine = !input.value.slice(cursor).includes("\n");
    if (onLastLine) {
      event.preventDefault();
      if (historyIndex < sentHistory.length - 1) {
        historyIndex++;
        input.value = sentHistory[historyIndex]!;
        input.setSelectionRange(input.value.length, input.value.length);
        syncAttachmentsWithInput();
        syncSendButton();
        saveStateThrottled.request();
      } else {
        restoreHistoryDraft();
      }
      return;
    }
  }

  if (event.key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    submit();
  }
});

function handleMarkdownContainerClick(event: MouseEvent): void {
  const target = event.target;
  if (!(target instanceof Element)) return;
  const link = target.closest("a[data-url]");
  if (link instanceof HTMLElement && link.dataset.url) {
    event.preventDefault();
    send({ type: "openLink", url: link.dataset.url });
    return;
  }
  const copyTarget = target.closest<HTMLElement>("[data-copy]");
  if (copyTarget && copyTarget.dataset.copy !== undefined) {
    if (
      (copyTarget.classList.contains("inline-code") || copyTarget.classList.contains("perm-summary")) &&
      (window.getSelection()?.toString() ?? "") !== ""
    ) {
      return;
    }
    event.preventDefault();
    void writeClipboard(copyTarget.dataset.copy).then((ok) => reportCopy(copyTarget, ok));
  }
}

btwPanel.addEventListener("click", handleMarkdownContainerClick);

transcript.addEventListener("click", (event) => {
  const target = event.target;
  if (!(target instanceof Element)) return;
  const avatarBtn = target.closest<HTMLElement>(".avatar-slot[data-role]");
  if (avatarBtn) {
    const role = avatarBtn.dataset.role;
    if (role === "user" || role === "assistant") {
      event.preventDefault();
      send({ type: "pickAvatar", role });
      return;
    }
  }
  handleMarkdownContainerClick(event);
});

/**
 * Whether a message comes from a frame inside this page. VS Code sets `window.parent` of a webview
 * to the page itself, so this cannot ask "is it my parent": it goes up from the sender. `parent` of a
 * frame that is gone is `null`, and such a frame was inside.
 */
function isFromInside(source: MessageEventSource): boolean {
  let at = source as Window | null;
  while (at && at !== window && at.parent !== at) at = at.parent;
  return at === window || at === null;
}

window.addEventListener("message", (event: MessageEvent<unknown>) => {
  // VS Code posts from the page around this one. The page of an MCP server is two frames down and
  // can post here too: it must not pass for the extension.
  const { source } = event;
  if (source === null || source === window || !isFromInside(source)) onHostMessage(event.data as HostMessage);
  else onFrameMessage(event);
});
const restored = loadPersistedState();
if (restored) {
  input.value = restored.draft;
  attachments = restored.attachments;
  imageAttachments = restored.images ?? [];
  renderChips();
  for (const [key, value] of Object.entries(restored.openDetails)) {
    openDetails.set(key, value);
  }
  pendingScrollRestore = { followTail: restored.followTail, scrollTop: restored.scrollTop };
}
applyState(state);
send({ type: "ready" });
