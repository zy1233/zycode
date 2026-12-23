// The question of Plan mode (`submit_plan`): the user reads the plan and approves it. The
// daemon forwards the agent's ACP `session/request_permission` as `PendingApproval.payload`.
// Design: `docs/specs/2026-12-23-plan-mode.md`.
import type { PendingApproval } from "./types";

export interface PlanQuestion {
  title: string;
  /** The whole plan, in Markdown. */
  plan: string;
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null;

/** The plan that an approval asks about, or `null` for any other approval. */
export function planQuestion(ap: PendingApproval): PlanQuestion | null {
  const call = isRecord(ap.payload) ? ap.payload.toolCall : null;
  if (!isRecord(call) || !isRecord(call._meta) || call._meta["pi/toolName"] !== "submit_plan") {
    return null;
  }
  const plan = isRecord(call.rawInput) ? call.rawInput.plan : null;
  if (typeof plan !== "string") return null;
  return { title: typeof call.title === "string" ? call.title : ap.tool_name, plan };
}

/** The name that the agent gives the option of a kind, for example "Start implementing". */
export function optionName(ap: PendingApproval, kind: string): string | null {
  return ap.options?.find((o) => o.kind === kind)?.name ?? null;
}
