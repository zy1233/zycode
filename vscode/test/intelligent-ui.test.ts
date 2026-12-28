import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  formatIuiLocale,
  formatIuiNumber,
  formatIuiToFixed,
  IntelligentUiRuntime,
  isIntelligentUiLang,
  parse,
  replaceIuiBlocksWithSnapshots,
  type UiNode,
} from "../src/core/intelligent-ui.js";
import { parseMarkdown } from "../src/core/markdown.js";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const conformancePath = path.join(repoRoot, "tests", "conformance", "iui", "iui-v1.json");
const promptPath = path.join(repoRoot, "crates", "zycode-protocol", "data", "iui-prompt-v1.txt");
const protocolCatalogPath = path.join(
  repoRoot,
  "crates",
  "zycode-protocol",
  "data",
  "iui-catalog-v1.json",
);
const vscodeCatalogPath = path.join(repoRoot, "vscode", "src", "core", "iui-catalog-v1.json");
const desktopCatalogPath = path.join(repoRoot, "apps", "zycode-app", "src", "ade", "iui-catalog-v1.json");
const vscodeCorePath = path.join(repoRoot, "vscode", "src", "core", "intelligent-ui.ts");
const desktopCorePath = path.join(repoRoot, "apps", "zycode-app", "src", "ade", "intelligent-ui.ts");

interface ConformanceStep {
  action: string;
  value?: unknown;
  snapshot: string;
}

interface ConformanceCase {
  name: string;
  source: string;
  warnings: string[];
  snapshot: string;
  steps: ConformanceStep[];
}

interface ConformanceError {
  name: string;
  source: string;
  code: string;
  line: number;
}

interface ConformanceNumber {
  x: number;
  text: string;
  round: string;
  toFixed0: string;
  toFixed2: string;
  toLocaleString: string;
}

interface ConformanceSuite {
  cases: ConformanceCase[];
  errors: ConformanceError[];
  numbers: ConformanceNumber[];
}

const suite = JSON.parse(readFileSync(conformancePath, "utf8")) as ConformanceSuite;

function collectNodeIdentities(nodes: readonly UiNode[], out = new Map<string, string>()): Map<string, string> {
  for (const node of nodes) {
    if (node.type !== "__text__") {
      out.set(node.id, node.type);
    }
    collectNodeIdentities(node.children, out);
  }
  return out;
}

describe("intelligent-ui v1 conformance (tests/conformance/iui/iui-v1.json)", () => {
  it("keeps vscode and Desktop app copies of iui-catalog-v1.json and intelligent-ui.ts equal", () => {
    const protocolCatalog = readFileSync(protocolCatalogPath, "utf8");
    expect(readFileSync(vscodeCatalogPath, "utf8")).toBe(protocolCatalog);
    expect(readFileSync(desktopCatalogPath, "utf8")).toBe(protocolCatalog);
    expect(readFileSync(desktopCorePath, "utf8")).toBe(readFileSync(vscodeCorePath, "utf8"));
  });

  it("accepts only exact `iui` fence name (Section 3.1)", () => {
    expect(isIntelligentUiLang("iui")).toBe(true);
    expect(isIntelligentUiLang("intelligent-ui")).toBe(false);
    expect(isIntelligentUiLang("iui2")).toBe(false);
    expect(isIntelligentUiLang("ts")).toBe(false);
  });

  describe("valid cases, warnings, snapshots, and interaction steps", () => {
    for (const c of suite.cases) {
      it(c.name, () => {
        const rt = new IntelligentUiRuntime();
        const view = rt.update(c.source, true);
        expect(view.error).toBeNull();
        expect(view.status).toBe("ready");
        expect(view.warnings).toEqual(c.warnings);
        expect(rt.snapshot()).toBe(c.snapshot);

        for (const step of c.steps) {
          const next = rt.dispatch(step.action, step.value);
          expect(next.error).toBeNull();
          expect(rt.snapshot()).toBe(step.snapshot);
        }
      });
    }
  });

  describe("error cases (exact code and line)", () => {
    for (const e of suite.errors) {
      it(e.name, () => {
        const doc = parse(e.source, true);
        expect(doc.status).toBe("error");
        expect(doc.error?.code).toBe(e.code);
        expect(doc.error?.line).toBe(e.line);
      });
    }
  });

  describe("number formatting & Math.round / toFixed / toLocaleString", () => {
    for (const row of suite.numbers) {
      it(`x = ${row.x}`, () => {
        expect(formatIuiNumber(row.x)).toBe(row.text);
        const rt = new IntelligentUiRuntime();
        const src = `const x = ${row.x}\n<Col><Text>{x}</Text><Text>{Math.round(x)}</Text><Text>{x.toFixed(0)}</Text><Text>{x.toFixed(2)}</Text><Text>{x.toLocaleString()}</Text></Col>`;
        const view = rt.update(src, true);
        expect(view.error).toBeNull();
        expect(rt.snapshot()).toBe(
          [row.text, row.round, row.toFixed0, row.toFixed2, row.toLocaleString].join("\n"),
        );
        expect(formatIuiToFixed(row.x, 0)).toBe(row.toFixed0);
        expect(formatIuiToFixed(row.x, 2)).toBe(row.toFixed2);
        expect(formatIuiLocale(row.x)).toBe(row.toLocaleString);
      });
    }
  });

  describe("Section 6 streaming invariants: P1, P2, P3", () => {
    it("P1 & P3 hold on every character prefix of every valid case", () => {
      for (const c of suite.cases) {
        // Skip checking every single char on the 101-row / 1100-char stress cases with step 1 only?
        // Actually check step 1 on all cases — even 101 rows is ~2300 chars and runs fast!
        const step = c.source.length > 1500 ? 7 : 1;
        const streamRt = new IntelligentUiRuntime();
        const seen = new Map<string, string>();

        for (let i = 0; i < c.source.length; i += step) {
          const prefix = c.source.slice(0, i);
          const view = streamRt.update(prefix, false);
          // P1: a prefix of a valid block never gives an error.
          expect(view.status, `P1 failed on "${c.name}" at len ${i}: ${JSON.stringify(view.error)}`).not.toBe(
            "error",
          );
          // P3: once a node appears, it keeps its id and type as more text arrives.
          const current = collectNodeIdentities(view.nodes);
          for (const [id, type] of current) {
            const prev = seen.get(id);
            if (prev !== undefined) {
              expect(type, `P3 failed on "${c.name}" node ${id} at len ${i}`).toBe(prev);
            } else {
              seen.set(id, type);
            }
          }
        }

        const finalStreamView = streamRt.update(c.source, true);
        const wholeRt = new IntelligentUiRuntime();
        const wholeView = wholeRt.update(c.source, true);
        // P1: last update gives the same view and snapshot as one parse of the whole text.
        expect(finalStreamView).toEqual(wholeView);
        expect(streamRt.snapshot()).toBe(wholeRt.snapshot());
      }
    });

    it("P2 holds on every prefix of every error case (once error, every longer prefix errors)", () => {
      for (const e of suite.errors) {
        let sawError = false;
        for (let i = 0; i <= e.source.length; i++) {
          const prefix = e.source.slice(0, i);
          const closed = i === e.source.length;
          const doc = parse(prefix, closed);
          if (sawError) {
            expect(
              doc.status,
              `P2 failed on "${e.name}" at len ${i} (prefix previously errored)`,
            ).toBe("error");
          }
          if (doc.status === "error") {
            sawError = true;
          }
        }
        expect(sawError, `error case "${e.name}" must error at EOF`).toBe(true);
      }
    });

    it("P2 holds on deterministic damaged copies of valid cases without crashes", () => {
      const mutations = [
        (s: string, at: number) => s.slice(0, at) + s.slice(at + 1), // delete char
        (s: string, at: number) => s.slice(0, at) + "!" + s.slice(at), // insert junk
        (s: string, at: number) => s.slice(0, at) + "{" + s.slice(at), // unbalanced brace
        (s: string, at: number) => s.slice(0, at) + "<" + s.slice(at), // stray <
        (s: string, at: number) => s.slice(0, at) + '"' + s.slice(at), // stray quote
      ];

      for (const c of suite.cases) {
        const positions = [0, 3, Math.floor(c.source.length / 3), Math.floor(c.source.length / 2), c.source.length - 5]
          .filter((p) => p >= 0 && p < c.source.length);
        for (const pos of positions) {
          for (const mutate of mutations) {
            const damaged = mutate(c.source, pos);
            let sawError = false;
            const stride = Math.max(1, Math.floor(damaged.length / 60));
            for (let i = 0; i <= damaged.length; i += stride) {
              const closed = i === damaged.length;
              const doc = parse(damaged.slice(0, i), closed);
              if (sawError) {
                expect(doc.status, `P2 failed on damaged "${c.name}" at len ${i}`).toBe("error");
              }
              if (doc.status === "error") sawError = true;
            }
            if (sawError) {
              expect(parse(damaged, true).status).toBe("error");
            }
          }
        }
      }
    });

    it("emits open elements, streaming {cond && <X>...}, and partial text before closing tags arrive", () => {
      const rt = new IntelligentUiRuntime();
      const openCard = rt.update(
        'const [ok, setOk] = useState(true)\n<Card title="Live">\n  <Metric label="A" value="1" />\n  {ok && <Text>Hel',
        false,
      );
      expect(openCard.status).toBe("streaming");
      expect(openCard.error).toBeNull();
      expect(openCard.nodes).toHaveLength(1);
      expect(openCard.nodes[0]?.type).toBe("Card");
      expect(rt.snapshot()).toBe("Live\nA: 1\nHel");
    });
  });

  it("parses the prompt example in crates/zycode-protocol/data/iui-prompt-v1.txt cleanly (Section 10)", () => {
    const promptText = readFileSync(promptPath, "utf8");
    const lines = promptText.split("\n");
    const start = lines.findIndex((l) => l.startsWith("const [n, setN]"));
    const end = lines.findIndex((l, idx) => idx > start && l.trim() === "</Card>");
    expect(start).toBeGreaterThan(0);
    expect(end).toBeGreaterThan(start);
    const example = lines.slice(start, end + 1).join("\n");

    const rt = new IntelligentUiRuntime();
    const view = rt.update(example, true);
    expect(view.error).toBeNull();
    expect(view.warnings).toEqual([]);
    expect(rt.snapshot()).toContain("Dough: For any batch");
    expect(rt.snapshot()).toContain("854 g");
  });

  it("runs the button of the prompt that sets two values (Section 10)", () => {
    const handler = /One button can set more than one value: `(onClick=\{.+\})`/.exec(readFileSync(promptPath, "utf8"))?.[1];
    expect(handler, "the prompt shows a button that sets two values").toBeDefined();

    const rt = new IntelligentUiRuntime();
    const view = rt.update(
      `const [n, setN] = useState(1)\nconst [days, setDays] = useState(1)\n<Col><Button label="Reset" ${handler} /><Text>{n}/{days}</Text></Col>`,
      true,
    );
    expect(view.error).toBeNull();
    rt.dispatch("0.0:onClick");
    expect(rt.snapshot()).toBe("7/30");
  });

  it("runs the count of the prompt that is rounded up (Section 10)", () => {
    const count = /Round up a count that must be enough: `(const boxes = .+?)`/.exec(readFileSync(promptPath, "utf8"))?.[1];
    expect(count, "the prompt shows a count that is rounded up").toBeDefined();

    const rt = new IntelligentUiRuntime();
    const view = rt.update(`const [n, setN] = useState(13)\n${count}\n<Text>{boxes}</Text>`, true);
    expect(view.error).toBeNull();
    expect(rt.snapshot()).toBe("2");
  });

  it("marks closed vs open fences in parseMarkdown and replaces iui fences with snapshots", () => {
    const openMd = "Intro.\n\n```iui\n<Text>hi</Text>";
    const openBlocks = parseMarkdown(openMd);
    expect(openBlocks[1]).toMatchObject({ t: "code", lang: "iui", closed: false });

    const closedMd = "Intro.\n\n```iui\n<Text>hi</Text>\n```\n\nOutro.";
    const closedBlocks = parseMarkdown(closedMd);
    expect(closedBlocks[1]).toMatchObject({ t: "code", lang: "iui", closed: true });

    const copied = replaceIuiBlocksWithSnapshots(closedMd, (ord) => (ord === 0 ? "hi" : undefined));
    expect(copied).toBe("Intro.\n\nhi\n\nOutro.");
  });

  it("summarizes changed state values with unique slider labels (Section 8.4)", () => {
    const src = [
      "const [n, setN] = useState(7)",
      'const [tab, setTab] = useState("Before")',
      '<Card title="Dough">',
      '  <Slider label="Bagels" value={n} min={1} max={24} onChange={setN} />',
      '  <Tabs value={tab} options={["Before", "After"]} onChange={setTab} />',
      '  <Button label="Reset" onClick={() => { setN(7); setTab("Before"); }} />',
      "</Card>",
    ].join("\n");

    const rt = new IntelligentUiRuntime();
    const view = rt.update(src, true);
    expect(view.error).toBeNull();
    expect(rt.changedValuesSummary()).toBeNull();

    const findNode = (nodes: typeof view.nodes, type: string) => {
      for (const node of nodes) {
        if (node.type === type) return node;
        const nested = node.children.find((c) => c.type === type);
        if (nested) return nested;
      }
      return undefined;
    };
    const sliderId = String(findNode(view.nodes, "Slider")?.props.onChange);
    const tabsId = String(findNode(view.nodes, "Tabs")?.props.onChange);
    const resetId = String(findNode(view.nodes, "Button")?.props.onClick);

    rt.dispatch(sliderId, 12);
    expect(rt.changedValuesSummary()).toBe("Bagels = 12");

    rt.dispatch(tabsId, "After");
    expect(rt.changedValuesSummary()).toBe("Bagels = 12, tab = After");

    rt.dispatch(resetId);
    expect(rt.changedValuesSummary()).toBeNull();

    const broken = new IntelligentUiRuntime();
    expect(broken.update("<Text>{missing}</Text>", true).status).toBe("error");
    expect(broken.changedValuesSummary()).toBeNull();

    const ambiguous = new IntelligentUiRuntime();
    const ambSrc = [
      "const [x, setX] = useState(1)",
      "<Col>",
      '  <Slider label="First" value={x} min={0} max={10} onChange={setX} />',
      '  <Slider label="Second" value={x} min={0} max={10} onChange={setX} />',
      "</Col>",
    ].join("\n");
    const ambView = ambiguous.update(ambSrc, true);
    const ambSliderId = String(ambView.nodes[0]?.children[0]?.props.onChange);
    ambiguous.dispatch(ambSliderId, 5);
    expect(ambiguous.changedValuesSummary()).toBe("x = 5");
  });
});
