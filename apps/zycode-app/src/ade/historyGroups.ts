// Workspace grouping helpers for persisted conversation history in Sidebar.tsx.

import type { PersistedSessionSummary, WorkspaceRecord } from "./types";

export function normalizePathForPlatform(p: string, os: string): string {
  const trimmed = p.replace(/[\\/]+$/, "");
  if (os === "windows") {
    return trimmed.replace(/\//g, "\\").toLowerCase();
  }
  if (os === "macos") {
    return trimmed.replace(/^\/(tmp|var|etc)(?=\/|$)/, "/private/$1");
  }
  return trimmed;
}

export function pathTail(p: string): string {
  const clean = p.replace(/[\\/]+$/, "");
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

function parentTail(p: string): string {
  const clean = p.replace(/[\\/]+$/, "");
  const parts = clean.split(/[\\/]/).filter(Boolean);
  if (parts.length < 2) return "";
  return parts[parts.length - 2] || "";
}

function shortHash(input: string): string {
  let h = 2166136261;
  for (let i = 0; i < input.length; i += 1) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0).toString(36).slice(0, 6);
}

function sanitizeSlug(raw: string): string {
  const s = raw
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return s || "workspace";
}

function isSameOrChildPath(normChild: string, normRoot: string): boolean {
  if (!normRoot) return false;
  return (
    normChild === normRoot ||
    normChild.startsWith(`${normRoot}/`) ||
    normChild.startsWith(`${normRoot}\\`)
  );
}

/** The registered workspace that has `path`: the deepest one when they are nested. */
export function deepestWorkspaceFor(
  path: string,
  workspaces: readonly WorkspaceRecord[],
  normalizePath: (p: string) => string,
): WorkspaceRecord | null {
  const target = normalizePath(path);
  if (!target) return null;
  let best: WorkspaceRecord | null = null;
  let bestLen = -1;
  for (const ws of workspaces) {
    const root = normalizePath(ws.path);
    if (root.length > bestLen && isSameOrChildPath(target, root)) {
      best = ws;
      bestLen = root.length;
    }
  }
  return best;
}

export interface HistoryWorkspaceGroup {
  key: string;
  path: string;
  label: string;
  subtitle?: string;
  slug: string;
  isActiveWorkspace: boolean;
  newestAtMs: number;
  items: PersistedSessionSummary[];
}

export function groupHistoryByWorkspace(
  items: readonly PersistedSessionSummary[],
  workspaces: readonly WorkspaceRecord[],
  normalizePath: (p: string) => string,
  activeWorkspacePath: string,
  unknownLabel: string,
): HistoryWorkspaceGroup[] {
  const normActive = normalizePath(activeWorkspacePath || "");
  // Match the deepest registered workspace root first when workspaces are nested.
  const sortedWorkspaces = [...workspaces]
    .map((ws) => ({ path: ws.path, norm: normalizePath(ws.path) }))
    .filter((ws) => ws.norm.length > 0)
    .sort((a, b) => b.norm.length - a.norm.length);

  const byKey = new Map<string, HistoryWorkspaceGroup>();

  for (const item of items) {
    const rawCwd = (item.cwd ?? "").trim();
    const normCwd = normalizePath(rawCwd);
    const matched = normCwd
      ? sortedWorkspaces.find((ws) => isSameOrChildPath(normCwd, ws.norm))
      : undefined;

    let key: string;
    let groupPath: string;
    let label: string;
    if (matched) {
      key = matched.norm;
      groupPath = matched.path;
      label = pathTail(matched.path);
    } else if (normCwd) {
      key = normCwd;
      groupPath = rawCwd;
      label = pathTail(rawCwd);
    } else {
      key = "__unknown__";
      groupPath = "";
      label = unknownLabel;
    }

    let group = byKey.get(key);
    if (!group) {
      group = {
        key,
        path: groupPath,
        label,
        slug: sanitizeSlug(label),
        isActiveWorkspace: Boolean(normActive) && key === normActive,
        newestAtMs: item.updated_at_ms ?? 0,
        items: [],
      };
      byKey.set(key, group);
    }
    group.items.push(item);
    if ((item.updated_at_ms ?? 0) > group.newestAtMs) {
      group.newestAtMs = item.updated_at_ms ?? 0;
    }
  }

  const groups = Array.from(byKey.values());
  for (const group of groups) {
    group.items.sort((a, b) => (b.updated_at_ms ?? 0) - (a.updated_at_ms ?? 0));
  }

  groups.sort((a, b) => {
    if (a.isActiveWorkspace !== b.isActiveWorkspace) {
      return a.isActiveWorkspace ? -1 : 1;
    }
    if (a.newestAtMs !== b.newestAtMs) {
      return b.newestAtMs - a.newestAtMs;
    }
    return a.label.localeCompare(b.label);
  });

  // Disambiguate groups sharing the same tail folder name.
  const labelCounts = new Map<string, number>();
  for (const g of groups) {
    labelCounts.set(g.label, (labelCounts.get(g.label) ?? 0) + 1);
  }
  const usedSlugs = new Set<string>();
  for (const g of groups) {
    if ((labelCounts.get(g.label) ?? 0) > 1 && g.path) {
      const parent = parentTail(g.path);
      g.subtitle = parent || g.path;
    }
    const baseSlug = sanitizeSlug(g.label);
    if ((labelCounts.get(g.label) ?? 0) > 1 || usedSlugs.has(baseSlug)) {
      g.slug = `${baseSlug}-${shortHash(g.key)}`;
    } else {
      g.slug = baseSlug;
    }
    usedSlugs.add(g.slug);
  }

  return groups;
}

export function relativeSubpath(
  itemCwd: string,
  groupPath: string,
  normalizePath: (p: string) => string,
): string | null {
  if (!itemCwd || !groupPath) return null;
  const normItem = normalizePath(itemCwd);
  const normGroup = normalizePath(groupPath);
  if (!normItem || !normGroup || normItem === normGroup) return null;
  const cleanItem = itemCwd.replace(/[\\/]+$/, "");
  const cleanGroup = groupPath.replace(/[\\/]+$/, "");
  if (
    normItem.startsWith(`${normGroup}/`) ||
    normItem.startsWith(`${normGroup}\\`)
  ) {
    const normRest = normItem.slice(normGroup.length).replace(/^[\\/]+/, "");
    if (!normRest) return null;
    if (normRest.length <= cleanItem.length) {
      return cleanItem.slice(cleanItem.length - normRest.length);
    }
    return normRest;
  }
  return pathTail(itemCwd);
}
