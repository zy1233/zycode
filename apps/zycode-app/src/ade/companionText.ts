// The words for a state of the companion, in the chat and in the window of its own.

import type { CompanionState } from "./avatarModel";
import { t } from "./i18n";

export function companionMoodLabel(state: CompanionState): string {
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
}

export function companionActivityText(state: CompanionState): string {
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
}
