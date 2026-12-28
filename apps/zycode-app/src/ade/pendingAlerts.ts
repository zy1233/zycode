// What waits for the user: tool approvals and the agent's form questions (`ask_user_question`).
// The desktop notifications read this list, so a hidden window tells of both in the same way.

import { t } from "./i18n";
import type { PendingApproval, PendingQuestion } from "./types";

const APPROVAL_PREFIX = "approval:";
const QUESTION_PREFIX = "question:";

/** One desktop notification. The id is also the id of the notification. */
export interface PendingAlert {
  id: string;
  title: string;
  body: string;
}

/**
 * The alerts of all sessions, oldest first. The text of a question stays out of the notification:
 * it can hold details of the project, and a notification can show on a locked screen.
 */
export function pendingAlerts(
  approvals: readonly PendingApproval[],
  questions: readonly PendingQuestion[],
): PendingAlert[] {
  const alerts = [
    ...approvals.map((ap) => ({
      at: ap.requested_at_ms,
      id: `${APPROVAL_PREFIX}${ap.request_id}`,
      title: t("notifications.approvalTitle"),
      body: t("notifications.approvalBody", { tool: ap.tool_name }),
    })),
    ...questions.map((q) => ({
      at: q.requested_at_ms,
      id: `${QUESTION_PREFIX}${q.request_id}`,
      title: t("notifications.questionTitle"),
      body: t("notifications.questionBody"),
    })),
  ];
  alerts.sort((a, b) => a.at - b.at);
  return alerts.map(({ id, title, body }) => ({ id, title, body }));
}

/** What a pressed notification is about, or null for one that names no request. */
export function alertTarget(
  id: string,
): { kind: "approval" | "question"; requestId: string } | null {
  if (id.startsWith(APPROVAL_PREFIX)) {
    return { kind: "approval", requestId: id.slice(APPROVAL_PREFIX.length) };
  }
  if (id.startsWith(QUESTION_PREFIX)) {
    return { kind: "question", requestId: id.slice(QUESTION_PREFIX.length) };
  }
  return null;
}
