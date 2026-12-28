/**
 * The detailed usage card: what the next model call carries, part by part (ACP extension X13,
 * `pi/session/context`; docs/specs/2026-12-12-context-breakdown.md). It has no `vscode` import: the
 * controller builds the card here and the webview draws it.
 *
 * The card follows the `/context` view of `zypi` (`scrollback/blocks/context_breakdown.rs`):
 * - a grid of 100 cells, one cell is 1% of the window. The filled cells are the provider's count
 *   (`used`), or the estimate before the first reply. They are split among the parts by the share of
 *   each part (largest remainder, so the cells add up). Without a window the grid is the estimate.
 * - a legend row for each part that has tokens, then the free tokens;
 * - the stable prefix and a line that says how the parts were counted.
 *
 * The desktop app has a copy of this logic in `apps/zycode-app/src/ade/contextBreakdown.ts`, and the
 * Agents window a markdown form in `crates/zycode-ahp/src/context_card.rs`. Keep the three in step.
 */

/** Cells in the grid. Each one is 1% of the window. */
export const CONTEXT_CELLS = 100;

/** Default cells per row (25×4 = 100 cells, keeping the grid to 4 rows). */
export const CONTEXT_GRID_COLUMNS = 25;

/** The ten part kinds, in the order of the wire. */
export const CONTEXT_PART_KINDS = [
  "system_prompt",
  "context_files",
  "skills",
  "tool_definitions",
  "user_messages",
  "assistant_text",
  "reasoning",
  "tool_calls",
  "tool_results",
  "summaries",
] as const;

export type CountMode = "local" | "provider";

export interface ContextPart {
  kind: string;
  tokens: number;
  count?: number;
  /** `estimate`, `tokenizer` or `provider`. An older agent sends none: an estimate. */
  method: string;
}

export interface ContextCounter {
  method: string;
  tokenizer?: string;
  note?: string;
  detail?: string;
}

/** The result of `pi/session/context`, read with care: an unknown field is left out. */
export interface ContextBreakdown {
  parts: ContextPart[];
  estimatedTokens: number;
  prefixTokens: number;
  used?: number;
  size?: number;
  counter: ContextCounter;
  /** The project instruction files with their sizes in bytes (rule U3). */
  contextFiles: { path: string; bytes: number }[];
  /** The agent's line when the files are large together. */
  contextFilesHint?: string;
}

export interface ContextCardRow {
  /** The part kind, or `free`. The webview colours the row by it. */
  kind: string;
  label: string;
  /** `1.2k`, with `~` before it for an estimate among counted parts. */
  tokens: string;
  /** `12%` of the parts. Absent for the free row. */
  share?: string;
  /** `2 files`. */
  detail?: string;
}

export interface ContextCardView {
  /** `12.0k / 200k tokens (6.00%)`. */
  header: string;
  /** One entry for each cell in reading order: the part kind, or `null` for a free cell. */
  cells: (string | null)[];
  rows: ContextCardRow[];
  /** The stable prefix line. Absent when there are no tokens. */
  prefix?: string;
  /** `/w/AGENTS.md (5230 bytes)`: one line for each project instruction file. Absent when
   * the agent sends none. */
  files?: string[];
  /** The agent's hint when the project instruction files are large together. */
  filesHint?: string;
  /** How the parts were counted. */
  counter: string;
  /** `local` or `provider`: what the client asked for. */
  count: CountMode;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function count(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? Math.round(value) : undefined;
}

function text(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() !== "" ? value.trim().slice(0, 200) : undefined;
}

/** The result of `pi/session/context`, or `undefined` when it is not one. */
export function parseContextBreakdown(raw: unknown): ContextBreakdown | undefined {
  if (!isRecord(raw) || !Array.isArray(raw.parts)) return undefined;
  const parts: ContextPart[] = [];
  for (const item of raw.parts) {
    if (!isRecord(item)) continue;
    const kind = text(item.kind);
    const tokens = count(item.tokens);
    if (kind === undefined || tokens === undefined) continue;
    const part: ContextPart = { kind, tokens, method: text(item.method) ?? "estimate" };
    const n = count(item.count);
    if (n !== undefined) part.count = n;
    parts.push(part);
  }
  const sum = parts.reduce((acc, p) => acc + p.tokens, 0);
  const breakdown: ContextBreakdown = {
    parts,
    estimatedTokens: count(raw.estimatedTokens) ?? sum,
    prefixTokens: count(raw.prefixTokens) ?? 0,
    counter: { method: "estimate" },
    contextFiles: [],
  };
  if (Array.isArray(raw.contextFiles)) {
    for (const item of raw.contextFiles) {
      if (!isRecord(item)) continue;
      const path = text(item.path);
      const bytes = count(item.bytes);
      if (path !== undefined && bytes !== undefined) breakdown.contextFiles.push({ path, bytes });
    }
  }
  const hint = text(raw.contextFilesHint);
  if (hint !== undefined) breakdown.contextFilesHint = hint;
  const used = count(raw.used);
  if (used !== undefined) breakdown.used = used;
  const size = count(raw.size);
  if (size !== undefined && size > 0) breakdown.size = size;
  if (isRecord(raw.counter)) {
    const counter: ContextCounter = { method: text(raw.counter.method) ?? "estimate" };
    const tokenizer = text(raw.counter.tokenizer);
    if (tokenizer !== undefined) counter.tokenizer = tokenizer;
    const note = text(raw.counter.note);
    if (note !== undefined) counter.note = note;
    const detail = text(raw.counter.detail);
    if (detail !== undefined) counter.detail = detail;
    breakdown.counter = counter;
  }
  return breakdown;
}

/** Label and count nouns (singular, plural) of a part kind. An unknown kind shows under its name. */
export function partLabel(kind: string): { label: string; one: string; many: string } {
  switch (kind) {
    case "system_prompt":
      return { label: "System prompt", one: "", many: "" };
    case "context_files":
      return { label: "Project files", one: "file", many: "files" };
    case "skills":
      return { label: "Skills", one: "skill", many: "skills" };
    case "tool_definitions":
      return { label: "Tool definitions", one: "tool", many: "tools" };
    case "user_messages":
      return { label: "Your messages", one: "message", many: "messages" };
    case "assistant_text":
      return { label: "Replies", one: "", many: "" };
    case "reasoning":
      return { label: "Reasoning", one: "", many: "" };
    case "tool_calls":
      return { label: "Tool calls", one: "call", many: "calls" };
    case "tool_results":
      return { label: "Tool results", one: "result", many: "results" };
    case "summaries":
      return { label: "Summaries", one: "summary", many: "summaries" };
    default:
      return { label: kind, one: "item", many: "items" };
  }
}

/**
 * Splits `cells` among `weights` in proportion, by largest remainder, so that the shares add up to
 * `cells` exactly. All weights zero gives no cells.
 */
export function splitCells(weights: readonly number[], cells: number): number[] {
  const total = weights.reduce((acc, w) => acc + w, 0);
  if (total === 0) return weights.map(() => 0);
  const exact = weights.map((w) => (w * cells) / total);
  const shares = exact.map((e) => Math.floor(e));
  let left = Math.max(0, cells - shares.reduce((acc, s) => acc + s, 0));
  const order = weights.map((_, i) => i);
  // A stable sort: equal remainders keep the order of the wire.
  order.sort((a, b) => exact[b]! - Math.floor(exact[b]!) - (exact[a]! - Math.floor(exact[a]!)));
  for (const idx of order) {
    if (left === 0) break;
    if (weights[idx]! > 0) {
      shares[idx]! += 1;
      left -= 1;
    }
  }
  return shares;
}

/** A compact count of tokens: `123`, `1.2k`, `188k`, `1.0m` (the same as `zypi`). */
export function formatContextTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}m`;
  if (n >= 99_500) return `${Math.floor((n + 500) / 1000)}k`;
  if (n >= 1000) return `${(n / 1000).toFixed(1)}k`;
  return String(n);
}

/** A share as a percent. A share above zero never shows as `0%`. */
export function formatShare(part: number, total: number): string {
  if (total === 0) return "-";
  const p = Math.max((part / total) * 100, part > 0 ? 0.1 : 0);
  return p < 10 ? `${p.toFixed(1)}%` : `${p.toFixed(0)}%`;
}

function counted(b: ContextBreakdown): boolean {
  return b.counter.method !== "estimate";
}

/** The tokens that the filled cells stand for: the provider's count, else the estimate. */
function shownTokens(b: ContextBreakdown): number {
  return b.used ?? b.estimatedTokens;
}

function filledCells(b: ContextBreakdown): number {
  if (b.size !== undefined && b.size > 0) {
    return Math.min(CONTEXT_CELLS, Math.round((shownTokens(b) / b.size) * CONTEXT_CELLS));
  }
  return b.estimatedTokens > 0 ? CONTEXT_CELLS : 0;
}

function header(b: ContextBreakdown): string {
  const pct = (n: number, size: number) => ((n / size) * 100).toFixed(2);
  if (b.size !== undefined && b.size > 0) {
    if (b.used !== undefined) {
      return `${formatContextTokens(b.used)} / ${formatContextTokens(b.size)} tokens (${pct(b.used, b.size)}%)`;
    }
    return `~${formatContextTokens(b.estimatedTokens)} / ${formatContextTokens(b.size)} tokens (${pct(b.estimatedTokens, b.size)}%, estimated before the first reply)`;
  }
  if (b.used !== undefined) return `${formatContextTokens(b.used)} tokens (the model declares no context window)`;
  return `~${formatContextTokens(b.estimatedTokens)} tokens (the model declares no context window)`;
}

/**
 * How the parts were counted, why a count is less exact than it could be, and whether the total is
 * the provider's. `slash` is how the user asks for the exact count in this client.
 */
export function counterNote(b: ContextBreakdown, exactCommand = "/context exact"): string {
  const c = b.counter;
  const name = c.tokenizer ?? "of the model";
  const detail = c.detail !== undefined ? `: ${c.detail}` : "";
  let out: string;
  switch (c.method) {
    case "tokenizer":
      out = `Part sizes: tokenizer ${name} (text only; the provider adds a few tokens per message).`;
      break;
    case "provider":
      out = "Part sizes: the provider's count, part by part.";
      break;
    default:
      out = "Part sizes are estimates (4 characters ≈ 1 token).";
  }
  if (counted(b) && b.parts.some((p) => p.method === "estimate" && p.tokens > 0)) {
    out += " Parts with ~ are estimates (images).";
  }
  switch (c.note) {
    case undefined:
      break;
    case "no_tokenizer":
      out += ` No tokenizer is known for this model; ${exactCommand} asks the provider where it can count.`;
      break;
    case "downloading":
      out += ` The tokenizer ${name} is downloading; ask again soon.`;
      break;
    case "download_off":
      out += " Tokenizer downloads are off (ZYCODE_TOKENIZER_DOWNLOAD=0).";
      break;
    case "download_failed":
      out += ` The tokenizer ${name} could not be downloaded${detail}.`;
      break;
    case "library_missing":
      out += " The agent lacks the tokenizers library (pi-agent-cli-lc[tokens]).";
      break;
    case "provider_unsupported":
      out += " The provider of this model cannot count tokens.";
      break;
    case "provider_failed":
      out += ` The provider's count failed${detail}.`;
      break;
    default:
      out += ` (${c.note}${detail})`;
  }
  if (b.used !== undefined) out += " The total is the provider's count.";
  return out;
}

/** The card for one `pi/session/context` result. */
export function buildContextCard(
  b: ContextBreakdown,
  countMode: CountMode = "local",
  exactCommand = "/context exact",
): ContextCardView {
  const shares = splitCells(
    b.parts.map((p) => p.tokens),
    filledCells(b),
  );
  const cells: (string | null)[] = [];
  b.parts.forEach((part, idx) => {
    for (let i = 0; i < shares[idx]!; i++) cells.push(part.kind);
  });
  while (cells.length < CONTEXT_CELLS) cells.push(null);
  cells.length = CONTEXT_CELLS;

  const rows: ContextCardRow[] = b.parts
    .filter((p) => p.tokens > 0)
    .map((p) => {
      const { label, one, many } = partLabel(p.kind);
      const mark = counted(b) && p.method === "estimate" ? "~" : "";
      const row: ContextCardRow = {
        kind: p.kind,
        label,
        tokens: `${mark}${formatContextTokens(p.tokens)}`,
        share: formatShare(p.tokens, b.estimatedTokens),
      };
      if (p.count !== undefined && one !== "") row.detail = `${p.count} ${p.count === 1 ? one : many}`;
      return row;
    });
  if (b.size !== undefined && b.size > 0) {
    rows.push({ kind: "free", label: "Free", tokens: formatContextTokens(Math.max(0, b.size - shownTokens(b))) });
  }

  const card: ContextCardView = {
    header: header(b),
    cells,
    rows,
    counter: counterNote(b, exactCommand),
    count: countMode,
  };
  if (b.contextFiles.length > 0) {
    card.files = b.contextFiles.map((f) => `${f.path} (${f.bytes} bytes)`);
    if (b.contextFilesHint !== undefined) card.filesHint = b.contextFilesHint;
  }
  if (b.estimatedTokens > 0) {
    card.prefix = `Stable prefix: ${formatContextTokens(b.prefixTokens)} tokens (${formatShare(b.prefixTokens, b.estimatedTokens)} of the ${counted(b) ? "parts" : "estimate"}): system prompt, project files, skills, tools.`;
  }
  return card;
}

/** Splits the 100 cells into display rows (default 4 rows of 25 cells). */
export function contextGridRows(
  cells: readonly (string | null)[],
  columns = CONTEXT_GRID_COLUMNS,
): (string | null)[][] {
  const step = Math.max(1, Math.floor(columns));
  const out: (string | null)[][] = [];
  for (let i = 0; i < cells.length; i += step) {
    out.push(cells.slice(i, i + step));
  }
  return out;
}

/** Tooltip text for a single cell in the context usage grid. */
export function contextCellTooltip(card: ContextCardView, kind: string | null): string {
  const rowKind = kind ?? "free";
  const row = card.rows.find((r) => r.kind === rowKind);
  if (!row) return kind === null ? "Free" : partLabel(kind).label;
  const heading = row.detail ? `${row.label} (${row.detail})` : row.label;
  const tokensText = `${row.tokens} tokens`;
  const hasWindow = card.rows.some((r) => r.kind === "free");
  if (hasWindow && card.cells.length > 0) {
    const kindCells = card.cells.filter((c) => c === kind).length;
    const windowPct = Math.round((kindCells / card.cells.length) * 100);
    if (kind !== null && row.share !== undefined) {
      return `${heading} · ${tokensText} · ${windowPct}% of window (${row.share} of used)`;
    }
    if (windowPct > 0) {
      return `${heading} · ${tokensText} · ${windowPct}% of window`;
    }
    return `${heading} · ${tokensText}`;
  }
  if (row.share !== undefined) {
    return `${heading} · ${tokensText} (${row.share})`;
  }
  return `${heading} · ${tokensText}`;
}

/** What `/context` with an argument asks for, or a notice when the argument is not known. */
export function parseContextArgument(arg: string): CountMode | { error: string } {
  const a = arg.trim().toLowerCase();
  if (a === "") return "local";
  if (a === "exact") return "provider";
  return { error: "Usage: /context, or /context exact for the provider's count." };
}

/** The line for an agent that does not announce `pi/capabilities.contextBreakdown`. */
export const CONTEXT_UNSUPPORTED = "This agent does not report its context part by part.";
