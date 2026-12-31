// Pure presentation helpers for agentic chat UX: semantic tool icons, diff counts,
// command previews for HITL approvals, permission cycling, and composer file drop/paste parsing.

import type { IconName } from "./icons";
import type { FileDiff, ModelChoice, PendingApproval } from "./types";

/** Maps a tool name (built-in or MCP) to a semantic Lucide icon name. */
export function toolIconName(toolName: string | null | undefined): IconName {
  const raw = (toolName ?? "").trim().toLowerCase();
  if (!raw) return "wrench";
  const base = raw.includes("/") ? raw.slice(raw.lastIndexOf("/") + 1) : raw;
  if (
    base === "bash" ||
    base === "shell" ||
    base === "run" ||
    base === "exec" ||
    base === "terminal" ||
    base.includes("command")
  ) {
    return "terminal";
  }
  if (base === "read" || base === "cat" || base === "view" || base === "read_file") {
    return "file-text";
  }
  if (
    base === "edit" ||
    base === "write" ||
    base === "patch" ||
    base === "multi_edit" ||
    base === "replace" ||
    base === "create_file"
  ) {
    return "pencil";
  }
  if (base === "grep" || base === "search" || base === "find" || base === "glob" || base === "rg") {
    return "search";
  }
  if (base === "ls" || base === "list" || base === "tree" || base === "dir") {
    return "folder-open";
  }
  if (base === "swarm" || base === "task" || base === "subagent") {
    return "kanban";
  }
  if (base === "submit_plan" || base === "plan") {
    return "list-checks";
  }
  if (base.includes("web") || base.includes("fetch") || base.includes("http") || base.includes("browse")) {
    return "globe";
  }
  if (base.includes("code") || base === "codemode" || base === "workflow") {
    return "code";
  }
  return "wrench";
}

export interface ToolDiffSummary {
  files: number;
  added: number;
  deleted: number;
}

function splitNonEmptyTail(text: string): string[] {
  if (!text) return [];
  const lines = text.split(/\r?\n/);
  if (lines.length > 0 && lines[lines.length - 1] === "") {
    lines.pop();
  }
  return lines;
}

/**
 * Counts added and deleted lines across a tool call's `FileDiff[]`, trimming common
 * leading and trailing lines so small edits inside large files report focused deltas.
 */
export function summarizeToolDiffs(diffs?: readonly FileDiff[] | null): ToolDiffSummary | null {
  if (!diffs || diffs.length === 0) return null;
  let added = 0;
  let deleted = 0;
  for (const d of diffs) {
    const oldLines = splitNonEmptyTail(d.old_text ?? "");
    const newLines = splitNonEmptyTail(d.new_text ?? "");
    let prefix = 0;
    const minLen = Math.min(oldLines.length, newLines.length);
    while (prefix < minLen && oldLines[prefix] === newLines[prefix]) {
      prefix += 1;
    }
    let suffix = 0;
    while (
      suffix < oldLines.length - prefix &&
      suffix < newLines.length - prefix &&
      oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
    ) {
      suffix += 1;
    }
    deleted += Math.max(0, oldLines.length - prefix - suffix);
    added += Math.max(0, newLines.length - prefix - suffix);
  }
  return { files: diffs.length, added, deleted };
}

/** Formats elapsed duration between tool start and end timestamps, or null if unavailable. */
export function formatToolDuration(
  startedAtMs?: number | null,
  finishedAtMs?: number | null,
): string | null {
  if (
    typeof startedAtMs !== "number" ||
    typeof finishedAtMs !== "number" ||
    !Number.isFinite(startedAtMs) ||
    !Number.isFinite(finishedAtMs) ||
    finishedAtMs <= startedAtMs
  ) {
    return null;
  }
  const ms = finishedAtMs - startedAtMs;
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const secs = ms / 1000;
  if (secs < 10) return `${secs.toFixed(1)}s`;
  const whole = Math.round(secs);
  if (whole < 60) return `${whole}s`;
  const mins = Math.floor(whole / 60);
  const rem = whole % 60;
  return rem > 0 ? `${mins}m ${rem}s` : `${mins}m`;
}

export interface ApprovalPreview {
  kind: "bash" | "path" | "text";
  label?: string;
  content: string;
}

function asRecord(v: unknown): Record<string, unknown> | null {
  return typeof v === "object" && v !== null && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : null;
}

/**
 * Extracts a concise, human-readable preview (shell command, target file path, etc.) from a
 * PendingApproval payload so inline chat approvals read like Codex/Claude Code rather than raw JSON.
 */
export function extractApprovalPreview(ap: PendingApproval): ApprovalPreview | null {
  const payload = asRecord(ap.payload);
  const toolCall = asRecord(payload?.toolCall);
  const rawInput = asRecord(toolCall?.rawInput) ?? asRecord(payload?.input) ?? payload;

  if (rawInput) {
    const cmd = rawInput.command ?? rawInput.cmd;
    if (typeof cmd === "string" && cmd.trim()) {
      return { kind: "bash", content: cmd.trim() };
    }
    const path = rawInput.path ?? rawInput.file_path ?? rawInput.filePath;
    if (typeof path === "string" && path.trim()) {
      return { kind: "path", content: path.trim() };
    }
  }
  const summary = (ap.summary ?? "").trim();
  if (summary && summary !== "{}" && summary !== "null") {
    return { kind: "text", content: summary };
  }
  return null;
}

/** Concise label for the active model pill in the composer footer. */
export function shortModelLabel(
  modelId: string | null | undefined,
  models?: readonly ModelChoice[],
): string {
  const id = (modelId ?? "").trim();
  if (!id) return "";
  const matched = models?.find((m) => m.id === id);
  if (matched?.name?.trim()) return matched.name.trim();
  const slash = id.lastIndexOf("/");
  return slash >= 0 && slash < id.length - 1 ? id.slice(slash + 1) : id;
}

/** Permission mode icon used in the composer mode picker and badges. */
export function permissionModeIcon(mode: string): IconName {
  switch (mode) {
    case "plan":
      return "compass";
    case "auto":
      return "zap";
    case "always-approve":
      return "alert-triangle";
    default:
      return "shield-check";
  }
}

/**
 * Cycles safe interactive permission modes (`ask` -> `auto` -> `plan` -> `ask`) for Shift+Tab.
 * Deliberately never cycles into `always-approve`.
 */
export function nextSafePermissionMode(current: string): "ask" | "auto" | "plan" {
  switch (current) {
    case "ask":
      return "auto";
    case "auto":
      return "plan";
    default:
      return "ask";
  }
}

/** Decodes a `file://` URI from drag-and-drop or clipboard paste into a local filesystem path. */
export function parseFileUriToPath(uri: string): string | null {
  const trimmed = uri.trim();
  if (!trimmed.toLowerCase().startsWith("file://")) return null;
  let rest = trimmed.slice("file://".length);
  // Strip optional "localhost" authority.
  if (rest.toLowerCase().startsWith("localhost/")) {
    rest = rest.slice("localhost".length);
  }
  // Windows drive letter: file:///C:/foo -> C:/foo
  if (/^\/[A-Za-z]:[\\/]/.test(rest)) {
    rest = rest.slice(1);
  }
  try {
    return decodeURIComponent(rest);
  } catch {
    return rest;
  }
}

const IMAGE_EXTENSIONS = new Set([".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"]);

/** Returns true when a filename/path or MIME type represents a supported image attachment. */
export function isImageFile(pathOrName: string, mimeType?: string): boolean {
  if (mimeType && mimeType.toLowerCase().startsWith("image/")) return true;
  const lower = pathOrName.trim().toLowerCase();
  const dot = lower.lastIndexOf(".");
  if (dot < 0) return false;
  return IMAGE_EXTENSIONS.has(lower.slice(dot));
}

/** Encodes raw bytes to standard base64 without relying on Node Buffer. */
export function bytesToBase64(bytes: Uint8Array): string {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  let out = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const b0 = bytes[i]!;
    const has1 = i + 1 < bytes.length;
    const has2 = i + 2 < bytes.length;
    const b1 = has1 ? bytes[i + 1]! : 0;
    const b2 = has2 ? bytes[i + 2]! : 0;
    const n = (b0 << 16) | (b1 << 8) | b2;
    out += alphabet[(n >> 18) & 63];
    out += alphabet[(n >> 12) & 63];
    out += has1 ? alphabet[(n >> 6) & 63] : "=";
    out += has2 ? alphabet[n & 63] : "=";
  }
  return out;
}
