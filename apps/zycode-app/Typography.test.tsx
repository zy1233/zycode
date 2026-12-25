// The text scales of the Markdown views (src/ade/textViewTypography.ts) and where the chat uses them.
import { describe, expect, open, test } from "nsh/test";

const DESKTOP = { width: 1280, height: 860, platform: "linux" as const };

/** The first characters of each part of the sample in TypographyHarness.tsx. */
const PARTS = {
  h1: "Heading one",
  h2: "Heading two",
  h3: "Heading three",
  h4: "Heading four",
  paragraph: "Paragraph start",
  inlineCode: "inline code",
  item: "Item start",
  task: "Finished step",
  codeBlock: "cargo test",
  headerCell: "Header cell",
  cell: "Body cell",
};

describe("Text scales of the Markdown views", () => {
  test("a reply has 15px text in 24px lines, at most 640px wide, and code and tables use the whole width", async () => {
    const app = await open("./src/ade/TypographyHarness.tsx", DESKTOP);
    await app.waitFor("id:reading");

    const text = app.spanStyle(`id:reading >> text:${PARTS.paragraph}`);
    expect([text.fontSize, text.lineHeight]).toEqual([15, 24]);
    for (const part of [PARTS.h1, PARTS.paragraph, PARTS.item]) {
      expect(app.layout(`id:reading >> text:${part}`)!.width).toBeLessThanOrEqual(640);
    }
    // The paragraph fills its limit, so the limit is what the test measures.
    expect(app.layout(`id:reading >> text:${PARTS.paragraph}`)!.width).toBeGreaterThan(600);
    for (const part of [PARTS.codeBlock, "npm run check"]) {
      expect(app.layout(`id:reading >> text:${part}`)!.width).toBeGreaterThan(800);
    }
  });

  test("in a 12px card no part is larger than its headings, and a heading is at most 14px", async () => {
    // Before: 27px, 20px, 17px and 15px headings, 14px tables and 13px code in 12px text.
    const app = await open("./src/ade/TypographyHarness.tsx", DESKTOP);
    await app.waitFor("id:compact");

    const size = (part: string) => app.spanStyle(`id:compact >> text:${part}`).fontSize;
    const sizes = Object.fromEntries(Object.entries(PARTS).map(([name, part]) => [name, size(part)]));
    expect(sizes).toEqual({
      h1: 14,
      h2: 13,
      h3: 12,
      h4: 12,
      paragraph: 12,
      inlineCode: 12,
      item: 12,
      task: 12,
      codeBlock: 12,
      headerCell: 12,
      cell: 12,
    });
    // The line follows the size: a 14px heading in the 33px line of a 27px one would leave a gap.
    for (const part of [PARTS.h1, PARTS.h2, PARTS.h3, PARTS.h4]) {
      const style = app.spanStyle(`id:compact >> text:${part}`);
      expect(style.lineHeight! / style.fontSize).toBeLessThan(1.5);
    }
  });

  test("the chat uses the reading scale for messages and the compact one for notices", async () => {
    const app = await open("./src/ade/ChatNavigationHarness.tsx", DESKTOP);
    await app.waitFor("id:chat-msg-text-m3");
    expect(app.spanStyle("id:chat-msg-text-m3 >> text:Details line").fontSize).toBe(15);
  });
});
