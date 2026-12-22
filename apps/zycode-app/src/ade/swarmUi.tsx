// Shared visual primitives and style helpers for SwarmBoard and ChatSwarmPanel.
// Live timers and pulse indicators stay isolated inside small leaf components so ticks
// never remount inputs or re-evaluate parent Kanban/chat trees.

import { effect, signal, Text } from "nsh";
import { t } from "./i18n";
import {
  actorToneIndex,
  formatLiveElapsedMs,
  type SwarmActivityEntry,
  type SwarmFeedKind,
  type SwarmRunStatus,
  type SwarmRunView,
  type SwarmTaskStatus,
  type SwarmVerifierState,
  type SwarmWorkerView,
} from "./swarmBoard";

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
  activeClass: string;
  idleClass: string;
  glyph: string;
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

  return (
    <Text
      class={
        props.running()
          ? `${props.activeClass} ${dim() ? "opacity-40" : "opacity-100"}`
          : props.idleClass
      }
    >
      {props.glyph}
    </Text>
  );
}
