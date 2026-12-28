// The detailed usage card (core/context-breakdown.ts). The cases are those of the `zypi` block
// (tui/crates/codegen/pi-pager/src/scrollback/blocks/context_breakdown.rs), so the two clients show
// the same cells and the same numbers for the same answer.
import { describe, expect, it } from "vitest";

import {
  CONTEXT_CELLS,
  CONTEXT_GRID_COLUMNS,
  buildContextCard,
  contextCellTooltip,
  contextGridRows,
  formatContextTokens,
  parseContextArgument,
  parseContextBreakdown,
  splitCells,
  type ContextBreakdown,
} from "../src/core/context-breakdown.js";

function part(kind: string, tokens: number, count?: number) {
  return { kind, tokens, method: "estimate", ...(count === undefined ? {} : { count }) };
}

function snapshot(used?: number, size?: number): ContextBreakdown {
  const parts = [
    part("system_prompt", 1_000),
    part("context_files", 500, 2),
    part("skills", 0, 0),
    part("tool_definitions", 3_500, 12),
    part("user_messages", 100, 1),
    part("assistant_text", 400),
    part("reasoning", 0),
    part("tool_calls", 0, 0),
    part("tool_results", 4_500, 3),
    part("summaries", 0, 0),
  ];
  const raw = {
    sessionId: "s1",
    estimator: "chars/4",
    counter: { method: "estimate" },
    parts,
    estimatedTokens: parts.reduce((acc, p) => acc + p.tokens, 0),
    prefixTokens: 5_000,
    ...(used === undefined ? {} : { used }),
    ...(size === undefined ? {} : { size }),
  };
  const parsed = parseContextBreakdown(raw);
  if (!parsed) throw new Error("not parsed");
  return parsed;
}

function all(card: ReturnType<typeof buildContextCard>): string {
  return [card.header, ...card.rows.map((r) => `${r.label} ${r.tokens} tokens ${r.share ?? ""} ${r.detail ?? ""}`), card.prefix ?? "", card.counter].join("\n");
}

describe("context breakdown card", () => {
  it("splits the cells by largest remainder", () => {
    expect(splitCells([1, 1, 1], 10).reduce((a, b) => a + b, 0)).toBe(10);
    expect(splitCells([3, 1, 0], 4)).toEqual([3, 1, 0]);
    expect(splitCells([0, 0], 5)).toEqual([0, 0]);
    expect(splitCells([1, 0, 1], 3)[1]).toBe(0);
  });

  it("fills the provider's count, split by the estimate", () => {
    const card = buildContextCard(snapshot(20_000, 200_000));
    expect(card.cells).toHaveLength(CONTEXT_CELLS);
    expect(card.cells.filter((c) => c !== null)).toHaveLength(10);
    const of = (kind: string) => card.cells.filter((c) => c === kind).length;
    expect(of("tool_definitions")).toBe(4);
    expect(of("tool_results")).toBe(4);
    expect(of("skills")).toBe(0);
  });

  it("shows the estimate before the first reply", () => {
    const card = buildContextCard(snapshot(undefined, 100_000));
    expect(card.cells.filter((c) => c !== null)).toHaveLength(10);
    expect(card.header.startsWith("~10.0k / 100k tokens")).toBe(true);
    expect(card.header).toContain("estimated");
  });

  it("without a window the grid is the estimate and there is no free row", () => {
    const card = buildContextCard(snapshot(12_000, undefined));
    expect(card.cells.every((c) => c !== null)).toBe(true);
    expect(card.header).toContain("declares no context window");
    expect(card.rows.some((r) => r.kind === "free")).toBe(false);
  });

  it("lists the parts that have tokens, with counts, the free tokens and the prefix", () => {
    const card = buildContextCard(snapshot(20_000, 200_000));
    const text = all(card);
    expect(text).toContain("20.0k / 200k tokens (10.00%)");
    expect(text).toContain("12 tools");
    expect(text).toContain("2 files");
    expect(text).toContain("1 message");
    expect(text).toContain("3 results");
    expect(card.rows.map((r) => r.label)).not.toContain("Skills");
    expect(card.rows.map((r) => r.label)).not.toContain("Reasoning");
    expect(card.rows.at(-1)).toEqual({ kind: "free", label: "Free", tokens: "180k" });
    expect(card.prefix).toContain("Stable prefix: 5.0k tokens (50% of the estimate)");
    expect(card.counter).toContain("estimates");
    expect(card.counter).toContain("provider's count");
  });

  it("lists the project files with their sizes and the agent's hint (rule U3)", () => {
    const raw = {
      parts: [{ kind: "context_files", tokens: 2250, count: 2 }],
      contextFiles: [{ path: "/w/AGENTS.md", bytes: 9000 }, { path: "/w/CLAUDE.md", bytes: 12 }, { path: 3 }],
      contextFilesHint: "Rules that a tool can check work better as a lint rule or a test.",
    };
    const card = buildContextCard(parseContextBreakdown(raw)!);
    expect(card.files).toEqual(["/w/AGENTS.md (9000 bytes)", "/w/CLAUDE.md (12 bytes)"]);
    expect(card.filesHint).toContain("lint rule");
    const none = buildContextCard(parseContextBreakdown({ parts: [], contextFilesHint: "x" })!);
    expect(none.files).toBeUndefined();
    expect(none.filesHint).toBeUndefined();
  });

  it("shows an unknown kind under its raw name", () => {
    const b = snapshot(undefined, 100_000);
    b.parts.push({ kind: "images", tokens: 1_200, count: 1, method: "estimate" });
    b.estimatedTokens += 1_200;
    const row = buildContextCard(b).rows.find((r) => r.kind === "images");
    expect(row).toMatchObject({ label: "images", detail: "1 item" });
  });

  it("says how the parts were counted", () => {
    const b = snapshot(20_000, 200_000);
    for (const p of b.parts) p.method = p.kind === "user_messages" ? "estimate" : "tokenizer";
    b.counter = { method: "tokenizer", tokenizer: "o200k" };
    let card = buildContextCard(b);
    expect(card.rows.find((r) => r.kind === "user_messages")?.tokens).toBe("~100");
    expect(card.rows.find((r) => r.kind === "tool_definitions")?.tokens).toBe("3.5k");
    expect(card.counter).toContain("tokenizer o200k");
    expect(card.counter).toContain("Parts with ~ are estimates");
    expect(card.prefix).toContain("of the parts");
    expect(card.counter).toContain("The total is the provider's count.");

    const e = snapshot(undefined, 200_000);
    e.counter.note = "no_tokenizer";
    card = buildContextCard(e);
    expect(card.counter).toContain("Part sizes are estimates");
    expect(card.counter).toContain("/context exact");
    expect(card.rows.some((r) => r.tokens.startsWith("~"))).toBe(false);

    const f = snapshot(undefined, undefined);
    f.counter = { method: "tokenizer", tokenizer: "qwen3", note: "provider_failed", detail: "HTTP 429" };
    expect(buildContextCard(f).counter).toContain("The provider's count failed: HTTP 429.");
  });

  it("reads a result with care", () => {
    expect(parseContextBreakdown(null)).toBeUndefined();
    expect(parseContextBreakdown({ parts: "x" })).toBeUndefined();
    const b = parseContextBreakdown({ parts: [{ kind: "skills", tokens: 5 }, { kind: 3 }, { tokens: 1 }], size: 0 });
    expect(b).toEqual({ parts: [{ kind: "skills", tokens: 5, method: "estimate" }], estimatedTokens: 5, prefixTokens: 0, counter: { method: "estimate" }, contextFiles: [] });
  });

  it("formats tokens as zypi does", () => {
    expect(formatContextTokens(123)).toBe("123");
    expect(formatContextTokens(1_234)).toBe("1.2k");
    expect(formatContextTokens(188_000)).toBe("188k");
    expect(formatContextTokens(1_000_000)).toBe("1.0m");
  });

  it("reads the argument of /context", () => {
    expect(parseContextArgument("")).toBe("local");
    expect(parseContextArgument(" EXACT ")).toBe("provider");
    expect(parseContextArgument("all")).toHaveProperty("error");
  });

  it("splits the 100 cells into 4 rows of 25 and formats per-cell tooltips", () => {
    const card = buildContextCard(snapshot(20_000, 200_000));
    const rows = contextGridRows(card.cells);
    expect(CONTEXT_GRID_COLUMNS).toBe(25);
    expect(rows).toHaveLength(4);
    expect(rows.every((r) => r.length === 25)).toBe(true);
    expect(contextCellTooltip(card, "tool_definitions")).toBe(
      "Tool definitions (12 tools) · 3.5k tokens · 4% of window (35% of used)",
    );
    expect(contextCellTooltip(card, "system_prompt")).toBe(
      "System prompt · 1.0k tokens · 1% of window (10% of used)",
    );
    expect(contextCellTooltip(card, null)).toBe("Free · 180k tokens · 90% of window");
    expect(contextCellTooltip(card, "unknown_part")).toBe("unknown_part");

    const noWindow = buildContextCard(snapshot(12_000, undefined));
    expect(contextCellTooltip(noWindow, "tool_definitions")).toBe(
      "Tool definitions (12 tools) · 3.5k tokens (35%)",
    );
  });
});
