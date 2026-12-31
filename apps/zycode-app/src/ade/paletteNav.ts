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

export interface GroupedPalette<T> {
  groups: PaletteSectionGroup<T>[];
  orderedItems: T[];
}

/**
 * Groups palette items by `section` (preserving first-seen section order and ranked item order
 * within each section), then assigns `flatIndex` sequentially in exact screen order so keyboard
 * Up/Down navigation and Enter submission always match what is displayed.
 */
export function groupPaletteItems<T extends { section: string }>(
  items: readonly T[],
): GroupedPalette<T> {
  const buckets = new Map<string, T[]>();
  const sections: string[] = [];
  for (const item of items) {
    let bucket = buckets.get(item.section);
    if (!bucket) {
      bucket = [];
      buckets.set(item.section, bucket);
      sections.push(item.section);
    }
    bucket.push(item);
  }
  const orderedItems: T[] = [];
  const groups: PaletteSectionGroup<T>[] = [];
  for (const section of sections) {
    const bucket = buckets.get(section)!;
    const entries: { item: T; flatIndex: number }[] = [];
    for (const item of bucket) {
      const flatIndex = orderedItems.length;
      orderedItems.push(item);
      entries.push({ item, flatIndex });
    }
    groups.push({ section, entries });
  }
  return { groups, orderedItems };
}

/**
 * Returns the target vertical scroll offset needed to bring `[itemTop, itemTop + itemHeight]`
 * inside `[scrollY, scrollY + viewportHeight]`, or `null` if it is already visible.
 */
export function computeScrollIntoViewY(
  itemTop: number,
  itemHeight: number,
  scrollY: number,
  viewportHeight: number,
  padding = 6,
): number | null {
  if (viewportHeight <= 0 || itemHeight <= 0) return null;
  const itemBottom = itemTop + itemHeight;
  if (itemTop < scrollY + padding) {
    return Math.max(0, itemTop - padding);
  }
  if (itemBottom > scrollY + viewportHeight - padding) {
    return Math.max(0, itemBottom - viewportHeight + padding);
  }
  return null;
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
