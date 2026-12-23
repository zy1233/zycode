import { describe, expect, it } from "vitest";

import { parseMarkdown, type Block } from "../src/core/markdown.js";
import { MarkdownStream } from "../src/core/markdownStream.js";

/** Sends `source` to a new stream in pieces of `size` characters, and checks the invariant at each step. */
function streamIn(source: string, size: number): { stream: MarkdownStream; maxFrozen: number } {
  const stream = new MarkdownStream();
  let shown: Block[] = [];
  let maxFrozen = 0;
  for (let end = Math.min(size, source.length); ; end = Math.min(end + size, source.length)) {
    const text = source.slice(0, end);
    const update = stream.update(text);
    if (update.reset) shown = [];
    shown = [...shown, ...update.frozen];
    expect([...shown, ...update.tail], `prefix of ${end} characters, pieces of ${size}`).toEqual(parseMarkdown(text));
    maxFrozen = Math.max(maxFrozen, shown.length);
    if (end === source.length) break;
  }
  return { stream, maxFrozen };
}

const SAMPLES: Record<string, string> = {
  paragraphs: "First paragraph with **bold** text.\n\nSecond one,\nwith a line break.\n\nThird.\n",
  "code fence with blank lines": "Before.\n\n```ts\nconst a = 1;\n\n\nconst b = 2;\n```\n\nAfter the code.\n\nEnd.",
  "loose and tight lists": "- one\n- two\n\n- three\n\nText between.\n\n1. a\n2. b\n\n   still item b\n\n3. c\n\nDone.",
  "a paragraph that becomes the next list item": "1. a\n2. b\n\n3. c\n\n- x\n\n-\n\n- y\n\nEnd.",
  "list started at 3": "Intro.\n\n3. three\n4. four\n\nAfter.\n\n5. five\n",
  "table from a paragraph": "Intro.\n\n| a | b |\n| --- | :-: |\n| 1 | 2 |\n| 3 | 4 |\n\nAfter the table.\n",
  "setext heading": "Intro.\n\nTitle\n=====\n\nSub\n---\n\nText.\n\n***\n\nMore.",
  "quote with blank lines": "> quoted\n>\n> more quote\n\nnot quoted\n\n> again\nlazy line\n\nend",
  "indented code": "Para.\n\n    code line 1\n\n    code line 2\n\nPara after.\n\n    other code\n",
  "nested list with code": "- item\n\n  ```py\n  print(1)\n\n  print(2)\n  ```\n\n- next item\n\n    indented in item\n\nOut.",
  "CRLF line ends": "One.\r\n\r\nTwo\r\nlines.\r\n\r\n- a\r\n- b\r\n\r\nEnd.\r\n",
  "Chinese and inline marks": "**重要：**后面的文字。\n\n第二段，`code` 和 [链接](https://example.com)。\n\n- 项目一\n- 项目二\n\n结束。",
  "headings and rules": "# H1\n\n## H2\n\ntext\n\n---\n\n### H3\ntext under\n\n___\n",
  "whitespace-only blank lines": "One.\n   \nTwo.\n\t\nThree.\n\n- a\n  \n- b\n",
};

// Pieces for generated answers: the kinds of lines that can join blocks, or split them.
const PIECES = [
  "[ref]: https://example.com", "> [ref]: https://example.com", "- [ref]: /x",
  "text", "more text", "- item", "* star", "+ plus", "1. one", "3. three", "-", "2.", "  indented", "    code",
  "> quote", ">", "```", "```py", "~~~", "| a | b |", "| --- | --- |", "===", "---", "***", "# head", "## sub",
  "see [ref]", "**bold", "bold**", "`tick", "  - nested", "     deep", "",
];

/** A small seeded random number generator, so that a failure can be run again. */
function random(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
}

describe("MarkdownStream", () => {
  it("gives the same blocks as a whole parse at each step: 300 generated answers", () => {
    let froze = 0;
    for (let seed = 1; seed <= 300; seed++) {
      const next = random(seed);
      const lines = Array.from({ length: 4 + Math.floor(next() * 20) }, () => PIECES[Math.floor(next() * PIECES.length)] ?? "");
      // Half of the line ends are blank lines: only there can a block be frozen.
      const source = lines.reduce((out, line, i) => (i === 0 ? line : `${out}${next() < 0.5 ? "\n\n" : "\n"}${line}`), "");
      if (streamIn(source, 1 + Math.floor(next() * 6)).maxFrozen > 0) froze++;
    }
    // Most answers must freeze something, or the test checks only the whole parse.
    expect(froze).toBeGreaterThan(150);
  });

  for (const [name, source] of Object.entries(SAMPLES)) {
    it(`gives the same blocks as a whole parse at each step: ${name}`, () => {
      for (const size of [1, 2, 3, 7, 13, source.length]) streamIn(source, size);
    });
  }

  it("freezes blocks of a long answer, and keeps the last two blocks in the tail", () => {
    const source = Array.from({ length: 40 }, (_, i) => `Paragraph ${i} with some words.`).join("\n\n");
    const { stream, maxFrozen } = streamIn(source, 50);
    expect(maxFrozen).toBe(38);
    expect(stream.frozenLength).toBe(source.lastIndexOf("Paragraph 38"));
  });

  it("does not freeze a block that is not followed by a blank line", () => {
    const stream = new MarkdownStream();
    const update = stream.update("# Title\nText right under it.\n```\ncode\n");
    expect(update.frozen).toEqual([]);
    expect(stream.frozenLength).toBe(0);
  });

  it("starts again when the text is replaced, not added to", () => {
    const stream = new MarkdownStream();
    stream.update("One.\n\nTwo.\n\nThree.");
    expect(stream.frozenLength).toBeGreaterThan(0);
    const update = stream.update("Other text.\n\nMore.");
    expect(update.reset).toBe(true);
    expect([...update.frozen, ...update.tail]).toEqual(parseMarkdown("Other text.\n\nMore."));
  });

  it("parses the whole text when it has a link reference definition, also one in a quote or a list item", () => {
    const sources = [
      "See [the docs][d] and more.\n\nSecond paragraph.\n\n[d]: https://example.com/docs\n\nLast.",
      "See [x] here\n\np2\n\np3\n\n> [x]: https://a.com\n\np4\n\np5\n",
      "See [x] here\n\np2\n\np3\n\n- [x]: https://a.com\n\np4\n\np5\n",
      "See [x] here\n\np2\n\n1. item\n\n   [x]: https://a.com\n\np4\n",
    ];
    for (const source of sources) for (const size of [1, 5, source.length]) streamIn(source, size);
    const stream = new MarkdownStream();
    stream.update("One.\n\nTwo.\n\nThree.");
    const update = stream.update("One.\n\nTwo.\n\nThree.\n\n[x]: https://example.com\n");
    expect(update.reset).toBe(true);
    expect(update.frozen).toEqual([]);
    expect(stream.frozenLength).toBe(0);
  });

  it("parses the whole text when it has a carriage return without a line feed", () => {
    const source = "One.\r\rTwo.\n\nThree.\n\nFour.";
    streamIn(source, 1);
    const stream = new MarkdownStream();
    stream.update(source);
    expect(stream.frozenLength).toBe(0);
  });
});
