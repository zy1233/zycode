import { describe, expect, it } from "vitest";

import { blockTextLines, readBlocks, textColumns } from "../src/core/tool-blocks.js";

// The expected lines are the ones of `ResultBlock::text_lines` in crates/zycode-protocol/src/blocks.rs
// (test `facts_and_a_table_as_text_lines`): the frontends show the same blocks.
describe("result blocks (ACP extension X15)", () => {
  it("reads facts and a table in order and leaves out an unknown kind", () => {
    const blocks = readBlocks({
      "pi/blocks": [
        { kind: "facts", title: "Sub-agent", items: [{ label: "Agent", value: "explore" }, { label: "Tokens", value: "1500" }] },
        { kind: "chart", data: [1, 2] },
        {
          kind: "table",
          title: "Board",
          columns: [{ name: "Task" }, { name: "Status" }, { name: "Tokens", align: "right" }],
          rows: [
            ["t1 write the note", "done", "27"],
            ["t2 check", "failed", "1500"],
          ],
          more: 3,
        },
      ],
    });
    expect(blocks?.map((b) => b.kind)).toEqual(["facts", "table"]);
    const [facts, table] = blocks ?? [];
    expect(facts && blockTextLines(facts)).toEqual(["Sub-agent", "Agent: explore", "Tokens: 1500"]);
    expect(table && blockTextLines(table)).toEqual([
      "Board",
      "Task               Status  Tokens",
      "t1 write the note  done        27",
      "t2 check           failed    1500",
      "+3 more rows",
    ]);
  });

  it("reads files and a checklist, with the same lines as zycode-protocol", () => {
    const blocks = readBlocks({
      "pi/blocks": [
        {
          kind: "files",
          title: "4 matches in 2 files",
          items: [
            { path: "src/a.rs", line: 3, count: 3 },
            { path: "b.rs", line: 9, count: 1 },
            { line: 1 },
          ],
          more: 1,
        },
        {
          kind: "checklist",
          title: "Ship it",
          items: [
            { text: "write", status: "done" },
            { text: "test", status: "doing" },
            { text: "deploy", status: "blocked" },
            { text: "tell", status: "new" },
          ],
        },
      ],
    });
    const [files, checklist] = blocks ?? [];
    expect(files && blockTextLines(files)).toEqual(["4 matches in 2 files", "src/a.rs:3  (3)", "b.rs:9  (1)", "+1 more files"]);
    expect(checklist && blockTextLines(checklist)).toEqual(["Ship it", "✓ write", "▸ test", "! deploy", "· tell"]);
  });

  it("keeps the last blocks when an update has no list", () => {
    expect(readBlocks({ "pi/progress": {} })).toBeUndefined();
    expect(readBlocks(undefined)).toBeUndefined();
    expect(readBlocks({ "pi/blocks": "not a list" })).toBeUndefined();
    expect(readBlocks({ "pi/blocks": [] })).toEqual([]);
  });

  it("counts a wide character as two columns, as zycode-protocol does", () => {
    const [table] =
      readBlocks({
        "pi/blocks": [
          {
            kind: "table",
            columns: [{ name: "Task" }, { name: "Status" }],
            rows: [
              ["t1 读取与解析", "done"],
              ["t2 check", "doing"],
            ],
          },
        ],
      }) ?? [];
    expect(table && blockTextLines(table)).toEqual(["Task           Status", "t1 读取与解析  done", "t2 check       doing"]);
    expect(textColumns("e\u0301")).toBe(1);
    expect(textColumns("ｗ")).toBe(2);
  });
});
