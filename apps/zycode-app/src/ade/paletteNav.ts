// Pure keyboard-selection and grouping helpers shared by CommandPalette and composer autocompletes.

/** Circularly steps a highlight index by `delta` (+1 / -1) across `count` items. */
export function stepSelection(current: number, delta: number, count: number): number {
  if (count <= 0) return 0;
  const clamped = ((current % count) + count) % count;
  return (clamped + delta + count) % count;
}

/** Clamps a highlight index into `[0, count - 1]` when a filtered list shrinks. */
export function clampSelection(current: number, count: number): number {
  if (count <= 0) return 0;
  if (current < 0) return 0;
  if (current >= count) return count - 1;
  return current;
}

export interface PaletteSectionGroup<T> {
  section: string;
  entries: { item: T; flatIndex: number }[];
}

/**
 * Groups flat palette items by their `section` label while preserving order of first appearance
 * and annotating each entry with its flat keyboard-navigation index.
 */
export function groupPaletteItems<T extends { section: string }>(
  items: readonly T[],
): PaletteSectionGroup<T>[] {
  const groups: PaletteSectionGroup<T>[] = [];
  const bySection = new Map<string, PaletteSectionGroup<T>>();
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i]!;
    let group = bySection.get(item.section);
    if (!group) {
      group = { section: item.section, entries: [] };
      bySection.set(item.section, group);
      groups.push(group);
    }
    group.entries.push({ item, flatIndex: i });
  }
  return groups;
}

/** Scores a palette match (lower is better; -1 means no match) for responsive prefix-first search. */
export function scorePaletteMatch(query: string, fields: readonly (string | undefined)[]): number {
  const q = query.trim().toLowerCase();
  if (!q) return 0;
  let best = -1;
  for (let i = 0; i < fields.length; i += 1) {
    const f = (fields[i] ?? "").toLowerCase();
    if (!f) continue;
    let score = -1;
    if (f === q) {
      score = i * 10;
    } else if (f.startsWith(q)) {
      score = i * 10 + 1;
    } else if (f.includes(` ${q}`) || f.includes(`-${q}`) || f.includes(`/${q}`)) {
      score = i * 10 + 2;
    } else if (f.includes(q)) {
      score = i * 10 + 3;
    }
    if (score >= 0 && (best < 0 || score < best)) {
      best = score;
    }
  }
  return best;
}
