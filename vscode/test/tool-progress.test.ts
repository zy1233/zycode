import { describe, expect, it } from "vitest";

import { progressRows, progressSummary, readProgress, statusMark } from "../src/core/tool-progress.js";

// The expected lines are the ones of `ToolProgress::summary` in crates/zycode-protocol/src/progress.rs
// (test `a_swarm_progress_parses_from_meta_and_sums_up`): the three frontends show the same card.
describe("tool progress card (ACP extension X14)", () => {
  it("sums up a swarm board and lists its first tasks", () => {
    const progress = readProgress({
      "pi/progress": {
        kind: "swarm",
        goal: "Fix the parser",
        counts: { done: 2, doing: 1, todo: 2 },
        tasks: [
          { id: "t1", title: "Read", status: "done", worker: "w1" },
          { id: "t2", title: "Fix", status: "doing", worker: "w2" },
          { id: "t3", title: "Test", status: "todo" },
        ],
        more: 2,
      },
    });
    expect(progress && progressSummary(progress)).toBe("2/5 done · 1 doing · 2 todo");
    expect(progress && progressRows(progress)).toEqual(["✓ t1 Read [w1]", "▸ t2 Fix [w2]", "· t3 Test", "+2 more"]);
  });

  it("shows at most eight task rows", () => {
    const tasks = Array.from({ length: 10 }, (_, i) => ({ id: `t${i + 1}`, title: "x", status: "todo" }));
    const progress = readProgress({ "pi/progress": { kind: "swarm", counts: { todo: 10 }, tasks } });
    const rows = progress ? progressRows(progress) : [];
    expect(rows).toHaveLength(9);
    expect(rows[8]).toBe("+2 more");
  });

  it("counts the tool calls of a task and shows its last step", () => {
    const progress = readProgress({ "pi/progress": { kind: "task", description: "Find it", toolCalls: 1, last: "read a.rs" } });
    expect(progress && progressSummary(progress)).toBe("1 tool call");
    expect(progress && progressRows(progress)).toEqual(["▸ read a.rs"]);
    expect(statusMark("failed")).toBe("✗");
  });

  it("reads nothing from no card, a card of an unknown kind, or a bad value", () => {
    expect(readProgress(undefined)).toBeUndefined();
    expect(readProgress({})).toBeUndefined();
    expect(readProgress({ "pi/progress": { kind: "chart" } })).toBeUndefined();
    expect(readProgress({ "pi/progress": "swarm" })).toBeUndefined();
    // A task with no id is left out; a negative count is not shown.
    const progress = readProgress({
      "pi/progress": { kind: "swarm", counts: { done: -1, todo: 1 }, tasks: [{ title: "no id" }, { id: "t1" }] },
    });
    expect(progress).toEqual({ kind: "swarm", goal: "", counts: { todo: 1 }, tasks: [{ id: "t1", title: "", status: "" }], more: 0 });
  });
});
