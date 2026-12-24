# Intelligent UI: Hybrid Architecture (Option 3) Design

Date: 2026-12-24. Status: **decided** (the owner, 2026-12-24: "可以，先做vscode插件端到端，最终采取方案3，把完整设计文档落库，然后提交PR").

Follows up on the 2026-12-21 research ("OpenAI Intelligent UI 调研与 zycode 借鉴", which led to X14 progress cards, X15 [structured result blocks](2026-12-21-structured-result-blocks.md), and [structured questions](2026-12-22-structured-questions.md)) and OpenAI's engineering post *"How we built Intelligent UI in ChatGPT"* (2026-12-18).

---

## 0. Why

X15 (`_meta["pi/blocks"]`) solved structured output for **tool results** (`table`, `facts`, `files`, `checklist`), where the tool code constructs fixed data shapes. It intentionally stopped short of **model-authored interactive UI** in assistant replies because early research assumed each frontend (`apps/zycode-app`, `vscode/`, `zypi`) would need its own compiler, JS sandbox, and rendering engine.

That assumption is unnecessary. By splitting Intelligent UI into **one shared streaming parser + zero-`eval` reactive runtime** producing a **14-primitive UI Tree IR**, and pairing it with **thin native adapters (~120–150 LOC per frontend)** plus an **optional WebView escape hatch reusing X17**, zycode gets model-authored interactive answers without maintaining multiple rendering engines.

---

## 1. Architecture (Option 3: Hybrid)

```
Assistant Markdown stream (```iui ... ```)
          │
          ▼
┌───────────────────────────────────────────────────────────┐
│  1. Single Streaming Parser + Safe Reactive Runtime       │
│     • Splits Markdown prose & ```iui``` blocks            │
│     • Auto-closes unclosed JSX tags while streaming       │
│     • Drops half-written trailing tags/expressions        │
│     • Preserves user-interacted state across chunks       │
│     • Zero `eval` / `new Function` (recursive-descent     │
│       evaluator + pure built-ins + prototype blocklist)   │
└───────────────────────────────────────────────────────────┘
          │  Normalized UI Tree IR (UiNode[]) + Action IDs
          ▼
┌─────────────────────┬─────────────────────┬───────────────┐
│  VS Code (`vscode`) │ Desktop (`nsh`)     │ TUI (`zypi`)  │
│  Thin DOM adapter   │ Thin nsh TSX adapter│ Unicode box / │
│  (`textContent`)    │ (`<View>/<Text>/    │ bar / table   │
│  ~150 LOC           │  <Button>`) ~120 LOC│ ~130 LOC      │
└─────────────────────┴─────────────────────┴───────────────┘
          │ (Optional escape hatch, Phase 3)
          ▼
┌───────────────────────────────────────────────────────────┐
│  <HtmlView> Escape Hatch (off by default)                 │
│  Reuses X17 MCP Apps dual-origin 127.0.0.1 + CSP sandbox  │
│  for arbitrary SVG / Canvas / interactive mini-apps       │
└───────────────────────────────────────────────────────────┘
```

### Why Option 3 over pure WebView (Option 1) or pure declarative (Option 2)

| Dimension | Option 1: Single WebView | Option 2: Declarative IR only | **Option 3: Hybrid (Decided)** |
|---|---|---|---|
| Native look & scroll perf in `zycode-app` (`nsh`) | Poor (multiple WebViews per chat feed risk OOM and scroll jank) | Strong (native `nsh` `<View>`/`<Text>`) | **Strong** (native for 80%+ answers) |
| Security boundary | Relies on WebView/iframe CSP for every answer | Zero arbitrary JS execution | **Zero JS by default**; X17 CSP sandbox only for opt-in `<HtmlView>` |
| Maintenance cost across 3+ frontends | 1 Web renderer, but TUI gets nothing | 1 core + 3 thin (~130 LOC) mappers | **1 core + 3 thin mappers + existing X17** |
| Complex visuals (custom SVG/Canvas/games) | Supported | Not supported | **Supported via `<HtmlView>` (Phase 3)** |

---

## 2. Authoring Format (`iui` Fenced Blocks)

The model writes normal Markdown and embeds interactive UI inside a fenced code block tagged `iui` (or `intelligent-ui`):

````markdown
For 7 bagels, multiply the 3-bagel recipe by 7/3:

```iui
const [bagels, setBagels] = useState(7)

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
    <Tr cells="Salt,{round(bagels * 2)} g" />
  </Table>
</Card>
```
````

### Design properties

1. **Familiar syntax**: Markdown + React `useState` + JSX primitives. Models already know this syntax from pretraining, so system prompt guidance stays compact (~350 tokens) and works across OpenAI, Anthropic, Google, DeepSeek, and local models.
2. **Graceful degradation & free replay**: Because ```` ```iui ```` lives inside standard assistant Markdown text, session persistence and `session/load` replay work with zero schema changes, and any client that does not know Intelligent UI renders the text cleanly.
3. **Streaming-first**:
   - Complete `const [x, setX] = useState(init)` lines take effect as soon as the line finishes.
   - Incomplete trailing tags (`<Metr`, unclosed quotes or `{...}`) are dropped until complete so raw syntax never flickers.
   - Unclosed container tags (`<Card>`, `<Row>`, `<Col>`, `<Grid>`, `<Table>`, `<TabPanel>`) are auto-closed at EOF so every partial prefix yields a valid UI tree.
   - User-interacted state values are preserved across subsequent stream chunks (keyed by message ID + block index).

---

## 3. Primitive Catalog (v1: 14 Primitives)

Every primitive has sensible visual defaults so the model does not spend tokens on CSS/layout details. Unknown tags fall back to rendering their children.

| Primitive | Props | Purpose |
|---|---|---|
| `Card` | `title`, `subtitle` | Bounded surface container with optional header |
| `Row` | — | Horizontal wrapping flex row |
| `Col` | — | Vertical stack |
| `Grid` | `cols` | Responsive multi-column grid (default `2`) |
| `Text` | `value` (or children), `variant` (`body\|muted\|bold\|mono\|heading`), `tone` | Styled prose/label |
| `Badge` | `label`, `tone` (`default\|ok\|warn\|danger\|accent`) | Compact status pill |
| `Metric` | `label`, `value`, `delta`, `tone` | Key/value stat tile |
| `Button` | `label`, `variant` (`primary\|secondary\|ghost`), `onClick` | Triggers a state setter action |
| `Slider` | `label`, `value`, `min`, `max`, `step`, `onChange` | Numeric range input bound to state |
| `Tabs` | `value`, `options` (comma-separated), `onChange` | Segmented tab switcher |
| `TabPanel` | `when` (boolean expression) | Conditional container rendered only when `when` is truthy |
| `Table` + `Tr` | `columns` (comma-separated) / `cells` (comma-separated) | Compact structured table |
| `BarChart` | `items` (`"Label:Value; ..."`), `unit` | Horizontal comparison bar chart |
| `Diff` | `title`, `before`, `after` | Side-by-side / stacked red-green diff |
| `Progress` | `label`, `value`, `max` | Percentage progress bar |
| `Divider` | — | Horizontal rule |

### Safe Expression Language & Built-ins

Evaluated by a dedicated recursive-descent parser (no `eval`, no `new Function`, no host globals):

- **Operators**: `+`, `-`, `*`, `/`, `%`, `==`, `===`, `!=`, `!==`, `<`, `<=`, `>`, `>=`, `&&`, `||`, `!`, ternary `c ? a : b`, parentheses, array/object literals, property/index access.
- **Pure built-ins**: `round(x, d?)`, `floor(x)`, `ceil(x)`, `abs(x)`, `min(...)`, `max(...)`, `clamp(x, lo, hi)`, `fixed(x, d?)`, `pct(a, b)`, `pad2(x)`, `hour12(h)`, `len(x)`.
- **Actions**: `onClick` / `onChange` accept `setX`, `setX(expr)`, `() => setX(expr)`, or `(v) => setX(expr)` (where `v` / `value` binds to the event value).
- **Hard limits**: blocked keys (`__proto__`, `constructor`, `prototype`); expression depth and node count capped to prevent pathological inputs; all rendered strings assigned via `textContent` (never `innerHTML`).

---

## 4. Capability Negotiation (ACP Extension X18)

Registered as **X18** in [`docs/specs/2026-11-05-acp-extension-registry.md`](2026-11-05-acp-extension-registry.md):

- **Capability key**: `ACP_INTELLIGENT_UI_CAPABILITY = "intelligentUi"` (defined once in `crates/zycode-protocol`).
- **Direction**:
  - Client → Agent: `initialize` `clientCapabilities._meta["pi/capabilities"].intelligentUi = true`.
  - Agent → Client: `initialize` `agentCapabilities._meta["pi/capabilities"].intelligentUi = true`.
- **Engine behavior**:
  - Only when the client announces `intelligentUi: true` (and the session is an interactive user session — not a sub-agent, headless `-p`, or chat gateway), the engine appends the compact Intelligent UI guidance section to the system prompt.
  - Third-party clients (e.g. Zed) that do not announce `intelligentUi` receive normal Markdown with zero prompt overhead.

---

## 5. Phased Rollout Plan

### Phase 1 — VS Code Extension End-to-End (this PR)

- **Protocol & Registry**: `ACP_INTELLIGENT_UI_CAPABILITY` in `crates/zycode-protocol`, X18 in `docs/specs/2026-11-05-acp-extension-registry.md`, and this design document.
- **Both Engines (`pi-rust` and `pi-python`)**: read `clientCapabilities._meta["pi/capabilities"].intelligentUi`, announce `intelligentUi: true`, and inject the Intelligent UI system prompt section when negotiated.
- **VS Code Extension (`vscode/`)**:
  - Announce `intelligentUi: true` in `AcpConnection.initialize`.
  - Streaming parser + zero-`eval` runtime in `vscode/src/core/intelligent-ui.ts`.
  - DOM renderer in `vscode/src/webview/intelligent-ui-dom.ts` wired into `dom.ts` and `main.ts` with per-message `IntelligentUiRuntime` persistence across streaming `MarkdownStream` tail updates, plus a `Source` toggle to view/copy the raw `iui` block.
  - VS Code theme-native styling in `vscode/media/chat.css`.
  - Unit & webview integration tests in `vscode/test/intelligent-ui.test.ts` and `vscode/test/webview.test.ts`.

### Phase 2 — Desktop / Mobile App (`apps/zycode-app`)

- Share the TypeScript `intelligent-ui` parser + runtime (or port the core to `zycode-protocol` / shared TS package).
- Add `apps/zycode-app/src/ade/IntelligentUiView.tsx` (~120 LOC) mapping the 14 IR primitives directly onto native `nsh` `<View>`, `<Text>`, `<Button>` controls (zero WebView).
- Announce `intelligentUi: true` through `zycode-daemon` when attached clients support it.

### Phase 3 — TUI (`zypi`) & `<HtmlView>` Escape Hatch

- Add a thin Rust TUI adapter in `tui/` rendering the 14 primitives as Unicode boxes, bars, tables, and diffs (or plain Markdown fallback when narrow).
- Add the opt-in `<HtmlView>` escape hatch primitive behind a user setting (off by default), delegating execution to the existing X17 MCP Apps dual-origin `127.0.0.1` + CSP sandbox (`crates/zycode-acp/src/mcp_apps.rs` / `apps/zycode-app/src/ade/McpAppView.tsx`) and a sandboxed `<iframe>` with strict `sandbox="allow-scripts"` + `default-src 'none'` CSP in VS Code.

---

## 6. Security Invariants

1. **No arbitrary JS in the declarative layer**: `eval`, `new Function`, `innerHTML`, and external URLs/images are never used by the 14-primitive renderer.
2. **Prototype & host isolation**: `evalExpr` resolves identifiers strictly against declared `useState` state and the pure `BUILTINS` table, and blocks `__proto__`, `constructor`, and `prototype`.
3. **Bounded work**: Parser and evaluator enforce depth/size bounds so a malformed or adversarial model response degrades gracefully to a normal code block without freezing the UI.
4. **Opt-in escape hatch**: `<HtmlView>` (Phase 3) is off by default and inherits all X17 origin/CSP/link-confirmation protections.
