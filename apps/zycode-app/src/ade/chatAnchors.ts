// Pure anchor extraction and selection helpers for ChatWorkspace quick-jump navigation.

import { isSwarmToolCall } from "./swarmModel";
import type { CommittedMessage } from "./types";

export type ChatAnchorKind = "user" | "swarm" | "error" | "diff" | "code" | "tools" | "notice";
export type ChatAnchorFilter = "all" | "user" | "key";

export interface ChatAnchor {
  id: string;
  messageId: string;
  messageIndex: number;
  role: string;
  kind: ChatAnchorKind;
  turnNumber?: number;
  title: string;
  steered?: boolean;
  toolCount: number;
  hasAttachment: boolean;
  isMilestone: boolean;
}

const MAX_TITLE_CHARS = 58;

function cleanLine(raw: string): string {
  const stripped = raw
    .replace(/^\s*(?:#{1,6}\s+|>\s*|[-*+]\s+)/, "")
    .replace(/\s+/g, " ")
    .trim();
  if (stripped.length <= MAX_TITLE_CHARS) return stripped;
  return `${stripped.slice(0, MAX_TITLE_CHARS - 1).trimEnd()}…`;
}

function firstNonEmptyLine(text: string): string {
  let inFence = false;
  for (const line of text.split(/\r?\n/)) {
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const cleaned = cleanLine(line);
    if (cleaned) return cleaned;
  }
  return "";
}

function firstHeading(text: string): string {
  let inFence = false;
  for (const line of text.split(/\r?\n/)) {
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const match = /^\s*#{1,3}\s+(.+)$/.exec(line);
    if (match) {
      const cleaned = cleanLine(match[1]);
      if (cleaned) return cleaned;
    }
  }
  return "";
}

function hasFencedCode(text: string): boolean {
  return /(?:^|\r?\n)\s*```/.test(text);
}

/**
 * Extracts key-content anchors from committed chat messages, keeping exact `messageIndex`
 * coordinates for `ListRef.scrollToIndex`.
 */
export function extractChatAnchors(messages: readonly CommittedMessage[]): ChatAnchor[] {
  const anchors: ChatAnchor[] = [];
  let userTurn = 0;

  for (let i = 0; i < messages.length; i++) {
    const m = messages[i];
    const tools = m.tool_calls ?? [];
    const hasAttachment = (m.attachments?.length ?? 0) > 0;

    if (m.role === "user") {
      userTurn += 1;
      anchors.push({
        id: `msg-${m.id}`,
        messageId: m.id,
        messageIndex: i,
        role: m.role,
        kind: "user",
        turnNumber: userTurn,
        title: firstNonEmptyLine(m.text),
        steered: Boolean(m.steered),
        toolCount: tools.length,
        hasAttachment,
        isMilestone: false,
      });
      continue;
    }

    if (m.role === "system") {
      anchors.push({
        id: `msg-${m.id}`,
        messageId: m.id,
        messageIndex: i,
        role: m.role,
        kind: "notice",
        title: firstNonEmptyLine(m.text),
        toolCount: tools.length,
        hasAttachment,
        isMilestone: true,
      });
      continue;
    }

    if (m.role !== "assistant") continue;

    const swarmTool = tools.find((tc) => isSwarmToolCall(tc));
    if (swarmTool) {
      const title =
        cleanLine(swarmTool.title || "") ||
        firstHeading(m.text) ||
        firstNonEmptyLine(m.text) ||
        cleanLine(swarmTool.tool_name ?? "");
      anchors.push({
        id: `msg-${m.id}`,
        messageId: m.id,
        messageIndex: i,
        role: m.role,
        kind: "swarm",
        title,
        toolCount: tools.length,
        hasAttachment,
        isMilestone: true,
      });
      continue;
    }

    const failedTool = tools.find((tc) => tc.status === "failed");
    if (failedTool) {
      const title =
        cleanLine(failedTool.title || failedTool.tool_name || "") || firstNonEmptyLine(m.text);
      anchors.push({
        id: `msg-${m.id}`,
        messageId: m.id,
        messageIndex: i,
        role: m.role,
        kind: "error",
        title,
        toolCount: tools.length,
        hasAttachment,
        isMilestone: true,
      });
      continue;
    }

    const diffTool = tools.find((tc) => (tc.diffs?.length ?? 0) > 0);
    if (diffTool) {
      const firstDiffPath = diffTool.diffs?.[0]?.path ?? "";
      const title =
        cleanLine(firstDiffPath || diffTool.title || "") ||
        firstHeading(m.text) ||
        firstNonEmptyLine(m.text) ||
        cleanLine(diffTool.tool_name ?? "");
      anchors.push({
        id: `msg-${m.id}`,
        messageId: m.id,
        messageIndex: i,
        role: m.role,
        kind: "diff",
        title,
        toolCount: tools.length,
        hasAttachment,
        isMilestone: true,
      });
      continue;
    }

    const heading = firstHeading(m.text);
    if (heading || hasFencedCode(m.text)) {
      anchors.push({
        id: `msg-${m.id}`,
        messageId: m.id,
        messageIndex: i,
        role: m.role,
        kind: "code",
        title: heading || firstNonEmptyLine(m.text),
        toolCount: tools.length,
        hasAttachment,
        isMilestone: true,
      });
      continue;
    }

    if (tools.length >= 2) {
      const first = tools[0];
      const title = cleanLine(first.title || first.tool_name || "") || firstNonEmptyLine(m.text);
      anchors.push({
        id: `msg-${m.id}`,
        messageId: m.id,
        messageIndex: i,
        role: m.role,
        kind: "tools",
        title,
        toolCount: tools.length,
        hasAttachment,
        isMilestone: true,
      });
    }
  }

  return anchors;
}

export function filterChatAnchors(
  anchors: readonly ChatAnchor[],
  filter: ChatAnchorFilter,
): ChatAnchor[] {
  if (filter === "user") return anchors.filter((a) => a.kind === "user");
  if (filter === "key") return anchors.filter((a) => a.isMilestone);
  return [...anchors];
}

export function findActiveAnchorId(
  anchors: readonly ChatAnchor[],
  visibleTopIndex: number | null,
  followTail: boolean,
): string | null {
  if (anchors.length === 0) return null;
  if (visibleTopIndex === null) {
    return followTail ? anchors[anchors.length - 1].id : anchors[0].id;
  }
  let current = anchors[0].id;
  for (const anchor of anchors) {
    if (anchor.messageIndex <= visibleTopIndex) {
      current = anchor.id;
    } else {
      break;
    }
  }
  return current;
}

export function selectRailAnchors(
  anchors: readonly ChatAnchor[],
  activeId: string | null,
  maxCount = 20,
): ChatAnchor[] {
  if (maxCount <= 0) return [];
  if (anchors.length <= maxCount) return [...anchors];

  const chosen = new Set<number>();
  chosen.add(0);
  chosen.add(anchors.length - 1);

  if (activeId !== null) {
    const activeIdx = anchors.findIndex((a) => a.id === activeId);
    if (activeIdx >= 0) chosen.add(activeIdx);
  }

  for (let i = 0; i < anchors.length && chosen.size < maxCount; i++) {
    const kind = anchors[i].kind;
    if (kind === "swarm" || kind === "error") {
      chosen.add(i);
    }
  }

  const remaining = maxCount - chosen.size;
  if (remaining > 0) {
    const step = (anchors.length - 1) / (remaining + 1);
    for (let s = 1; s <= remaining; s++) {
      let idx = Math.round(step * s);
      if (chosen.has(idx)) {
        // Pick the nearest unchosen index so we fill up to maxCount evenly.
        for (let offset = 1; offset < anchors.length; offset++) {
          if (idx + offset < anchors.length && !chosen.has(idx + offset)) {
            idx = idx + offset;
            break;
          }
          if (idx - offset >= 0 && !chosen.has(idx - offset)) {
            idx = idx - offset;
            break;
          }
        }
      }
      chosen.add(idx);
    }
  }

  return [...chosen].sort((a, b) => a - b).map((i) => anchors[i]);
}
