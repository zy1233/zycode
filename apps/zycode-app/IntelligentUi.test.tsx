// Desktop app Intelligent UI v1 tests (docs/specs/2026-12-24-intelligent-ui-design.md 8.1, 8.3, 8.4).
import { describe, expect, open, test } from "nsh/test";
import {
  createDesktopIuiStore,
  IUI_INFLIGHT_MESSAGE_KEY,
  listIuiFences,
} from "./src/ade/IntelligentUiView";

describe("Intelligent UI (Desktop app)", () => {
  test("listIuiFences tracks open vs closed fences and ignores other languages", () => {
    const md = [
      "```ts",
      "const x = 1;",
      "```",
      "```iui",
      "<Text>one</Text>",
      "```",
      "```iui",
      "<Text>two",
    ].join("\n");
    expect(listIuiFences(md)).toEqual([
      { text: "<Text>one</Text>", closed: true },
      { text: "<Text>two", closed: false },
    ]);
  });

  test("store promotes inflight runtime state to committed message and forgets closed sessions", () => {
    const store = createDesktopIuiStore();
    const src = [
      "const [n, setN] = useState(7)",
      '<Slider label="Bagels" value={n} min={1} max={24} onChange={setN} />',
    ].join("\n");

    const liveEntry = store.sync("s1", IUI_INFLIGHT_MESSAGE_KEY, 0, src, false);
    const firstNode = liveEntry.view().nodes[0];
    expect(firstNode).toBeDefined();
    const sliderId = String(firstNode!.props.onChange);
    store.dispatch(liveEntry, sliderId, 12);
    expect(liveEntry.changedSummary()).toBe("Bagels = 12");

    store.promoteInFlight("s1", "m1");
    const committed = store.sync("s1", "m1", 0, src, true);
    expect(committed.changedSummary()).toBe("Bagels = 12");

    store.forget("s1");
    const reopened = store.sync("s1", "m1", 0, src, true);
    expect(reopened.changedSummary()).toBe(null);
  });

  // All answers of a session have the same key while they are written. The key is given to the
  // answer at its end, but not when the user was in another chat then, or stopped the answer.
  test("a new view does not take the values of the view that was written before it", () => {
    const store = createDesktopIuiStore();
    const slider = (first: number, label: string) =>
      [
        `const [n, setN] = useState(${first})`,
        `<Slider label="${label}" value={n} min={1} max={24} onChange={setN} />`,
      ].join("\n");
    const live = (source: string, closed: boolean) =>
      store.sync("s1", IUI_INFLIGHT_MESSAGE_KEY, 0, source, closed);

    const old = live(slider(7, "Bagels"), true);
    store.dispatch(old, String(old.view().nodes[0]!.props.onChange), 12);
    expect(old.runtime.snapshot()).toBe("Bagels: 12 (1 to 24)");

    const source = slider(3, "Workers");
    for (let end = 1; end < source.length; end += 1) live(source.slice(0, end), false);
    const next = live(source, true);
    expect(next.runtime.snapshot()).toBe("Workers: 3 (1 to 24)");
    expect(next.changedSummary()).toBe(null);

    store.promoteInFlight("s1", "m2");
    expect(store.sync("s1", "m2", 0, source, true).runtime.snapshot()).toBe("Workers: 3 (1 to 24)");
  });

  test("the values that the user changed stay while the rest of the view arrives", () => {
    const store = createDesktopIuiStore();
    const start = [
      "const [n, setN] = useState(7)",
      '<Slider label="Bagels" value={n} min={1} max={24} onChange={setN} />',
    ].join("\n");
    const live = (source: string, closed: boolean) =>
      store.sync("s1", IUI_INFLIGHT_MESSAGE_KEY, 0, source, closed);

    const entry = live(start, false);
    store.dispatch(entry, String(entry.view().nodes[0]!.props.onChange), 12);
    // The closing line comes in pieces, and is a line of the source until it is whole.
    for (const more of ["\n<Divider />", "\n<Divider />\n`", "\n<Divider />\n``"]) {
      live(start + more, false);
    }
    expect(live(`${start}\n<Divider />`, true).changedSummary()).toBe("Bagels = 12");
  });

  test("renders assistant iui blocks, ignores user fences, streams, and inserts values/errors without sending", async () => {
    const app = await open("./src/ade/IntelligentUiHarness.tsx", {
      width: 960,
      height: 1200,
      platform: "macos" as const,
    });

    // Valid assistant block draws frame and computed metric; user block stays plain code.
    expect(app.shows("id:valid-iui-0")).toBe(true);
    expect(app.shows("id:valid-iui-0-use-values")).toBe(false);
    expect(app.shows("id:valid-iui-0-ask-fix")).toBe(false);
    expect(app.texts().some((t) => t.includes("Interactive view · changes only this view"))).toBe(
      true,
    );
    expect(app.texts().some((t) => t.includes("854 g"))).toBe(true);
    expect(app.texts().some((t) => t.includes("UserCard"))).toBe(true);

    // Clicking tab changes state -> "Use these values" appears and inserts into composer without submitting.
    await app.press("text:After");
    await app.waitUntil(() => app.shows("id:valid-iui-0-use-values"), { timeout: 5000 });
    await app.press("id:valid-iui-0-use-values");
    await app.waitUntil(
      () => (app.value("id:chat-composer") ?? "").includes("tab = After"),
      { timeout: 5000 },
    );
    expect(app.texts().includes("0")).toBe(true);

    // Reset hides "Use these values" again.
    await app.press("label:Reset");
    await app.waitUntil(() => !app.shows("id:valid-iui-0-use-values"), { timeout: 5000 });

    // A drag goes on after its first step: the slider is not built again while its value changes.
    // The label names the thumb. One step of the pointer is less than one step of the value, so a
    // drag that ends after the first change stops at 8.
    const flour = () => {
      const text = app.texts().find((t) => /^\d+ g$/.test(t));
      return Number.parseInt(text ?? "", 10) / 122;
    };
    expect(flour()).toBe(7);
    await app.drag("label:Bagels", { x: 300, y: 0 });
    await app.waitUntil(() => flour() >= 14, { timeout: 5000 });
    await app.press("label:Reset");
    await app.waitUntil(() => flour() === 7, { timeout: 5000 });

    // Source toggle swaps preview and raw source.
    await app.press("id:valid-iui-0-source-toggle");
    await app.waitUntil(() => app.shows("id:valid-iui-0-source"), { timeout: 5000 });
    await app.press("id:valid-iui-0-source-toggle");
    await app.waitUntil(() => app.shows("id:valid-iui-0-stage"), { timeout: 5000 });

    // Copy message substitutes snapshot().
    await app.press("id:btn-copy-valid");
    await app.waitUntil(
      () => app.texts().some((t) => t.includes("Dough: For any batch")),
      { timeout: 5000 },
    );
    expect(app.texts().some((t) => t.includes("```iui"))).toBe(false);

    // Broken block shows error + "Ask for a fix", which appends error text without sending.
    expect(app.shows("id:broken-iui-0-error")).toBe(true);
    expect(app.shows("id:broken-iui-0-ask-fix")).toBe(true);
    expect(app.shows("id:broken-iui-0-use-values")).toBe(false);
    await app.press("id:broken-iui-0-ask-fix");
    await app.waitUntil(
      () =>
        (app.value("id:chat-composer") ?? "").includes(
          'This view cannot be drawn: unknown name "count"',
        ),
      { timeout: 5000 },
    );
    expect(app.texts().includes("0")).toBe(true);

    // Streaming: open fence before elements shows "Preparing the view", then elements render.
    expect(app.shows("id:stream-iui-0-streaming")).toBe(true);
    await app.press("id:btn-stream-partial");
    await app.waitUntil(() => app.shows("id:stream-iui-0-stage"), { timeout: 5000 });
    await app.press("id:btn-stream-close");
    await app.press("id:btn-stream-commit");
    await app.waitUntil(() => app.shows("id:committed-iui-0-stage"), { timeout: 5000 });
  });
});
