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
 * A table as text lines: the header, then the rows, with the columns aligned (two spaces between
 * them, right-aligned columns padded on the left), then `+N more rows`. No title line.
 */
export function tableLines(block: Extract<ResultBlock, { kind: "table" }>): string[] {
  const columns = block.columns ?? [];
  const rows = block.rows ?? [];
  const len = (text: string) => [...text].length;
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
