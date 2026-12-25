// The type rules of media/chat.css. What they give on a page is in webview.test.ts (headless Chrome).
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const css = readFileSync(path.join(root, "media", "chat.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** Each declaration of `property`, with the selector of its rule. */
function declarations(property: string): { selector: string; value: string }[] {
  return [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].flatMap(([, selector, body]) =>
    [...body!.matchAll(new RegExp(`(?:^|[;\\s])${property}:\\s*([^;]+)`, "g"))].map((m) => ({
      selector: selector!.trim(),
      value: m[1]!.trim(),
    })),
  );
}

describe("the type rules of chat.css", () => {
  it("has two sizes under the text size, 12px and 11px at the 13px of VS Code", () => {
    // Before: 11 sizes from 0.75em to 0.95em (9.75px to 12.35px), and an em in an em got smaller still.
    expect(declarations("--zy-text-sm")).toEqual([{ selector: ":root", value: "calc(var(--vscode-font-size, 13px) * 12 / 13)" }]);
    expect(declarations("--zy-text-xs")).toEqual([{ selector: ":root", value: "calc(var(--vscode-font-size, 13px) * 11 / 13)" }]);
    const other = declarations("font-size").filter(({ value }) => {
      if (["var(--zy-text-sm)", "var(--zy-text-xs)", "var(--vscode-font-size)", "inherit"].includes(value)) return false;
      const em = /^([\d.]+)em$/.exec(value);
      return !(em && Number(em[1]) >= 1); // a heading: larger than its text
    });
    // Inline code follows its text, so it is the one size in em that is smaller than its text.
    expect(other, "use var(--zy-text-sm) or var(--zy-text-xs) for a small text").toEqual([{ selector: "code", value: "calc(12em / 13)" }]);
  });

  it("loads a font file for each weight that a rule asks for", () => {
    // Without a file for 500 and 600, the browser draws them as Regular and Bold, and nothing says so.
    const faces = [...css.matchAll(/@font-face\s*\{([^}]*)\}/g)].map((m) => m[1]!).filter((body) => /"Inter"/.test(body) && /font-style: normal/.test(body));
    const shipped = faces.map((body) => /font-weight: (\d+)/.exec(body)![1]!);
    const asked = declarations("font-weight").map(({ value }) => value);
    expect([...new Set(asked)].filter((weight) => !shipped.includes(weight))).toEqual([]);
    expect(shipped).toEqual(["400", "500", "600", "700"]);
  });
});
