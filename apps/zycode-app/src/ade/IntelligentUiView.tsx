// Native Paper & Ink renderer for Intelligent UI v1 (` ```iui ` fenced blocks in assistant
// messages only, docs/specs/2026-12-24-intelligent-ui-design.md sections 8.1, 8.3, and 8.4).
//
// `createDesktopIuiStore()` keeps `IntelligentUiRuntime` instances and reactive signals outside
// components so streaming `TextView` re-renders never reset user-adjusted controls.

import { Clipboard, type Signal, signal, Text, View } from "nsh";
import {
  Button,
  type MarkdownExtension,
  Progress,
  Slider,
  Tab,
  Tabs,
  TextView,
  type TextViewCustomNode,
} from "nsh/base";
import {
  formatIuiError,
  formatIuiNumber,
  IntelligentUiRuntime,
  type IuiValue,
  type IuiView,
  MAX_TABLE_ROWS,
  NA,
  replaceIuiBlocksWithSnapshots,
  type UiNode,
} from "./intelligent-ui";

export const IUI_EXTENSIONS: MarkdownExtension[] = [{ name: "iui", language: "iui" }];
export const IUI_INFLIGHT_MESSAGE_KEY = "__inflight__";

export interface FencedIuiBlock {
  text: string;
  closed: boolean;
}

/** Scan CommonMark fenced code blocks and return every `iui` block in document order. */
export function listIuiFences(markdown: string): FencedIuiBlock[] {
  const lines = markdown.split(/\r?\n/);
  const out: FencedIuiBlock[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i]!;
    const open = /^([ \t>]*)(`{3,}|~{3,})[ \t]*([^\s]*).*$/.exec(line);
    if (!open) {
      i += 1;
      continue;
    }
    const prefix = open[1]!;
    const fenceChar = open[2]![0]!;
    const fenceLen = open[2]!.length;
    const lang = open[3]!;
    const closeRe = new RegExp(`^[ \\t>]*${fenceChar}{${fenceLen},}[ \\t]*$`);
    let j = i + 1;
    let closed = false;
    while (j < lines.length) {
      if (closeRe.test(lines[j]!)) {
        closed = true;
        break;
      }
      j += 1;
    }

    if (lang === "iui") {
      const bodyLines: string[] = [];
      const end = closed ? j : lines.length;
      for (let k = i + 1; k < end; k += 1) {
        const rawLine = lines[k]!;
        if (prefix.length > 0 && rawLine.startsWith(prefix)) {
          bodyLines.push(rawLine.slice(prefix.length));
        } else if (prefix.includes(">")) {
          bodyLines.push(rawLine.replace(/^[ \t]*(?:>[ \t]?)+/, ""));
        } else {
          bodyLines.push(rawLine);
        }
      }
      out.push({ text: bodyLines.join("\n"), closed });
    }

    i = closed ? j + 1 : lines.length;
  }

  return out;
}

function normalizeSource(s: string): string {
  return s.replace(/\r\n/g, "\n").replace(/\n$/, "");
}

function wrapFencedCode(lang: string, code: string): string {
  const matches = code.match(/`+/g);
  const maxRun = matches ? matches.reduce((max, m) => Math.max(max, m.length), 0) : 0;
  const fence = "`".repeat(Math.max(3, maxRun + 1));
  return `${fence}${lang}\n${code}\n${fence}`;
}

export interface DesktopIuiEntry {
  readonly key: string;
  readonly ordinal: number;
  readonly runtime: IntelligentUiRuntime;
  readonly view: Signal<IuiView>;
  readonly source: Signal<string>;
  readonly showSource: Signal<boolean>;
  readonly copied: Signal<boolean>;
  readonly changedSummary: Signal<string | null>;
  readonly errorLine: Signal<string | null>;
  lastSource: string;
  lastClosed: boolean;
  hasSynced: boolean;
}

export interface DesktopIuiStore {
  sync(
    sessionId: string,
    messageKey: string,
    ordinal: number,
    source: string,
    closed: boolean,
  ): DesktopIuiEntry;
  dispatch(entry: DesktopIuiEntry, actionId: string, value?: unknown): void;
  promoteInFlight(sessionId: string, committedMessageId: string): void;
  forget(sessionId?: string): void;
  snapshotMarkdown(sessionId: string, messageKey: string, markdown: string): string;
  resolveCustomBlock(
    markdown: string,
    messageClosed: boolean,
    node: TextViewCustomNode,
  ): { ordinal: number; source: string; closed: boolean };
}

function makeKey(sessionId: string, messageKey: string, ordinal: number): string {
  return `${sessionId}\0${messageKey}\0${ordinal}`;
}

function unexpectedErrorLine(err: unknown): string {
  const raw = err instanceof Error ? err.message : String(err);
  const single = raw.replace(/\s+/g, " ").trim() || "unexpected error";
  return `This view cannot be drawn: ${single}`;
}

export function createDesktopIuiStore(): DesktopIuiStore {
  const entries = new Map<string, DesktopIuiEntry>();
  let lastScanKey = "";
  let lastScanFences: FencedIuiBlock[] = [];
  let scanCursorBySource = new Map<string, number>();

  const getOrCreate = (sessionId: string, messageKey: string, ordinal: number): DesktopIuiEntry => {
    const key = makeKey(sessionId, messageKey, ordinal);
    let entry = entries.get(key);
    if (!entry) {
      entry = {
        key,
        ordinal,
        runtime: new IntelligentUiRuntime(),
        view: signal<IuiView>({ status: "streaming", nodes: [], error: null, warnings: [] }),
        source: signal(""),
        showSource: signal(false),
        copied: signal(false),
        changedSummary: signal<string | null>(null),
        errorLine: signal<string | null>(null),
        lastSource: "",
        lastClosed: false,
        hasSynced: false,
      };
      entries.set(key, entry);
    }
    return entry;
  };

  const applyViewToEntry = (entry: DesktopIuiEntry, view: IuiView): void => {
    entry.view.set(view);
    if (view.status === "error" && view.error) {
      entry.errorLine.set(formatIuiError(view.error));
      entry.changedSummary.set(null);
    } else {
      entry.errorLine.set(null);
      entry.changedSummary.set(entry.runtime.changedValuesSummary());
    }
  };

  const sync = (
    sessionId: string,
    messageKey: string,
    ordinal: number,
    source: string,
    closed: boolean,
  ): DesktopIuiEntry => {
    const entry = getOrCreate(sessionId, messageKey, ordinal);
    if (entry.hasSynced && entry.lastSource === source && entry.lastClosed === closed) {
      return entry;
    }
    entry.hasSynced = true;
    if (entry.lastSource !== source) {
      entry.lastSource = source;
      entry.source.set(source);
      entry.copied.set(false);
    }
    entry.lastClosed = closed;
    try {
      const next = entry.runtime.update(source, closed);
      applyViewToEntry(entry, next);
    } catch (err) {
      entry.errorLine.set(unexpectedErrorLine(err));
      entry.changedSummary.set(null);
      entry.view.set({
        status: "error",
        nodes: [],
        error: { code: "syntax", message: String(err), line: 1 },
        warnings: [],
      });
    }
    return entry;
  };

  const dispatch = (entry: DesktopIuiEntry, actionId: string, value?: unknown): void => {
    try {
      const next = entry.runtime.dispatch(actionId, value);
      applyViewToEntry(entry, next);
    } catch (err) {
      entry.errorLine.set(unexpectedErrorLine(err));
      entry.changedSummary.set(null);
    }
  };

  const promoteInFlight = (sessionId: string, committedMessageId: string): void => {
    if (!sessionId || !committedMessageId) return;
    const prefix = `${sessionId}\0${IUI_INFLIGHT_MESSAGE_KEY}\0`;
    const toMove: Array<[string, DesktopIuiEntry]> = [];
    for (const [k, entry] of entries) {
      if (k.startsWith(prefix)) {
        toMove.push([k, entry]);
      }
    }
    for (const [oldKey, entry] of toMove) {
      entries.delete(oldKey);
      const newKey = makeKey(sessionId, committedMessageId, entry.ordinal);
      entries.set(newKey, { ...entry, key: newKey });
    }
  };

  const forget = (sessionId?: string): void => {
    if (!sessionId) {
      entries.clear();
      return;
    }
    const prefix = `${sessionId}\0`;
    for (const k of Array.from(entries.keys())) {
      if (k.startsWith(prefix)) {
        entries.delete(k);
      }
    }
  };

  const snapshotMarkdown = (sessionId: string, messageKey: string, markdown: string): string => {
    const fences = listIuiFences(markdown);
    return replaceIuiBlocksWithSnapshots(markdown, (ord) => {
      const existing = entries.get(makeKey(sessionId, messageKey, ord));
      if (existing) {
        return existing.runtime.snapshot();
      }
      const fence = fences[ord];
      if (!fence) return undefined;
      const tmp = new IntelligentUiRuntime();
      const view = tmp.update(fence.text, fence.closed);
      if (view.status === "error") return undefined;
      return tmp.snapshot();
    });
  };

  const resolveCustomBlock = (
    markdown: string,
    messageClosed: boolean,
    node: TextViewCustomNode,
  ): { ordinal: number; source: string; closed: boolean } => {
    const rawSource = normalizeSource(node.text ?? "");
    const scanKey = `${messageClosed ? "1" : "0"}\0${markdown}`;
    if (scanKey !== lastScanKey) {
      lastScanKey = scanKey;
      lastScanFences = listIuiFences(markdown);
      scanCursorBySource = new Map();
    }
    const matches: number[] = [];
    for (let idx = 0; idx < lastScanFences.length; idx += 1) {
      if (normalizeSource(lastScanFences[idx]!.text) === rawSource) {
        matches.push(idx);
      }
    }
    let ordinal = 0;
    if (matches.length === 1) {
      ordinal = matches[0]!;
    } else if (matches.length > 1) {
      const cursor = scanCursorBySource.get(rawSource) ?? 0;
      ordinal = matches[cursor % matches.length]!;
      scanCursorBySource.set(rawSource, cursor + 1);
    } else if (lastScanFences.length > 0) {
      ordinal = lastScanFences.length - 1;
    }
    const closed = messageClosed ? true : (lastScanFences[ordinal]?.closed ?? false);
    return { ordinal, source: rawSource, closed };
  };

  return {
    sync,
    dispatch,
    promoteInFlight,
    forget,
    snapshotMarkdown,
    resolveCustomBlock,
  };
}

function formatNumProp(value: unknown): string {
  if (typeof value === "number") return formatIuiNumber(value);
  if (value === NA) return "n/a";
  return "";
}

function tonePrefix(tone: string): string {
  switch (tone) {
    case "ok":
      return "✓ ";
    case "warn":
      return "! ";
    case "danger":
      return "✕ ";
    case "accent":
      return "• ";
    default:
      return "";
  }
}

function badgeContainerToneClass(tone: string): string {
  switch (tone) {
    case "ok":
      return "border-ok/40 bg-ok/15";
    case "warn":
      return "border-warn/40 bg-warn/15";
    case "danger":
      return "border-destructive/40 bg-destructive/15";
    case "accent":
      return "border-primary/40 bg-primary/15";
    default:
      return "border-border bg-secondary";
  }
}

function toneTextClass(tone: string, defaultCls = "text-foreground"): string {
  switch (tone) {
    case "ok":
      return "text-ok";
    case "warn":
      return "text-warn";
    case "danger":
      return "text-destructive";
    case "accent":
      return "text-primary";
    default:
      return defaultCls;
  }
}

function gapClass(gap: unknown): string {
  switch (gap) {
    case "sm":
      return "gap-1.5";
    case "lg":
      return "gap-4";
    default:
      return "gap-2.5";
  }
}

function alignClass(align: unknown): string {
  switch (align) {
    case "start":
      return "items-start";
    case "end":
      return "items-end";
    case "stretch":
      return "items-stretch";
    default:
      return "items-center";
  }
}

function renderIuiNode(
  node: UiNode,
  onAction: (actionId: string, value?: unknown) => void,
  idPrefix: string,
) {
  const p = node.props;
  const nodeTestId = `${idPrefix}-${node.type.toLowerCase()}-${node.id}`;

  switch (node.type) {
    case "__text__":
      return <Text class="text-sm text-foreground">{String(p.value ?? "")}</Text>;

    case "Card": {
      const title = typeof p.title === "string" ? p.title : "";
      const subtitle = typeof p.subtitle === "string" ? p.subtitle : "";
      return (
        <View
          testID={nodeTestId}
          class="w-full min-w-0 rounded-lg border border-border bg-background/80 p-3 gap-2"
        >
          {title || subtitle ? (
            <View class="gap-0.5 min-w-0">
              {title ? (
                <Text class="text-sm font-semibold text-foreground">{title}</Text>
              ) : null}
              {subtitle ? (
                <Text class="text-xs text-muted-foreground">{subtitle}</Text>
              ) : null}
            </View>
          ) : null}
          {node.children.map((ch) => renderIuiNode(ch, onAction, idPrefix))}
        </View>
      );
    }

    case "Row": {
      const wrap = p.wrap === "wrap" || p.wrap === true || p.wrap === "true";
      return (
        <View
          testID={nodeTestId}
          class={`w-full min-w-0 flex-row ${wrap ? "flex-wrap" : ""} ${alignClass(p.align)} ${gapClass(p.gap)}`}
        >
          {node.children.map((ch) => renderIuiNode(ch, onAction, idPrefix))}
        </View>
      );
    }

    case "Col":
      return (
        <View testID={nodeTestId} class={`w-full min-w-0 ${gapClass(p.gap)}`}>
          {node.children.map((ch) => renderIuiNode(ch, onAction, idPrefix))}
        </View>
      );

    case "Grid": {
      const cols = Math.max(1, Math.min(4, typeof p.cols === "number" ? Math.round(p.cols) : 2));
      const rows: UiNode[][] = [];
      for (let i = 0; i < node.children.length; i += cols) {
        rows.push(node.children.slice(i, i + cols));
      }
      return (
        <View testID={nodeTestId} class={`w-full min-w-0 ${gapClass(p.gap)}`}>
          {rows.map((row) => (
            <View class={`w-full min-w-0 flex-row items-stretch ${gapClass(p.gap)}`}>
              {row.map((ch) => (
                <View class="flex-1 min-w-0">{renderIuiNode(ch, onAction, idPrefix)}</View>
              ))}
            </View>
          ))}
        </View>
      );
    }

    case "Text": {
      const text = node.children
        .map((c) => (c.type === "__text__" ? String(c.props.value ?? "") : ""))
        .join("");
      const tone = typeof p.tone === "string" ? p.tone : "default";
      const variantCls =
        p.variant === "heading"
          ? "text-base font-semibold"
          : p.variant === "bold"
            ? "text-sm font-semibold"
            : p.variant === "muted"
              ? "text-xs"
              : p.variant === "mono"
                ? "font-mono text-xs"
                : "text-sm";
      const colorCls = toneTextClass(
        tone,
        p.variant === "muted" ? "text-muted-foreground" : "text-foreground",
      );
      const prefix = tone !== "default" ? tonePrefix(tone) : "";
      return (
        <Text testID={nodeTestId} class={`min-w-0 ${variantCls} ${colorCls}`}>
          {`${prefix}${text}`}
        </Text>
      );
    }

    case "Badge": {
      const tone = typeof p.tone === "string" ? p.tone : "default";
      const label = String(p.label ?? "");
      return (
        <View
          testID={nodeTestId}
          class={`self-start rounded-full border px-2 py-0.5 ${badgeContainerToneClass(tone)}`}
        >
          <Text class={`text-xs font-medium ${toneTextClass(tone)}`}>{`${tonePrefix(tone)}${label}`}</Text>
        </View>
      );
    }

    case "Metric": {
      const tone = typeof p.tone === "string" ? p.tone : "default";
      const label = String(p.label ?? "");
      const value = String(p.value ?? "");
      const delta = typeof p.delta === "string" && p.delta.length > 0 ? p.delta : "";
      const prefix = tone !== "default" ? tonePrefix(tone) : "";
      return (
        <View
          testID={nodeTestId}
          class="min-w-0 rounded-md border border-border/70 bg-card px-3 py-2 gap-0.5"
        >
          <Text class="text-xs text-muted-foreground">{label}</Text>
          <Text class={`text-lg font-semibold ${toneTextClass(tone)}`}>
            {delta ? value : `${prefix}${value}`}
          </Text>
          {delta ? (
            <Text class={`text-xs ${toneTextClass(tone, "text-muted-foreground")}`}>
              {`${prefix}${delta}`}
            </Text>
          ) : null}
        </View>
      );
    }

    case "Divider":
      return <View testID={nodeTestId} class="h-px w-full bg-border" />;

    case "Button": {
      const label = String(p.label ?? "");
      const actionId = typeof p.onClick === "string" ? p.onClick : null;
      const variantCls =
        p.variant === "primary"
          ? "bg-primary hover:opacity-90 active:opacity-80"
          : p.variant === "ghost"
            ? "bg-transparent hover:bg-accent"
            : "border border-border bg-secondary hover:bg-accent";
      const textCls =
        p.variant === "primary"
          ? "text-xs font-medium text-primary-foreground"
          : p.variant === "ghost"
            ? "text-xs font-medium text-foreground"
            : "text-xs font-medium text-secondary-foreground";
      return (
        <Button
          testID={nodeTestId}
          accessibilityLabel={label}
          onPress={() => {
            if (actionId) onAction(actionId);
          }}
          class={`self-start rounded-md px-3 py-1.5 focus-visible:ring-2 focus-visible:ring-ring ${variantCls}`}
        >
          <Text class={textCls}>{label}</Text>
        </Button>
      );
    }

    case "Slider": {
      const label = String(p.label ?? "");
      const unit = typeof p.unit === "string" && p.unit.length > 0 ? ` ${p.unit}` : "";
      const val = typeof p.value === "number" ? p.value : undefined;
      const min = typeof p.min === "number" ? p.min : 0;
      const max = typeof p.max === "number" ? p.max : 100;
      const step = typeof p.step === "number" && p.step > 0 ? p.step : 1;
      const actionId = typeof p.onChange === "string" ? p.onChange : null;
      return (
        <View testID={nodeTestId} class="w-full min-w-0 gap-1">
          <View class="flex-row items-center justify-between gap-2 min-w-0">
            <Text class="text-xs font-medium text-foreground">{label}</Text>
            <Text testID={`${nodeTestId}-value`} class="font-mono text-xs text-muted-foreground">
              {`${formatNumProp(p.value)}${unit}`}
            </Text>
          </View>
          {val !== undefined ? (
            <Slider
              testID={`${nodeTestId}-input`}
              value={val}
              min={min}
              max={max}
              step={step}
              accessibilityLabel={label}
              onChange={({ value }) => {
                if (actionId && typeof value === "number") {
                  onAction(actionId, value);
                }
              }}
              class="w-full min-w-0"
              trackClass="h-6 justify-center"
              indicatorClass="h-1.5 rounded-full bg-secondary"
              rangeClass="rounded-full bg-primary"
              thumbClass="h-4 w-4 rounded-full border border-primary bg-background focus-visible:ring-2 focus-visible:ring-ring"
            />
          ) : (
            <Text class="text-xs text-muted-foreground">n/a</Text>
          )}
        </View>
      );
    }

    case "Tabs": {
      const current = String(p.value ?? "");
      const options = Array.isArray(p.options) ? (p.options as string[]) : [];
      const actionId = typeof p.onChange === "string" ? p.onChange : null;
      return (
        <Tabs
          testID={nodeTestId}
          orientation="horizontal"
          accessibilityLabel={String(p.label ?? "Options")}
          class="flex-row flex-wrap items-center gap-1 rounded-lg bg-secondary/70 p-1 self-start"
          indicatorClass="inset-y-1 rounded-md bg-background shadow-sm"
        >
          {options.map((opt) => (
            <Tab
              testID={`${nodeTestId}-tab-${opt}`}
              selected={opt === current}
              onPress={() => {
                if (actionId && opt !== current) onAction(actionId, opt);
              }}
              class="rounded-md px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text
                class={
                  opt === current
                    ? "text-xs font-medium text-foreground"
                    : "text-xs text-muted-foreground"
                }
              >
                {opt}
              </Text>
            </Tab>
          ))}
        </Tabs>
      );
    }

    case "Table": {
      const cols = Array.isArray(p.columns) ? (p.columns as string[]) : [];
      const rows = node.children.filter((c) => c.type === "Tr");
      const shown = rows.slice(0, MAX_TABLE_ROWS);
      const extra = rows.length - shown.length;
      return (
        <View
          testID={nodeTestId}
          class="w-full min-w-0 overflow-hidden rounded-md border border-border"
        >
          <View class="w-full min-w-0 flex-row border-b border-border bg-secondary/60 px-2.5 py-1.5 gap-2">
            {cols.map((col) => (
              <Text class="flex-1 min-w-0 text-xs font-semibold text-foreground">{col}</Text>
            ))}
          </View>
          {shown.map((row, idx) => {
            const cells = Array.isArray(row.props.cells) ? (row.props.cells as string[]) : [];
            return (
              <View
                class={`w-full min-w-0 flex-row px-2.5 py-1.5 gap-2 ${
                  idx > 0 ? "border-t border-border/60" : ""
                }`}
              >
                {cells.map((cell) => (
                  <Text class="flex-1 min-w-0 text-xs text-foreground">{cell}</Text>
                ))}
              </View>
            );
          })}
          {extra > 0 ? (
            <View class="w-full border-t border-border/60 bg-secondary/30 px-2.5 py-1">
              <Text class="text-xs text-muted-foreground">{`+${extra} more rows`}</Text>
            </View>
          ) : null}
        </View>
      );
    }

    case "BarChart": {
      const items = Array.isArray(p.items) ? (p.items as Array<[string, number | typeof NA]>) : [];
      const unit = typeof p.unit === "string" && p.unit.length > 0 ? ` ${p.unit}` : "";
      let maxVal = 0;
      for (const [, val] of items) {
        if (typeof val === "number" && Number.isFinite(val) && val > maxVal) {
          maxVal = val;
        }
      }
      return (
        <View testID={nodeTestId} class="w-full min-w-0 gap-1.5">
          {items.map(([label, num]) => {
            const pct =
              typeof num === "number" && Number.isFinite(num) && maxVal > 0
                ? Math.max(0, Math.min(100, (Math.max(0, num) / maxVal) * 100))
                : 0;
            const formatted =
              num === NA ? "n/a" : `${formatIuiNumber(num)}${unit}`;
            return (
              <View class="w-full min-w-0 flex-row items-center gap-2">
                <Text class="w-24 shrink-0 line-clamp-1 text-xs text-muted-foreground">
                  {label}
                </Text>
                <Progress
                  value={pct}
                  accessibilityLabel={label}
                  class="flex-1 min-w-0"
                  trackClass="h-2.5 w-full overflow-hidden rounded-full bg-secondary"
                  indicatorClass="h-full rounded-full bg-primary"
                />
                <Text class="w-20 shrink-0 text-right font-mono text-xs text-foreground">
                  {formatted}
                </Text>
              </View>
            );
          })}
        </View>
      );
    }

    case "Code": {
      const code = String(p.code ?? "");
      const lang = typeof p.lang === "string" ? p.lang : "";
      // Intentionally omit `extensions` so nested ```iui fences never recurse.
      return (
        <View testID={nodeTestId} class="w-full min-w-0 overflow-hidden rounded-md border border-border">
          <TextView
            markdown={wrapFencedCode(lang, code)}
            selectable
            class="w-full min-w-0"
          />
        </View>
      );
    }

    case "Progress": {
      const label = String(p.label ?? "");
      const val = p.value as IuiValue;
      const rawMax = p.max === undefined ? 100 : p.max;
      const hasNums =
        typeof val === "number" &&
        Number.isFinite(val) &&
        typeof rawMax === "number" &&
        Number.isFinite(rawMax) &&
        rawMax > 0;
      const pct = hasNums
        ? Math.max(0, Math.min(100, Math.round((val / rawMax) * 100)))
        : 0;
      const summary = hasNums ? `${pct}%` : "n/a";
      return (
        <View testID={nodeTestId} class="w-full min-w-0 gap-1">
          <View class="flex-row items-center justify-between gap-2 min-w-0">
            <Text class="text-xs font-medium text-foreground">{label}</Text>
            <Text class="font-mono text-xs text-muted-foreground">{summary}</Text>
          </View>
          <Progress
            value={pct}
            accessibilityLabel={label}
            class="w-full min-w-0"
            trackClass="h-2 w-full overflow-hidden rounded-full bg-secondary"
            indicatorClass="h-full rounded-full bg-primary"
          />
        </View>
      );
    }

    default:
      return null;
  }
}

export interface IntelligentUiBlockProps {
  store: DesktopIuiStore;
  entry: DesktopIuiEntry;
  testIDPrefix?: string;
  onInsertIntoInput?: (text: string) => void;
}

export function IntelligentUiBlock(props: IntelligentUiBlockProps) {
  const prefix = () => props.testIDPrefix ?? `iui-${props.entry.ordinal}`;
  const hasError = () => props.entry.view().status === "error" && props.entry.errorLine() !== null;
  const showingSource = () => hasError() || props.entry.showSource();

  const handleCopySource = () => {
    const src = props.entry.source();
    void Clipboard.writeText(src)
      .then(() => props.entry.copied.set(true))
      .catch(() => {
        // Ignore clipboard errors on headless hosts.
      });
  };

  return (
    <View
      testID={prefix()}
      class="w-full min-w-0 overflow-hidden rounded-lg border border-border bg-card"
    >
      <View class="w-full min-w-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-border bg-secondary/40 px-3 py-1.5">
        <Text testID={`${prefix()}-label`} class="text-xs text-muted-foreground">
          Interactive view · changes only this view
        </Text>
        <View class="flex-row flex-wrap items-center gap-1.5">
          {!hasError() && props.entry.changedSummary() !== null && props.onInsertIntoInput ? (
            <Button
              testID={`${prefix()}-use-values`}
              accessibilityLabel="Use these values"
              onPress={() => {
                const summary = props.entry.runtime.changedValuesSummary();
                if (summary) props.onInsertIntoInput?.(summary);
              }}
              class="rounded border border-border bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs text-foreground">Use these values</Text>
            </Button>
          ) : null}
          {hasError() && props.onInsertIntoInput ? (
            <Button
              testID={`${prefix()}-ask-fix`}
              accessibilityLabel="Ask for a fix"
              onPress={() => {
                const errLine = props.entry.errorLine();
                if (errLine) props.onInsertIntoInput?.(errLine);
              }}
              class="rounded border border-border bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs text-foreground">Ask for a fix</Text>
            </Button>
          ) : null}
          {!hasError() ? (
            <Button
              testID={`${prefix()}-source-toggle`}
              accessibilityLabel={props.entry.showSource() ? "Preview" : "Source"}
              onPress={() => props.entry.showSource.update((v) => !v)}
              class="rounded border border-border bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs text-foreground">
                {props.entry.showSource() ? "Preview" : "Source"}
              </Text>
            </Button>
          ) : null}
          <Button
            testID={`${prefix()}-copy-source`}
            accessibilityLabel={props.entry.copied() ? "Copied" : "Copy source"}
            onPress={handleCopySource}
            class="rounded border border-border bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs text-foreground">
              {props.entry.copied() ? "Copied" : "Copy source"}
            </Text>
          </Button>
        </View>
      </View>

      {hasError() ? (
        <View
          testID={`${prefix()}-error`}
          class="w-full min-w-0 border-b border-destructive/30 bg-destructive/10 px-3 py-2"
        >
          <Text class="text-xs text-destructive">{props.entry.errorLine() ?? ""}</Text>
        </View>
      ) : null}

      {showingSource() ? (
        <View testID={`${prefix()}-source`} class="w-full min-w-0 p-2">
          {/* Intentionally omit `extensions` so raw source never recurses into renderCustom. */}
          <TextView
            markdown={wrapFencedCode("iui", props.entry.source())}
            selectable
            class="w-full min-w-0"
          />
        </View>
      ) : props.entry.view().nodes.length === 0 ? (
        <View testID={`${prefix()}-streaming`} class="w-full min-w-0 px-3 py-2.5">
          <Text class="text-xs text-muted-foreground">Preparing the view</Text>
        </View>
      ) : (
        <View testID={`${prefix()}-stage`} class="w-full min-w-0 p-3 gap-2.5">
          {props.entry.view().nodes.map((node) =>
            renderIuiNode(
              node,
              (actionId, value) => props.store.dispatch(props.entry, actionId, value),
              prefix(),
            ),
          )}
        </View>
      )}
    </View>
  );
}
