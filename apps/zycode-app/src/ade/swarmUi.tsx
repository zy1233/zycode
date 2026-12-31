// Shared visual primitives and style helpers for SwarmBoard and ChatSwarmPanel.
// Live timers and pulse indicators stay isolated inside small leaf components so ticks
// never remount inputs or re-evaluate parent Kanban/chat trees.

import { effect, Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { ThemedTextView as TextView } from "./ThemedTextView";
import { t } from "./i18n";
import { AppIcon } from "./icons";
import {
  actorToneIndex,
  formatLiveElapsedMs,
  type SwarmActivityEntry,
  type SwarmFeedKind,
  type SwarmRunStatus,
  type SwarmRunView,
  type SwarmTaskStatus,
  type SwarmTranscriptBlock,
  type SwarmVerifierState,
  type SwarmWorkerView,
} from "./swarmModel";
import type { PendingApproval } from "./types";

export interface ActorBadgeStyle {
  pillClass: string;
  activePillClass: string;
  textClass: string;
  dotClass: string;
}

const WORKER_TONES: ActorBadgeStyle[] = [
  {
    pillClass: "border-sky-500/40 bg-sky-500/15",
    activePillClass: "border-sky-500 bg-sky-500/20",
    textClass: "text-sky-700 dark:text-sky-300",
    dotClass: "text-sky-600 dark:text-sky-400",
  },
  {
    pillClass: "border-emerald-500/40 bg-emerald-500/15",
    activePillClass: "border-emerald-500 bg-emerald-500/20",
    textClass: "text-emerald-700 dark:text-emerald-300",
    dotClass: "text-emerald-600 dark:text-emerald-400",
  },
  {
    pillClass: "border-violet-500/40 bg-violet-500/15",
    activePillClass: "border-violet-500 bg-violet-500/20",
    textClass: "text-violet-700 dark:text-violet-300",
    dotClass: "text-violet-600 dark:text-violet-400",
  },
  {
    pillClass: "border-amber-500/40 bg-amber-500/15",
    activePillClass: "border-amber-500 bg-amber-500/20",
    textClass: "text-amber-800 dark:text-amber-300",
    dotClass: "text-amber-600 dark:text-amber-400",
  },
  {
    pillClass: "border-rose-500/40 bg-rose-500/15",
    activePillClass: "border-rose-500 bg-rose-500/20",
    textClass: "text-rose-700 dark:text-rose-300",
    dotClass: "text-rose-600 dark:text-rose-400",
  },
  {
    pillClass: "border-teal-500/40 bg-teal-500/15",
    activePillClass: "border-teal-500 bg-teal-500/20",
    textClass: "text-teal-700 dark:text-teal-300",
    dotClass: "text-teal-600 dark:text-teal-400",
  },
];

const COORDINATOR_TONE: ActorBadgeStyle = {
  pillClass: "border-primary/40 bg-primary/15",
  activePillClass: "border-primary bg-primary/20",
  textClass: "text-primary",
  dotClass: "text-primary",
};

const VERIFIER_TONE: ActorBadgeStyle = {
  pillClass: "border-indigo-500/40 bg-indigo-500/15",
  activePillClass: "border-indigo-500 bg-indigo-500/20",
  textClass: "text-indigo-700 dark:text-indigo-300",
  dotClass: "text-indigo-600 dark:text-indigo-400",
};

/** Returns explicit container, text, and dot classes for a worker/actor pill (NSH never inherits text color). */
export function actorBadgeClasses(actor: string): ActorBadgeStyle {
  if (actor === "coordinator") return COORDINATOR_TONE;
  if (actor === "verifier") return VERIFIER_TONE;
  return WORKER_TONES[actorToneIndex(actor)] ?? WORKER_TONES[0];
}

export function runStatusDot(status: SwarmRunStatus): string {
  switch (status) {
    case "running":
      return "●";
    case "completed":
      return "✓";
    case "failed":
      return "✕";
    case "cancelled":
      return "○";
  }
}

export function runStatusBadgeClass(status: SwarmRunStatus): string {
  switch (status) {
    case "running":
      return "shrink-0 flex-row items-center gap-1 rounded-md bg-primary/15 px-2 py-0.5";
    case "completed":
      return "shrink-0 flex-row items-center gap-1 rounded-md bg-ok/15 px-2 py-0.5";
    case "failed":
      return "shrink-0 flex-row items-center gap-1 rounded-md bg-destructive/15 px-2 py-0.5";
    case "cancelled":
      return "shrink-0 flex-row items-center gap-1 rounded-md bg-muted px-2 py-0.5";
  }
}

export function runStatusTextClass(status: SwarmRunStatus): string {
  switch (status) {
    case "running":
      return "text-xs font-semibold text-primary";
    case "completed":
      return "text-xs font-semibold text-ok";
    case "failed":
      return "text-xs font-semibold text-destructive";
    case "cancelled":
      return "text-xs font-medium text-muted-foreground";
  }
}

export function verifierBadgeClass(state: SwarmVerifierState): string {
  switch (state) {
    case "PASS":
      return "shrink-0 rounded-md bg-ok/15 px-2 py-0.5";
    case "FAIL":
    case "ERROR":
      return "shrink-0 rounded-md bg-destructive/15 px-2 py-0.5";
    case "running":
      return "shrink-0 rounded-md bg-primary/15 px-2 py-0.5";
    case "UNCLEAR":
      return "shrink-0 rounded-md bg-warn/15 px-2 py-0.5";
    default:
      return "shrink-0 rounded-md bg-muted px-2 py-0.5";
  }
}

export function verifierTextClass(state: SwarmVerifierState): string {
  switch (state) {
    case "PASS":
      return "text-xs font-semibold text-ok";
    case "FAIL":
    case "ERROR":
      return "text-xs font-semibold text-destructive";
    case "running":
      return "text-xs font-semibold text-primary";
    case "UNCLEAR":
      return "text-xs font-semibold text-warn";
    default:
      return "text-xs font-medium text-muted-foreground";
  }
}

export function segmentClass(status: SwarmTaskStatus): string {
  switch (status) {
    case "done":
      return "flex-1 h-2 rounded-sm bg-ok";
    case "doing":
      return "flex-1 h-2 rounded-sm bg-primary";
    case "failed":
      return "flex-1 h-2 rounded-sm bg-destructive";
    case "skipped":
      return "flex-1 h-2 rounded-sm bg-warn";
    case "todo":
      return "flex-1 h-2 rounded-sm bg-border";
  }
}

export function taskStatusTextClass(status: SwarmTaskStatus): string {
  switch (status) {
    case "done":
      return "text-xs font-semibold text-ok";
    case "doing":
      return "text-xs font-semibold text-primary";
    case "failed":
      return "text-xs font-semibold text-destructive";
    case "skipped":
      return "text-xs font-semibold text-warn";
    case "todo":
      return "text-xs font-medium text-muted-foreground";
  }
}

export function workerDotClass(state: SwarmWorkerView["state"]): string {
  switch (state) {
    case "working":
      return "shrink-0 text-xs font-semibold text-primary";
    case "done":
      return "shrink-0 text-xs font-semibold text-ok";
    case "failed":
      return "shrink-0 text-xs font-semibold text-destructive";
    case "idle":
      return "shrink-0 text-xs text-muted-foreground";
  }
}

export function workerDotGlyph(state: SwarmWorkerView["state"]): string {
  switch (state) {
    case "working":
      return "●";
    case "done":
      return "✓";
    case "failed":
      return "✕";
    case "idle":
      return "○";
  }
}

export function activityKindClass(kind: SwarmActivityEntry["kind"]): string {
  switch (kind) {
    case "done":
      return "text-xs font-semibold text-ok";
    case "failed":
      return "text-xs font-semibold text-destructive";
    case "note":
    case "add":
      return "text-xs font-semibold text-warn";
    case "verifier":
    case "start":
      return "text-xs font-semibold text-primary";
    default:
      return "text-xs font-medium text-muted-foreground";
  }
}

export function feedKindClass(kind: SwarmFeedKind): string {
  switch (kind) {
    case "plan":
      return "text-xs font-semibold text-primary";
    case "done":
      return "text-xs font-semibold text-ok";
    case "failed":
      return "text-xs font-semibold text-destructive";
    case "note":
    case "add":
      return "text-xs font-semibold text-warn";
    case "verifier":
    case "start":
      return "text-xs font-semibold text-indigo-700 dark:text-indigo-300";
    default:
      return "text-xs font-medium text-muted-foreground";
  }
}

export function progressSummaryText(run: SwarmRunView): string {
  const parts = [
    t("swarm.overview.doneCount", { done: run.counts.done, total: run.counts.total }),
  ];
  if (run.counts.doing > 0) parts.push(t("swarm.overview.doingCount", { count: run.counts.doing }));
  if (run.counts.todo > 0) parts.push(t("swarm.overview.todoCount", { count: run.counts.todo }));
  if (run.counts.failed > 0) {
    parts.push(t("swarm.overview.failedCount", { count: run.counts.failed }));
  }
  if (run.counts.skipped > 0) {
    parts.push(t("swarm.overview.skippedCount", { count: run.counts.skipped }));
  }
  if (run.more > 0) parts.push(t("swarm.overview.moreTasks", { count: run.more }));
  return parts.join(" · ");
}

/** Leaf component that ticks every second while `running()` is true without re-rendering parents. */
export function LiveElapsedText(props: {
  testID?: string;
  startedAtMs: () => number;
  finishedAtMs: () => number | null;
  running: () => boolean;
  class?: string;
}) {
  const nowMs = signal(Date.now());
  effect(() => {
    if (!props.running()) return;
    nowMs.set(Date.now());
    const timer = setInterval(() => nowMs.set(Date.now()), 1000);
    return () => clearInterval(timer);
  });

  const text = () => formatLiveElapsedMs(props.startedAtMs(), props.finishedAtMs(), nowMs());
  return (
    <Text testID={props.testID} class={props.class ?? "font-mono text-xs text-muted-foreground"}>
      {text() ?? ""}
    </Text>
  );
}

/** Leaf component that pulses opacity gently while `running()` is true without re-rendering parents. */
export function LivePulseDot(props: {
  running: () => boolean;
  activeClass: string | (() => string);
  idleClass: string | (() => string);
  glyph: string | (() => string);
}) {
  const dim = signal(false);
  effect(() => {
    if (!props.running()) {
      dim.set(false);
      return;
    }
    const timer = setInterval(() => dim.update((v) => !v), 900);
    return () => clearInterval(timer);
  });

  const read = (v: string | (() => string)) => (typeof v === "function" ? v() : v);

  return (
    <Text
      class={
        props.running()
          ? `${read(props.activeClass)} ${dim() ? "opacity-40" : "opacity-100"}`
          : read(props.idleClass)
      }
    >
      {read(props.glyph)}
    </Text>
  );
}

function isTrustApproval(ap: PendingApproval): boolean {
  return ap.kind === "project_trust" || ap.tool_name === "project_trust";
}

/** Attributed inline HITL approval card used inside Swarm inspectors and panels. */
export function InlineApprovalCard(props: {
  testID: string;
  approval: PendingApproval;
  onRespond: (decision: "allow_once" | "allow_always" | "reject") => void;
  onJumpActor?: (actor: string) => void;
  onJumpTask?: (taskId: string) => void;
  onInspectAll?: () => void;
}) {
  const ap = props.approval;
  const isTrust = isTrustApproval(ap);
  const actor = ap.origin?.actor ?? null;
  const taskId = ap.origin?.taskId ?? null;
  const actorTone = actor ? actorBadgeClasses(actor) : null;

  return (
    <View
      testID={props.testID}
      role="alert"
      class="w-full min-w-0 overflow-hidden rounded-lg border border-warn/60 bg-warn/10 p-2.5 gap-2"
    >
      <View class="w-full min-w-0 flex-row flex-wrap items-center gap-1.5">
        <Text class="shrink-0 font-mono text-xs font-semibold text-warn">{ap.tool_name}</Text>
        {actor && actorTone ? (
          props.onJumpActor ? (
            <Button
              testID={`${props.testID}-actor`}
              onPress={() => props.onJumpActor!(actor)}
              class={`min-h-5 rounded border px-1.5 py-0.5 hover:opacity-90 ${actorTone.pillClass}`}
            >
              <Text class={`font-mono text-xs font-semibold ${actorTone.textClass}`}>
                {`@${actor}`}
              </Text>
            </Button>
          ) : (
            <View class={`shrink-0 rounded border px-1.5 py-0.5 ${actorTone.pillClass}`}>
              <Text class={`font-mono text-xs font-semibold ${actorTone.textClass}`}>
                {`@${actor}`}
              </Text>
            </View>
          )
        ) : null}
        {taskId ? (
          props.onJumpTask ? (
            <Button
              testID={`${props.testID}-task`}
              onPress={() => props.onJumpTask!(taskId)}
              class="min-h-5 rounded border border-border bg-card px-1.5 py-0.5 hover:bg-accent"
            >
              <Text class="font-mono text-xs font-medium text-primary">{taskId}</Text>
            </Button>
          ) : (
            <View class="shrink-0 rounded border border-border bg-card px-1.5 py-0.5">
              <Text class="font-mono text-xs font-medium text-primary">{taskId}</Text>
            </View>
          )
        ) : null}
        {!actor && !taskId ? (
          <View
            testID={`${props.testID}-unknown-origin`}
            class="shrink-0 rounded border border-border bg-muted px-1.5 py-0.5"
          >
            <Text class="text-xs font-medium text-muted-foreground">
              {t("swarm.approval.unknownOrigin")}
            </Text>
          </View>
        ) : null}
      </View>

      <Text class="w-full min-w-0 text-xs text-foreground">{ap.summary}</Text>

      <View class="flex-row flex-wrap gap-1.5">
        <Button
          testID={`${props.testID}-allow`}
          onPress={() => props.onRespond(isTrust ? "allow_always" : "allow_once")}
          class="min-h-6 flex-row items-center justify-center gap-1 rounded bg-primary px-2.5 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <AppIcon
            name={isTrust ? "shield-check" : "check"}
            size={11}
            class="tint-primary-foreground"
          />
          <Text class="text-xs font-medium text-primary-foreground">
            {isTrust ? t("chat.trustRemember") : t("chat.allowOnce")}
          </Text>
        </Button>
        <Button
          testID={`${props.testID}-reject`}
          onPress={() => props.onRespond("reject")}
          class="min-h-6 flex-row items-center justify-center gap-1 rounded bg-destructive px-2.5 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <AppIcon name="x" size={11} class="tint-destructive-foreground" />
          <Text class="text-xs font-medium text-destructive-foreground">
            {isTrust ? t("chat.dontTrust") : t("chat.reject")}
          </Text>
        </Button>
        {props.onInspectAll ? (
          <Button
            testID={`${props.testID}-inspect`}
            onPress={props.onInspectAll}
            class="min-h-6 flex-row items-center justify-center gap-1 rounded border border-border bg-card px-2 py-0.5 hover:bg-accent"
          >
            <AppIcon name="eye" size={11} class="tint-foreground" />
            <Text class="text-xs font-medium text-foreground">{t("chat.inspectPayload")}</Text>
          </Button>
        ) : null}
      </View>
    </View>
  );
}

function statusStateLabel(state: string): string {
  switch (state) {
    case "started":
      return t("swarm.transcript.status.started");
    case "done":
      return t("swarm.transcript.status.done");
    case "failed":
      return t("swarm.transcript.status.failed");
    case "note":
      return t("swarm.transcript.status.note");
    case "task_added":
      return t("swarm.transcript.status.task_added");
    case "verifier_start":
      return t("swarm.transcript.status.verifier_start");
    case "verifier_done":
      return t("swarm.transcript.status.verifier_done");
    default:
      return state;
  }
}

/**
 * Live X16 transcript renderer for a single worker, task, or verifier.
 * Keeps collapse state keyed by block id and renders blocks via keyed `<Each>` so streaming
 * refreshes update blocks in place without snapping disclosures shut or dropping clicks.
 */
export function SubagentTranscriptView(props: {
  testID: string;
  blocks: () => SwarmTranscriptBlock[];
  droppedCount?: () => number;
  emptyText?: string;
}) {
  const expandedThoughts = signal<Record<string, boolean>>({});
  const expandedOutputs = signal<Record<string, boolean>>({});

  const toggleThought = (key: string) => {
    expandedThoughts.update((cur) => ({ ...cur, [key]: !cur[key] }));
  };

  const toggleOutput = (key: string) => {
    expandedOutputs.update((cur) => ({ ...cur, [key]: !cur[key] }));
  };

  return (
    <View testID={props.testID} class="w-full min-w-0 gap-1.5">
      <If when={(props.droppedCount?.() ?? 0) > 0}>
        <View
          testID={`${props.testID}-trimmed`}
          class="w-full min-w-0 rounded-md border border-border bg-secondary/50 px-2 py-1"
        >
          <Text class="text-xs text-muted-foreground">
            {t("swarm.transcript.trimmed", { count: props.droppedCount?.() ?? 0 })}
          </Text>
        </View>
      </If>
      <If when={props.blocks().length === 0}>
        <Text class="text-xs text-muted-foreground">
          {props.emptyText ?? t("swarm.transcript.empty")}
        </Text>
      </If>
      <Each of={props.blocks()} key={(block: SwarmTranscriptBlock) => block.key}>
        {(block) => {
          const initial = block();
          const blockKey = initial.key;

          if (initial.kind === "thought") {
            const open = () => Boolean(expandedThoughts()[blockKey]);
            const thoughtText = () => {
              const cur = block();
              return cur.kind === "thought" ? cur.text : "";
            };
            return (
              <View class="w-full min-w-0 overflow-hidden rounded-lg border border-border/70 bg-background">
                <Button
                  testID={`${props.testID}-thought-${blockKey}`}
                  onPress={() => toggleThought(blockKey)}
                  class="w-full min-w-0 flex-row items-center justify-between gap-2 px-2.5 py-1.5 hover:bg-accent/50"
                >
                  <Text class="text-xs font-medium text-muted-foreground">
                    {open()
                      ? `▾ ${t("swarm.transcript.thinking")}`
                      : `▸ ${t("swarm.transcript.thinking")}`}
                  </Text>
                  <Text class="shrink-0 font-mono text-xs text-muted-foreground">
                    {open() ? t("swarm.transcript.hideOutput") : t("swarm.transcript.showOutput")}
                  </Text>
                </Button>
                <If when={open()}>
                  <View class="border-t border-border/60 px-2.5 py-2 overflow-hidden">
                    <TextView
                      markdown={thoughtText()}
                      selectable
                      typography="compact"
                      class="w-full min-w-0 text-muted-foreground"
                    />
                  </View>
                </If>
              </View>
            );
          }

          if (initial.kind === "text") {
            const bodyText = () => {
              const cur = block();
              return cur.kind === "text" ? cur.text : "";
            };
            return (
              <View class="w-full min-w-0 overflow-hidden rounded-lg border border-border bg-background px-2.5 py-2">
                <TextView
                  markdown={bodyText()}
                  selectable
                  typography="compact"
                  class="w-full min-w-0 text-foreground"
                />
              </View>
            );
          }

          if (initial.kind === "tool") {
            const toolCallId = initial.toolCallId;
            const toolBlock = () => {
              const cur = block();
              return cur.kind === "tool" ? cur : initial;
            };
            const hasOutput = () => Boolean(toolBlock().output && toolBlock().output!.trim().length > 0);
            const open = () => Boolean(expandedOutputs()[blockKey]);
            const glyph = () => {
              const cur = toolBlock();
              return cur.interrupted ? "⊘" : cur.done ? (cur.isError ? "✕" : "✓") : "●";
            };
            const glyphClass = () => {
              const cur = toolBlock();
              return cur.interrupted
                ? "shrink-0 font-mono text-xs font-semibold text-muted-foreground"
                : cur.done
                  ? cur.isError
                    ? "shrink-0 font-mono text-xs font-semibold text-destructive"
                    : "shrink-0 font-mono text-xs font-semibold text-ok"
                  : "shrink-0 font-mono text-xs font-semibold text-primary";
            };
            const labelText = () => toolBlock().summary || toolBlock().toolName;
            return (
              <View class="w-full min-w-0 overflow-hidden rounded-lg border border-border bg-card">
                <Button
                  testID={`${props.testID}-tool-${toolCallId}`}
                  onPress={() => {
                    if (hasOutput()) toggleOutput(blockKey);
                  }}
                  class="w-full min-w-0 flex-row items-center justify-between gap-2 px-2.5 py-1.5 hover:bg-accent/50"
                >
                  <View class="flex-1 min-w-0 flex-row items-center gap-1.5">
                    <Text class={glyphClass()}>{glyph()}</Text>
                    <Text class="shrink-0 font-mono text-xs font-semibold text-foreground">
                      {toolBlock().toolName}
                    </Text>
                    <If when={labelText() !== toolBlock().toolName}>
                      <Text class="flex-1 min-w-0 line-clamp-1 font-mono text-xs text-muted-foreground">
                        {labelText()}
                      </Text>
                    </If>
                  </View>
                  <If when={hasOutput()}>
                    <Text class="shrink-0 font-mono text-xs text-muted-foreground">
                      {open() ? t("swarm.transcript.hideOutput") : t("swarm.transcript.showOutput")}
                    </Text>
                  </If>
                </Button>
                <If when={hasOutput() && open()}>
                  <Scroll
                    class="max-h-48 w-full min-w-0 border-t border-border/70 bg-background"
                    contentClass="p-2"
                  >
                    <Text class="w-full min-w-0 font-mono text-xs text-foreground">
                      {toolBlock().output ?? ""}
                    </Text>
                  </Scroll>
                </If>
              </View>
            );
          }

          const statusBlock = () => {
            const cur = block();
            return cur.kind === "status" ? cur : initial;
          };
          return (
            <View class="w-full min-w-0 flex-row flex-wrap items-center gap-1.5 rounded-md bg-secondary/60 px-2 py-1">
              <Text class="shrink-0 font-mono text-xs font-semibold text-primary">
                {statusStateLabel(statusBlock().state)}
              </Text>
              <If when={Boolean(statusBlock().detail)}>
                <Text class="flex-1 min-w-0 text-xs text-muted-foreground">
                  {statusBlock().detail ?? ""}
                </Text>
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}
