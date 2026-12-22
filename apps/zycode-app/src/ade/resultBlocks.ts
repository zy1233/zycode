// The result blocks of a tool call: ACP extension X15, `_meta["pi/blocks"]`, which the daemon keeps
// as `ToolCallRecord.blocks`. This version knows four kinds: `facts` (the final result of `task`),
// `table` (the final board of `swarm`, the results of `web_search`), `files` (`grep`, `find`)
// and `checklist` (the steps of a goal). The card draws them in place of the progress card.
// The text lines are the ones of `ResultBlock::text_lines` in `crates/zycode-protocol/src/blocks.rs`.
import type { ResultBlock } from "./types";

/** The blocks of a record that this app knows; a block of another kind is left out. */
export function knownBlocks(blocks: ResultBlock[] | null | undefined): ResultBlock[] {
  const known = ["facts", "table", "files", "checklist"];
  return (blocks ?? []).filter((block) => known.includes(block.kind));
}

/**
 * The number of monospace columns of a text: two for a wide character (CJK, Hangul, full-width
 * forms, most emoji), none for a combining mark, one for the rest. The same table as
 * `columns_of` in `crates/zycode-protocol/src/blocks.rs`.
 */
export function textColumns(text: string): number {
  let n = 0;
  for (const ch of text) {
    const c = ch.codePointAt(0) ?? 0;
    if ((c >= 0x300 && c <= 0x36f) || (c >= 0x200b && c <= 0x200f) || (c >= 0x20d0 && c <= 0x20ff) || (c >= 0xfe00 && c <= 0xfe0f)) {
      continue;
    }
    const wide =
      (c >= 0x1100 && c <= 0x115f) ||
      (c >= 0x2e80 && c <= 0x303e) ||
      (c >= 0x3041 && c <= 0x33ff) ||
      (c >= 0x3400 && c <= 0x4dbf) ||
      (c >= 0x4e00 && c <= 0x9fff) ||
      (c >= 0xa000 && c <= 0xa4cf) ||
      (c >= 0xac00 && c <= 0xd7a3) ||
      (c >= 0xf900 && c <= 0xfaff) ||
      (c >= 0xfe30 && c <= 0xfe4f) ||
      (c >= 0xff00 && c <= 0xff60) ||
      (c >= 0xffe0 && c <= 0xffe6) ||
      (c >= 0x1f300 && c <= 0x1f64f) ||
      (c >= 0x1f900 && c <= 0x1f9ff) ||
      (c >= 0x20000 && c <= 0x2fffd) ||
      (c >= 0x30000 && c <= 0x3fffd);
    n += wide ? 2 : 1;
  }
  return n;
}

/**
 * A table as text lines: the header, then the rows, with the columns aligned (two spaces between
 * them, right-aligned columns padded on the left), then `+N more rows`. No title line.
 */
export function tableLines(block: Extract<ResultBlock, { kind: "table" }>): string[] {
  const columns = block.columns ?? [];
  const rows = block.rows ?? [];
  const len = textColumns;
  const widths = columns.map((c, i) => Math.max(len(c.name), ...rows.map((row) => len(row[i] ?? ""))));
  const line = (cells: string[]) =>
    columns
      .map((column, i) => {
        const text = cells[i] ?? "";
        const fill = " ".repeat(Math.max(0, (widths[i] ?? 0) - len(text)));
        return column.align === "right" ? fill + text : text + fill;
      })
      .join("  ")
      .trimEnd();
  const lines = [line(columns.map((c) => c.name)), ...rows.map(line)];
  if ((block.more ?? 0) > 0) lines.push(`+${block.more} more rows`);
  return lines;
}

/** A `files` block as text lines: `path:line  (count)`, then `+N more files`. No title line. */
export function fileLines(block: Extract<ResultBlock, { kind: "files" }>): string[] {
  const lines = (block.items ?? []).map((item) => {
    let line = item.path;
    if (item.line) line += `:${item.line}`;
    if (item.count) line += `  (${item.count})`;
    return line;
  });
  if ((block.more ?? 0) > 0) lines.push(`+${block.more} more files`);
  return lines;
}

/** The mark of a checklist item, as `checklist_mark` in zycode-protocol. */
export function checklistMark(status: string | undefined): string {
  switch (status) {
    case "done":
      return "✓";
    case "doing":
      return "▸";
    case "blocked":
      return "!";
    case "failed":
      return "✗";
    default:
      return "·";
  }
}
