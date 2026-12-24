import { describe, expect, it } from "vitest";
import {
  evalExpr,
  IntelligentUiRuntime,
  isIntelligentUiLang,
  parseUiBlock,
  type UiNode,
} from "../src/core/intelligent-ui.js";
import { parseMarkdown } from "../src/core/markdown.js";

const BAGEL_SOURCE = `const [bagels, setBagels] = useState(7)

<Card title="Bagel Recipe Scaler" subtitle="Adjust batch size locally">
  <Row>
    <Metric label="Batch size" value="{bagels} bagels" delta="{round(bagels / 3, 2)}x base" />
    <Metric label="Total dough" value="{round(bagels * 122)} g" />
  </Row>
  <Slider label="Bagels" value={bagels} min={1} max={24} onChange={setBagels} />
  <Row>
    <Button label="-1" onClick={() => setBagels(max(1, bagels - 1))} />
    <Button label="+1" onClick={() => setBagels(min(24, bagels + 1))} />
  </Row>
  <Table columns="Ingredient,Amount">
    <Tr cells="Bread flour,{round(bagels * 75)} g" />
    <Tr cells="Water,{round(bagels * 45)} g" />
  </Table>
</Card>`;

const TABS_SOURCE = `const [tab, setTab] = useState("Overview")

<Card title="Architecture">
  <Tabs value={tab} options="Overview,Diff" onChange={setTab} />
  <TabPanel when={tab == "Overview"}>
    <Metric label="LOC" value="950" />
  </TabPanel>
  <TabPanel when={tab == "Diff"}>
    <Diff title="blocks.rs" before="old" after="new" />
  </TabPanel>
</Card>`;

function findProp(nodes: UiNode[], type: string, prop: string): unknown {
  for (const node of nodes) {
    if (node.type === type && node.props[prop] !== undefined) return node.props[prop];
    const found = findProp(node.children, type, prop);
    if (found !== undefined) return found;
  }
  return undefined;
}

describe("intelligent-ui core", () => {
  it("recognizes iui and intelligent-ui fenced languages", () => {
    expect(isIntelligentUiLang("iui")).toBe(true);
    expect(isIntelligentUiLang("IUI")).toBe(true);
    expect(isIntelligentUiLang("intelligent-ui")).toBe(true);
    expect(isIntelligentUiLang("typescript")).toBe(false);
    expect(isIntelligentUiLang("")).toBe(false);
  });

  it("parses and evaluates every streaming prefix without throwing", () => {
    const rt = new IntelligentUiRuntime();
    for (let i = 1; i <= BAGEL_SOURCE.length; i += 2) {
      const prefix = BAGEL_SOURCE.slice(0, i);
      const parsed = parseUiBlock(prefix);
      expect(Array.isArray(parsed.nodes)).toBe(true);
      const tree = rt.update(prefix);
      expect(Array.isArray(tree)).toBe(true);
    }
  });

  it("preserves user-interacted state when subsequent stream chunks arrive", () => {
    const cut = BAGEL_SOURCE.indexOf("<Table");
    expect(cut).toBeGreaterThan(0);

    const rt = new IntelligentUiRuntime();
    const partialTree = rt.update(BAGEL_SOURCE.slice(0, cut));
    expect(rt.state.bagels).toBe(7);

    const sliderAction = findProp(partialTree, "Slider", "onChange");
    expect(typeof sliderAction).toBe("string");
    rt.dispatch(sliderAction as string, 12);
    expect(rt.state.bagels).toBe(12);

    const finalTree = rt.update(BAGEL_SOURCE);
    expect(rt.state.bagels).toBe(12);
    const firstRowCells = findProp(finalTree, "Tr", "cells");
    expect(firstRowCells).toBe("Bread flour,900 g");
  });

  it("switches TabPanel conditionally when Tabs action is dispatched", () => {
    const rt = new IntelligentUiRuntime();
    let tree = rt.update(TABS_SOURCE);
    expect(findProp(tree, "Metric", "value")).toBe("950");
    expect(findProp(tree, "Diff", "after")).toBeUndefined();

    const tabAction = findProp(tree, "Tabs", "onChange");
    expect(typeof tabAction).toBe("string");
    tree = rt.dispatch(tabAction as string, "Diff");
    expect(findProp(tree, "Metric", "value")).toBeUndefined();
    expect(findProp(tree, "Diff", "after")).toBe("new");
  });

  it("blocks prototype, constructor, and host global access in expressions", () => {
    const scope = { x: 5 };
    expect(evalExpr("x * 2 + 1", scope)).toBe(11);
    expect(evalExpr("constructor", scope)).toBeUndefined();
    expect(evalExpr("x.constructor", scope)).toBeUndefined();
    expect(evalExpr("x.__proto__", scope)).toBeUndefined();
    expect(evalExpr("globalThis", scope)).toBeUndefined();
    expect(evalExpr("process", scope)).toBeUndefined();
    expect(evalExpr("fetch", scope)).toBeUndefined();
    expect(() => evalExpr("x.constructor('return 1')()", scope)).toThrow();
  });

  it("integrates with parseMarkdown as a fenced code block with lang iui", () => {
    const md = `Intro paragraph.\n\n\`\`\`iui\n${BAGEL_SOURCE}\n\`\`\`\n`;
    const blocks = parseMarkdown(md);
    expect(blocks).toHaveLength(2);
    expect(blocks[1]).toMatchObject({ t: "code", lang: "iui" });
  });
});
