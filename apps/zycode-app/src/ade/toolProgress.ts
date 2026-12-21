// The progress card of a sub-agent tool (`task`, `swarm`): ACP extension X14,
// `_meta["pi/progress"]`, which the daemon keeps as `ToolCallRecord.progress`.
// The same summary as `ToolProgress::summary` in `crates/zycode-protocol/src/progress.rs`.
import type { ToolProgress } from "./types";

/** The most task rows that the card shows; the rest is one "+N more" line. */
export const PROGRESS_SHOWN_TASKS = 8;

const STATUS_ORDER = ["done", "doing", "todo", "failed", "skipped"];

/** One line: `3/5 done · 1 doing · 1 todo` for a swarm, `7 tool calls` for a task. */
export function progressSummary(progress: ToolProgress): string {
  if (progress.kind === "task") {
    const n = progress.toolCalls ?? 0;
    return n === 1 ? "1 tool call" : `${n} tool calls`;
  }
  const counts = progress.counts ?? {};
  const total = Object.values(counts).reduce((a, b) => a + b, 0);
  const parts = [`${counts.done ?? 0}/${total} done`];
  for (const status of STATUS_ORDER.slice(1)) {
    if ((counts[status] ?? 0) > 0) parts.push(`${counts[status]} ${status}`);
  }
  for (const [status, n] of Object.entries(counts).sort(([a], [b]) => a.localeCompare(b))) {
    if (!STATUS_ORDER.includes(status) && n > 0) parts.push(`${n} ${status}`);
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

/** The rows of a swarm card: the first tasks, then "+N more" for the rest. */
export function progressRows(progress: ToolProgress): string[] {
  if (progress.kind !== "swarm") return [];
  const tasks = progress.tasks ?? [];
  const rows = tasks.slice(0, PROGRESS_SHOWN_TASKS).map((task) => {
    const worker = task.worker ? ` [${task.worker}]` : "";
    return `${statusMark(task.status)} ${task.id} ${task.title}${worker}`;
  });
  const more = tasks.length - Math.min(tasks.length, PROGRESS_SHOWN_TASKS) + (progress.more ?? 0);
  if (more > 0) rows.push(`+${more} more`);
  return rows;
}
