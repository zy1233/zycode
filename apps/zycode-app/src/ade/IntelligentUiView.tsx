// Native Paper & Ink renderer for Intelligent UI v1 (` ```iui ` fenced blocks in assistant
// messages only, docs/specs/2026-12-24-intelligent-ui-design.md sections 8.1, 8.3, and 8.4).
//
// `createDesktopIuiStore()` keeps `IntelligentUiRuntime` instances and reactive signals outside
// components so streaming `TextView` re-renders never reset user-adjusted controls.

import { Clipboard, Each, If, type Signal, signal, Text, View } from "nsh";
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
  runtime: IntelligentUiRuntime;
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

/**
 * Whether `next` is `prev` with more text, so that the values the user changed stay. The answer
 * that is being written has one key for all answers of a session: the next block under that key
 * is another view, which must start with its own values. While the closing line of the fence
 * arrives (`` ` ``, then ``` `` ```), it is the last line of the source for a moment.
 */
export function continuesIuiSource(prev: string, next: string): boolean {
  return next.startsWith(prev.replace(/(?:^|\r?\n)[ \t>]*(?:`+|~+)[ \t]*$/, ""));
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
      if (!continuesIuiSource(entry.lastSource, source)) {
        entry.runtime = new IntelligentUiRuntime();
        entry.showSource.set(false);
      }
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

type IuiActionHandler = (actionId: string, value?: unknown) => void;

function str(value: unknown): string {
  return typeof value === "string" ? value : "";
}

/** Rows with a key, so that `Each` keeps the elements of an item when its values change. */
function indexed<T>(items: readonly T[]): Array<{ index: number; item: T }> {
  return items.map((item, index) => ({ index, item }));
}

/**
 * The elements stay while the values change: the runtime makes new node objects at each step of a
 * slider, and a slider that is built again in the middle of a drag loses the drag (spec 8.2,
 * point 3). So lists are `Each` by the id of the node, not `.map()`, and a branch that holds a
 * control is an `If`, not `? :`. Both `.map()` and `? :` build again when what they read changes.
 */
function IuiNodes(props: {
  nodes: readonly UiNode[];
  onAction: IuiActionHandler;
  idPrefix: string;
}) {
  return (
    <Each of={props.nodes} key={(n: UiNode) => `${n.id}:${n.type}`}>
      {(node) => <IuiNode node={node()} onAction={props.onAction} idPrefix={props.idPrefix} />}
    </Each>
  );
}

function IuiNode(props: { node: UiNode; onAction: IuiActionHandler; idPrefix: string }) {
  // The type and the id are in the key of the row: they never change here. The rest can.
  const { type, id } = props.node;
  const p = () => props.node.props;
  const tone = () => str(p().tone) || "default";
  const nodeTestId = `${props.idPrefix}-${type.toLowerCase()}-${id}`;
  const children = () => (
    <IuiNodes nodes={props.node.children} onAction={props.onAction} idPrefix={props.idPrefix} />
  );

  switch (type) {
    case "__text__":
      return <Text class="text-sm text-foreground">{String(p().value ?? "")}</Text>;

    case "Card":
      return (
        <View
          testID={nodeTestId}
          class="w-full min-w-0 rounded-lg border border-border bg-background/80 p-3 gap-2"
        >
          <If when={str(p().title) || str(p().subtitle)}>
            <View class="gap-0.5 min-w-0">
              <If when={str(p().title)}>
                <Text class="text-sm font-semibold text-foreground">{str(p().title)}</Text>
              </If>
              <If when={str(p().subtitle)}>
                <Text class="text-xs text-muted-foreground">{str(p().subtitle)}</Text>
              </If>
            </View>
          </If>
          {children()}
        </View>
      );

    case "Row":
      return (
        <View
          testID={nodeTestId}
          class="w-full min-w-0 flex-row flex-wrap items-center gap-2.5"
        >
          {children()}
        </View>
      );

    case "Col":
      return (
        <View testID={nodeTestId} class="w-full min-w-0 gap-2.5">
          {children()}
        </View>
      );

    case "Grid": {
      const rows = () => {
        const cols = p().cols;
        const width = Math.max(1, Math.min(4, typeof cols === "number" ? Math.round(cols) : 2));
        const out: UiNode[][] = [];
        for (let i = 0; i < props.node.children.length; i += width) {
          out.push(props.node.children.slice(i, i + width));
        }
        return indexed(out);
      };
      return (
        <View testID={nodeTestId} class="w-full min-w-0 gap-2.5">
          <Each of={rows()} key={(row: { index: number; item: UiNode[] }) => row.index}>
            {(row) => (
              <View class="w-full min-w-0 flex-row items-stretch gap-2.5">
                <Each of={row().item} key={(n: UiNode) => `${n.id}:${n.type}`}>
                  {(node) => (
                    <View class="flex-1 min-w-0">
                      <IuiNode
                        node={node()}
                        onAction={props.onAction}
                        idPrefix={props.idPrefix}
                      />
                    </View>
                  )}
                </Each>
              </View>
            )}
          </Each>
        </View>
      );
    }

    case "Text": {
      const text = () =>
        props.node.children
          .map((c) => (c.type === "__text__" ? String(c.props.value ?? "") : ""))
          .join("");
      const variantClass = () => {
        switch (p().variant) {
          case "heading":
            return "text-base font-semibold";
          case "bold":
            return "text-sm font-semibold";
          case "muted":
            return "text-xs";
          case "mono":
            return "font-mono text-xs";
          default:
            return "text-sm";
        }
      };
      const colorClass = () =>
        toneTextClass(
          tone(),
          p().variant === "muted" ? "text-muted-foreground" : "text-foreground",
        );
      return (
        <Text testID={nodeTestId} class={`min-w-0 ${variantClass()} ${colorClass()}`}>
          {`${tonePrefix(tone())}${text()}`}
        </Text>
      );
    }

    case "Badge":
      return (
        <View
          testID={nodeTestId}
          class={`self-start rounded-full border px-2 py-0.5 ${badgeContainerToneClass(tone())}`}
        >
          <Text class={`text-xs font-medium ${toneTextClass(tone())}`}>
            {`${tonePrefix(tone())}${String(p().label ?? "")}`}
          </Text>
        </View>
      );

    case "Metric":
      return (
        <View
          testID={nodeTestId}
          class="min-w-0 rounded-md border border-border/70 bg-card px-3 py-2 gap-0.5"
        >
          <Text class="text-xs text-muted-foreground">{String(p().label ?? "")}</Text>
          <Text class={`text-lg font-semibold ${toneTextClass(tone())}`}>
            {`${str(p().delta) ? "" : tonePrefix(tone())}${String(p().value ?? "")}`}
          </Text>
          <If when={str(p().delta)}>
            <Text class={`text-xs ${toneTextClass(tone(), "text-muted-foreground")}`}>
              {`${tonePrefix(tone())}${str(p().delta)}`}
            </Text>
          </If>
        </View>
      );

    case "Divider":
      return <View testID={nodeTestId} class="h-px w-full bg-border" />;

    case "Button": {
      const label = () => String(p().label ?? "");
      const variantClass = () =>
        p().variant === "primary"
          ? "bg-primary hover:opacity-90 active:opacity-80"
          : p().variant === "ghost"
            ? "bg-transparent hover:bg-accent"
            : "border border-border bg-secondary hover:bg-accent";
      const textClass = () =>
        p().variant === "primary"
          ? "text-xs font-medium text-primary-foreground"
          : p().variant === "ghost"
            ? "text-xs font-medium text-foreground"
            : "text-xs font-medium text-secondary-foreground";
      return (
        <Button
          testID={nodeTestId}
          accessibilityLabel={label()}
          onPress={() => {
            const actionId = str(p().onClick);
            if (actionId) props.onAction(actionId);
          }}
          class={`self-start rounded-md px-3 py-1.5 focus-visible:ring-2 focus-visible:ring-ring ${variantClass()}`}
        >
          <Text class={textClass()}>{label()}</Text>
        </Button>
      );
    }

    case "Slider": {
      const num = (value: unknown, fallback: number) =>
        typeof value === "number" ? value : fallback;
      const hasValue = () => typeof p().value === "number";
      return (
        <View testID={nodeTestId} class="w-full min-w-0 gap-1">
          <View class="flex-row items-center justify-between gap-2 min-w-0">
            <Text class="text-xs font-medium text-foreground">{String(p().label ?? "")}</Text>
            <Text testID={`${nodeTestId}-value`} class="font-mono text-xs text-muted-foreground">
              {formatNumProp(p().value)}
            </Text>
          </View>
          <If when={hasValue()}>
            <Slider
              testID={`${nodeTestId}-input`}
              value={num(p().value, 0)}
              min={num(p().min, 0)}
              max={num(p().max, 100)}
              step={num(p().step, 0) > 0 ? num(p().step, 1) : 1}
              accessibilityLabel={String(p().label ?? "")}
              onChange={({ value }) => {
                const actionId = str(p().onChange);
                if (actionId && typeof value === "number") {
                  props.onAction(actionId, value);
                }
              }}
              class="w-full min-w-0"
              trackClass="h-6 justify-center"
              indicatorClass="h-1.5 rounded-full bg-secondary"
              rangeClass="rounded-full bg-primary"
              thumbClass="h-4 w-4 rounded-full border border-primary bg-background focus-visible:ring-2 focus-visible:ring-ring"
            />
          </If>
          <If when={!hasValue()}>
            <Text class="text-xs text-muted-foreground">n/a</Text>
          </If>
        </View>
      );
    }

    case "Tabs": {
      const current = () => String(p().value ?? "");
      const options = () => indexed(Array.isArray(p().options) ? (p().options as string[]) : []);
      return (
        <Tabs
          testID={nodeTestId}
          orientation="horizontal"
          accessibilityLabel="Options"
          class="flex-row flex-wrap items-center gap-1 rounded-lg bg-secondary/70 p-1 self-start"
          indicatorClass="inset-y-1 rounded-md bg-background shadow-sm"
        >
          <Each of={options()} key={(opt: { index: number; item: string }) => opt.index}>
            {(opt) => (
              <Tab
                testID={`${nodeTestId}-tab-${opt().index}`}
                selected={opt().item === current()}
                onPress={() => {
                  const actionId = str(p().onChange);
                  if (actionId && opt().item !== current()) props.onAction(actionId, opt().item);
                }}
                class="rounded-md px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text
                  class={
                    opt().item === current()
                      ? "text-xs font-medium text-foreground"
                      : "text-xs text-muted-foreground"
                  }
                >
                  {opt().item}
                </Text>
              </Tab>
            )}
          </Each>
        </Tabs>
      );
    }

    case "Table": {
      const cols = () => (Array.isArray(p().columns) ? (p().columns as string[]) : []);
      const rows = () => props.node.children.filter((c) => c.type === "Tr");
      const extra = () => rows().length - MAX_TABLE_ROWS;
      const cellsOf = (row: UiNode) =>
        Array.isArray(row.props.cells) ? (row.props.cells as string[]) : [];
      return (
        <View
          testID={nodeTestId}
          class="w-full min-w-0 overflow-hidden rounded-md border border-border"
        >
          <View class="w-full min-w-0 flex-row border-b border-border bg-secondary/60 px-2.5 py-1.5 gap-2">
            {cols().map((col) => (
              <Text class="flex-1 min-w-0 text-xs font-semibold text-foreground">{col}</Text>
            ))}
          </View>
          <Each of={rows().slice(0, MAX_TABLE_ROWS)} key={(row: UiNode) => row.id}>
            {(row, index) => (
              <View
                class={`w-full min-w-0 flex-row px-2.5 py-1.5 gap-2 ${
                  index() > 0 ? "border-t border-border/60" : ""
                }`}
              >
                {cellsOf(row()).map((cell) => (
                  <Text class="flex-1 min-w-0 text-xs text-foreground">{cell}</Text>
                ))}
              </View>
            )}
          </Each>
          <If when={extra() > 0}>
            <View class="w-full border-t border-border/60 bg-secondary/30 px-2.5 py-1">
              <Text class="text-xs text-muted-foreground">{`+${extra()} more rows`}</Text>
            </View>
          </If>
        </View>
      );
    }

    case "BarChart": {
      type Bar = [string, number | typeof NA];
      const items = () => (Array.isArray(p().items) ? (p().items as Bar[]) : []);
      const unit = () => (str(p().unit) ? ` ${str(p().unit)}` : "");
      const share = (num: number | typeof NA) => {
        const max = items().reduce((m, [, v]) => (typeof v === "number" && v > m ? v : m), 0);
        return typeof num === "number" && max > 0 ? Math.max(0, (num / max) * 100) : 0;
      };
      return (
        <View testID={nodeTestId} class="w-full min-w-0 gap-1.5">
          <Each of={indexed(items())} key={(bar: { index: number; item: Bar }) => bar.index}>
            {(bar) => (
              <View class="w-full min-w-0 flex-row items-center gap-2">
                <Text class="w-24 shrink-0 line-clamp-1 text-xs text-muted-foreground">
                  {bar().item[0]}
                </Text>
                <Progress
                  value={share(bar().item[1])}
                  accessibilityLabel={bar().item[0]}
                  class="flex-1 min-w-0"
                  trackClass="h-2.5 w-full overflow-hidden rounded-full bg-secondary"
                  indicatorClass="h-full rounded-full bg-primary"
                />
                <Text class="w-20 shrink-0 text-right font-mono text-xs text-foreground">
                  {bar().item[1] === NA ? "n/a" : `${formatNumProp(bar().item[1])}${unit()}`}
                </Text>
              </View>
            )}
          </Each>
        </View>
      );
    }

    case "Code":
      // Intentionally omit `extensions` so nested ```iui fences never recurse.
      return (
        <View testID={nodeTestId} class="w-full min-w-0 overflow-hidden rounded-md border border-border">
          <TextView
            markdown={wrapFencedCode(str(p().lang), String(p().code ?? ""))}
            selectable
            class="w-full min-w-0"
          />
        </View>
      );

    case "Progress": {
      // `null`: a value that cannot be computed, or no maximum above 0.
      const percent = (): number | null => {
        const value = p().value;
        const max = p().max === undefined ? 100 : p().max;
        if (typeof value !== "number" || typeof max !== "number" || max <= 0) return null;
        return Math.max(0, Math.min(100, Math.round((value / max) * 100)));
      };
      return (
        <View testID={nodeTestId} class="w-full min-w-0 gap-1">
          <View class="flex-row items-center justify-between gap-2 min-w-0">
            <Text class="text-xs font-medium text-foreground">{String(p().label ?? "")}</Text>
            <Text class="font-mono text-xs text-muted-foreground">
              {percent() === null ? "n/a" : `${percent()}%`}
            </Text>
          </View>
          <Progress
            value={percent() ?? 0}
            accessibilityLabel={String(p().label ?? "")}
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
  const hasNodes = () => props.entry.view().nodes.length > 0;
  const canInsert = () => props.onInsertIntoInput !== undefined;

  const handleCopySource = () => {
    const src = props.entry.source();
    void Clipboard.writeText(src)
      .then(() => props.entry.copied.set(true))
      .catch(() => {
        // Ignore clipboard errors on headless hosts.
      });
  };

  // `If`, not `? :`: `view()` changes at each step of a slider, and the stage must stay (`IuiNodes`).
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
          <If when={!hasError() && props.entry.changedSummary() !== null && canInsert()}>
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
          </If>
          <If when={hasError() && canInsert()}>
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
          </If>
          <If when={!hasError()}>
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
          </If>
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

      <If when={hasError()}>
        <View
          testID={`${prefix()}-error`}
          class="w-full min-w-0 border-b border-destructive/30 bg-destructive/10 px-3 py-2"
        >
          <Text class="text-xs text-destructive">{props.entry.errorLine() ?? ""}</Text>
        </View>
      </If>

      <If when={showingSource()}>
        <View testID={`${prefix()}-source`} class="w-full min-w-0 p-2">
          {/* Intentionally omit `extensions` so raw source never recurses into renderCustom. */}
          <TextView
            markdown={wrapFencedCode("iui", props.entry.source())}
            selectable
            class="w-full min-w-0"
          />
        </View>
      </If>
      <If when={!showingSource() && !hasNodes()}>
        <View testID={`${prefix()}-streaming`} class="w-full min-w-0 px-3 py-2.5">
          <Text class="text-xs text-muted-foreground">Preparing the view</Text>
        </View>
      </If>
      <If when={!showingSource() && hasNodes()}>
        <View testID={`${prefix()}-stage`} class="w-full min-w-0 p-3 gap-2.5">
          <IuiNodes
            nodes={props.entry.view().nodes}
            onAction={(actionId, value) => props.store.dispatch(props.entry, actionId, value)}
            idPrefix={prefix()}
          />
        </View>
      </If>
    </View>
  );
}
