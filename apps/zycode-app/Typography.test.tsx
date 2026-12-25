// The text scales of the Markdown views (src/ade/textViewTypography.ts) and their use in the chat.
import { describe, expect, open, test } from "nsh/test";

const DESKTOP = { width: 1280, height: 860, platform: "linux" as const };
const HARNESS = "./src/ade/TypographyHarness.tsx";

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
// `layout` takes the whole text of a view.
const PARAGRAPH = `Paragraph start. ${"A long paragraph of the answer. ".repeat(12)}`.trim();
const ITEM = `Item start. ${"A long item of a list. ".repeat(12)}`.trim();

type App = Awaited<ReturnType<typeof open>>;

/** "size/line" of each part, in points. */
function scale(app: App, view: string): Record<string, string> {
  return Object.fromEntries(
    Object.entries(PARTS).map(([name, part]) => {
      const style = app.spanStyle(`id:${view} >> text:${part}`);
      return [name, `${style.fontSize}/${Math.round(style.lineHeight ?? 0)}`];
    }),
  );
}

type LayoutNode = ReturnType<App["layoutTree"]>[number];

function find(nodes: LayoutNode[], testID: string): LayoutNode | null {
  for (const node of nodes) {
    const found = node.testID === testID ? node : find(node.children, testID);
    if (found) return found;
  }
  return null;
}

function scrolls(node: LayoutNode): LayoutNode[] {
  return node.type === "scroll" ? [node] : node.children.flatMap(scrolls);
}

describe("Text scales of the Markdown views", () => {
  test("a reply has 15px text in 24px lines, at most 640px wide, and code and tables use the whole width", async () => {
    // Before: 14px text in 25.5px lines, as wide as the view.
    const app = await open(HARNESS, DESKTOP);
    await app.waitFor("id:reading");

    const sizes = scale(app, "reading");
    expect([sizes.paragraph, sizes.item, sizes.task]).toEqual(["15/24", "15/24", "15/24"]);

    const width = (text: string) => app.layout(`id:reading >> text:${text}`)!.width;
    expect(app.layout("id:reading")!.width).toBe(900);
    // Longer than a line, so the limit is what gives the width.
    expect(width(PARAGRAPH)).toBe(640);
    expect(width(ITEM)).toBe(640);
    expect(width(PARTS.h1)).toBeLessThanOrEqual(640);
    // The scroll views of the code in the list, the code block and the table.
    const wide = scrolls(find(app.layoutTree(), "reading")!).map((node) => node.frame.width);
    expect(wide.length).toBe(3);
    for (const scroll of wide) expect(scroll).toBeGreaterThan(850);
  });

  test("in a 12px card every part follows the text, and a heading is at most 14px", async () => {
    // Before: 12px text in 25.5px lines, headings of 27px, 20px, 17px and 15px, 14px tables and
    // 13px code.
    const app = await open(HARNESS, DESKTOP);
    await app.waitFor("id:compact");
    expect(scale(app, "compact")).toEqual({
      h1: "14/20",
      h2: "13/18",
      h3: "12/18",
      h4: "12/18",
      paragraph: "12/18",
      inlineCode: "12/18",
      item: "12/18",
      task: "12/18",
      codeBlock: "12/18",
      headerCell: "12/18",
      cell: "12/18",
    });
  });

  test("the messages of the chat use the reading scale", async () => {
    const app = await open("./src/ade/ChatNavigationHarness.tsx", DESKTOP);
    await app.waitFor("id:chat-msg-text-m2");
    const style = app.spanStyle("id:chat-msg-text-m2 >> text:Sure, I inspected");
    expect([style.fontSize, style.lineHeight]).toEqual([15, 24]);
  });
});
