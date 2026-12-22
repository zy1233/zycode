/**
 * The result blocks of a tool call: ACP extension X15, `_meta["pi/blocks"]` of a
 * `tool_call_update` (docs/specs/2026-11-05-acp-extension-registry.md, design
 * docs/specs/2026-12-21-structured-result-blocks.md). This version knows four kinds: `facts`
 * (the final result of `task`), `table` (the final board of `swarm`, the results of
 * `web_search`), `files` (`grep`, `find`) and `checklist` (the steps of a goal). The host reads them into
 * `ToolCallView.blocks`, and the webview draws them in place of the progress card, with its own
 * controls and `textContent` only. A block of an unknown kind is left out.
 */

export interface FactView {
  label: string;
  value: string;
}

export interface ColumnView {
  name: string;
  right: boolean;
}

export interface FileItemView {
  path: string;
  line?: number;
  count?: number;
}

export interface CheckItemView {
  text: string;
  status: string;
}

export type ResultBlockView =
  | { kind: "facts"; title: string; items: FactView[] }
  | { kind: "table"; title: string; columns: ColumnView[]; rows: string[][]; more: number }
  | { kind: "files"; title: string; items: FileItemView[]; more: number }
  | { kind: "checklist"; title: string; items: CheckItemView[] };

/** The mark of a checklist item, as `checklist_mark` in `crates/zycode-protocol/src/blocks.rs`. */
export function checklistMark(status: string): string {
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

function positive(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? Math.floor(value) : undefined;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function str(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function readBlock(value: unknown): ResultBlockView | undefined {
  if (!isRecord(value)) return undefined;
  const title = str(value.title);
  if (value.kind === "facts") {
    const items: FactView[] = [];
    if (Array.isArray(value.items)) {
      for (const item of value.items) {
        if (isRecord(item)) items.push({ label: str(item.label), value: str(item.value) });
      }
    }
    return { kind: "facts", title, items };
  }
  if (value.kind === "files") {
    const items: FileItemView[] = [];
    if (Array.isArray(value.items)) {
      for (const item of value.items) {
        if (!isRecord(item) || typeof item.path !== "string") continue;
        const view: FileItemView = { path: item.path };
        const line = positive(item.line);
        const count = positive(item.count);
        if (line !== undefined) view.line = line;
        if (count !== undefined) view.count = count;
        items.push(view);
      }
    }
    return { kind: "files", title, items, more: positive(value.more) ?? 0 };
  }
  if (value.kind === "checklist") {
    const items: CheckItemView[] = [];
    if (Array.isArray(value.items)) {
      for (const item of value.items) {
        if (isRecord(item)) items.push({ text: str(item.text), status: str(item.status) });
      }
    }
    return { kind: "checklist", title, items };
  }
  if (value.kind !== "table") return undefined;
  const columns: ColumnView[] = [];
  if (Array.isArray(value.columns)) {
    for (const column of value.columns) {
      if (isRecord(column)) columns.push({ name: str(column.name), right: column.align === "right" });
    }
  }
  const rows: string[][] = [];
  if (Array.isArray(value.rows)) {
    for (const row of value.rows) {
      if (Array.isArray(row)) rows.push(row.map(str));
    }
  }
  return { kind: "table", title, columns, rows, more: positive(value.more) ?? 0 };
}

/**
 * The blocks in the `_meta` of an update, or `undefined` when the update has no list (so the last
 * blocks stay). Unknown kinds are left out.
 */
export function readBlocks(meta: unknown): ResultBlockView[] | undefined {
  if (!isRecord(meta)) return undefined;
  const list = meta["pi/blocks"];
  if (!Array.isArray(list)) return undefined;
  return list.map(readBlock).filter((block): block is ResultBlockView => block !== undefined);
}

/**
 * The blocks as text lines, the same lines as `ResultBlock::text_lines` in
 * `crates/zycode-protocol/src/blocks.rs`: the title, then `label: value` for each fact, a
 * table with its columns aligned (two spaces between them) and `+N more rows`, one
 * `path:line  (count)` line for each path and `+N more files`, or `mark text` for each item.
 */
export function blockTextLines(block: ResultBlockView): string[] {
  const lines: string[] = [];
  if (block.title !== "") lines.push(block.title);
  if (block.kind === "facts") {
    for (const item of block.items) lines.push(`${item.label}: ${item.value}`);
    return lines;
  }
  if (block.kind === "files") {
    for (const item of block.items) lines.push(fileLine(item));
    if (block.more > 0) lines.push(`+${block.more} more files`);
    return lines;
  }
  if (block.kind === "checklist") {
    for (const item of block.items) lines.push(`${checklistMark(item.status)} ${item.text}`);
    return lines;
  }
  const n = block.columns.length;
  const widths = block.columns.map((c, i) =>
    Math.max([...c.name].length, ...block.rows.map((row) => [...(row[i] ?? "")].length)),
  );
  const line = (cells: string[]) =>
    Array.from({ length: n }, (_, i) => {
      const text = cells[i] ?? "";
      const fill = " ".repeat(Math.max(0, (widths[i] ?? 0) - [...text].length));
      return block.columns[i]?.right ? fill + text : text + fill;
    })
      .join("  ")
      .trimEnd();
  lines.push(line(block.columns.map((c) => c.name)));
  for (const row of block.rows) lines.push(line(row));
  if (block.more > 0) lines.push(`+${block.more} more rows`);
  return lines;
}

/** One path of a `files` block as text: `path:line  (count)`. */
export function fileLine(item: FileItemView): string {
  let line = item.path;
  if (item.line !== undefined) line += `:${item.line}`;
  if (item.count !== undefined) line += `  (${item.count})`;
  return line;
}
