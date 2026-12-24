/**
 * Thin VS Code webview DOM adapter for Intelligent UI (`docs/specs/2026-12-24-intelligent-ui-design.md`).
 *
 * Maps the 14-primitive normalized `UiNode[]` IR to safe DOM nodes using
 * `textContent` only (never `innerHTML`). Includes a Source toggle so users can
 * inspect or copy the raw `iui` markup at any time.
 */
import { IntelligentUiRuntime, type UiNode } from "../core/intelligent-ui.js";

export interface IntelligentUiStore {
  runtimes: Map<string, IntelligentUiRuntime>;
  showSource: Set<string>;
}

export function createIntelligentUiStore(): IntelligentUiStore {
  return { runtimes: new Map(), showSource: new Set() };
}

/**
 * Render an `iui` fenced code block into an interactive DOM container.
 * Reuses the stored `IntelligentUiRuntime` for `key` so user state survives
 * streaming tail re-renders.
 */
export function renderIntelligentUiBlock(
  source: string,
  key: string,
  store?: IntelligentUiStore,
): HTMLElement {
  let runtime = store?.runtimes.get(key);
  if (!runtime) {
    runtime = new IntelligentUiRuntime();
    store?.runtimes.set(key, runtime);
  }
  const activeRuntime = runtime;

  const root = document.createElement("div");
  root.className = "iui-block";
  root.dataset.iuiKey = key;

  const toolbar = document.createElement("div");
  toolbar.className = "iui-toolbar";

  const label = document.createElement("span");
  label.className = "iui-toolbar-label";
  label.textContent = "Interactive UI";

  const toggleBtn = document.createElement("button");
  toggleBtn.type = "button";
  toggleBtn.className = "iui-source-toggle";

  const copyBtn = document.createElement("button");
  copyBtn.type = "button";
  copyBtn.className = "copy-btn iui-copy";
  copyBtn.setAttribute("aria-label", "Copy iui source");
  copyBtn.title = "Copy iui source";
  copyBtn.dataset.copy = source;
  copyBtn.dataset.label = "Copy";
  const copyIcon = document.createElement("span");
  copyIcon.className = "copy-icon";
  copyIcon.setAttribute("aria-hidden", "true");
  copyBtn.append(copyIcon);

  const actions = document.createElement("div");
  actions.className = "iui-toolbar-actions";
  actions.append(toggleBtn, copyBtn);
  toolbar.append(label, actions);

  const stage = document.createElement("div");
  stage.className = "iui-stage";

  const sourcePre = document.createElement("pre");
  sourcePre.className = "code iui-source";
  const sourceCode = document.createElement("code");
  sourceCode.textContent = source;
  sourcePre.append(sourceCode);

  const syncMode = (): void => {
    const showingSource = store ? store.showSource.has(key) : false;
    toggleBtn.textContent = showingSource ? "Preview" : "Source";
    stage.hidden = showingSource;
    sourcePre.hidden = !showingSource;
  };

  toggleBtn.addEventListener("click", () => {
    if (!store) {
      stage.hidden = !stage.hidden;
      sourcePre.hidden = !stage.hidden;
      toggleBtn.textContent = sourcePre.hidden ? "Source" : "Preview";
      return;
    }
    if (store.showSource.has(key)) store.showSource.delete(key);
    else store.showSource.add(key);
    syncMode();
  });

  const redraw = (nodes: UiNode[]): void => {
    if (nodes.length === 0) {
      const placeholder = document.createElement("div");
      placeholder.className = "iui-streaming";
      placeholder.textContent = "Building interactive view…";
      stage.replaceChildren(placeholder);
      return;
    }
    const frag = document.createDocumentFragment();
    for (const node of nodes) {
      const dom = buildUiNode(node, (actionId, value) => {
        redraw(activeRuntime.dispatch(actionId, value));
      });
      if (dom) frag.append(dom);
    }
    stage.replaceChildren(frag);
  };

  redraw(activeRuntime.update(source));
  syncMode();
  root.append(toolbar, stage, sourcePre);
  return root;
}

function buildUiNode(
  node: UiNode,
  onAction: (actionId: string, value?: unknown) => void,
): Node | null {
  const p = node.props;
  const make = <K extends keyof HTMLElementTagNameMap>(
    tag: K,
    className?: string,
    text?: unknown,
  ): HTMLElementTagNameMap[K] => {
    const element = document.createElement(tag);
    if (className) element.className = className;
    if (text !== undefined) element.textContent = String(text);
    return element;
  };
  const appendKids = (parent: HTMLElement): void => {
    for (const child of node.children) {
      const dom = buildUiNode(child, onAction);
      if (dom) parent.append(dom);
    }
  };

  switch (node.type) {
    case "__text__":
      return document.createTextNode(String(p.value ?? ""));

    case "Card": {
      const card = make("div", "iui-card");
      if (p.title) card.append(make("div", "iui-card-title", p.title));
      if (p.subtitle) card.append(make("div", "iui-card-sub", p.subtitle));
      const body = make("div", "iui-card-body");
      appendKids(body);
      card.append(body);
      return card;
    }

    case "Row": {
      const row = make("div", "iui-row");
      appendKids(row);
      return row;
    }

    case "Col":
    case "TabPanel": {
      const col = make("div", "iui-col");
      appendKids(col);
      return col;
    }

    case "Grid": {
      const grid = make("div", "iui-grid");
      appendKids(grid);
      return grid;
    }

    case "Text": {
      const variant = String(p.variant ?? "body");
      const tone = String(p.tone ?? "default");
      const div = make("div", `iui-text iui-variant-${variant} iui-tone-${tone}`);
      if (node.children.length > 0) appendKids(div);
      else div.textContent = String(p.value ?? "");
      return div;
    }

    case "Badge":
      return make("span", `iui-badge iui-tone-${String(p.tone ?? "default")}`, p.label ?? "");

    case "Metric": {
      const box = make("div", "iui-metric");
      box.append(
        make("div", "iui-metric-label", p.label ?? ""),
        make("div", `iui-metric-val iui-tone-${String(p.tone ?? "default")}`, p.value ?? ""),
      );
      if (p.delta) box.append(make("div", "iui-metric-delta", p.delta));
      return box;
    }

    case "Button": {
      const variant = String(p.variant ?? "secondary");
      const btn = make("button", `iui-btn iui-btn-${variant}`, p.label ?? "Action");
      btn.type = "button";
      const actionId = typeof p.onClick === "string" ? p.onClick : null;
      if (actionId) btn.addEventListener("click", () => onAction(actionId));
      return btn;
    }

    case "Slider": {
      const wrap = make("label", "iui-slider");
      const head = make("div", "iui-slider-head");
      head.append(
        make("span", "iui-slider-label", p.label ?? ""),
        make("span", "iui-slider-val", p.value ?? 0),
      );
      const input = document.createElement("input");
      input.type = "range";
      input.min = String(p.min ?? 0);
      input.max = String(p.max ?? 100);
      input.step = String(p.step ?? 1);
      input.value = String(p.value ?? 0);
      const actionId = typeof p.onChange === "string" ? p.onChange : null;
      if (actionId) {
        input.addEventListener("input", () => onAction(actionId, Number(input.value)));
      }
      wrap.append(head, input);
      return wrap;
    }

    case "Tabs": {
      const bar = make("div", "iui-tabs");
      bar.setAttribute("role", "tablist");
      const options = String(p.options ?? "")
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const current = String(p.value ?? "");
      const actionId = typeof p.onChange === "string" ? p.onChange : null;
      for (const opt of options) {
        const active = opt === current;
        const btn = make("button", `iui-tab${active ? " is-active" : ""}`, opt);
        btn.type = "button";
        btn.setAttribute("role", "tab");
        btn.setAttribute("aria-selected", active ? "true" : "false");
        if (actionId) btn.addEventListener("click", () => onAction(actionId, opt));
        bar.append(btn);
      }
      return bar;
    }

    case "Progress": {
      const max = Number(p.max ?? 100);
      const val = Number(p.value ?? 0);
      const pct = max > 0 ? Math.max(0, Math.min(100, Math.round((val / max) * 100))) : 0;
      const wrap = make("div", "iui-progress");
      const head = make("div", "iui-progress-head");
      head.append(make("span", "", p.label ?? ""), make("span", "iui-mono", `${pct}%`));
      const track = make("div", "iui-progress-track");
      const fill = make("div", "iui-progress-fill");
      fill.style.width = `${pct}%`;
      track.append(fill);
      wrap.append(head, track);
      return wrap;
    }

    case "Table": {
      const wrap = make("div", "table-wrap");
      const table = make("table", "iui-table");
      const thead = document.createElement("thead");
      const headRow = document.createElement("tr");
      for (const col of String(p.columns ?? "").split(",")) {
        headRow.append(make("th", "", col.trim()));
      }
      thead.append(headRow);
      const tbody = document.createElement("tbody");
      for (const row of node.children.filter((c) => c.type === "Tr")) {
        const tr = document.createElement("tr");
        for (const cell of String(row.props.cells ?? "").split(",")) {
          tr.append(make("td", "", cell.trim()));
        }
        tbody.append(tr);
      }
      table.append(thead, tbody);
      wrap.append(table);
      return wrap;
    }

    case "BarChart": {
      const wrap = make("div", "iui-bars");
      const items = String(p.items ?? "")
        .split(";")
        .map((s) => s.trim())
        .filter(Boolean)
        .map((entry) => {
          const [name, rawVal] = entry.split(":");
          return { label: (name ?? "").trim(), value: Number((rawVal ?? "0").trim()) };
        });
      const maxVal = Math.max(1, ...items.map((item) => item.value));
      const unit = p.unit ? ` ${String(p.unit)}` : "";
      for (const item of items) {
        const row = make("div", "iui-bar-row");
        row.append(make("span", "iui-bar-label", item.label));
        const track = make("div", "iui-bar-track");
        const fill = make("div", "iui-bar-fill");
        fill.style.width = `${Math.max(0, Math.min(100, Math.round((item.value / maxVal) * 100)))}%`;
        track.append(fill);
        row.append(track, make("span", "iui-bar-val", `${item.value}${unit}`));
        wrap.append(row);
      }
      return wrap;
    }

    case "Diff": {
      const wrap = make("div", "iui-diff");
      if (p.title) wrap.append(make("div", "iui-diff-title", p.title));
      wrap.append(
        make("div", "iui-diff-del", `- ${String(p.before ?? "")}`),
        make("div", "iui-diff-add", `+ ${String(p.after ?? "")}`),
      );
      return wrap;
    }

    case "Divider":
      return document.createElement("hr");

    default: {
      const fallback = make("div", "iui-col");
      appendKids(fallback);
      return fallback;
    }
  }
}
