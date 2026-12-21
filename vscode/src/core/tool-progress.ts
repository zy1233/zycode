/**
 * The progress card of a sub-agent tool (`task`, `swarm`): ACP extension X14,
 * `_meta["pi/progress"]` of a `tool_call_update` (docs/specs/2026-11-05-acp-extension-registry.md).
 * The host reads it into `ToolCallView.progress`, and the webview draws it above the text lines of
 * the call. The summary line is the one of `ToolProgress::summary` in
 * `crates/zycode-protocol/src/progress.rs`.
 */

export interface ProgressTaskView {
  id: string;
  title: string;
  status: string;
  worker?: string;
}

export type ToolProgressView =
  | { kind: "swarm"; goal: string; counts: Record<string, number>; tasks: ProgressTaskView[]; more: number }
  | { kind: "task"; description: string; toolCalls: number; last: string };

/** The most task rows that the card shows; the rest is one "+N more" row. */
export const PROGRESS_SHOWN_TASKS = 8;

const STATUS_ORDER = ["done", "doing", "todo", "failed", "skipped"];

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function str(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function count(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? Math.floor(value) : 0;
}

/** The card in the `_meta` of an update, or `undefined` when there is none or its kind is unknown. */
export function readProgress(meta: unknown): ToolProgressView | undefined {
  if (!isRecord(meta)) return undefined;
  const card = meta["pi/progress"];
  if (!isRecord(card)) return undefined;
  if (card.kind === "task") {
    return { kind: "task", description: str(card.description), toolCalls: count(card.toolCalls), last: str(card.last) };
  }
  if (card.kind !== "swarm") return undefined;
  const counts: Record<string, number> = {};
  if (isRecord(card.counts)) {
    for (const [status, n] of Object.entries(card.counts)) {
      if (count(n) > 0) counts[status] = count(n);
    }
  }
  const tasks: ProgressTaskView[] = [];
  if (Array.isArray(card.tasks)) {
    for (const task of card.tasks) {
      if (!isRecord(task) || typeof task.id !== "string") continue;
      const view: ProgressTaskView = { id: task.id, title: str(task.title), status: str(task.status) };
      if (typeof task.worker === "string" && task.worker !== "") view.worker = task.worker;
      tasks.push(view);
    }
  }
  return { kind: "swarm", goal: str(card.goal), counts, tasks, more: count(card.more) };
}

/** One line: `3/5 done · 1 doing · 1 todo` for a swarm, `7 tool calls` for a task. */
export function progressSummary(progress: ToolProgressView): string {
  if (progress.kind === "task") {
    return progress.toolCalls === 1 ? "1 tool call" : `${progress.toolCalls} tool calls`;
  }
  const total = Object.values(progress.counts).reduce((a, b) => a + b, 0);
  const parts = [`${progress.counts.done ?? 0}/${total} done`];
  for (const status of STATUS_ORDER.slice(1)) {
    const n = progress.counts[status] ?? 0;
    if (n > 0) parts.push(`${n} ${status}`);
  }
  for (const status of Object.keys(progress.counts).sort()) {
    if (!STATUS_ORDER.includes(status)) parts.push(`${progress.counts[status]} ${status}`);
  }
  return parts.join(" · ");
}

/** The mark of a task status: ✓ done, ▸ doing, · todo, ✗ failed, - skipped. */
export function statusMark(status: string): string {
  switch (status) {
    case "done":
      return "✓";
    case "doing":
      return "▸";
    case "failed":
      return "✗";
    case "skipped":
      return "-";
    default:
      return "·";
  }
}

/** The rows of the card: the first tasks of a swarm and "+N more", or the last step of a task. */
export function progressRows(progress: ToolProgressView): string[] {
  if (progress.kind === "task") return progress.last === "" ? [] : [`▸ ${progress.last}`];
  const rows = progress.tasks.slice(0, PROGRESS_SHOWN_TASKS).map((task) => {
    const worker = task.worker !== undefined ? ` [${task.worker}]` : "";
    return `${statusMark(task.status)} ${task.id} ${task.title}${worker}`;
  });
  const more = progress.tasks.length - Math.min(progress.tasks.length, PROGRESS_SHOWN_TASKS) + progress.more;
  if (more > 0) rows.push(`+${more} more`);
  return rows;
}
