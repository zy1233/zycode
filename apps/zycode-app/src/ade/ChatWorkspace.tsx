import {
  cleanup,
  computed,
  effect,
  type InputRef,
  keymap,
  linkedSignal,
  List,
  type ListRef,
  type PasteEvent,
  Scroll,
  type ScrollEvent,
  type ScrollRef,
  signal,
  Text,
  View,
} from "nsh";
import { Button, Collapsible, Popover, ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { AvatarPortrait } from "./AvatarPortrait";
import {
  BUILTIN_AVATAR_PRESETS,
  type CompanionState,
  deriveCompanionState,
} from "./avatarModel";
import { ThemedInput } from "./ThemedInput";
import { ThemedTextView as TextView } from "./ThemedTextView";
import {
  type ChatAnchor,
  type ChatAnchorFilter,
  extractChatAnchors,
  filterChatAnchors,
  findActiveAnchorId,
  selectRailAnchors,
} from "./chatAnchors";
import { ChatSwarmPanel } from "./ChatSwarmPanel";
import {
  CONTEXT_GRID_COLUMNS,
  contextCellTooltip,
  contextGridRows,
  type ContextCardView,
} from "./contextBreakdown";
import { pathTail } from "./historyGroups";
import { currentLocaleTag, stateLabel, t } from "./i18n";
import { AppIcon, type IconName } from "./icons";
import {
  IntelligentUiBlock,
  IUI_EXTENSIONS,
  IUI_INFLIGHT_MESSAGE_KEY,
} from "./IntelligentUiView";
import { McpAppView } from "./McpAppView";
import { callsWithPage } from "./mcpApps";
import { MENU_POPUP_ENDING, MENU_POPUP_STARTING } from "./menuStyles";
import { clampSelection, computeScrollIntoViewY, stepSelection } from "./paletteNav";
import { optionName, planQuestion } from "./planApproval";
import { QuestionCard } from "./QuestionCard";
import { OnboardingBanner } from "./SetupWizard";
import type { AdeStore, ContextCardState } from "./store";
import { AppTooltip } from "./tooltip";
import { checklistMark, fileLines, knownBlocks, tableLines } from "./resultBlocks";
import { isSwarmToolCall } from "./swarmModel";
import { LivePulseDot } from "./swarmUi";
import {
  bytesToBase64,
  extractApprovalPreview,
  formatFileMentionPath,
  formatToolDuration,
  isImageFile,
  MAX_IMAGE_ATTACHMENT_BYTES,
  nextSafePermissionMode,
  parseFileUriToPath,
  permissionModeIcon,
  resolveSupportedImageMime,
  shortModelLabel,
  summarizeToolDiffs,
  toolIconName,
} from "./toolPresentation";
import { progressRows, progressSummary } from "./toolProgress";
import {
  COMPOSER_PILL_BTN,
  COMPOSER_PILL_BTN_ACTIVE,
  COMPOSER_PILL_PLAN,
  COMPOSER_PILL_WARN,
  GHOST_ICON_BTN,
  GHOST_ICON_BTN_ACTIVE,
  GHOST_ICON_BTN_SM,
  PICKER_OPTION_ACTIVE_CLASS,
  PICKER_OPTION_CLASS,
  PICKER_POPUP_CLASS,
} from "./uiStyles";
import type {
  CommittedMessage,
  FileDiff,
  ModelChoice,
  PendingApproval,
  PromptAttachment,
  RunningTool,
  ToolCallRecord,
} from "./types";

/** How far (in points) from the end of the timeline still counts as "at the end". */
const TAIL_FOLLOW_THRESHOLD = 48;
const MIN_COMPOSER_HEIGHT = 48;
const MAX_COMPOSER_HEIGHT = 180;

function firstLinePreview(markdown: string, maxLen = 78): string {
  const first = markdown
    .split(/\r?\n/)
    .map((line) => line.replace(/^[#>*\-\s`]+/, "").trim())
    .find((line) => line.length > 0);
  if (!first) return t("chat.noticeFallback");
  return first.length > maxLen ? `${first.slice(0, maxLen - 1)}…` : first;
}

function extractFirstFencedCode(markdown: string): string | null {
  const re = /```([a-zA-Z0-9_-]*)\r?\n([\s\S]*?)```/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(markdown)) !== null) {
    if (match[1].trim() === "iui") continue;
    if (match[2].trim()) return match[2].replace(/\n$/, "");
  }
  return null;
}

/** Wraps content in a fence longer than any backtick run inside `content`. */
export function fencedCodeMarkdown(lang: string, content: string): string {
  const matches = content.match(/`+/g);
  const maxRun = matches ? matches.reduce((max, s) => Math.max(max, s.length), 0) : 0;
  const fence = "`".repeat(Math.max(3, maxRun + 1));
  return `${fence}${lang}\n${content}\n${fence}`;
}

function formatToolInputDetail(
  tc: ToolCallRecord,
  fullLabel: string,
): { lang: string; content: string } | null {
  if (tc.raw_input !== undefined && tc.raw_input !== null) {
    if (
      typeof tc.raw_input === "object" &&
      !Array.isArray(tc.raw_input) &&
      typeof (tc.raw_input as Record<string, unknown>).command === "string"
    ) {
      const cmd = (tc.raw_input as Record<string, unknown>).command as string;
      return { lang: "sh", content: cmd };
    }
    try {
      return { lang: "json", content: JSON.stringify(tc.raw_input, null, 2) };
    } catch {
      return { lang: "text", content: String(tc.raw_input) };
    }
  }
  if (fullLabel.includes("\n") || fullLabel.length > 120) {
    return { lang: "text", content: fullLabel };
  }
  return null;
}

function formatFileDiffPatch(d: FileDiff): string {
  const oldLines = (d.old_text ?? "").split("\n");
  const newLines = d.new_text.split("\n");
  return [
    `--- a/${d.path}`,
    `+++ b/${d.path}`,
    `@@ -1,${oldLines.length} +1,${newLines.length} @@`,
    ...oldLines.filter((l, i) => !(i === oldLines.length - 1 && l === "")).map((l) => `-${l}`),
    ...newLines.filter((l, i) => !(i === newLines.length - 1 && l === "")).map((l) => `+${l}`),
  ].join("\n");
}

function isProjectTrustApproval(ap: PendingApproval): boolean {
  return ap.kind === "project_trust" || ap.tool_name === "project_trust";
}

/** Grid colour of a part kind (Tailwind palette; the legend uses the same). */
function contextCellClass(kind: string | null): string {
  switch (kind) {
    case null:
      return "bg-muted";
    case "system_prompt":
      return "bg-zinc-500";
    case "context_files":
      return "bg-sky-500";
    case "skills":
      return "bg-fuchsia-500";
    case "tool_definitions":
      return "bg-indigo-500";
    case "user_messages":
      return "bg-emerald-500";
    case "assistant_text":
      return "bg-amber-500";
    case "reasoning":
      return "bg-violet-400";
    case "tool_calls":
      return "bg-orange-500";
    case "tool_results":
      return "bg-rose-500";
    case "summaries":
      return "bg-teal-500";
    default:
      return "bg-stone-400";
  }
}

/** The detailed usage card (`/context`): a grid of 100 cells, a legend, and how it was counted. */
export function ContextCardBody(props: { card: ContextCardView }) {
  const card = props.card;
  const rows = contextGridRows(card.cells, CONTEXT_GRID_COLUMNS);
  const tooltipByKind = new Map<string | null, string>();
  const tooltipFor = (kind: string | null): string => {
    const cached = tooltipByKind.get(kind);
    if (cached !== undefined) return cached;
    const label = contextCellTooltip(card, kind);
    tooltipByKind.set(kind, label);
    return label;
  };
  return (
    <View class="gap-2 min-w-0">
      <Text testID="context-card-header" class="text-xs font-medium text-foreground">
        {card.header}
      </Text>
      <View testID="context-card-grid" class="w-full gap-1">
        {rows.map((row, rowIdx) => (
          <View testID={`context-card-grid-row-${rowIdx}`} class="w-full flex-row gap-1">
            {row.map((kind, colIdx) => {
              const cellIdx = rowIdx * CONTEXT_GRID_COLUMNS + colIdx;
              const label = tooltipFor(kind);
              return (
                <View
                  testID={`context-card-cell-${cellIdx}`}
                  accessibilityLabel={label}
                  tooltip={<AppTooltip label={label} placement="top" delay={120} />}
                  class={`flex-1 h-3 rounded-sm hover:opacity-80 hover:ring-1 hover:ring-ring ${contextCellClass(kind)}`}
                />
              );
            })}
          </View>
        ))}
      </View>
      <View testID="context-card-legend" class="gap-1 min-w-0">
        {card.rows.map((row) => (
          <View class="flex-row items-center gap-2 min-w-0">
            <View
              class={`shrink-0 h-2.5 w-2.5 rounded-sm ${contextCellClass(row.kind === "free" ? null : row.kind)}`}
            />
            <Text class="flex-1 min-w-0 line-clamp-1 text-xs text-foreground">
              {row.detail ? `${row.label} (${row.detail})` : row.label}
            </Text>
            <Text class="shrink-0 text-xs text-foreground">
              {t("context.tokensCount", { tokens: row.tokens })}
            </Text>
            <Text class="shrink-0 w-12 text-right text-xs text-muted-foreground">
              {row.share ? `(${row.share})` : ""}
            </Text>
          </View>
        ))}
      </View>
      {card.files && card.files.length > 0 ? (
        <View testID="context-card-files" class="gap-0.5 min-w-0">
          <Text class="text-xs text-muted-foreground">{t("context.projectFiles")}</Text>
          {card.files.map((line) => (
            <Text class="pl-3 w-full min-w-0 line-clamp-1 text-xs text-muted-foreground">
              {line}
            </Text>
          ))}
          {card.filesHint ? (
            <Text testID="context-card-files-hint" class="text-xs text-foreground">
              {card.filesHint}
            </Text>
          ) : null}
        </View>
      ) : null}
      {card.prefix ? (
        <Text class="text-xs text-muted-foreground">{card.prefix}</Text>
      ) : null}
      <Text testID="context-card-counter" class="text-xs text-muted-foreground">
        {card.counter}
      </Text>
    </View>
  );
}

function ContextCardPanel(props: { state: ContextCardState; onClose: () => void }) {
  const st = props.state;
  return (
    <View
      testID="context-card"
      class="mx-5 mt-3 w-full max-w-3xl self-center gap-2 rounded-2xl border border-border/80 bg-card px-4 py-3.5 shadow-sm min-w-0 overflow-hidden"
    >
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-row items-center gap-2">
          <AppIcon name="gauge" size={14} class="tint-muted-foreground" />
          <Text role="header" accessibilityLevel={2} class="text-sm font-semibold text-foreground">
            {st.count === "provider" ? t("context.titleProvider") : t("context.title")}
          </Text>
        </View>
        <Button
          testID="context-card-close-btn"
          accessibilityLabel={t("context.closeA11y")}
          tooltip={<AppTooltip label={t("context.closeA11y")} />}
          onPress={props.onClose}
          class={GHOST_ICON_BTN_SM}
        >
          <AppIcon name="x" size={13} class="tint-muted-foreground" />
        </Button>
      </View>
      {st.loading ? (
        <Text class="text-xs text-muted-foreground">{t("context.loading")}</Text>
      ) : st.card ? (
        <ContextCardBody card={st.card} />
      ) : (
        <Text testID="context-card-notice" class="text-xs text-muted-foreground">
          {st.notice ?? ""}
        </Text>
      )}
    </View>
  );
}

function NoticeCard(props: { text: () => string; testID: string }) {
  const open = signal(false);
  return (
    <View
      testID={props.testID}
      class="w-full max-w-3xl self-center rounded-xl border border-border/45 bg-muted/40 px-3 py-1.5 min-w-0 overflow-hidden"
    >
      <Collapsible
        open={open()}
        reveal
        class="gap-2"
        content={
          <View class="border-t border-border/50 pt-2 min-w-0 overflow-hidden">
            <TextView
              markdown={props.text()}
              selectable
              typography="compact"
              class="w-full min-w-0 text-muted-foreground"
            />
          </View>
        }
      >
        <View
          role="button"
          accessibilityLabel={t("chat.toggleNoticeA11y")}
          accessibilityState={{ expanded: open() }}
          onPress={() => open.update((v) => !v)}
          class="flex-row items-center justify-between gap-2 rounded bg-transparent py-0.5 hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring min-w-0"
        >
          <View class="flex-1 min-w-0 flex-row items-center gap-2">
            <AppIcon
              name={open() ? "chevron-down" : "chevron-right"}
              size={12}
              class="tint-muted-foreground"
            />
            <Text class="shrink-0 text-xs font-medium text-muted-foreground">
              {t("chat.noticeHeading")}
            </Text>
            <Text class="flex-1 min-w-0 line-clamp-1 text-xs text-muted-foreground">
              {firstLinePreview(props.text())}
            </Text>
          </View>
          <Text class="shrink-0 text-xs text-muted-foreground">
            {open() ? t("chat.noticeHide") : t("chat.noticeDetails")}
          </Text>
        </View>
      </Collapsible>
    </View>
  );
}

/** Quiet, borderless collapsible reasoning block inspired by Claude Code's "Thought" disclosure. */
function ThinkingDisclosure(props: {
  text: () => string;
  testID?: string;
  streaming?: boolean;
}) {
  const open = signal(false);
  return (
    <View testID={props.testID} class="min-w-0 overflow-hidden">
      <Collapsible
        open={open()}
        reveal
        class="gap-1.5"
        content={
          <View class="ml-1.5 border-l-2 border-border/80 pl-3 py-1 min-w-0 overflow-hidden">
            {props.streaming ? (
              <Scroll
                testID={props.testID ? `${props.testID}-scroll` : undefined}
                class="max-h-60 min-w-0"
              >
                <Text class="w-full min-w-0 text-xs text-muted-foreground">{props.text()}</Text>
              </Scroll>
            ) : (
              <Text class="w-full min-w-0 text-xs text-muted-foreground">{props.text()}</Text>
            )}
          </View>
        }
      >
        <View
          testID={props.testID ? `${props.testID}-toggle` : undefined}
          role="button"
          accessibilityLabel={t("chat.toggleReasoningA11y")}
          accessibilityState={{ expanded: open() }}
          onPress={() => open.update((v) => !v)}
          class="self-start flex-row items-center gap-1.5 rounded-lg px-2 py-1 hover:bg-muted/60 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring min-w-0 max-w-full"
        >
          <AppIcon
            name={open() ? "chevron-down" : "chevron-right"}
            size={12}
            class="tint-muted-foreground"
          />
          <AppIcon name="brain" size={12} class="tint-muted-foreground" />
          <Text class="min-w-0 line-clamp-1 text-xs font-medium text-muted-foreground">
            {t("chat.reasoningHeader", {
              chevron: "",
              count: props.text().length,
            }).trim()}
          </Text>
          <Text class="shrink-0 text-[11px] text-muted-foreground/80">
            {open() ? t("common.hide") : t("common.show")}
          </Text>
        </View>
      </Collapsible>
    </View>
  );
}

/**
 * Compact, Codex/Claude-style activity step card with semantic tool icon, diff counts, duration,
 * clickable expand row, and narrow-viewport overflow safety.
 */
export function ToolCallCard(props: {
  tc: ToolCallRecord | (() => ToolCallRecord);
  persisted?: boolean;
  onOpenSwarmBoard?: (toolCallId: string) => void;
  onOpenSwarmSidePanel?: (toolCallId: string) => void;
}) {
  const expanded = signal(false);
  const tc = () => (typeof props.tc === "function" ? props.tc() : props.tc);
  const initialId = tc().tool_call_id;
  // X14: the card of a sub-agent tool (`task`, `swarm`), when the agent sent one.
  // X15: the result blocks of the call show in place of the card.
  const blocks = () => knownBlocks(tc().blocks);
  const progress = () => (blocks().length > 0 ? null : (tc().progress ?? null));
  const fullLabel = () => {
    const cur = tc();
    return cur.tool_name ? `${cur.tool_name}: ${cur.title}` : cur.title;
  };
  const singleLineLabel = () => fullLabel().replace(/\s+/g, " ").trim();
  const isDone = () => tc().status === "completed";
  const isFailed = () => tc().status === "failed";
  const isRunning = () => !isDone() && !isFailed();
  const inputDetail = () => formatToolInputDetail(tc(), fullLabel());
  const diffStats = computed(() => summarizeToolDiffs(tc().diffs));
  const durationLabel = () => formatToolDuration(tc().started_at_ms, tc().finished_at_ms);
  const hasDetails = () =>
    Boolean(inputDetail()) ||
    Boolean(tc().output?.trim()) ||
    Boolean(tc().diffs && tc().diffs!.length > 0);
  const cardId = props.persisted ? `persisted-tool-${initialId}` : `chat-tool-${initialId}`;
  const titleId = props.persisted
    ? `persisted-tool-title-${initialId}`
    : `chat-tool-title-${initialId}`;
  const toggleId = props.persisted
    ? `persisted-tool-toggle-${initialId}`
    : `chat-tool-toggle-${initialId}`;

  return (
    <View
      testID={cardId}
      class={
        isFailed()
          ? "w-full min-w-0 overflow-hidden rounded-xl border border-destructive/35 bg-destructive/5 px-3 py-2 gap-1.5"
          : isDone()
            ? "w-full min-w-0 overflow-hidden rounded-xl border border-border/50 bg-muted/35 px-3 py-1.5 gap-1.5"
            : "w-full min-w-0 overflow-hidden rounded-xl border border-primary/35 bg-card px-3 py-2 gap-1.5 shadow-sm"
      }
    >
      <View class="w-full min-w-0 flex-row items-center justify-between gap-2">
        <View
          role={hasDetails() ? "button" : undefined}
          onPress={hasDetails() ? () => expanded.update((v) => !v) : undefined}
          class="flex-1 min-w-0 flex-row items-start gap-2 py-0.5"
        >
          <View class="mt-0.5 shrink-0 flex-row items-center gap-1.5">
            <If when={isDone()}>
              <AppIcon name="circle-check" size={13} class="tint-ok" />
            </If>
            <If when={isFailed()}>
              <AppIcon name="circle-x" size={13} class="tint-destructive" />
            </If>
            <If when={isRunning()}>
              <LivePulseDot
                running={() => true}
                activeClass="text-xs font-semibold text-primary"
                idleClass="text-xs font-semibold text-warn"
                glyph="●"
              />
            </If>
            <AppIcon
              name={toolIconName(tc().tool_name)}
              size={12}
              class="tint-muted-foreground"
            />
          </View>
          <View class="flex-1 min-w-0 gap-0.5">
            <Text
              testID={titleId}
              class={
                expanded()
                  ? "w-full min-w-0 text-xs font-medium text-foreground"
                  : "w-full min-w-0 line-clamp-1 text-xs font-medium text-foreground"
              }
            >
              {t("chat.toolLabel", { label: singleLineLabel() })}
            </Text>
            <View class="flex-row flex-wrap items-center gap-2">
              <Text class="shrink-0 text-[11px] text-muted-foreground">
                {`(${stateLabel("tool", tc().status)})`}
              </Text>
              <If when={typeof tc().exit_code === "number"}>
                <Text
                  class={
                    tc().exit_code === 0
                      ? "shrink-0 font-mono text-[11px] text-ok"
                      : "shrink-0 font-mono text-[11px] font-semibold text-destructive"
                  }
                >
                  {t("chat.toolExit", { code: tc().exit_code ?? 0 })}
                </Text>
              </If>
              <If when={diffStats() !== null}>
                <View class="shrink-0 flex-row items-center gap-1">
                  <Text class="font-mono text-[11px] font-medium text-ok">
                    {`+${diffStats()?.added ?? 0}`}
                  </Text>
                  <Text class="font-mono text-[11px] font-medium text-destructive">
                    {`-${diffStats()?.deleted ?? 0}`}
                  </Text>
                </View>
              </If>
              <If when={Boolean(durationLabel())}>
                <Text class="shrink-0 font-mono text-[11px] text-muted-foreground">
                  {durationLabel() ?? ""}
                </Text>
              </If>
            </View>
          </View>
        </View>
        <View class="shrink-0 flex-row items-center gap-1">
          <If when={isSwarmToolCall(tc()) && Boolean(props.onOpenSwarmSidePanel)}>
            <Button
              testID={`${cardId}-open-side`}
              accessibilityLabel={t("chat.openSwarmSide")}
              tooltip={<AppTooltip label={t("chat.openSwarmSide")} />}
              onPress={() => props.onOpenSwarmSidePanel?.(tc().tool_call_id)}
              class={GHOST_ICON_BTN_SM}
            >
              <AppIcon name="columns-2" size={12} class="tint-foreground" />
            </Button>
          </If>
          <If when={isSwarmToolCall(tc()) && Boolean(props.onOpenSwarmBoard)}>
            <Button
              testID={`${cardId}-open-board`}
              accessibilityLabel={t("chat.openSwarmBoard")}
              tooltip={<AppTooltip label={t("chat.openSwarmBoard")} />}
              onPress={() => props.onOpenSwarmBoard?.(tc().tool_call_id)}
              class={GHOST_ICON_BTN_SM}
            >
              <AppIcon name="kanban" size={12} class="tint-primary" />
            </Button>
          </If>
          <If when={hasDetails()}>
            <Button
              testID={toggleId}
              accessibilityLabel={expanded() ? t("chat.toolHide") : t("chat.toolInspect")}
              tooltip={
                <AppTooltip label={expanded() ? t("chat.toolHide") : t("chat.toolInspect")} />
              }
              onPress={() => expanded.update((v) => !v)}
              class={GHOST_ICON_BTN_SM}
            >
              <AppIcon
                name={expanded() ? "chevron-up" : "chevron-down"}
                size={12}
                class="tint-muted-foreground"
              />
            </Button>
          </If>
        </View>
      </View>

      <If when={blocks().length > 0}>
        <View testID={`${cardId}-blocks`} class="w-full min-w-0 pl-5 gap-1 overflow-hidden">
          {blocks().map((block) => (
            <View class="w-full min-w-0 gap-0.5 overflow-hidden">
              {block.title ? (
                <Text class="w-full min-w-0 text-xs font-medium text-foreground">{block.title}</Text>
              ) : null}
              {block.kind === "facts"
                ? (block.items ?? []).map((item) => (
                    <View class="flex-row gap-2 min-w-0">
                      <Text class="text-xs text-muted-foreground">{item.label}</Text>
                      <Text class="min-w-0 line-clamp-1 text-xs text-foreground">{item.value}</Text>
                    </View>
                  ))
                : block.kind === "checklist"
                  ? (block.items ?? []).map((item) => (
                      <View class="flex-row gap-2 min-w-0">
                        <Text class="text-xs text-muted-foreground">{checklistMark(item.status)}</Text>
                        <Text class="min-w-0 line-clamp-1 text-xs text-foreground">{item.text}</Text>
                      </View>
                    ))
                  : (block.kind === "files" ? fileLines(block) : tableLines(block)).map((line) => (
                      <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-muted-foreground">
                        {line}
                      </Text>
                    ))}
            </View>
          ))}
        </View>
      </If>

      <If when={progress()}>
        {(prog) => {
          const taskLast = () => {
            const p = prog();
            return p.kind === "task" ? (p.last ?? "") : "";
          };
          return (
            <View testID={`${cardId}-progress`} class="w-full min-w-0 pl-5 gap-0.5 overflow-hidden">
              <Text class="w-full min-w-0 text-xs font-medium text-foreground">
                {progressSummary(prog())}
              </Text>
              {progressRows(prog()).map((row) => (
                <Text class="w-full min-w-0 line-clamp-1 text-xs text-muted-foreground">{row}</Text>
              ))}
              <If when={Boolean(taskLast())}>
                <Text class="w-full min-w-0 line-clamp-1 text-xs text-muted-foreground">
                  {`▸ ${taskLast()}`}
                </Text>
              </If>
            </View>
          );
        }}
      </If>

      {/* The result blocks already say what the call found: no copy of the end of its text. */}
      <If
        when={
          blocks().length === 0 &&
          (tc().progress_lines?.length ?? 0) > 0 &&
          progress()?.kind !== "task"
        }
      >
        <View class="w-full min-w-0 pl-5 gap-0.5 overflow-hidden">
          {(tc().progress_lines ?? []).slice(progress() ? -2 : -4).map((line) => (
            <Text class="w-full min-w-0 line-clamp-2 text-xs text-muted-foreground">{line}</Text>
          ))}
        </View>
      </If>

      <If when={expanded()}>
        <View class="w-full min-w-0 overflow-hidden gap-2 border-t border-border/50 pt-2">
          <If when={inputDetail()}>
            {(detail) => (
              <View class="w-full min-w-0 gap-1 overflow-hidden">
                <Text class="text-[11px] font-medium text-muted-foreground">
                  {t("chat.toolInputLabel")}
                </Text>
                <TextView
                  markdown={fencedCodeMarkdown(detail().lang, detail().content)}
                  selectable
                  typography="compact"
                  class="w-full min-w-0 text-foreground"
                />
              </View>
            )}
          </If>
          <If when={Boolean(tc().output?.trim())}>
            <View class="w-full min-w-0 gap-1 overflow-hidden">
              <If when={Boolean(inputDetail())}>
                <Text class="text-[11px] font-medium text-muted-foreground">
                  {t("chat.toolOutputLabel")}
                </Text>
              </If>
              <TextView
                markdown={fencedCodeMarkdown("text", tc().output ?? "")}
                selectable
                typography="compact"
                class="w-full min-w-0 text-foreground"
              />
            </View>
          </If>
          {(tc().diffs ?? []).map((d) => (
            <View class="w-full min-w-0 gap-1 overflow-hidden">
              <If when={Boolean(inputDetail())}>
                <Text class="text-[11px] font-medium text-muted-foreground">
                  {t("chat.toolDiffLabel")}
                </Text>
              </If>
              <TextView
                markdown={fencedCodeMarkdown("diff", formatFileDiffPatch(d))}
                selectable
                typography="compact"
                class="w-full min-w-0 text-foreground"
              />
            </View>
          ))}
        </View>
      </If>
      <If
        when={
          !expanded() &&
          blocks().length === 0 &&
          !(tc().progress_lines?.length ?? 0) &&
          Boolean(tc().output?.trim())
        }
      >
        <Text class="w-full min-w-0 line-clamp-1 pl-5 font-mono text-[11px] text-muted-foreground">
          {tc().output?.trim() ?? ""}
        </Text>
      </If>
    </View>
  );
}

/** A turn that ended with tool calls and no words: it has no reply card. */
function isToolsOnly(m: CommittedMessage): boolean {
  return (
    m.role === "assistant" &&
    (m.tool_calls ?? []).length > 0 &&
    !m.text.trim() &&
    !m.thinking &&
    (m.attachments ?? []).length === 0
  );
}

export function ChatWorkspace(props: { store: AdeStore }) {
  const { store } = props;
  const draft = signal("");
  const composing = signal(false);
  const composerFocused = signal(false);
  const composerHeight = signal(MIN_COMPOSER_HEIGHT);
  const fileDragOver = signal(false);
  const btwDraft = signal("");
  const btwComposing = signal(false);
  const attachOpen = signal(false);
  const attachPath = signal("");
  const attachError = signal<string | null>(null);
  const attachments = signal<PromptAttachment[]>([]);
  const fileSuggestions = signal<string[]>([]);
  const slashIndex = signal(0);
  const fileIndex = signal(0);
  const autocompleteTouched = signal(false);
  const modelPickerOpen = signal(false);
  const thinkPickerOpen = signal(false);
  const modePickerOpen = signal(false);
  const copiedMsgId = signal<string | null>(null);
  const copiedFullMsgId = signal<string | null>(null);
  let composerRef: InputRef | null = null;
  let slashScrollRef: ScrollRef | null = null;
  let slashScrollY = 0;
  let slashViewportH = 192;
  const slashRowBounds = new Map<number, { y: number; height: number }>();
  let fileScrollRef: ScrollRef | null = null;
  let fileScrollY = 0;
  let fileViewportH = 192;
  const fileRowBounds = new Map<number, { y: number; height: number }>();
  let wasInFlight = false;
  const anchorsOpen = linkedSignal<boolean>(() => {
    void store.activeSessionId();
    return false;
  });
  const anchorFilter = linkedSignal<ChatAnchorFilter>(() => {
    void store.activeSessionId();
    return "all";
  });
  const visibleTopIndex = linkedSignal<number | null>(() => {
    void store.activeSessionId();
    return null;
  });
  const isScrolledUp = linkedSignal<boolean>(() => {
    void store.activeSessionId();
    return false;
  });
  const tailFollowing = linkedSignal<boolean>(() => {
    void store.activeSessionId();
    return true;
  });

  const snap = () => store.activeSnapshot();
  const hasSnap = computed(() => snap() !== null);
  const status = () => snap()?.session_meta.status ?? "idle";
  const isBusy = computed(() => status() === "busy");
  const isCancelledIdle = computed(
    () => snap()?.session_meta.last_stop_reason === "cancelled" && !isBusy(),
  );
  const committed = (): CommittedMessage[] => store.activeCommittedMessages();
  const inFlight = () => snap()?.in_flight_assistant ?? null;
  const hasInFlight = computed(() => inFlight() !== null);
  // A turn that starts with a tool call has no text yet: the card is there from the start, so the
  // reply does not appear at a new place later.
  const showLiveReply = computed(
    () => hasInFlight() || (isBusy() && (snap()?.active_tool_calls ?? []).length > 0),
  );
  const hasInFlightThinking = computed(() => Boolean(inFlight()?.thinking));
  const activeToolCalls = (): ToolCallRecord[] => snap()?.active_tool_calls ?? [];
  const runningTools = () => snap()?.running_tools ?? [];
  const pendingApprovals = () => snap()?.pending_approvals ?? [];
  const pendingSteers = () => snap()?.pending_steers ?? [];
  const activeMode = () => store.activePermissionMode();
  const activeThinking = () =>
    snap()?.session_meta.thinking_level ?? store.configSummary()?.thinking_level ?? "off";
  const activeModelId = () => {
    const m = snap()?.session_meta.model;
    if (m) return m;
    const c = store.configSummary();
    return c?.has_model ? `${c.provider}/${c.model_id}` : "";
  };
  const activeSessionTrusted = () => store.activeSessionWorkspaceTrusted();
  const activeWs = () => store.activeWorkspace();

  const avatarPopoverOpen = linkedSignal<boolean>(() => {
    void store.activeSessionId();
    return false;
  });
  // Back to false for another session, and when a turn starts.
  const recentlyCompleted = linkedSignal<boolean>(() => {
    void store.activeSessionId();
    void isBusy();
    return false;
  });
  let doneTimer: ReturnType<typeof setTimeout> | null = null;
  let prevCompanionSessionId = "";
  let prevCompanionBusy = false;

  const clearDoneTimer = () => {
    if (doneTimer !== null) {
      clearTimeout(doneTimer);
      doneTimer = null;
    }
  };
  cleanup(clearDoneTimer);

  effect(() => {
    const sid = store.activeSessionId();
    const curSnap = snap();
    // A turn that the user stops is `aborting` for a moment: it is not over yet.
    const turnStatus = curSnap?.session_meta.status ?? "idle";
    const busyNow = turnStatus !== "idle";
    const stopReason = curSnap?.session_meta.last_stop_reason ?? null;
    const hasErr = Boolean(store.sessionError()?.trim() || curSnap?.session_meta.last_error?.trim());

    if (sid !== prevCompanionSessionId) {
      prevCompanionSessionId = sid;
      prevCompanionBusy = busyNow;
      clearDoneTimer();
      return;
    }

    if (busyNow) {
      clearDoneTimer();
    } else if (prevCompanionBusy && !hasErr && stopReason !== "cancelled" && stopReason !== "error") {
      clearDoneTimer();
      queueMicrotask(() => {
        if (store.activeSessionId() !== sid || isBusy()) return;
        recentlyCompleted.set(true);
        doneTimer = setTimeout(() => {
          doneTimer = null;
          recentlyCompleted.set(false);
        }, 8000);
      });
    }
    prevCompanionBusy = busyNow;
  });

  const companionState = computed<CompanionState>(() =>
    deriveCompanionState({
      link: store.connected() ? "online" : store.connecting() ? "connecting" : "offline",
      snapshot: snap(),
      pendingApprovalsCount: pendingApprovals().length,
      pendingQuestionsCount: store.activeQuestions().length,
      runningSwarms: store.activeSessionSwarmRuns().filter((r) => r.status === "running"),
      sessionError: store.sessionError(),
      recentlyCompleted: recentlyCompleted(),
    }),
  );

  const avatarMoodLabel = (state: CompanionState): string => {
    if (state.activity === "offline") return t("avatar.mood.offline");
    if (state.activity === "connecting") return t("avatar.mood.connecting");
    switch (state.mood) {
      case "thinking":
        return t("avatar.mood.thinking");
      case "working":
        return t("avatar.mood.working");
      case "waiting_approval":
        return t("avatar.mood.waitingApproval");
      case "done":
        return t("avatar.mood.done");
      case "error":
        return t("avatar.mood.error");
      default:
        return t("avatar.mood.idle");
    }
  };

  const companionActivityText = (state: CompanionState): string => {
    switch (state.activity) {
      case "approval":
        return t("avatar.activity.approval", { count: state.waiting_count ?? 1 });
      case "question":
        return t("avatar.activity.question", { count: state.waiting_count ?? 1 });
      case "swarm":
        return t("avatar.activity.swarm", {
          done: state.swarm_done ?? 0,
          total: state.swarm_total ?? 0,
        });
      case "tool":
        return t("avatar.activity.tool", { tool: state.tool_name ?? "tool" });
      case "thinking":
        return t("avatar.activity.thinking");
      case "connecting":
        return t("avatar.activity.connecting");
      case "responding":
        return t("avatar.activity.responding");
      case "done":
        return t("avatar.activity.done");
      case "error":
        return t("avatar.activity.error");
      case "offline":
        return t("avatar.activity.offline");
      default:
        return t("avatar.activity.idle");
    }
  };

  const companionName = () => store.avatarConfig().name.trim() || "Pipi";
  /** The active custom avatar, and then the newest ones: two in all. */
  const quickFaces = () => {
    const activeId = store.avatarConfig().active_id;
    const faces = store.avatarFaces();
    return [...faces.filter((f) => f.id === activeId), ...faces.filter((f) => f.id !== activeId)].slice(
      0,
      2,
    );
  };
  const dirtyFileCount = () => {
    const gs = store.gitStatus();
    if (!gs) return 0;
    return gs.staged.length + gs.modified.length + gs.untracked.length;
  };

  // Derive from serialized keys only (without reading `snap()` inside the outer `computed`) so
  // streaming deltas do not invalidate `sessionModels` / `sessionThinkingLevels` and remount the
  // model and thinking selector triggers on every frame.
  const sessionModelsKey = computed(() => JSON.stringify(snap()?.session_meta.models ?? []));
  const sessionModels = computed<ModelChoice[]>(() => JSON.parse(sessionModelsKey()) as ModelChoice[]);
  const sessionThinkingLevelsKey = computed(() =>
    JSON.stringify(snap()?.session_meta.thinking_levels ?? []),
  );
  const sessionThinkingLevels = computed<string[]>(
    () => JSON.parse(sessionThinkingLevelsKey()) as string[],
  );

  const anchors = computed(() => extractChatAnchors(committed()));
  const hasMilestones = computed(() => anchors().some((a) => a.isMilestone));
  const filteredAnchors = computed(() =>
    filterChatAnchors(anchors(), hasMilestones() ? anchorFilter() : "all"),
  );
  const activeAnchorId = computed(() =>
    findActiveAnchorId(anchors(), visibleTopIndex(), tailFollowing()),
  );
  const railAnchors = computed(() => selectRailAnchors(anchors(), activeAnchorId(), 20));

  const anchorKindLabel = (a: ChatAnchor): string => {
    switch (a.kind) {
      case "user":
        return `#${a.turnNumber ?? 1}`;
      case "swarm":
        return t("chat.anchors.kindSwarm");
      case "error":
        return t("chat.anchors.kindError");
      case "diff":
        return t("chat.anchors.kindDiff");
      case "code":
        return t("chat.anchors.kindCode");
      case "tools":
        return t("chat.anchors.kindTools", { count: a.toolCount });
      case "notice":
        return t("chat.anchors.kindNotice");
    }
  };

  const anchorPreviewText = (a: ChatAnchor): string => {
    if (a.title) return a.title;
    if (a.hasAttachment) return t("chat.anchors.attachmentFallback");
    return anchorKindLabel(a);
  };

  const anchorSummaryLabel = (a: ChatAnchor): string => {
    const preview = anchorPreviewText(a);
    const kind = anchorKindLabel(a);
    return preview === kind ? kind : `${kind} · ${preview}`;
  };

  const anchorTickBarClass = (a: ChatAnchor, active: boolean): string => {
    const size = active
      ? "h-1.5 w-3 rounded-full"
      : a.isMilestone
        ? "h-0.5 w-1.5 rounded-full"
        : "h-1 w-2.5 rounded-full";
    if (active) return `${size} bg-primary`;
    switch (a.kind) {
      case "error":
        return `${size} bg-destructive`;
      case "swarm":
        return `${size} bg-primary/70`;
      case "diff":
        return `${size} bg-ok`;
      default:
        return `${size} bg-muted-foreground/55`;
    }
  };

  // The timeline follows its tail while the reader is at the end. A scroll up pauses it; sending a
  // message or switching session resumes it.
  let timelineRef: ListRef | undefined;
  let followTail = true;
  let lastScrollY = 0;
  let lastSessionId = "";
  let lastCommittedCount = 0;

  const onTimelineScroll = (e: ScrollEvent) => {
    if (e.offset.y === lastScrollY) return;
    lastScrollY = e.offset.y;
    const distanceFromBottom = e.contentSize.height - (e.offset.y + e.size.height);
    followTail = distanceFromBottom <= TAIL_FOLLOW_THRESHOLD;
    tailFollowing.set(followTail);
    isScrolledUp.set(e.contentSize.height > e.size.height + 80 && !followTail);
  };

  const onTimelineViewableChange = (info: {
    viewableItems: { index: number; isViewable: boolean }[];
  }) => {
    let minIdx: number | null = null;
    for (const v of info.viewableItems) {
      if (v.isViewable && (minIdx === null || v.index < minIdx)) {
        minIdx = v.index;
      }
    }
    if (minIdx !== null) {
      visibleTopIndex.set(minIdx);
    }
  };

  const jumpToAnchor = (anchor: ChatAnchor) => {
    followTail = false;
    tailFollowing.set(false);
    visibleTopIndex.set(anchor.messageIndex);
    isScrolledUp.set(anchor.messageIndex < Math.max(0, committed().length - 1));
    timelineRef?.scrollToIndex({ index: anchor.messageIndex, animated: true, viewPosition: 0 });
    anchorsOpen.set(false);
  };

  const jumpToTop = () => {
    followTail = false;
    tailFollowing.set(false);
    visibleTopIndex.set(0);
    isScrolledUp.set(committed().length > 1);
    timelineRef?.scrollToOffset({ offset: 0, animated: true });
    anchorsOpen.set(false);
  };

  const jumpToLatest = () => {
    followTail = true;
    tailFollowing.set(true);
    isScrolledUp.set(false);
    visibleTopIndex.set(committed().length > 0 ? committed().length - 1 : null);
    timelineRef?.scrollToEnd({ animated: true });
    anchorsOpen.set(false);
  };

  let scrollRafId: number | null = null;
  const scheduleScrollToEnd = () => {
    if (scrollRafId !== null) return;
    scrollRafId = requestAnimationFrame(() => {
      scrollRafId = null;
      if (followTail) timelineRef?.scrollToEnd({ animated: false });
    });
  };
  cleanup(() => {
    if (scrollRafId !== null) {
      cancelAnimationFrame(scrollRafId);
      scrollRafId = null;
    }
  });

  effect(() => {
    const sessionId = store.activeSessionId();
    const messages = committed();
    const live = inFlight();
    void (live?.text.length ?? 0);
    void hasInFlightThinking();
    void activeToolCalls().length;
    void runningTools().length;
    void pendingSteers().length;

    if (sessionId !== lastSessionId) {
      lastSessionId = sessionId;
      wasInFlight = Boolean(live);
      followTail = true;
    } else {
      const lastMsg = messages[messages.length - 1];
      if (wasInFlight && !live && lastMsg && lastMsg.role === "assistant") {
        store.iui.promoteInFlight(sessionId, lastMsg.id);
      }
      wasInFlight = Boolean(live);
      if (messages.length > lastCommittedCount && lastMsg?.role === "user") {
        followTail = true;
      }
    }
    lastCommittedCount = messages.length;

    if (followTail) scheduleScrollToEnd();
  });

  const starterCards = (): { icon: IconName; title: string; prompt: string }[] => [
    { icon: "folder-open", title: t("chat.starterExploreTitle"), prompt: t("chat.starter1") },
    { icon: "git-compare", title: t("chat.starterReviewTitle"), prompt: t("chat.starter2") },
    { icon: "compass", title: t("chat.starterPlanTitle"), prompt: t("chat.starterPlanPrompt") },
    { icon: "panel-right", title: t("chat.starterBtwTitle"), prompt: t("chat.starter3") },
  ];

  const sessionHeading = () => {
    const cur = snap();
    if (!cur) return t("chat.defaultHeading");
    const firstUser = committed().find((m) => m.role === "user")?.text.trim();
    if (firstUser) {
      return firstUser.length > 56 ? `${firstUser.slice(0, 55)}…` : firstUser;
    }
    return t("chat.sessionHeading", { id: cur.session_meta.session_id.slice(0, 14) });
  };

  const slashSuggestions = () => {
    const text = draft();
    const m = /^\/([^\s]*)$/.exec(text.trimStart());
    if (!m) return [];
    const q = m[1].toLowerCase();
    const base = [
      ...(snap()?.session_meta.commands ?? []),
      { name: "compact", description: t("chat.slashCompactDesc") },
      { name: "context", description: t("chat.slashContextDesc") },
      { name: "btw", description: t("chat.slashBtwDesc") },
      { name: "avatar", description: t("chat.slashAvatarDesc") },
    ];
    const seen = new Set<string>();
    return base
      .filter((c) => {
        const clean = c.name.replace(/^\//, "");
        if (seen.has(clean)) return false;
        seen.add(clean);
        return !q || clean.toLowerCase().includes(q);
      })
      .slice(0, 8);
  };

  const handleDraftChange = (val: string) => {
    draft.set(val);
    slashIndex.set(0);
    fileIndex.set(0);
    autocompleteTouched.set(false);
    if (!val.trim()) {
      composerHeight.set(MIN_COMPOSER_HEIGHT);
    }
    const atMatch = /(?:^|\s)@([^\s@]*)$/.exec(val);
    if (atMatch && store.connected()) {
      const q = atMatch[1];
      void store.listWorkspaceFiles(q, 10).then((items) => {
        fileSuggestions.set(items);
        fileIndex.set(0);
      });
    } else if (fileSuggestions().length > 0) {
      fileSuggestions.set([]);
    }
  };

  const agentCommand = (name: string) =>
    (snap()?.session_meta.commands ?? []).some((c) => c.name.replace(/^\//, "") === name);

  const applySlashCommand = (name: string) => {
    const clean = name.replace(/^\//, "");
    autocompleteTouched.set(false);
    if (clean === "compact") {
      draft.set("");
      composerHeight.set(MIN_COMPOSER_HEIGHT);
      void store.compactActiveSession();
      return;
    }
    if (clean === "context" && !agentCommand("context")) {
      draft.set("");
      composerHeight.set(MIN_COMPOSER_HEIGHT);
      void store.showContext("local");
      return;
    }
    if (clean === "avatar" && !agentCommand("avatar")) {
      draft.set("");
      composerHeight.set(MIN_COMPOSER_HEIGHT);
      store.openAvatarStudio();
      return;
    }
    draft.set(`/${clean} `);
    composerRef?.focus();
  };

  const applyFileSuggestion = (relPath: string) => {
    autocompleteTouched.set(false);
    const next = draft().replace(/@([^\s@]*)$/, `@${relPath} `);
    draft.set(next);
    fileSuggestions.set([]);
    composerRef?.focus();
  };

  const scrollAutocompleteIndexIntoView = (kind: "slash" | "file", index: number) => {
    const scrollRef = kind === "slash" ? slashScrollRef : fileScrollRef;
    if (!scrollRef) return;
    const bounds = (kind === "slash" ? slashRowBounds : fileRowBounds).get(index);
    const curY = kind === "slash" ? slashScrollY : fileScrollY;
    const viewH = kind === "slash" ? slashViewportH : fileViewportH;
    const rowTop = bounds?.y ?? index * 34;
    const rowH = bounds?.height ?? 32;
    const targetY = computeScrollIntoViewY(rowTop, rowH, curY, viewH, 4);
    if (targetY !== null) {
      scrollRef.scrollTo({ y: targetY, animated: false });
      if (kind === "slash") slashScrollY = targetY;
      else fileScrollY = targetY;
    }
  };

  // Keyboard navigation for Slash (/) & @file autocomplete (Up/Down/Tab, only while composer has focus).
  let disposeAutocompleteKeys: (() => void) | null = null;
  effect(() => {
    if (disposeAutocompleteKeys) {
      try {
        disposeAutocompleteKeys();
      } catch {
        // Ignore cleanup errors on test hosts.
      }
      disposeAutocompleteKeys = null;
    }
    const slashLen = slashSuggestions().length;
    const fileLen = fileSuggestions().length;
    const active =
      composerFocused() &&
      (slashLen > 0 || fileLen > 0) &&
      !composing() &&
      !store.commandPaletteOpen() &&
      store.activeMenu() === null;
    if (!active) return;

    const acceptCurrent = () => {
      const sl = slashSuggestions();
      if (sl.length > 0) {
        const picked = sl[clampSelection(slashIndex(), sl.length)];
        if (picked) applySlashCommand(picked.name);
        return;
      }
      const fl = fileSuggestions();
      if (fl.length > 0) {
        const picked = fl[clampSelection(fileIndex(), fl.length)];
        if (picked) applyFileSuggestion(picked);
      }
    };

    try {
      const bound = keymap.bind(
        {
          down: () => {
            autocompleteTouched.set(true);
            if (slashSuggestions().length > 0) {
              const next = stepSelection(slashIndex(), 1, slashSuggestions().length);
              slashIndex.set(next);
              scrollAutocompleteIndexIntoView("slash", next);
            } else if (fileSuggestions().length > 0) {
              const next = stepSelection(fileIndex(), 1, fileSuggestions().length);
              fileIndex.set(next);
              scrollAutocompleteIndexIntoView("file", next);
            }
          },
          up: () => {
            autocompleteTouched.set(true);
            if (slashSuggestions().length > 0) {
              const next = stepSelection(slashIndex(), -1, slashSuggestions().length);
              slashIndex.set(next);
              scrollAutocompleteIndexIntoView("slash", next);
            } else if (fileSuggestions().length > 0) {
              const next = stepSelection(fileIndex(), -1, fileSuggestions().length);
              fileIndex.set(next);
              scrollAutocompleteIndexIntoView("file", next);
            }
          },
          tab: () => acceptCurrent(),
        },
        { when: "always", overFocused: true, repeat: true },
      );
      if (typeof bound === "function") {
        disposeAutocompleteKeys = bound;
      }
    } catch {
      // Headless or restricted test hosts may omit keymap.bind.
    }
  });
  cleanup(() => {
    try {
      disposeAutocompleteKeys?.();
    } catch {
      // Ignore cleanup errors.
    }
    disposeAutocompleteKeys = null;
  });

  // Claude Code-style Shift+Tab cycles safe permission modes (`ask` -> `auto` -> `plan` -> `ask`)
  // strictly while the main chat composer has focus so Shift+Tab still moves focus everywhere else.
  let disposeModeCycleKey: (() => void) | null = null;
  effect(() => {
    if (disposeModeCycleKey) {
      try {
        disposeModeCycleKey();
      } catch {
        // Ignore cleanup errors.
      }
      disposeModeCycleKey = null;
    }
    const canCycle =
      composerFocused() &&
      hasSnap() &&
      store.activeTab() === "chat" &&
      !store.setupWizardOpen() &&
      !store.commandPaletteOpen() &&
      store.activeMenu() === null &&
      !composing();
    if (!canCycle) return;
    try {
      const bound = keymap.bind(
        "shift+tab",
        () => {
          const next = nextSafePermissionMode(activeMode());
          void store.setActivePermissionMode(next);
        },
        { when: "always", overFocused: true },
      );
      if (typeof bound === "function") {
        disposeModeCycleKey = bound;
      }
    } catch {
      // Ignore on hosts without keymap support.
    }
  });
  cleanup(() => {
    try {
      disposeModeCycleKey?.();
    } catch {
      // Ignore cleanup errors.
    }
    disposeModeCycleKey = null;
  });

  const handleAttachImage = () => {
    attachError.set(null);
    const p = attachPath().trim();
    if (!p) return;
    try {
      const att = store.readImageAttachment(p);
      attachments.update((prev) => [...prev, att]);
      attachPath.set("");
      attachOpen.set(false);
    } catch (err) {
      attachError.set(err instanceof Error ? err.message : String(err));
    }
  };

  const attachPathsOrMention = (paths: readonly string[]) => {
    attachError.set(null);
    const mentions: string[] = [];
    const errors: string[] = [];
    const baseCwd = snap()?.session_meta.cwd || store.activeWorkspacePath();
    for (const rawPath of paths) {
      if (!rawPath) continue;
      if (isImageFile(rawPath)) {
        try {
          const att = store.readImageAttachment(rawPath);
          attachments.update((prev) => [...prev, att]);
        } catch (err) {
          errors.push(err instanceof Error ? err.message : String(err));
        }
      } else {
        const mentionPath = formatFileMentionPath(rawPath, baseCwd, store.normalizePathForCompare);
        if (mentionPath) mentions.push(`@${mentionPath}`);
      }
    }
    if (mentions.length > 0) {
      const cur = draft();
      const sep = cur.length === 0 || /\s$/.test(cur) ? "" : " ";
      handleDraftChange(`${cur}${sep}${mentions.join(" ")} `);
      composerRef?.focus();
    }
    if (errors.length > 0) {
      attachError.set(errors.join("; "));
    }
  };

  const handleComposerPaste = (e: PasteEvent) => {
    // When the clipboard carries text alongside an image (e.g. copied spreadsheet cells), let the
    // input insert the text without also attaching a rasterized image duplicate.
    const hasText = Boolean(e.text && e.text.length > 0);
    if (!hasText) {
      const pasteErrors: string[] = [];
      if (e.tooLarge && e.tooLarge.length > 0) {
        pasteErrors.push(t("chat.pasteImageTooLarge", { name: e.tooLarge[0]!.name }));
      }
      if (e.files && e.files.length > 0) {
        const validFiles: { file: File; mime: string }[] = [];
        for (const f of e.files) {
          const mime = resolveSupportedImageMime(f.name, f.type);
          if (!mime) {
            if (f.type?.toLowerCase().startsWith("image/") || /\.(tiff?|bmp|svg|heic|avif)$/i.test(f.name)) {
              pasteErrors.push(t("chat.pasteUnsupportedImage", { name: f.name || f.type }));
            }
            continue;
          }
          if (f.size > MAX_IMAGE_ATTACHMENT_BYTES) {
            pasteErrors.push(t("chat.pasteImageTooLarge", { name: f.name || "image" }));
            continue;
          }
          validFiles.push({ file: f, mime });
        }
        if (validFiles.length > 0) {
          void Promise.all(
            validFiles.map(async ({ file: f, mime }) => {
              const buf = await f.arrayBuffer();
              if (buf.byteLength > MAX_IMAGE_ATTACHMENT_BYTES) {
                attachError.set(t("chat.pasteImageTooLarge", { name: f.name || "image" }));
                return;
              }
              const att: PromptAttachment = {
                kind: "image",
                mime_type: mime,
                data: bytesToBase64(new Uint8Array(buf)),
                name: f.name || "pasted-image.png",
              };
              attachments.update((prev) => [...prev, att]);
            }),
          ).catch((err) => {
            attachError.set(err instanceof Error ? err.message : String(err));
          });
        }
      }
      if (pasteErrors.length > 0) {
        attachError.set(pasteErrors.join("; "));
      }
    }
    if (e.uris && e.uris.length > 0) {
      const decoded = e.uris
        .map((u) => parseFileUriToPath(u))
        .filter((p): p is string => Boolean(p));
      if (decoded.length > 0) {
        attachPathsOrMention(decoded);
      }
    }
  };

  const handleComposerSubmit = (text: string) => {
    if (composing()) return;
    if (autocompleteTouched()) {
      const sl = slashSuggestions();
      if (sl.length > 0) {
        const picked = sl[clampSelection(slashIndex(), sl.length)];
        if (picked) {
          applySlashCommand(picked.name);
          return;
        }
      }
      const fl = fileSuggestions();
      if (fl.length > 0) {
        const picked = fl[clampSelection(fileIndex(), fl.length)];
        if (picked) {
          applyFileSuggestion(picked);
          return;
        }
      }
    }
    const trimmed = text.trim();
    const atts = attachments();
    if (!trimmed && atts.length === 0) return;
    draft.set("");
    composerHeight.set(MIN_COMPOSER_HEIGHT);
    attachments.set([]);
    attachError.set(null);
    fileSuggestions.set([]);
    autocompleteTouched.set(false);
    tailFollowing.set(true);
    void store.sendPromptOrSteer(trimmed, atts);
  };

  const handleBtwSubmit = (text: string) => {
    if (btwComposing()) return;
    const trimmed = text.trim();
    if (!trimmed) return;
    btwDraft.set("");
    void store.askBtw(trimmed);
  };

  const copyCode = async (msgId: string, code: string) => {
    const ok = await store.copyTextToClipboard(code);
    if (ok) {
      copiedMsgId.set(msgId);
    }
  };

  const copyMessage = async (msgId: string, markdown: string) => {
    const text = store.iui.snapshotMarkdown(store.activeSessionId(), msgId, markdown);
    const ok = await store.copyTextToClipboard(text);
    if (ok) {
      copiedFullMsgId.set(msgId);
    }
  };

  const insertLineIntoComposer = (line: string) => {
    const cur = draft();
    const next = cur.trim().length === 0 ? line : `${cur.replace(/\n+$/, "")}\n${line}`;
    handleDraftChange(next);
    composerRef?.focus();
  };

  const renderAssistantIui = (
    messageKey: string,
    markdown: () => string,
    messageClosed: boolean,
  ) => {
    return (node: Parameters<typeof store.iui.resolveCustomBlock>[2]) => {
      if (node.name !== "iui") {
        return <Text>{node.text ?? ""}</Text>;
      }
      const sid = store.activeSessionId();
      const { ordinal, source, closed } = store.iui.resolveCustomBlock(
        markdown(),
        messageClosed,
        node,
      );
      const entry = store.iui.sync(sid, messageKey, ordinal, source, closed);
      return (
        <IntelligentUiBlock
          store={store.iui}
          entry={entry}
          testIDPrefix={`chat-iui-${messageKey}-${ordinal}`}
          onInsertIntoInput={insertLineIntoComposer}
        />
      );
    };
  };

  const contextMeterText = () => {
    const loc = currentLocaleTag();
    const ctx = snap()?.session_meta.context_usage;
    if (ctx && ctx.size > 0) {
      const pct = Math.round((ctx.used / ctx.size) * 100);
      return t("chat.contextMeter", {
        used: ctx.used.toLocaleString(loc),
        size: ctx.size.toLocaleString(loc),
        pct,
      });
    }
    const u = snap()?.session_meta.last_usage;
    if (u && u.total_tokens > 0) {
      return t("chat.lastTurnTokens", { tokens: u.total_tokens.toLocaleString(loc) });
    }
    return t("chat.contextEmpty");
  };

  const headerSwarmRun = () => {
    const activeRunning = store.activeSessionSwarmRuns().find((r) => r.status === "running");
    if (activeRunning) return activeRunning;
    return store.runningSwarmRuns()[0] ?? null;
  };

  const modePillClass = () => {
    const m = activeMode();
    if (m === "plan") return COMPOSER_PILL_PLAN;
    if (m === "always-approve") return COMPOSER_PILL_WARN;
    return modePickerOpen() ? COMPOSER_PILL_BTN_ACTIVE : COMPOSER_PILL_BTN;
  };

  const modeTextClass = () => {
    const m = activeMode();
    if (m === "plan") return "text-xs font-semibold text-primary";
    if (m === "always-approve") return "text-xs font-semibold text-destructive";
    return "text-xs font-medium text-foreground";
  };

  const modeIconClass = () => {
    const m = activeMode();
    if (m === "plan") return "tint-primary";
    if (m === "always-approve") return "tint-destructive";
    if (m === "auto") return "tint-ok";
    return "tint-muted-foreground";
  };

  const permissionModes = () => [
    {
      id: "ask" as const,
      icon: "shield-check" as IconName,
      label: stateLabel("mode", "ask"),
      desc: t("chat.modeAskDesc"),
      disabled: false,
      destructive: false,
    },
    {
      id: "auto" as const,
      icon: "zap" as IconName,
      label: stateLabel("mode", "auto"),
      desc: t("chat.modeAutoDesc"),
      disabled: false,
      destructive: false,
    },
    {
      id: "plan" as const,
      icon: "compass" as IconName,
      label: stateLabel("mode", "plan"),
      desc: t("chat.modePlanDesc"),
      disabled: false,
      destructive: false,
    },
    {
      id: "always-approve" as const,
      icon: "alert-triangle" as IconName,
      label: activeSessionTrusted()
        ? stateLabel("mode", "always-approve")
        : t("menu.session.alwaysApproveTrustRequired"),
      desc: t("chat.modeAlwaysDesc"),
      disabled: !activeSessionTrusted(),
      destructive: true,
    },
  ];

  return (
    <ResizablePanelGroup
      axis="horizontal"
      class="flex-1 bg-background min-w-0"
      handleClass="bg-border/60 group-hover:bg-primary/60 group-active:bg-primary"
      handleThumbClass="h-8 w-[3px] rounded-full bg-muted-foreground opacity-0 group-hover:opacity-60 transition"
    >
      {/* Main Conversation Column */}
      <ResizablePanel minSize={380} class="flex-col min-w-0 overflow-hidden bg-background">
        {/* Slim Single-Line Contextual Header (model/think/mode controls live in the Composer Dock) */}
        <View class="border-b border-border/70 bg-background px-5 py-2 min-w-0 overflow-hidden">
          <View class="flex-row items-center justify-between gap-3 min-w-0">
            <View class="flex-1 flex-row items-center gap-2.5 min-w-0">
              <If when={store.avatarConfig().enabled}>
                <Popover
                  open={avatarPopoverOpen()}
                  onOpenChange={({ open }) => avatarPopoverOpen.set(open)}
                  placement="bottom"
                  align="start"
                  offset={6}
                  margin={12}
                  popupClass="w-80 max-w-80 rounded-xl border border-border bg-popover p-3 gap-2.5 shadow-lg transition-all duration-150"
                  popupStartingClass={MENU_POPUP_STARTING}
                  popupEndingClass={MENU_POPUP_ENDING}
                  trigger={
                    <Button
                      testID="chat-avatar-btn"
                      selected={avatarPopoverOpen()}
                      accessibilityLabel={t("avatar.headerA11y", {
                        name: companionName(),
                        mood: avatarMoodLabel(companionState()),
                      })}
                      tooltip={
                        <AppTooltip
                          label={`${companionName()} · ${companionActivityText(companionState())}`}
                          placement="bottom"
                        />
                      }
                      class="shrink-0 flex-row items-center gap-2 rounded-xl bg-transparent p-0.5 hover:bg-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AvatarPortrait
                        store={store}
                        mood={companionState().mood}
                        activity={companionState().activity}
                        size={36}
                        showMoodDot
                        testID="chat-avatar-portrait"
                      />
                    </Button>
                  }
                >
                  <View testID="chat-avatar-popover" class="w-full min-w-0 gap-2.5 bg-popover">
                    <View class="flex-row items-center gap-2.5 min-w-0">
                      <AvatarPortrait
                        store={store}
                        mood={companionState().mood}
                        activity={companionState().activity}
                        size={52}
                        showMoodDot
                        testID="chat-avatar-popover-portrait"
                      />
                      <View class="flex-1 min-w-0 gap-0.5">
                        <View class="flex-row items-center gap-1.5 min-w-0">
                          <Text
                            testID="chat-avatar-popover-name"
                            class="line-clamp-1 text-sm font-semibold text-popover-foreground"
                          >
                            {companionName()}
                          </Text>
                          <View class="shrink-0 rounded-full border border-border/70 bg-muted px-2 py-0.5">
                            <Text
                              testID="chat-avatar-popover-mood"
                              class="text-[11px] font-medium text-foreground"
                            >
                              {avatarMoodLabel(companionState())}
                            </Text>
                          </View>
                        </View>
                        <Text
                          testID="chat-avatar-popover-activity"
                          class="text-xs text-muted-foreground"
                        >
                          {companionActivityText(companionState())}
                        </Text>
                      </View>
                    </View>

                    {/* A question has its card above the composer of this same page. */}
                    <If when={companionState().activity === "approval"}>
                      <Button
                        testID="chat-avatar-jump-approvals"
                        onPress={() => {
                          avatarPopoverOpen.set(false);
                          store.setupWizardOpen.set(false);
                          store.activeTab.set("approvals");
                        }}
                        class="min-h-7 w-full flex-row items-center justify-center gap-1.5 rounded-lg border border-warn/50 bg-warn/15 px-2.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="shield-alert" size={12} class="tint-warn" />
                        <Text class="text-xs font-medium text-foreground">
                          {t("avatar.popover.reviewPending")}
                        </Text>
                      </Button>
                    </If>

                    <If when={companionState().activity === "swarm"}>
                      <Button
                        testID="chat-avatar-jump-swarm"
                        onPress={() => {
                          avatarPopoverOpen.set(false);
                          store.openChatSwarmPanel();
                        }}
                        class="min-h-7 w-full flex-row items-center justify-center gap-1.5 rounded-lg border border-primary/40 bg-primary/10 px-2.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="users" size={12} class="tint-primary" />
                        <Text class="text-xs font-medium text-foreground">
                          {t("avatar.popover.inspectSwarm")}
                        </Text>
                      </Button>
                    </If>

                    <View class="gap-1.5 border-t border-border/60 pt-2">
                      <Text class="text-[11px] font-medium text-muted-foreground">
                        {t("avatar.popover.quickSwitch")}
                      </Text>
                      <View class="flex-row flex-wrap gap-1.5">
                        {BUILTIN_AVATAR_PRESETS.map((preset) => {
                          const selected = () => store.avatarConfig().active_id === preset.activeId;
                          return (
                            <Button
                              testID={`chat-avatar-quick-${preset.id}`}
                              selected={selected()}
                              onPress={() => {
                                store.selectAvatarId(preset.activeId);
                              }}
                              class={
                                selected()
                                  ? "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-primary bg-primary/12 px-2 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                  : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-border/70 bg-card px-2 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                              }
                            >
                              <AvatarPortrait
                                store={store}
                                activeId={preset.activeId}
                                mood="idle"
                                size={18}
                                showRing={false}
                              />
                              <Text class="text-xs font-medium text-foreground">
                                {t(preset.nameKey)}
                              </Text>
                            </Button>
                          );
                        })}
                        {quickFaces()
                          .map((face) => {
                            const selected = () => store.avatarConfig().active_id === face.id;
                            return (
                              <Button
                                testID={`chat-avatar-quick-face-${face.id}`}
                                selected={selected()}
                                onPress={() => {
                                  store.selectAvatarId(face.id);
                                }}
                                class={
                                  selected()
                                    ? "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-primary bg-primary/12 px-2 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                    : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-border/70 bg-card px-2 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                }
                              >
                                <AvatarPortrait
                                  store={store}
                                  activeId={face.id}
                                  mood="idle"
                                  size={18}
                                  showRing={false}
                                />
                                <Text class="max-w-20 line-clamp-1 text-xs font-medium text-foreground">
                                  {face.name}
                                </Text>
                              </Button>
                            );
                          })}
                      </View>
                    </View>

                    <View class="flex-row items-center gap-1.5 border-t border-border/60 pt-2">
                      <Button
                        testID="chat-avatar-open-studio-btn"
                        onPress={() => {
                          avatarPopoverOpen.set(false);
                          store.openAvatarStudio({ tab: "presets" });
                        }}
                        class="flex-1 min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="sparkles" size={12} class="tint-primary-foreground" />
                        <Text class="text-xs font-medium text-primary-foreground">
                          {t("avatar.popover.openStudio")}
                        </Text>
                      </Button>
                      <Button
                        testID="chat-avatar-import-btn"
                        onPress={() => {
                          avatarPopoverOpen.set(false);
                          store.openAvatarStudio({ tab: "import" });
                        }}
                        class="min-h-7 flex-row items-center justify-center gap-1 rounded-lg border border-border bg-card px-2.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="upload" size={12} class="tint-foreground" />
                        <Text class="text-xs font-medium text-foreground">
                          {t("avatar.popover.importMedia")}
                        </Text>
                      </Button>
                    </View>
                  </View>
                </Popover>
              </If>
              <View class="flex-1 min-w-0 gap-0.5">
                <View class="flex-row items-center gap-2 min-w-0">
                  {/* The companion has a status dot of its own, and it also shows "offline". */}
                  <If when={isBusy() && !store.avatarConfig().enabled}>
                    <LivePulseDot
                      running={() => true}
                      activeClass="shrink-0 text-xs font-semibold text-primary"
                      idleClass="shrink-0 text-xs font-semibold text-primary"
                      glyph="●"
                    />
                  </If>
                  <If when={!isBusy() && !store.avatarConfig().enabled}>
                    <View
                      class={
                        hasSnap()
                          ? "shrink-0 h-2 w-2 rounded-full bg-ok"
                          : "shrink-0 h-2 w-2 rounded-full bg-muted-foreground/45"
                      }
                    />
                  </If>
                  <Text
                    testID="chat-session-title"
                    role="header"
                    accessibilityLevel={1}
                    class="flex-1 min-w-0 line-clamp-1 text-sm font-semibold text-foreground"
                  >
                    {sessionHeading()}
                  </Text>
                  <If when={store.avatarConfig().enabled}>
                    <View
                      testID="chat-avatar-mood-chip"
                      class="shrink-0 rounded-full border border-border/70 bg-card px-2 py-0.5"
                    >
                      <Text class="text-[11px] font-medium text-muted-foreground">
                        {`${companionName()} · ${avatarMoodLabel(companionState())}`}
                      </Text>
                    </View>
                  </If>
                  <If when={isCancelledIdle()}>
                    <View
                      testID="chat-cancelled-chip"
                      class="shrink-0 rounded-full border border-border/70 bg-muted px-2 py-0.5"
                    >
                      <Text class="text-[11px] font-medium text-muted-foreground">
                        {t("chat.cancelled")}
                      </Text>
                    </View>
                  </If>
                </View>
                <Text
                  testID="chat-session-status"
                  class="w-full min-w-0 line-clamp-1 pl-4 text-[11px] text-muted-foreground"
                >
                  {snap()
                    ? t("chat.statusLine", {
                        status: stateLabel("session", status()),
                        engine: snap()!.session_meta.engine,
                        mode: stateLabel("mode", snap()!.session_meta.permission_mode),
                      })
                    : t("chat.statusDisconnected")}
                </Text>
              </View>
            </View>

            <View class="shrink-0 flex-row items-center gap-1">
              <If when={Boolean(activeWs())}>
                <Button
                  testID="chat-diff-shortcut-btn"
                  accessibilityLabel={t("chat.diffShortcutA11y")}
                  tooltip={
                    <AppTooltip
                      label={t("chat.diffShortcutA11y")}
                      shortcut="mod+3"
                      placement="bottom"
                    />
                  }
                  onPress={() => {
                    store.setupWizardOpen.set(false);
                    store.activeTab.set("diff");
                  }}
                  class="min-h-7 flex-row items-center gap-1.5 rounded-lg bg-transparent px-2 py-1 hover:bg-accent/80 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="file-diff" size={13} class="tint-muted-foreground" />
                  <If when={dirtyFileCount() > 0}>
                    <View class="rounded-full bg-primary/15 px-1.5 py-0.5">
                      <Text class="font-mono text-[11px] font-semibold text-primary">
                        {String(dirtyFileCount())}
                      </Text>
                    </View>
                  </If>
                </Button>
              </If>
              <If when={hasSnap()}>
                <View
                  testID="chat-context-btn"
                  role="button"
                  accessibilityLabel={t("chat.contextBtnA11y")}
                  tooltip={<AppTooltip label={t("chat.contextBtnA11y")} placement="bottom" />}
                  onPress={() => void store.showContext("local")}
                  class="min-h-7 flex-row items-center gap-1.5 rounded-lg bg-transparent px-2 py-1 hover:bg-accent/80 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="gauge" size={13} class="tint-muted-foreground" />
                  <Text testID="chat-context-usage" class="text-xs text-muted-foreground">
                    {contextMeterText()}
                  </Text>
                </View>
              </If>
              <If when={hasSnap() && !isBusy()}>
                <Button
                  testID="chat-compact-btn"
                  accessibilityLabel={t("chat.compactA11y")}
                  tooltip={<AppTooltip label={t("chat.compactA11y")} placement="bottom" />}
                  onPress={() => void store.compactActiveSession()}
                  class={GHOST_ICON_BTN}
                >
                  <AppIcon name="minimize-2" size={13} class="tint-muted-foreground" />
                </Button>
              </If>
              <Button
                testID="chat-swarm-toggle-btn"
                selected={store.chatSwarmPanelOpen()}
                accessibilityLabel={t("chat.swarmPanel.toggleA11y")}
                tooltip={
                  <AppTooltip
                    label={t("chat.swarmPanel.toggleA11y")}
                    shortcut="mod+shift+s"
                    placement="bottom"
                  />
                }
                onPress={() => store.toggleChatSwarmPanel()}
                class={
                  store.chatSwarmPanelOpen()
                    ? "min-h-7 min-w-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-secondary px-2 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    : "min-h-7 min-w-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-transparent px-2 py-1 hover:bg-accent/80 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <AppIcon
                  name="kanban"
                  size={13}
                  class={headerSwarmRun() ? "tint-primary" : "tint-muted-foreground"}
                />
                <If when={headerSwarmRun() !== null}>
                  <View class="flex-row items-center gap-1">
                    <LivePulseDot
                      running={() => true}
                      activeClass="text-xs font-semibold text-primary"
                      idleClass="text-xs font-semibold text-primary"
                      glyph="●"
                    />
                    <Text class="font-mono text-xs font-semibold text-primary">
                      {(() => {
                        const run = headerSwarmRun();
                        return run ? `${run.counts.done}/${run.counts.total}` : "";
                      })()}
                    </Text>
                  </View>
                </If>
              </Button>
              <If when={anchors().length > 0}>
                <Popover
                  open={anchorsOpen()}
                  onOpenChange={({ open }) => anchorsOpen.set(open)}
                  placement="bottom"
                  align="end"
                  offset={6}
                  margin={12}
                  popupClass="w-80 max-w-80 rounded-xl border border-border bg-popover p-2 gap-1.5 shadow-lg transition-all duration-150"
                  popupStartingClass={MENU_POPUP_STARTING}
                  popupEndingClass={MENU_POPUP_ENDING}
                  trigger={
                    <Button
                      testID="chat-anchors-toggle-btn"
                      selected={anchorsOpen()}
                      accessibilityLabel={t("chat.anchors.toggleA11y")}
                      tooltip={<AppTooltip label={t("chat.anchors.toggleA11y")} placement="bottom" />}
                      class={
                        anchorsOpen()
                          ? "min-h-7 min-w-7 flex-row items-center justify-center gap-1 rounded-lg bg-secondary px-2 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                          : "min-h-7 min-w-7 flex-row items-center justify-center gap-1 rounded-lg bg-transparent px-2 py-1 hover:bg-accent/80 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      }
                    >
                      <AppIcon name="list-tree" size={13} class="tint-muted-foreground" />
                      <Text class="font-mono text-xs text-muted-foreground">
                        {String(anchors().length)}
                      </Text>
                    </Button>
                  }
                >
                  <View testID="chat-anchors-popover" class="w-full min-w-0 gap-1.5 bg-popover">
                    <View class="flex-row items-center justify-between gap-2 px-1">
                      <View class="flex-row items-center gap-1.5 min-w-0">
                        <Text class="text-xs font-semibold text-popover-foreground">
                          {t("chat.anchors.title")}
                        </Text>
                        <Text class="text-xs text-muted-foreground">
                          {t("chat.anchors.count", { count: anchors().length })}
                        </Text>
                      </View>
                      <View class="shrink-0 flex-row items-center gap-1">
                        <Button
                          testID="chat-anchor-top-btn"
                          accessibilityLabel={t("chat.anchors.jumpTop")}
                          tooltip={<AppTooltip label={t("chat.anchors.jumpTop")} placement="bottom" />}
                          onPress={jumpToTop}
                          class={GHOST_ICON_BTN_SM}
                        >
                          <AppIcon name="arrow-up" size={12} class="tint-foreground" />
                        </Button>
                        <Button
                          testID="chat-anchor-bottom-btn"
                          accessibilityLabel={t("chat.anchors.jumpLatest")}
                          tooltip={<AppTooltip label={t("chat.anchors.jumpLatest")} placement="bottom" />}
                          onPress={jumpToLatest}
                          class={GHOST_ICON_BTN_SM}
                        >
                          <AppIcon name="arrow-down" size={12} class="tint-foreground" />
                        </Button>
                      </View>
                    </View>
                    <If when={hasMilestones()}>
                      <View class="flex-row items-center gap-1 px-1">
                        <Button
                          testID="chat-anchors-filter-all"
                          selected={anchorFilter() === "all"}
                          onPress={() => anchorFilter.set("all")}
                          class={
                            anchorFilter() === "all"
                              ? "min-h-6 justify-center rounded-md bg-secondary px-2 py-0.5"
                              : "min-h-6 justify-center rounded-md bg-transparent px-2 py-0.5 hover:bg-accent"
                          }
                        >
                          <Text class="text-xs font-medium text-popover-foreground">
                            {t("chat.anchors.filterAll")}
                          </Text>
                        </Button>
                        <Button
                          testID="chat-anchors-filter-user"
                          selected={anchorFilter() === "user"}
                          onPress={() => anchorFilter.set("user")}
                          class={
                            anchorFilter() === "user"
                              ? "min-h-6 justify-center rounded-md bg-secondary px-2 py-0.5"
                              : "min-h-6 justify-center rounded-md bg-transparent px-2 py-0.5 hover:bg-accent"
                          }
                        >
                          <Text class="text-xs font-medium text-popover-foreground">
                            {t("chat.anchors.filterUser")}
                          </Text>
                        </Button>
                        <Button
                          testID="chat-anchors-filter-key"
                          selected={anchorFilter() === "key"}
                          onPress={() => anchorFilter.set("key")}
                          class={
                            anchorFilter() === "key"
                              ? "min-h-6 justify-center rounded-md bg-secondary px-2 py-0.5"
                              : "min-h-6 justify-center rounded-md bg-transparent px-2 py-0.5 hover:bg-accent"
                          }
                        >
                          <Text class="text-xs font-medium text-popover-foreground">
                            {t("chat.anchors.filterKey")}
                          </Text>
                        </Button>
                      </View>
                    </If>
                    <Scroll
                      testID="chat-anchors-list"
                      class="max-h-72 w-full min-w-0"
                      contentClass="gap-0.5 pr-2"
                    >
                      <If when={filteredAnchors().length === 0}>
                        <Text class="px-2 py-3 text-xs text-muted-foreground">
                          {t("chat.anchors.empty")}
                        </Text>
                      </If>
                      <Each of={filteredAnchors()} key={(a: ChatAnchor) => a.id}>
                        {(a) => {
                          const isActive = () => activeAnchorId() === a().id;
                          return (
                            <Button
                              testID={`chat-anchor-item-${a().id}`}
                              selected={isActive()}
                              onPress={() => jumpToAnchor(a())}
                              class={
                                isActive()
                                  ? `w-full min-w-0 flex-row items-center gap-2 rounded-lg bg-accent py-1.5 pr-2 ${a().isMilestone ? "pl-3" : "px-2"}`
                                  : `w-full min-w-0 flex-row items-center gap-2 rounded-lg bg-transparent py-1.5 pr-2 hover:bg-accent/80 ${a().isMilestone ? "pl-3" : "px-2"}`
                              }
                            >
                              <Text
                                class={
                                  a().kind === "error"
                                    ? "shrink-0 font-mono text-xs font-semibold text-destructive"
                                    : a().kind === "swarm"
                                      ? "shrink-0 font-mono text-xs font-semibold text-primary"
                                      : a().kind === "diff"
                                        ? "shrink-0 font-mono text-xs font-semibold text-ok"
                                        : "shrink-0 font-mono text-xs text-muted-foreground"
                                }
                              >
                                {anchorKindLabel(a())}
                              </Text>
                              <Text class="flex-1 min-w-0 line-clamp-1 text-xs text-popover-foreground">
                                {anchorPreviewText(a())}
                              </Text>
                              <If when={Boolean(a().steered)}>
                                <Text class="shrink-0 text-xs font-medium text-primary">
                                  {t("chat.steered")}
                                </Text>
                              </If>
                            </Button>
                          );
                        }}
                      </Each>
                    </Scroll>
                  </View>
                </Popover>
              </If>
              <Button
                testID="btw-toggle-btn"
                selected={store.btwOpen()}
                accessibilityLabel={t("chat.btwA11y")}
                tooltip={
                  <AppTooltip
                    label={store.btwOpen() ? t("chat.btwClose") : t("chat.btwOpen")}
                    shortcut="mod+/"
                    placement="bottom"
                  />
                }
                onPress={() => {
                  const next = !store.btwOpen();
                  if (next) store.chatSwarmPanelOpen.set(false);
                  store.btwOpen.set(next);
                }}
                class={store.btwOpen() ? GHOST_ICON_BTN_ACTIVE : GHOST_ICON_BTN}
              >
                <AppIcon
                  name="panel-right"
                  size={13}
                  class={store.btwOpen() ? "tint-foreground" : "tint-muted-foreground"}
                />
              </Button>
            </View>
          </View>
        </View>

        {/* Detailed usage card (`/context`, ACP X13) of the active session */}
        {store.contextCard() && store.contextCard()!.sessionId === store.activeSessionId() ? (
          <ContextCardPanel state={store.contextCard()!} onClose={() => store.closeContextCard()} />
        ) : null}

        {/* Protocol Version Mismatch Force-Drain Banner */}
        {store.protocolMismatch() ? (
          <View
            testID="chat-protocol-mismatch-banner"
            role="alert"
            class="flex-row flex-wrap items-center justify-between gap-2 border-b border-warn/40 bg-card px-5 py-2 overflow-hidden"
          >
            <Text class="flex-1 min-w-0 text-xs font-medium text-warn">
              {t("chat.protocolMismatch", { message: store.protocolMismatch() ?? "" })}
            </Text>
            <Button
              testID="chat-force-drain-reconnect-btn"
              onPress={() => void store.forceDrainAndReconnect()}
              class="shrink-0 min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-destructive px-3 py-1 hover:opacity-90"
            >
              <AppIcon name="rotate-cw" size={12} class="tint-destructive-foreground" />
              <Text class="text-xs font-medium text-destructive-foreground">
                {t("chat.forceDrainRestart")}
              </Text>
            </Button>
          </View>
        ) : null}

        {/* First-run setup & legacy ~/.pi-python migration strip */}
        <OnboardingBanner store={store} />

        {/* Visible session/engine error banner */}
        {store.sessionError() ? (
          <View
            testID="chat-session-error"
            role="alert"
            accessibilityLiveRegion="assertive"
            class="flex-row items-center justify-between gap-3 border-b border-destructive/30 bg-destructive/5 px-5 py-2 overflow-hidden"
          >
            <View class="flex-1 min-w-0 flex-row items-center gap-2">
              <AppIcon name="alert-triangle" size={13} class="tint-destructive" />
              <Text class="flex-1 min-w-0 text-xs font-medium text-destructive">
                {store.sessionError()}
              </Text>
            </View>
            <Button
              accessibilityLabel={t("chat.dismissErrorA11y")}
              tooltip={<AppTooltip label={t("chat.dismissErrorA11y")} />}
              onPress={() => store.sessionError.set(null)}
              class={GHOST_ICON_BTN_SM}
            >
              <AppIcon name="x" size={12} class="tint-destructive" />
            </Button>
          </View>
        ) : null}

        {/* Virtualized Editorial Message Timeline with floating key-content anchor rail */}
        <View class="relative flex-1 min-w-0 overflow-hidden bg-background">
          <List<CommittedMessage>
            testID="chat-timeline"
            each={committed()}
            keyExtractor={(m) => m.id}
            ref={(r) => {
              timelineRef = r;
            }}
            onScroll={onTimelineScroll}
            onViewableItemsChange={onTimelineViewableChange}
            initialScrollAtEnd
            class="flex-1 min-w-0 bg-background"
            contentClass="px-5 py-6 gap-5"
            header={
              store.activeHasMoreHistory() ? (
                <View class="w-full max-w-3xl self-center pb-1 items-center">
                  <Button
                    testID="chat-load-earlier-btn"
                    busy={store.loadingEarlier()}
                    onPress={() => void store.loadEarlierHistory(100)}
                    class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-full border border-border/70 bg-card px-4 py-1.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="history" size={12} class="tint-muted-foreground" />
                    <Text class="text-xs font-medium text-foreground">
                      {store.loadingEarlier() ? t("chat.loadingHistory") : t("chat.loadEarlier")}
                    </Text>
                  </Button>
                </View>
              ) : undefined
            }
            empty={
              <View class="w-full max-w-3xl self-center my-10 px-1 gap-6 items-center">
                <View class="items-center gap-3">
                  {store.avatarConfig().enabled ? (
                    <AvatarPortrait
                      store={store}
                      mood={companionState().mood}
                      activity={companionState().activity}
                      size={64}
                      showMoodDot
                      testID="chat-empty-avatar"
                    />
                  ) : (
                    <View class="h-11 w-11 items-center justify-center rounded-2xl border border-primary/25 bg-primary/10">
                      <AppIcon name="sparkles" size={20} class="tint-primary" />
                    </View>
                  )}
                  <View class="items-center gap-1">
                    <Text class="text-xl font-semibold text-foreground text-center">
                      {store.avatarConfig().enabled
                        ? t("avatar.emptyGreeting", { name: companionName() })
                        : t("chat.emptyTitle")}
                    </Text>
                    <Text class="text-xs text-muted-foreground text-center max-w-md">
                      {t("chat.emptyBody")}
                    </Text>
                  </View>
                  <View class="flex-row flex-wrap items-center justify-center gap-2 pt-0.5">
                    {activeWs() ? (
                      <View class="flex-row items-center gap-1.5 rounded-full border border-border/70 bg-card px-3 py-1">
                        <AppIcon name="folder-open" size={12} class="tint-muted-foreground" />
                        <Text class="text-xs font-medium text-foreground">
                          {pathTail(activeWs()!.path)}
                        </Text>
                        <View
                          class={
                            activeWs()!.trusted
                              ? "h-1.5 w-1.5 rounded-full bg-ok"
                              : "h-1.5 w-1.5 rounded-full bg-warn"
                          }
                        />
                      </View>
                    ) : null}
                    {store.avatarConfig().enabled ? (
                      <Button
                        testID="chat-empty-customize-avatar-btn"
                        onPress={() => store.openAvatarStudio({ tab: "presets" })}
                        class="min-h-7 flex-row items-center gap-1.5 rounded-full border border-border/70 bg-card px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="sparkles" size={12} class="tint-primary" />
                        <Text class="text-xs font-medium text-foreground">
                          {t("avatar.emptyCustomize")}
                        </Text>
                      </Button>
                    ) : null}
                    {!store.connected() ? (
                      <Button
                        testID="chat-empty-connect-btn"
                        onPress={() => void store.connectDaemon()}
                        class="min-h-7 flex-row items-center gap-1.5 rounded-full bg-primary px-3.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="plug" size={12} class="tint-primary-foreground" />
                        <Text class="text-xs font-medium text-primary-foreground">
                          {t("chat.connectToStart")}
                        </Text>
                      </Button>
                    ) : null}
                  </View>
                </View>

                <View class="w-full gap-2.5">
                  <Text class="px-1 text-[11px] font-semibold text-muted-foreground">
                    {t("chat.tryAsking")}
                  </Text>
                  <View class="w-full gap-2.5">
                    {[starterCards().slice(0, 2), starterCards().slice(2, 4)].map((row) => (
                      <View class="w-full flex-row gap-2.5">
                        {row.map((card) => (
                          <Button
                            onPress={() => {
                              handleDraftChange(card.prompt);
                              composerRef?.focus();
                            }}
                            class="flex-1 min-w-0 rounded-2xl border border-border/65 bg-card/85 p-3.5 items-start gap-1.5 hover:bg-card hover:border-border active:opacity-85 focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            <View class="flex-row items-center gap-2">
                              <View class="h-6 w-6 items-center justify-center rounded-lg bg-muted">
                                <AppIcon name={card.icon} size={13} class="tint-foreground" />
                              </View>
                              <Text class="text-xs font-semibold text-foreground">{card.title}</Text>
                            </View>
                            <Text class="w-full min-w-0 line-clamp-2 text-xs text-muted-foreground text-left">
                              {card.prompt}
                            </Text>
                          </Button>
                        ))}
                      </View>
                    ))}
                  </View>
                </View>
              </View>
            }
            footer={
              <View class="w-full max-w-3xl self-center gap-2.5 pt-1 min-w-0">
                {/* Live tool executions (U2: immediate running -> completed transition mid-turn).
                    Keyed `<Each>` keeps running cards mounted across streaming deltas so their
                    expand/open-board buttons stay clickable. */}
                <If when={activeToolCalls().length > 0}>
                  <View class="w-full gap-1.5 min-w-0">
                    <Each of={activeToolCalls()} key={(tc: ToolCallRecord) => tc.tool_call_id}>
                      {(tc) => (
                        <ToolCallCard
                          tc={tc}
                          onOpenSwarmBoard={(toolCallId) =>
                            store.openSwarmBoard(store.activeSessionId(), toolCallId)
                          }
                          onOpenSwarmSidePanel={(toolCallId) =>
                            store.openChatSwarmPanel(store.activeSessionId(), toolCallId)
                          }
                        />
                      )}
                    </Each>
                  </View>
                </If>
                <If when={activeToolCalls().length === 0 && runningTools().length > 0}>
                  <View class="w-full gap-1.5 min-w-0">
                    <Each of={runningTools()} key={(tool: RunningTool) => tool.tool_call_id}>
                      {(tool) => (
                        <View
                          testID={`chat-tool-${tool().tool_call_id}`}
                          class="w-full min-w-0 overflow-hidden rounded-xl border border-primary/35 bg-card px-3 py-2 gap-1.5 shadow-sm"
                        >
                          <View class="w-full min-w-0 flex-row items-center gap-2">
                            <LivePulseDot
                              running={() => true}
                              activeClass="shrink-0 text-xs font-semibold text-primary"
                              idleClass="shrink-0 text-xs font-semibold text-warn"
                              glyph="●"
                            />
                            <AppIcon
                              name={toolIconName(tool().name)}
                              size={12}
                              class="tint-muted-foreground"
                            />
                            <Text class="flex-1 min-w-0 line-clamp-1 text-xs font-medium text-foreground">
                              {t("chat.toolLabel", {
                                label: tool().name.replace(/\s+/g, " ").trim(),
                              })}
                            </Text>
                            <Text class="shrink-0 text-[11px] text-muted-foreground">
                              {`(${stateLabel("tool", tool().status)})`}
                            </Text>
                          </View>
                          <If when={Boolean(tool().output_tail)}>
                            <Text class="w-full min-w-0 line-clamp-2 pl-5 font-mono text-[11px] text-muted-foreground">
                              {tool().output_tail}
                            </Text>
                          </If>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>

                {/* Live reply (thinking and text) stays under the tool calls, open editorial style. */}
                {showLiveReply() ? (
                  <View
                    testID="chat-inflight-card"
                    class="w-full min-w-0 overflow-hidden border-l-2 border-primary/70 pl-3.5 py-1 gap-2"
                  >
                    <View class="flex-row items-center gap-2">
                      <LivePulseDot
                        running={() => true}
                        activeClass="shrink-0 text-xs font-semibold text-primary"
                        idleClass="shrink-0 text-xs font-semibold text-primary"
                        glyph="●"
                      />
                      <Text class="shrink-0 text-xs font-semibold text-foreground">
                        {t("chat.assistant")}
                      </Text>
                      <Text class="text-xs text-muted-foreground">{t("chat.streaming")}</Text>
                    </View>
                    {hasInFlightThinking() ? (
                      <ThinkingDisclosure
                        testID="chat-inflight-thinking"
                        streaming
                        text={() => inFlight()?.thinking ?? ""}
                      />
                    ) : null}
                    <TextView
                      testID="chat-inflight-text"
                      markdown={inFlight()?.text || "..."}
                      selectable
                      options={{ streaming: true }}
                      extensions={IUI_EXTENSIONS}
                      renderCustom={renderAssistantIui(
                        IUI_INFLIGHT_MESSAGE_KEY,
                        () => inFlight()?.text || "",
                        false,
                      )}
                      copyMarkdownText={() =>
                        store.iui.snapshotMarkdown(
                          store.activeSessionId(),
                          IUI_INFLIGHT_MESSAGE_KEY,
                          inFlight()?.text || "",
                        )
                      }
                      streamingCaret={<View class="ml-1 h-4 w-2 rounded-sm bg-primary" />}
                      typography="reading"
                      class="w-full min-w-0 text-foreground"
                    />
                  </View>
                ) : null}
              </View>
            }
          >
            {(item) => {
              const firstCode = () => extractFirstFencedCode(item().text);
              return (
                <View class="w-full min-w-0 gap-2.5">
                  {/* The records of the tool calls come between the user's message and the reply,
                      as in the live turn, tightly grouped as a subtle activity stack. */}
                  {(item().tool_calls ?? []).length > 0 ? (
                    <View
                      testID={`chat-msg-tools-${item().id}`}
                      class="w-full max-w-3xl self-center gap-1.5 min-w-0"
                    >
                      {(item().tool_calls ?? []).map((tc) => (
                        <ToolCallCard
                          tc={tc}
                          persisted
                          onOpenSwarmBoard={(toolCallId) =>
                            store.openSwarmBoard(store.activeSessionId(), toolCallId)
                          }
                          onOpenSwarmSidePanel={(toolCallId) =>
                            store.openChatSwarmPanel(store.activeSessionId(), toolCallId)
                          }
                        />
                      ))}
                    </View>
                  ) : null}
                  {/* Not in the card below: each event of the session brings new message objects,
                      and the card is built again. `Each` keeps a row by its key, so an open page
                      does not load again. */}
                  <Each
                    of={callsWithPage(item())}
                    key={(tc) => `${store.activeSessionId()} ${tc.tool_call_id}`}
                  >
                    {(tc) => (
                      <McpAppView
                        apps={store.mcpApps}
                        sessionId={store.activeSessionId()}
                        toolCallId={tc().tool_call_id}
                        app={tc().mcp_app!}
                      />
                    )}
                  </Each>
                  {item().role === "system" ? (
                    <NoticeCard testID={`chat-msg-${item().id}`} text={() => item().text} />
                  ) : isToolsOnly(item()) ? null : item().role === "user" ? (
                    /* User Message: sleek softly-tinted right-aligned pill without redundant header chrome */
                    <View class="w-full max-w-3xl self-center flex-row justify-end">
                      <View
                        testID={`chat-msg-${item().id}`}
                        role="group"
                        accessibilityLabel={t("chat.you")}
                        class="max-w-[82%] min-w-0 overflow-hidden rounded-2xl border border-border/55 bg-secondary/80 px-4 py-2.5 gap-1.5"
                      >
                        {item().steered || (item().attachments ?? []).length > 0 ? (
                          <View class="flex-row flex-wrap items-center gap-1.5 min-w-0">
                            {item().steered ? (
                              <View class="shrink-0 rounded-full bg-primary/15 px-2 py-0.5">
                                <Text class="text-[11px] font-semibold text-primary">
                                  {t("chat.steered")}
                                </Text>
                              </View>
                            ) : null}
                            {(item().attachments ?? []).length > 0 ? (
                              <View
                                testID={`chat-msg-attachments-${item().id}`}
                                class="flex-row flex-wrap gap-1.5 min-w-0"
                              >
                                {(item().attachments ?? []).map((att) => {
                                  const kb =
                                    typeof att.size_bytes === "number" && att.size_bytes > 0
                                      ? ` (${Math.max(1, Math.round(att.size_bytes / 1024))} KB)`
                                      : "";
                                  return (
                                    <View class="max-w-full flex-row items-center gap-1 rounded-full border border-border/70 bg-card/80 px-2.5 py-0.5 overflow-hidden">
                                      <AppIcon name="image" size={11} class="tint-muted-foreground" />
                                      <Text class="min-w-0 line-clamp-1 text-xs text-muted-foreground">
                                        {`${att.name ?? att.mime_type}${kb}`}
                                      </Text>
                                    </View>
                                  );
                                })}
                              </View>
                            ) : null}
                          </View>
                        ) : null}
                        <TextView
                          testID={`chat-msg-text-${item().id}`}
                          markdown={item().text}
                          selectable
                          typography="reading"
                          class="min-w-0 text-foreground"
                        />
                      </View>
                    </View>
                  ) : (
                    /* Assistant Message: open, borderless editorial prose on calm canvas */
                    <View
                      testID={`chat-msg-${item().id}`}
                      role="group"
                      accessibilityLabel={t("chat.assistant")}
                      class="w-full max-w-3xl self-center min-w-0 overflow-hidden px-1 py-0.5 gap-2"
                    >
                      {Boolean(item().thinking) ? (
                        <ThinkingDisclosure
                          testID={`chat-msg-thinking-${item().id}`}
                          text={() => item().thinking ?? ""}
                        />
                      ) : null}
                      {(item().attachments ?? []).length > 0 ? (
                        <View
                          testID={`chat-msg-attachments-${item().id}`}
                          class="flex-row flex-wrap gap-1.5 min-w-0"
                        >
                          {(item().attachments ?? []).map((att) => {
                            const kb =
                              typeof att.size_bytes === "number" && att.size_bytes > 0
                                ? ` (${Math.max(1, Math.round(att.size_bytes / 1024))} KB)`
                                : "";
                            return (
                              <View class="max-w-full flex-row items-center gap-1 rounded-full border border-border/70 bg-card px-2.5 py-0.5 overflow-hidden">
                                <AppIcon name="image" size={11} class="tint-muted-foreground" />
                                <Text class="min-w-0 line-clamp-1 text-xs text-muted-foreground">
                                  {`${att.name ?? att.mime_type}${kb}`}
                                </Text>
                              </View>
                            );
                          })}
                        </View>
                      ) : null}
                      <TextView
                        testID={`chat-msg-text-${item().id}`}
                        markdown={item().text}
                        selectable
                        extensions={IUI_EXTENSIONS}
                        renderCustom={renderAssistantIui(item().id, () => item().text, true)}
                        copyMarkdownText={() =>
                          store.iui.snapshotMarkdown(
                            store.activeSessionId(),
                            item().id,
                            item().text,
                          )
                        }
                        typography="reading"
                        class="w-full min-w-0 text-foreground"
                      />
                      {/* Quiet bottom ghost action toolbar (Copy Message / Copy Code) */}
                      <View class="flex-row items-center gap-1 pt-0.5">
                        <Button
                          testID={`chat-copy-msg-${item().id}`}
                          accessibilityLabel={
                            copiedFullMsgId() === item().id
                              ? t("chat.copiedMessage")
                              : t("chat.copyMessage")
                          }
                          tooltip={
                            <AppTooltip
                              label={
                                copiedFullMsgId() === item().id
                                  ? t("chat.copiedMessage")
                                  : t("chat.copyMessage")
                              }
                            />
                          }
                          onPress={() => void copyMessage(item().id, item().text)}
                          class={GHOST_ICON_BTN_SM}
                        >
                          <AppIcon
                            name={copiedFullMsgId() === item().id ? "check" : "copy"}
                            size={12}
                            class={
                              copiedFullMsgId() === item().id
                                ? "tint-ok"
                                : "tint-muted-foreground"
                            }
                          />
                        </Button>
                        {firstCode() ? (
                          <Button
                            testID={`chat-copy-code-${item().id}`}
                            accessibilityLabel={
                              copiedMsgId() === item().id ? t("chat.copiedCode") : t("chat.copyCode")
                            }
                            tooltip={
                              <AppTooltip
                                label={
                                  copiedMsgId() === item().id
                                    ? t("chat.copiedCode")
                                    : t("chat.copyCode")
                                }
                              />
                            }
                            onPress={() => void copyCode(item().id, firstCode()!)}
                            class={GHOST_ICON_BTN_SM}
                          >
                            <AppIcon
                              name={copiedMsgId() === item().id ? "check" : "code"}
                              size={12}
                              class={
                                copiedMsgId() === item().id ? "tint-ok" : "tint-muted-foreground"
                              }
                            />
                          </Button>
                        ) : null}
                      </View>
                    </View>
                  )}
                </View>
              );
            }}
          </List>

          <If when={anchors().length >= 2}>
            <View
              style={{ pointerEvents: "box-none" }}
              class="absolute inset-y-4 right-3.5 justify-center items-end"
            >
              <View
                testID="chat-anchor-rail"
                accessibilityLabel={t("chat.anchors.railA11y")}
                class="rounded-full border border-border/70 bg-popover/90 px-1 py-1.5 gap-1 shadow-sm items-center"
              >
                <Each of={railAnchors()} key={(a: ChatAnchor) => a.id}>
                  {(a) => {
                    const isActive = () => activeAnchorId() === a().id;
                    return (
                      <Button
                        testID={`chat-anchor-tick-${a().id}`}
                        selected={isActive()}
                        accessibilityLabel={anchorSummaryLabel(a())}
                        tooltip={
                          <AppTooltip label={anchorSummaryLabel(a())} placement="left" delay={150} />
                        }
                        onPress={() => jumpToAnchor(a())}
                        class="h-3 w-4 items-center justify-center rounded-full hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <View class={anchorTickBarClass(a(), isActive())} />
                      </Button>
                    );
                  }}
                </Each>
                <View class="my-0.5 h-px w-2.5 bg-border" />
                <Button
                  testID="chat-anchor-rail-outline-btn"
                  accessibilityLabel={t("chat.anchors.toggleA11y")}
                  tooltip={<AppTooltip label={t("chat.anchors.toggleA11y")} placement="left" />}
                  onPress={() => anchorsOpen.update((v) => !v)}
                  class="h-5 w-5 items-center justify-center rounded-full hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="list-tree" size={11} class="tint-muted-foreground" />
                </Button>
              </View>
            </View>
          </If>

          <If when={isScrolledUp()}>
            <Button
              testID="chat-scroll-bottom-btn"
              accessibilityLabel={t("chat.anchors.jumpLatest")}
              tooltip={<AppTooltip label={t("chat.anchors.jumpLatest")} placement="left" />}
              onPress={jumpToLatest}
              class="absolute bottom-3 right-11 min-h-8 min-w-8 items-center justify-center rounded-full border border-border bg-popover/95 px-2 py-1.5 shadow-md hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <AppIcon name="arrow-down" size={13} class="tint-foreground" />
            </Button>
          </If>
        </View>

        {/* Bottom Dock: Contextual Questions / Approvals / Steers / Autocomplete + Floating Composer */}
        <View class="bg-background px-5 pb-4 pt-1.5 gap-2.5 min-w-0">
          {/* The agent's form question (ask_user_question), docked above composer */}
          {store.activeQuestions().length > 0 ? (
            <QuestionCard store={store} question={store.activeQuestions()[0]} />
          ) : null}

          {/* Docked HITL Approval / Plan Review Card above composer */}
          {pendingApprovals().length > 0 ? (
            <View
              testID="chat-approval-banner"
              role="alert"
              accessibilityLiveRegion="assertive"
              class="w-full max-w-3xl self-center rounded-2xl border border-primary/45 bg-card px-4 py-3.5 shadow-md gap-2.5 min-w-0 overflow-hidden"
            >
              {(() => {
                const ap = pendingApprovals()[0];
                const isTrust = isProjectTrustApproval(ap);
                const plan = planQuestion(ap);
                const planAuto = plan ? optionName(ap, "allow_always") : null;
                const preview = !plan && !isTrust ? extractApprovalPreview(ap) : null;
                return (
                  <View class="w-full gap-2.5 min-w-0 overflow-hidden">
                    <View class="flex-row items-center gap-2 min-w-0">
                      <View
                        class={
                          isTrust
                            ? "shrink-0 flex-row items-center gap-1 rounded-full bg-warn/15 px-2 py-0.5"
                            : "shrink-0 flex-row items-center gap-1 rounded-full bg-primary/15 px-2 py-0.5"
                        }
                      >
                        <AppIcon
                          name={
                            plan
                              ? "compass"
                              : isTrust
                                ? "shield-alert"
                                : toolIconName(ap.tool_name)
                          }
                          size={11}
                          class={isTrust ? "tint-warn" : "tint-primary"}
                        />
                        <Text
                          class={
                            isTrust
                              ? "text-[11px] font-semibold text-warn"
                              : "text-[11px] font-semibold text-primary"
                          }
                        >
                          {plan
                            ? t("chat.approvalPlanBadge")
                            : isTrust
                              ? t("chat.approvalTrustBadge")
                              : t("chat.approvalToolBadge")}
                        </Text>
                      </View>
                      <Text class="flex-1 min-w-0 line-clamp-2 text-xs font-semibold text-foreground">
                        {plan
                          ? plan.title
                          : t("chat.pendingApproval", {
                              count: pendingApprovals().length,
                              tool: ap.tool_name,
                              summary: ap.summary,
                            })}
                      </Text>
                    </View>

                    {plan ? (
                      <Scroll
                        class="max-h-80 w-full min-w-0 rounded-xl border border-border/70 bg-background"
                        contentClass="p-3.5"
                      >
                        <TextView
                          testID="chat-plan"
                          markdown={plan.plan}
                          selectable
                          typography="reading"
                          class="w-full min-w-0 text-foreground"
                        />
                      </Scroll>
                    ) : preview ? (
                      <Scroll
                        testID="chat-approval-preview"
                        class="max-h-32 w-full min-w-0 rounded-xl border border-border/60 bg-muted/60"
                        contentClass="px-3 py-2"
                      >
                        <Text class="w-full min-w-0 font-mono text-xs text-foreground">
                          {preview.kind === "bash" ? `$ ${preview.content}` : preview.content}
                        </Text>
                      </Scroll>
                    ) : null}

                    <View class="flex-row flex-wrap items-center gap-2 pt-0.5">
                      {isTrust ? (
                        <Button
                          testID="chat-trust-remember-btn"
                          onPress={() =>
                            void store.respondApproval(
                              ap.session_id,
                              ap.request_id,
                              ap.tool_name,
                              "allow_always",
                            )
                          }
                          class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <AppIcon name="shield-check" size={12} class="tint-primary-foreground" />
                          <Text class="text-xs font-semibold text-primary-foreground">
                            {t("chat.trustRemember")}
                          </Text>
                        </Button>
                      ) : (
                        <Button
                          testID="chat-quick-allow-btn"
                          onPress={() =>
                            void store.respondApproval(
                              ap.session_id,
                              ap.request_id,
                              ap.tool_name,
                              "allow_once",
                            )
                          }
                          class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <AppIcon name="check" size={12} class="tint-primary-foreground" />
                          <Text class="text-xs font-semibold text-primary-foreground">
                            {(plan && optionName(ap, "allow_once")) || t("chat.allowOnce")}
                          </Text>
                        </Button>
                      )}
                      {planAuto ? (
                        <Button
                          testID="chat-plan-auto-btn"
                          onPress={() =>
                            void store.respondApproval(
                              ap.session_id,
                              ap.request_id,
                              ap.tool_name,
                              "allow_always",
                            )
                          }
                          class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-secondary px-3.5 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <AppIcon
                            name="check-check"
                            size={12}
                            class="tint-secondary-foreground"
                          />
                          <Text class="text-xs font-medium text-secondary-foreground">
                            {planAuto}
                          </Text>
                        </Button>
                      ) : null}
                      <Button
                        testID="chat-quick-reject-btn"
                        onPress={() =>
                          void store.respondApproval(
                            ap.session_id,
                            ap.request_id,
                            ap.tool_name,
                            "reject",
                          )
                        }
                        class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-destructive px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="x" size={12} class="tint-destructive-foreground" />
                        <Text class="text-xs font-semibold text-destructive-foreground">
                          {isTrust
                            ? t("chat.dontTrust")
                            : (plan && optionName(ap, "reject_once")) || t("chat.reject")}
                        </Text>
                      </Button>
                      <Button
                        testID="chat-open-approvals-btn"
                        onPress={() => store.activeTab.set("approvals")}
                        class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-transparent px-2.5 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="eye" size={12} class="tint-muted-foreground" />
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("chat.inspectPayload")}
                        </Text>
                      </Button>
                    </View>
                  </View>
                );
              })()}
            </View>
          ) : null}

          {/* Active Mid-Turn Steer Queue */}
          {pendingSteers().length > 0 ? (
            <View
              testID="chat-steer-queue"
              class="w-full max-w-3xl self-center min-w-0 overflow-hidden rounded-xl border border-primary/35 bg-primary/5 px-3.5 py-2 gap-1"
            >
              <Text class="text-xs font-semibold text-primary">
                {t("chat.queuedSteers", { count: pendingSteers().length })}
              </Text>
              {pendingSteers().map((st) => (
                <Text class="w-full min-w-0 line-clamp-1 text-xs text-muted-foreground">
                  {`• ${st.preview} (${st.steer_id})`}
                </Text>
              ))}
            </View>
          ) : null}

          {/* Slash Command Autocomplete Palette (keyboard navigable) */}
          {slashSuggestions().length > 0 ? (
            <View
              testID="chat-slash-palette"
              class="w-full max-w-3xl self-center min-w-0 overflow-hidden rounded-xl border border-border bg-popover p-1.5 gap-0.5 shadow-lg"
            >
              <Text class="px-2.5 py-1 text-[11px] font-semibold text-muted-foreground">
                {t("chat.slashCommands")}
              </Text>
              <Scroll
                testID="chat-slash-scroll"
                ref={(node) => {
                  slashScrollRef = node;
                }}
                onScroll={(e) => {
                  slashScrollY = e.offset.y;
                  if (e.size.height > 0) slashViewportH = e.size.height;
                }}
                onLayout={({ bounds }) => {
                  if (bounds.size.height > 0) slashViewportH = bounds.size.height;
                }}
                class="max-h-48 w-full min-w-0"
                contentClass="gap-0.5"
              >
                {slashSuggestions().map((cmd, idx) => {
                  const highlighted = () =>
                    clampSelection(slashIndex(), slashSuggestions().length) === idx;
                  return (
                    <Button
                      testID={`chat-slash-item-${cmd.name}`}
                      selected={highlighted()}
                      onLayout={({ bounds }) => {
                        slashRowBounds.set(idx, {
                          y: bounds.origin.y,
                          height: bounds.size.height,
                        });
                      }}
                      onPress={() => applySlashCommand(cmd.name)}
                      class={
                        highlighted()
                          ? "w-full min-w-0 overflow-hidden min-h-8 flex-row items-center justify-between gap-2 rounded-lg bg-accent px-2.5 py-1.5"
                          : "w-full min-w-0 overflow-hidden min-h-8 flex-row items-center justify-between gap-2 rounded-lg bg-transparent px-2.5 py-1.5 hover:bg-accent/70"
                      }
                    >
                      <View class="flex-1 min-w-0 flex-row items-center gap-2">
                        <Text class="shrink-0 font-mono text-xs font-semibold text-popover-foreground">
                          {`/${cmd.name}`}
                        </Text>
                        {cmd.description ? (
                          <Text class="flex-1 min-w-0 line-clamp-1 text-xs text-muted-foreground">
                            {cmd.description}
                          </Text>
                        ) : null}
                      </View>
                      {highlighted() ? (
                        <AppIcon name="corner-down-left" size={11} class="tint-muted-foreground" />
                      ) : null}
                    </Button>
                  );
                })}
              </Scroll>
            </View>
          ) : null}

          {/* @file Path Autocomplete Palette (keyboard navigable) */}
          {fileSuggestions().length > 0 ? (
            <View
              testID="chat-file-palette"
              class="w-full max-w-3xl self-center min-w-0 overflow-hidden rounded-xl border border-border bg-popover p-1.5 gap-0.5 shadow-lg"
            >
              <Text class="px-2.5 py-1 text-[11px] font-semibold text-muted-foreground">
                {t("chat.workspaceFiles")}
              </Text>
              <Scroll
                testID="chat-file-scroll"
                ref={(node) => {
                  fileScrollRef = node;
                }}
                onScroll={(e) => {
                  fileScrollY = e.offset.y;
                  if (e.size.height > 0) fileViewportH = e.size.height;
                }}
                onLayout={({ bounds }) => {
                  if (bounds.size.height > 0) fileViewportH = bounds.size.height;
                }}
                class="max-h-48 w-full min-w-0"
                contentClass="gap-0.5"
              >
                {fileSuggestions().map((f, idx) => {
                  const highlighted = () =>
                    clampSelection(fileIndex(), fileSuggestions().length) === idx;
                  return (
                    <Button
                      testID={`chat-file-item-${f}`}
                      selected={highlighted()}
                      onLayout={({ bounds }) => {
                        fileRowBounds.set(idx, {
                          y: bounds.origin.y,
                          height: bounds.size.height,
                        });
                      }}
                      onPress={() => applyFileSuggestion(f)}
                      class={
                        highlighted()
                          ? "w-full min-w-0 overflow-hidden min-h-8 flex-row items-center justify-between gap-2 rounded-lg bg-accent px-2.5 py-1.5"
                          : "w-full min-w-0 overflow-hidden min-h-8 flex-row items-center justify-between gap-2 rounded-lg bg-transparent px-2.5 py-1.5 hover:bg-accent/70"
                      }
                    >
                      <View class="flex-1 min-w-0 flex-row items-center gap-2">
                        <AppIcon name="file-text" size={12} class="tint-muted-foreground" />
                        <Text class="flex-1 min-w-0 line-clamp-1 font-mono text-xs text-popover-foreground">
                          {`@${f}`}
                        </Text>
                      </View>
                      {highlighted() ? (
                        <AppIcon name="corner-down-left" size={11} class="tint-muted-foreground" />
                      ) : null}
                    </Button>
                  );
                })}
              </Scroll>
            </View>
          ) : null}

          {/* Floating Elevated IME-Safe Composer Dock with Drag & Drop + Inline Pickers */}
          <View
            testID="chat-composer-dropzone"
            onFileDragEnter={() => fileDragOver.set(true)}
            onFileDragLeave={() => fileDragOver.set(false)}
            onFileDrop={(e) => {
              fileDragOver.set(false);
              const paths = (e.uris ?? [])
                .map((u) => parseFileUriToPath(u))
                .filter((p): p is string => Boolean(p));
              if (paths.length > 0) attachPathsOrMention(paths);
            }}
            class={
              fileDragOver()
                ? "w-full max-w-3xl self-center min-w-0 rounded-2xl border border-primary bg-primary/5 px-3.5 pt-2.5 pb-2 gap-2 shadow-sm"
                : "w-full max-w-3xl self-center min-w-0 rounded-2xl border border-input bg-card px-3.5 pt-2.5 pb-2 gap-2 shadow-sm focus-within:border-ring"
            }
          >
            {fileDragOver() ? (
              <View testID="chat-drop-hint" class="flex-row items-center gap-2 px-1 py-0.5">
                <AppIcon name="upload" size={12} class="tint-primary" />
                <Text class="text-xs font-medium text-primary">{t("chat.dropFilesHint")}</Text>
              </View>
            ) : null}

            {/* Attached Images Strip */}
            {attachments().length > 0 ? (
              <View class="flex-row flex-wrap gap-1.5 min-w-0">
                {attachments().map((att, idx) => (
                  <View
                    testID={`chat-attach-chip-${idx}`}
                    class="max-w-full flex-row items-center gap-1.5 rounded-full border border-border/70 bg-background px-2.5 py-1 overflow-hidden"
                  >
                    <AppIcon name="image" size={11} class="tint-muted-foreground" />
                    <Text class="min-w-0 line-clamp-1 text-xs text-foreground">
                      {att.name ?? att.mime_type}
                    </Text>
                    <Button
                      accessibilityLabel={t("common.remove")}
                      tooltip={<AppTooltip label={t("common.remove")} />}
                      onPress={() =>
                        attachments.update((prev) => prev.filter((_, i) => i !== idx))
                      }
                      class="shrink-0 min-h-4 min-w-4 items-center justify-center rounded-full hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="x" size={11} class="tint-muted-foreground" />
                    </Button>
                  </View>
                ))}
              </View>
            ) : null}

            {/* Inline Image Path Attachment Picker */}
            {attachOpen() ? (
              <View class="flex-row flex-wrap items-center gap-2 rounded-xl border border-border/70 bg-background p-2">
                <ThemedInput
                  testID="chat-attach-path-input"
                  accessibilityLabel={t("chat.attachPathA11y")}
                  value={attachPath()}
                  placeholder={t("chat.attachPathPlaceholder")}
                  onChange={({ value }) => attachPath.set(value)}
                  onSubmit={() => handleAttachImage()}
                  class="flex-1 min-w-0 rounded-lg border border-input bg-card px-2.5 py-1 text-xs text-foreground focus:border-ring"
                />
                <Button
                  testID="chat-attach-add-btn"
                  accessibilityLabel={t("chat.attachBtn")}
                  tooltip={<AppTooltip label={t("chat.attachBtn")} />}
                  onPress={handleAttachImage}
                  class="shrink-0 min-h-7 min-w-7 items-center justify-center rounded-lg bg-primary px-1.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="plus" size={12} class="tint-primary-foreground" />
                </Button>
              </View>
            ) : null}

            {attachError() ? (
              <Text testID="chat-attach-error" class="w-full text-xs text-destructive">
                {`⚠ ${attachError()}`}
              </Text>
            ) : null}

            {/* Auto-growing IME-Safe Multiline Composer Input */}
            <ThemedInput
              ref={(node) => {
                composerRef = node;
              }}
              testID="chat-composer"
              accessibilityLabel={t("chat.composerA11y")}
              multiline
              submitBehavior="submit"
              pasteMaxSize={MAX_IMAGE_ATTACHMENT_BYTES}
              value={draft()}
              placeholder={
                store.creatingSession()
                  ? t("chat.composerStarting")
                  : isBusy()
                    ? t("chat.composerBusy")
                    : t("chat.composerIdle")
              }
              onFocus={() => composerFocused.set(true)}
              onBlur={() => composerFocused.set(false)}
              onChange={({ value }) => handleDraftChange(value)}
              onCompositionChange={({ composing: c }) => composing.set(c)}
              onPaste={handleComposerPaste}
              onContentSizeChange={({ size }) => {
                const next = Math.max(
                  MIN_COMPOSER_HEIGHT,
                  Math.min(MAX_COMPOSER_HEIGHT, Math.ceil(size.height + 14)),
                );
                if (next !== composerHeight()) composerHeight.set(next);
              }}
              onSubmit={({ text }) => handleComposerSubmit(text)}
              style={{ height: composerHeight() }}
              class="w-full rounded-lg bg-transparent px-1 py-1 text-sm text-foreground"
            />

            {/* Composer Bottom Bar: Inline Agent Controls (left) + Status & Send/Stop (right) */}
            <View class="flex-row items-center justify-between gap-2 pt-1 min-w-0">
              <View class="flex-1 min-w-0 flex-row flex-wrap items-center gap-1">
                <Button
                  testID="chat-attach-toggle-btn"
                  accessibilityLabel={t("chat.addImageBtn")}
                  tooltip={<AppTooltip label={t("chat.addImageBtn")} />}
                  onPress={() => {
                    void store.pickImageAttachments().then((res) => {
                      if (!res.available) {
                        attachOpen.update((v) => !v);
                        return;
                      }
                      if (res.attachments.length > 0) {
                        attachments.update((prev) => [...prev, ...res.attachments]);
                      }
                      if (res.errors.length > 0) {
                        attachError.set(res.errors.join("; "));
                      } else if (res.attachments.length > 0) {
                        attachError.set(null);
                      }
                    });
                  }}
                  class={GHOST_ICON_BTN}
                >
                  <AppIcon name="image" size={14} class="tint-muted-foreground" />
                </Button>
                <Button
                  testID="chat-attach-path-toggle-btn"
                  accessibilityLabel={t("chat.pathToggleA11y")}
                  tooltip={<AppTooltip label={t("chat.pathToggleA11y")} />}
                  onPress={() => attachOpen.update((v) => !v)}
                  class={attachOpen() ? GHOST_ICON_BTN_ACTIVE : GHOST_ICON_BTN}
                >
                  <AppIcon name="paperclip" size={13} class="tint-muted-foreground" />
                </Button>

                <If when={hasSnap()}>
                  <View class="mx-0.5 h-4 w-px bg-border/70" />
                </If>

                {/* Inline Model Picker Popover */}
                <If when={hasSnap()}>
                  <Popover
                    open={modelPickerOpen()}
                    onOpenChange={({ open }) => modelPickerOpen.set(open)}
                    placement="top"
                    align="start"
                    offset={8}
                    margin={12}
                    popupClass={PICKER_POPUP_CLASS}
                    popupStartingClass={MENU_POPUP_STARTING}
                    popupEndingClass={MENU_POPUP_ENDING}
                    trigger={
                      <Button
                        testID="chat-model-picker-btn"
                        selected={modelPickerOpen()}
                        accessibilityLabel={t("chat.modelPickerA11y")}
                        tooltip={<AppTooltip label={t("chat.modelPickerA11y")} />}
                        class={modelPickerOpen() ? COMPOSER_PILL_BTN_ACTIVE : COMPOSER_PILL_BTN}
                      >
                        <AppIcon name="cpu" size={12} class="tint-muted-foreground" />
                        <Text class="max-w-36 line-clamp-1 text-xs font-medium text-foreground">
                          {shortModelLabel(activeModelId(), sessionModels()) ||
                            t("statusbar.noModel")}
                        </Text>
                        <AppIcon name="chevron-down" size={11} class="tint-muted-foreground" />
                      </Button>
                    }
                  >
                    <View testID="chat-model-popover" class="w-full min-w-0 gap-0.5 bg-popover">
                      <Text class="px-2.5 py-1 text-[11px] font-semibold text-muted-foreground">
                        {t("chat.modelLabel").replace(/[:：]\s*$/, "")}
                      </Text>
                      <Scroll class="max-h-60 w-full min-w-0" contentClass="gap-0.5">
                        <Each of={sessionModels()} key={(m: ModelChoice) => m.id}>
                          {(m) => {
                            const modelId = m().id;
                            const active = () => snap()?.session_meta.model === modelId;
                            return (
                              <Button
                                testID={`chat-model-${modelId}`}
                                selected={active()}
                                onPress={() => {
                                  modelPickerOpen.set(false);
                                  void store.setActiveModel(modelId);
                                }}
                                class={active() ? PICKER_OPTION_ACTIVE_CLASS : PICKER_OPTION_CLASS}
                              >
                                <View class="flex-1 min-w-0 gap-0.5 items-start">
                                  <Text class="w-full min-w-0 line-clamp-1 text-xs font-medium text-popover-foreground">
                                    {m().name || modelId}
                                  </Text>
                                  {m().name && m().name !== modelId ? (
                                    <Text class="w-full min-w-0 line-clamp-1 font-mono text-[11px] text-muted-foreground">
                                      {modelId}
                                    </Text>
                                  ) : null}
                                </View>
                                {active() ? (
                                  <AppIcon name="check" size={12} class="tint-primary" />
                                ) : null}
                              </Button>
                            );
                          }}
                        </Each>
                      </Scroll>
                      <View class="my-1 h-px bg-border" />
                      <Button
                        testID="chat-model-configure-btn"
                        onPress={() => {
                          modelPickerOpen.set(false);
                          store.setupWizardDismissed.set(false);
                          store.setupWizardOpen.set(true);
                          store.activeTab.set("chat");
                        }}
                        class={PICKER_OPTION_CLASS}
                      >
                        <View class="flex-row items-center gap-2">
                          <AppIcon name="sliders-horizontal" size={12} class="tint-muted-foreground" />
                          <Text class="text-xs text-muted-foreground">
                            {t("chat.configureModels")}
                          </Text>
                        </View>
                      </Button>
                    </View>
                  </Popover>
                </If>

                {/* Inline Thinking Level Picker Popover */}
                <If when={hasSnap() && sessionThinkingLevels().length > 0}>
                  <Popover
                    open={thinkPickerOpen()}
                    onOpenChange={({ open }) => thinkPickerOpen.set(open)}
                    placement="top"
                    align="start"
                    offset={8}
                    margin={12}
                    popupClass={PICKER_POPUP_CLASS}
                    popupStartingClass={MENU_POPUP_STARTING}
                    popupEndingClass={MENU_POPUP_ENDING}
                    trigger={
                      <Button
                        testID="chat-think-picker-btn"
                        selected={thinkPickerOpen()}
                        accessibilityLabel={t("chat.thinkPickerA11y")}
                        tooltip={<AppTooltip label={t("chat.thinkPickerA11y")} />}
                        class={thinkPickerOpen() ? COMPOSER_PILL_BTN_ACTIVE : COMPOSER_PILL_BTN}
                      >
                        <AppIcon
                          name="brain"
                          size={12}
                          class={
                            activeThinking() !== "off" ? "tint-primary" : "tint-muted-foreground"
                          }
                        />
                        <Text class="text-xs font-medium text-foreground">{activeThinking()}</Text>
                        <AppIcon name="chevron-down" size={11} class="tint-muted-foreground" />
                      </Button>
                    }
                  >
                    <View testID="chat-think-popover" class="w-full min-w-0 gap-0.5 bg-popover">
                      <Text class="px-2.5 py-1 text-[11px] font-semibold text-muted-foreground">
                        {t("chat.thinkLabel").replace(/[:：]\s*$/, "")}
                      </Text>
                      <Each of={sessionThinkingLevels()} key={(lvl: string) => lvl}>
                        {(lvl) => {
                          const level = lvl();
                          const active = () => snap()?.session_meta.thinking_level === level;
                          return (
                            <Button
                              testID={`chat-think-${level}`}
                              selected={active()}
                              onPress={() => {
                                thinkPickerOpen.set(false);
                                void store.setActiveThinkingLevel(level);
                              }}
                              class={active() ? PICKER_OPTION_ACTIVE_CLASS : PICKER_OPTION_CLASS}
                            >
                              <Text class="text-xs font-medium text-popover-foreground">
                                {level}
                              </Text>
                              {active() ? (
                                <AppIcon name="check" size={12} class="tint-primary" />
                              ) : null}
                            </Button>
                          );
                        }}
                      </Each>
                    </View>
                  </Popover>
                </If>

                {/* Inline Permission / Plan Mode Picker Popover (plus Shift+Tab cycling) */}
                <If when={hasSnap()}>
                  <Popover
                    open={modePickerOpen()}
                    onOpenChange={({ open }) => modePickerOpen.set(open)}
                    placement="top"
                    align="start"
                    offset={8}
                    margin={12}
                    popupClass={PICKER_POPUP_CLASS}
                    popupStartingClass={MENU_POPUP_STARTING}
                    popupEndingClass={MENU_POPUP_ENDING}
                    trigger={
                      <Button
                        testID="chat-mode-picker-btn"
                        selected={modePickerOpen()}
                        accessibilityLabel={t("chat.modePickerA11y")}
                        tooltip={
                          <AppTooltip
                            label={t("chat.modePickerA11y")}
                            shortcut="shift+tab"
                          />
                        }
                        class={modePillClass()}
                      >
                        <AppIcon
                          name={permissionModeIcon(activeMode())}
                          size={12}
                          class={modeIconClass()}
                        />
                        <Text class={modeTextClass()}>{stateLabel("mode", activeMode())}</Text>
                        <AppIcon name="chevron-down" size={11} class="tint-muted-foreground" />
                      </Button>
                    }
                  >
                    <View testID="chat-mode-popover" class="w-full min-w-0 gap-0.5 bg-popover">
                      <Text class="px-2.5 py-1 text-[11px] font-semibold text-muted-foreground">
                        {t("chat.modeLabel")}
                      </Text>
                      {permissionModes().map((opt) => {
                        const active = () => activeMode() === opt.id;
                        return (
                          <Button
                            testID={`chat-mode-${opt.id}`}
                            selected={active()}
                            disabled={opt.disabled}
                            onPress={() => {
                              modePickerOpen.set(false);
                              void store.setActivePermissionMode(opt.id);
                            }}
                            class={
                              active()
                                ? `${PICKER_OPTION_ACTIVE_CLASS} disabled:opacity-45`
                                : `${PICKER_OPTION_CLASS} disabled:opacity-45`
                            }
                          >
                            <View class="flex-1 min-w-0 flex-row items-start gap-2">
                              <View class="mt-0.5 shrink-0">
                                <AppIcon
                                  name={opt.icon}
                                  size={13}
                                  class={
                                    opt.destructive
                                      ? "tint-destructive"
                                      : opt.id === "plan"
                                        ? "tint-primary"
                                        : "tint-muted-foreground"
                                  }
                                />
                              </View>
                              <View class="flex-1 min-w-0 gap-0.5 items-start">
                                <Text
                                  class={
                                    opt.destructive
                                      ? "text-xs font-medium text-destructive"
                                      : "text-xs font-medium text-popover-foreground"
                                  }
                                >
                                  {opt.label}
                                </Text>
                                <Text class="w-full min-w-0 line-clamp-2 text-[11px] text-muted-foreground text-left">
                                  {opt.desc}
                                </Text>
                              </View>
                            </View>
                            {active() ? (
                              <AppIcon name="check" size={12} class="tint-primary" />
                            ) : null}
                          </Button>
                        );
                      })}
                      <View class="mt-1 border-t border-border/70 px-2.5 pt-1.5 pb-0.5">
                        <Text class="text-[11px] text-muted-foreground">
                          {t("chat.modeCycleHint")}
                        </Text>
                      </View>
                    </View>
                  </Popover>
                </If>
              </View>

              <View class="shrink-0 flex-row items-center gap-1.5">
                <If when={store.creatingSession() || Boolean(store.lastSteerStatus())}>
                  <Text
                    testID="chat-composer-hint"
                    class="max-w-44 line-clamp-1 text-[11px] text-muted-foreground pr-1"
                  >
                    {store.creatingSession()
                      ? t("chat.composerStarting")
                      : (store.lastSteerStatus() ?? "")}
                  </Text>
                </If>
                <If when={isBusy()}>
                  <Button
                    testID="chat-cancel-btn"
                    accessibilityLabel={t("chat.cancelA11y")}
                    tooltip={<AppTooltip label={t("chat.cancelA11y")} shortcut="mod+." />}
                    onPress={() => void store.cancelActiveTurn()}
                    class="shrink-0 min-h-8 min-w-8 items-center justify-center rounded-xl bg-destructive px-2 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="square" size={12} class="tint-destructive-foreground" />
                  </Button>
                </If>
                <Button
                  testID="chat-send-btn"
                  busy={store.creatingSession()}
                  accessibilityLabel={isBusy() ? t("chat.sendSteerA11y") : t("chat.sendA11y")}
                  tooltip={
                    <AppTooltip
                      label={
                        store.creatingSession()
                          ? t("chat.sendStarting")
                          : isBusy()
                            ? t("chat.sendSteerA11y")
                            : t("chat.sendA11y")
                      }
                    />
                  }
                  onPress={() => handleComposerSubmit(draft())}
                  class="shrink-0 min-h-8 min-w-8 items-center justify-center rounded-xl bg-primary px-2.5 py-1.5 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon
                    testID="icon-chat-send"
                    name={isBusy() ? "send" : "arrow-up"}
                    size={14}
                    class="tint-primary-foreground"
                  />
                </Button>
              </View>
            </View>
          </View>
          <View class="w-full max-w-3xl self-center flex-row items-center justify-end px-2">
            <Text testID="chat-composer-newline-hint" class="text-[11px] text-muted-foreground/80">
              {t("chat.newlineHint")}
            </Text>
          </View>
        </View>
      </ResizablePanel>

      {/* Live Swarm Side Panel (mutually exclusive with /btw) */}
      <ResizablePanel
        visible={store.chatSwarmPanelOpen() && !store.btwOpen()}
        size={store.swarmSideWidth()}
        minSize={300}
        maxSize={620}
        fixed
        onResize={({ size }) => store.swarmSideWidth.set(Math.round(size))}
        class="flex-col min-w-0 overflow-hidden bg-sidebar"
      >
        <If when={store.chatSwarmPanelOpen() && !store.btwOpen()}>
          {() => <ChatSwarmPanel store={store} />}
        </If>
      </ResizablePanel>

      {/* Ephemeral /btw Side Drawer */}
      <ResizablePanel
        visible={store.btwOpen()}
        size={330}
        minSize={260}
        maxSize={480}
        fixed
        class="flex-col min-w-0 overflow-hidden bg-sidebar"
      >
        <If when={store.btwOpen()}>
          {() => (
            <View testID="btw-drawer" class="flex-1 flex-col min-w-0 overflow-hidden">
              <View class="flex-row items-center justify-between gap-2 border-b border-sidebar-border px-3.5 py-2.5">
                <View class="flex-1 min-w-0 gap-0.5">
                  <Text class="text-sm font-semibold text-sidebar-foreground">
                    {t("chat.btw.title")}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">{t("chat.btw.subtitle")}</Text>
                </View>
                <Button
                  testID="btw-close-btn"
                  accessibilityLabel={t("chat.btw.closeA11y")}
                  tooltip={
                    <AppTooltip
                      label={t("chat.btw.closeA11y")}
                      shortcut="escape"
                      placement="bottom"
                    />
                  }
                  onPress={() => {
                    btwComposing.set(false);
                    store.btwComposing.set(false);
                    store.btwOpen.set(false);
                  }}
                  class={GHOST_ICON_BTN_SM}
                >
                  <AppIcon name="x" size={13} class="tint-muted-foreground" />
                </Button>
              </View>

              <Scroll testID="btw-turns" class="flex-1 min-w-0" contentClass="p-3.5 gap-3">
                {store.btwTurns().length === 0 ? (
                  <View class="rounded-xl border border-sidebar-border/70 bg-card/80 p-3.5">
                    <Text class="text-xs text-muted-foreground">{t("chat.btw.empty")}</Text>
                  </View>
                ) : (
                  store.btwTurns().map((turn) => (
                    <View
                      testID={`btw-turn-${turn.id}`}
                      class="w-full min-w-0 overflow-hidden rounded-xl border border-sidebar-border/70 bg-card p-3 gap-1.5"
                    >
                      <Text class="w-full min-w-0 text-xs font-semibold text-foreground">
                        {t("chat.btw.questionPrefix", { question: turn.question })}
                      </Text>
                      <TextView
                        markdown={
                          turn.answer || (turn.status === "streaming" ? t("chat.btw.thinking") : "")
                        }
                        selectable
                        options={{ streaming: turn.status === "streaming" }}
                        typography="compact"
                        class="w-full min-w-0 text-foreground"
                      />
                      {turn.error ? (
                        <Text class="w-full min-w-0 text-xs text-destructive">
                          {`⚠ ${turn.error}`}
                        </Text>
                      ) : null}
                    </View>
                  ))
                )}
              </Scroll>

              <View class="border-t border-sidebar-border p-3 gap-2">
                <View class="flex-row items-center gap-1.5">
                  <ThemedInput
                    testID="btw-input"
                    accessibilityLabel={t("chat.btw.inputA11y")}
                    value={btwDraft()}
                    placeholder={t("chat.btw.placeholder")}
                    onChange={({ value }) => btwDraft.set(value)}
                    onCompositionChange={({ composing: c }) => {
                      btwComposing.set(c);
                      store.btwComposing.set(c);
                    }}
                    onSubmit={({ text }) => handleBtwSubmit(text)}
                    class="flex-1 min-w-0 rounded-xl border border-input bg-card px-3 py-2 text-xs text-foreground focus:border-ring"
                  />
                  <Button
                    testID="btw-send-btn"
                    busy={store.btwBusy()}
                    accessibilityLabel={store.btwBusy() ? t("chat.btw.asking") : t("chat.btw.ask")}
                    tooltip={
                      <AppTooltip label={store.btwBusy() ? t("chat.btw.asking") : t("chat.btw.ask")} />
                    }
                    onPress={() => handleBtwSubmit(btwDraft())}
                    class="shrink-0 min-h-8 min-w-8 items-center justify-center rounded-xl bg-primary px-2 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="arrow-up" size={13} class="tint-primary-foreground" />
                  </Button>
                  {store.btwBusy() ? (
                    <Button
                      testID="btw-cancel-btn"
                      accessibilityLabel={t("chat.cancel")}
                      tooltip={<AppTooltip label={t("chat.cancel")} />}
                      onPress={() => void store.cancelBtw()}
                      class="shrink-0 min-h-8 min-w-8 items-center justify-center rounded-xl bg-destructive px-2 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="square" size={12} class="tint-destructive-foreground" />
                    </Button>
                  ) : null}
                </View>
              </View>
            </View>
          )}
        </If>
      </ResizablePanel>
    </ResizablePanelGroup>
  );
}
