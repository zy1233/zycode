/**
 * Thin VS Code webview DOM adapter for Intelligent UI v1
 * (`docs/specs/2026-12-24-intelligent-ui-design.md`, sections 8.1 and 8.2).
 *
 * - Keeps one persistent root element per `iui` fence ordinal so `drawText`
 *   updates never detach the block from the document while the user interacts.
 * - Patches `.iui-stage` children in place by `(type, id)` so `<input type="range">`
 *   keeps focus and its live value while dragging or during streaming.
 * - Never writes `innerHTML` and never sets a `style` attribute (uses `textContent`
 *   and `element.style.*` for CSP compliance).
 */
import {
  formatIuiError,
  formatIuiNumber,
  IntelligentUiRuntime,
  MAX_TABLE_ROWS,
  NA,
  type IuiView,
  type UiNode,
} from "../core/intelligent-ui.js";

export type CodeLineTokenizer = (line: string, lang?: string) => Node[];

export interface IntelligentUiEntry {
  runtime: IntelligentUiRuntime;
  root: HTMLElement;
  stage: HTMLElement;
  errorBanner: HTMLElement;
  sourcePre: HTMLPreElement;
  sourceCode: HTMLElement;
  useValuesBtn: HTMLButtonElement;
  askFixBtn: HTMLButtonElement;
  toggleBtn: HTMLButtonElement;
  copyBtn: HTMLButtonElement;
  showSource: boolean;
  lastSource: string;
}

export interface IntelligentUiStore {
  entries: Map<number, IntelligentUiEntry>;
  onStateChange?: () => void;
  onInsertIntoInput?: (text: string) => void;
}

export function createIntelligentUiStore(
  onStateChange?: () => void,
  onInsertIntoInput?: (text: string) => void,
): IntelligentUiStore {
  return { entries: new Map(), onStateChange, onInsertIntoInput };
}

type ActionHandler = (actionId: string, value?: unknown) => void;

interface ActionBinding {
  actionId: string | null;
  onAction: ActionHandler;
}

interface TabButtonBinding {
  option: string;
  actionId: string | null;
  onAction: ActionHandler;
}

const actionBindings = new WeakMap<HTMLElement, ActionBinding>();
const tabBindings = new WeakMap<HTMLButtonElement, TabButtonBinding>();
const codeSignatures = new WeakMap<HTMLElement, string>();

let nextSliderUid = 1;

/**
 * Render or update an `iui` fenced code block in place and return its persistent root element.
 * Keyed by the `iui` fence ordinal in the assistant message (not Markdown block index).
 */
export function renderIntelligentUiBlock(
  source: string,
  closed: boolean,
  ordinal: number,
  store: IntelligentUiStore,
  tokenizeCodeLine: CodeLineTokenizer,
): HTMLElement {
  let entry = store.entries.get(ordinal);
  if (!entry) {
    entry = createEntry(ordinal, store, tokenizeCodeLine);
    store.entries.set(ordinal, entry);
  }

  if (entry.lastSource !== source) {
    entry.lastSource = source;
    entry.copyBtn.dataset.copy = source;
    entry.sourceCode.textContent = source;
  }

  try {
    const view = entry.runtime.update(source, closed);
    applyView(entry, view, store, tokenizeCodeLine);
  } catch (err) {
    showUnexpectedError(entry, store, err);
  }
  return entry.root;
}

function showUnexpectedError(
  entry: IntelligentUiEntry,
  store: IntelligentUiStore,
  err: unknown,
): void {
  const raw = err instanceof Error ? err.message : String(err);
  const singleLine = raw.replace(/\s+/g, " ").trim() || "unexpected error";
  const text = `This view cannot be drawn: ${singleLine}`;
  if (entry.errorBanner.textContent !== text) {
    entry.errorBanner.textContent = text;
  }
  syncVisibility(entry, store, true);
}

function createEntry(
  ordinal: number,
  store: IntelligentUiStore,
  tokenizeCodeLine: CodeLineTokenizer,
): IntelligentUiEntry {
  const runtime = new IntelligentUiRuntime();

  const root = document.createElement("div");
  root.className = "iui-block";
  root.dataset.iuiOrdinal = String(ordinal);

  const toolbar = document.createElement("div");
  toolbar.className = "iui-toolbar";

  const label = document.createElement("span");
  label.className = "iui-toolbar-label";
  label.textContent = "Interactive view · changes only this view";

  const useValuesBtn = document.createElement("button");
  useValuesBtn.type = "button";
  useValuesBtn.className = "iui-use-values";
  useValuesBtn.textContent = "Use these values";
  useValuesBtn.hidden = true;

  const askFixBtn = document.createElement("button");
  askFixBtn.type = "button";
  askFixBtn.className = "iui-ask-fix";
  askFixBtn.textContent = "Ask for a fix";
  askFixBtn.hidden = true;

  const toggleBtn = document.createElement("button");
  toggleBtn.type = "button";
  toggleBtn.className = "iui-source-toggle";
  toggleBtn.textContent = "Source";

  const copyBtn = document.createElement("button");
  copyBtn.type = "button";
  copyBtn.className = "copy-btn iui-copy";
  copyBtn.setAttribute("aria-label", "Copy source");
  copyBtn.title = "Copy source";
  copyBtn.dataset.copy = "";
  copyBtn.dataset.label = "Copy source";
  const copyIcon = document.createElement("span");
  copyIcon.className = "copy-icon";
  copyIcon.setAttribute("aria-hidden", "true");
  copyBtn.append(copyIcon);

  const actions = document.createElement("div");
  actions.className = "iui-toolbar-actions";
  actions.append(useValuesBtn, askFixBtn, toggleBtn, copyBtn);
  toolbar.append(label, actions);

  const errorBanner = document.createElement("div");
  errorBanner.className = "iui-error";
  errorBanner.hidden = true;

  const stage = document.createElement("div");
  stage.className = "iui-stage";

  const sourcePre = document.createElement("pre");
  sourcePre.className = "code iui-source";
  sourcePre.hidden = true;
  const sourceCode = document.createElement("code");
  sourcePre.append(sourceCode);

  root.append(toolbar, errorBanner, stage, sourcePre);

  const entry: IntelligentUiEntry = {
    runtime,
    root,
    stage,
    errorBanner,
    sourcePre,
    sourceCode,
    useValuesBtn,
    askFixBtn,
    toggleBtn,
    copyBtn,
    showSource: false,
    lastSource: "",
  };

  useValuesBtn.addEventListener("click", () => {
    const summary = entry.runtime.changedValuesSummary();
    if (summary) store.onInsertIntoInput?.(summary);
  });

  askFixBtn.addEventListener("click", () => {
    const errText = entry.errorBanner.textContent?.trim();
    if (errText) store.onInsertIntoInput?.(errText);
  });

  toggleBtn.addEventListener("click", () => {
    entry.showSource = !entry.showSource;
    syncVisibility(entry, store, false);
  });

  // Unused directly here, kept symmetric with applyView.
  void tokenizeCodeLine;

  return entry;
}

function syncVisibility(
  entry: IntelligentUiEntry,
  store: IntelligentUiStore,
  hasError: boolean,
): void {
  const canInsert = store.onInsertIntoInput !== undefined;
  if (hasError) {
    entry.errorBanner.hidden = false;
    entry.stage.hidden = true;
    entry.sourcePre.hidden = false;
    entry.toggleBtn.hidden = true;
    entry.useValuesBtn.hidden = true;
    entry.askFixBtn.hidden = !canInsert;
    return;
  }
  entry.errorBanner.hidden = true;
  entry.toggleBtn.hidden = false;
  entry.toggleBtn.textContent = entry.showSource ? "Preview" : "Source";
  entry.stage.hidden = entry.showSource;
  entry.sourcePre.hidden = !entry.showSource;
  entry.askFixBtn.hidden = true;
  entry.useValuesBtn.hidden = !canInsert || entry.runtime.changedValuesSummary() === null;
}

function applyView(
  entry: IntelligentUiEntry,
  view: IuiView,
  store: IntelligentUiStore,
  tokenizeCodeLine: CodeLineTokenizer,
): void {
  if (view.status === "error" && view.error) {
    const text = formatIuiError(view.error);
    if (entry.errorBanner.textContent !== text) {
      entry.errorBanner.textContent = text;
    }
    syncVisibility(entry, store, true);
    return;
  }

  syncVisibility(entry, store, false);

  if (view.nodes.length === 0) {
    const first = entry.stage.firstElementChild;
    if (
      entry.stage.childNodes.length === 1 &&
      first instanceof HTMLElement &&
      first.className === "iui-streaming"
    ) {
      if (first.textContent !== "Preparing the view") {
        first.textContent = "Preparing the view";
      }
      return;
    }
    const placeholder = document.createElement("div");
    placeholder.className = "iui-streaming";
    placeholder.textContent = "Preparing the view";
    entry.stage.replaceChildren(placeholder);
    return;
  }

  const onAction: ActionHandler = (actionId, value) => {
    try {
      const nextView = entry.runtime.dispatch(actionId, value);
      applyView(entry, nextView, store, tokenizeCodeLine);
      store.onStateChange?.();
    } catch (err) {
      showUnexpectedError(entry, store, err);
    }
  };

  patchChildren(entry.stage, view.nodes, onAction, tokenizeCodeLine);
}

/**
 * Reconcile `parent`'s child nodes to match `desired` in order without detaching
 * any node that is already present in `desired`.
 */
export function reconcileChildNodes(
  parent: HTMLElement,
  fromIndex: number,
  desired: readonly Node[],
): void {
  const desiredSet = new Set<Node>(desired);
  for (let i = parent.childNodes.length - 1; i >= fromIndex; i--) {
    const child = parent.childNodes[i];
    if (child && !desiredSet.has(child)) {
      parent.removeChild(child);
    }
  }
  for (let j = 0; j < desired.length; j++) {
    const target = desired[j]!;
    const current = parent.childNodes[fromIndex + j] ?? null;
    if (current === target) continue;
    parent.insertBefore(target, current);
  }
}

function patchChildren(
  parent: HTMLElement,
  nodes: readonly UiNode[],
  onAction: ActionHandler,
  tokenizeCodeLine: CodeLineTokenizer,
): void {
  const existingByKey = new Map<string, HTMLElement>();
  const existingTexts: Text[] = [];

  for (const child of Array.from(parent.childNodes)) {
    if (child instanceof HTMLElement) {
      const id = child.dataset.iuiId;
      const type = child.dataset.iuiType;
      if (id !== undefined && type !== undefined) {
        existingByKey.set(`${type}\0${id}`, child);
      }
    } else if (child.nodeType === Node.TEXT_NODE) {
      existingTexts.push(child as Text);
    }
  }

  let textCursor = 0;
  const desired: Node[] = [];

  for (const node of nodes) {
    if (node.type === "__text__") {
      const value = String(node.props.value ?? "");
      const reused = existingTexts[textCursor++];
      if (reused) {
        if (reused.nodeValue !== value) reused.nodeValue = value;
        desired.push(reused);
      } else {
        desired.push(document.createTextNode(value));
      }
      continue;
    }

    const key = `${node.type}\0${node.id}`;
    let el = existingByKey.get(key);
    if (el) {
      existingByKey.delete(key);
    } else {
      el = createUiElement(node);
    }
    updateUiElement(el, node, onAction, tokenizeCodeLine);
    desired.push(el);
  }

  reconcileChildNodes(parent, 0, desired);
}

function createUiElement(node: UiNode): HTMLElement {
  let el: HTMLElement;
  switch (node.type) {
    case "Card": {
      el = document.createElement("div");
      el.className = "iui-card";
      const title = document.createElement("div");
      title.className = "iui-card-title";
      title.hidden = true;
      const sub = document.createElement("div");
      sub.className = "iui-card-sub";
      sub.hidden = true;
      const body = document.createElement("div");
      body.className = "iui-card-body";
      el.append(title, sub, body);
      break;
    }
    case "Row":
      el = document.createElement("div");
      el.className = "iui-row";
      break;
    case "Col":
      el = document.createElement("div");
      el.className = "iui-col";
      break;
    case "Grid":
      el = document.createElement("div");
      el.className = "iui-grid";
      break;
    case "Text":
      el = document.createElement("div");
      el.className = "iui-text";
      break;
    case "Badge":
      el = document.createElement("span");
      el.className = "iui-badge";
      break;
    case "Metric": {
      el = document.createElement("div");
      el.className = "iui-metric";
      const label = document.createElement("div");
      label.className = "iui-metric-label";
      const val = document.createElement("div");
      val.className = "iui-metric-val";
      const delta = document.createElement("div");
      delta.className = "iui-metric-delta";
      delta.hidden = true;
      el.append(label, val, delta);
      break;
    }
    case "Button": {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "iui-btn";
      btn.addEventListener("click", () => {
        const binding = actionBindings.get(btn);
        if (binding?.actionId) binding.onAction(binding.actionId);
      });
      el = btn;
      break;
    }
    case "Slider": {
      el = document.createElement("div");
      el.className = "iui-slider";
      const uid = `iui-slider-${nextSliderUid++}`;
      const head = document.createElement("div");
      head.className = "iui-slider-head";
      const label = document.createElement("label");
      label.className = "iui-slider-label";
      label.setAttribute("for", uid);
      const val = document.createElement("span");
      val.className = "iui-slider-val";
      head.append(label, val);

      const input = document.createElement("input");
      input.type = "range";
      input.id = uid;
      input.addEventListener("input", () => {
        const binding = actionBindings.get(input);
        if (binding?.actionId) binding.onAction(binding.actionId, Number(input.value));
      });
      el.append(head, input);
      break;
    }
    case "Tabs": {
      el = document.createElement("div");
      el.className = "iui-tabs";
      el.setAttribute("role", "group");
      el.setAttribute("aria-label", "Tabs");
      break;
    }
    case "Table": {
      el = document.createElement("div");
      el.className = "table-wrap iui-table-wrap";
      const table = document.createElement("table");
      table.className = "iui-table";
      const thead = document.createElement("thead");
      const tbody = document.createElement("tbody");
      table.append(thead, tbody);
      const more = document.createElement("div");
      more.className = "iui-table-more";
      more.hidden = true;
      el.append(table, more);
      break;
    }
    case "BarChart":
      el = document.createElement("div");
      el.className = "iui-bars";
      break;
    case "Code": {
      el = document.createElement("div");
      el.className = "iui-code-wrap";
      const pre = document.createElement("pre");
      pre.className = "code iui-code";
      const code = document.createElement("code");
      pre.append(code);
      el.append(pre);
      break;
    }
    case "Progress": {
      el = document.createElement("div");
      el.className = "iui-progress";
      const head = document.createElement("div");
      head.className = "iui-progress-head";
      const label = document.createElement("span");
      const pct = document.createElement("span");
      pct.className = "iui-mono";
      head.append(label, pct);
      const track = document.createElement("div");
      track.className = "iui-progress-track";
      track.setAttribute("role", "progressbar");
      track.setAttribute("aria-valuemin", "0");
      const fill = document.createElement("div");
      fill.className = "iui-progress-fill";
      track.append(fill);
      el.append(head, track);
      break;
    }
    case "Divider":
      el = document.createElement("hr");
      el.className = "iui-divider";
      break;
    default:
      el = document.createElement("div");
      el.className = "iui-col";
      break;
  }

  el.dataset.iuiId = node.id;
  el.dataset.iuiType = node.type;
  return el;
}

function setTextIfChanged(el: HTMLElement, value: string): void {
  if (el.textContent !== value) el.textContent = value;
}

function setClassIfChanged(el: HTMLElement, value: string): void {
  if (el.className !== value) el.className = value;
}

function setAttrIfChanged(el: HTMLElement, name: string, value: string): void {
  if (el.getAttribute(name) !== value) el.setAttribute(name, value);
}

function formatNumDisplay(raw: unknown): string {
  if (raw === NA || raw === undefined || raw === null) return "n/a";
  if (typeof raw === "number") return formatIuiNumber(raw);
  return String(raw);
}

function updateUiElement(
  el: HTMLElement,
  node: UiNode,
  onAction: ActionHandler,
  tokenizeCodeLine: CodeLineTokenizer,
): void {
  const p = node.props;

  switch (node.type) {
    case "Card": {
      const titleEl = el.children[0] as HTMLElement;
      const subEl = el.children[1] as HTMLElement;
      const bodyEl = el.children[2] as HTMLElement;
      const title = typeof p.title === "string" && p.title.length > 0 ? p.title : "";
      const sub = typeof p.subtitle === "string" && p.subtitle.length > 0 ? p.subtitle : "";
      titleEl.hidden = title === "";
      if (title !== "") setTextIfChanged(titleEl, title);
      subEl.hidden = sub === "";
      if (sub !== "") setTextIfChanged(subEl, sub);
      patchChildren(bodyEl, node.children, onAction, tokenizeCodeLine);
      return;
    }

    case "Row":
    case "Col":
      patchChildren(el, node.children, onAction, tokenizeCodeLine);
      return;

    case "Grid": {
      const rawCols = p.cols;
      if (typeof rawCols === "number" && Number.isFinite(rawCols)) {
        const cols = Math.max(1, Math.min(4, Math.trunc(rawCols)));
        const template = `repeat(${cols}, minmax(0, 1fr))`;
        if (el.style.gridTemplateColumns !== template) {
          el.style.gridTemplateColumns = template;
        }
      } else if (el.style.gridTemplateColumns !== "") {
        el.style.gridTemplateColumns = "";
      }
      patchChildren(el, node.children, onAction, tokenizeCodeLine);
      return;
    }

    case "Text": {
      const variant = typeof p.variant === "string" ? p.variant : "body";
      const tone = typeof p.tone === "string" ? p.tone : "default";
      setClassIfChanged(el, `iui-text iui-variant-${variant} iui-tone-${tone}`);
      const text = node.children
        .map((c) => (c.type === "__text__" ? String(c.props.value ?? "") : ""))
        .join("");
      setTextIfChanged(el, text);
      return;
    }

    case "Badge": {
      const tone = typeof p.tone === "string" ? p.tone : "default";
      setClassIfChanged(el, `iui-badge iui-tone-${tone}`);
      setTextIfChanged(el, String(p.label ?? ""));
      return;
    }

    case "Metric": {
      const labelEl = el.children[0] as HTMLElement;
      const valEl = el.children[1] as HTMLElement;
      const deltaEl = el.children[2] as HTMLElement;
      const tone = typeof p.tone === "string" ? p.tone : "default";
      setTextIfChanged(labelEl, String(p.label ?? ""));
      setClassIfChanged(valEl, `iui-metric-val iui-tone-${tone}`);
      setTextIfChanged(valEl, String(p.value ?? ""));
      const delta = typeof p.delta === "string" && p.delta.length > 0 ? p.delta : "";
      deltaEl.hidden = delta === "";
      if (delta !== "") setTextIfChanged(deltaEl, delta);
      return;
    }

    case "Button": {
      const variant = typeof p.variant === "string" ? p.variant : "secondary";
      setClassIfChanged(el, `iui-btn iui-btn-${variant}`);
      setTextIfChanged(el, String(p.label ?? ""));
      const actionId = typeof p.onClick === "string" ? p.onClick : null;
      actionBindings.set(el, { actionId, onAction });
      return;
    }

    case "Slider": {
      const head = el.children[0] as HTMLElement;
      const labelEl = head.children[0] as HTMLElement;
      const valEl = head.children[1] as HTMLElement;
      const input = el.children[1] as HTMLInputElement;

      const labelText = String(p.label ?? "");
      const valText = formatNumDisplay(p.value);
      setTextIfChanged(labelEl, labelText);
      setTextIfChanged(valEl, valText);

      const minStr = typeof p.min === "number" && Number.isFinite(p.min) ? String(p.min) : "0";
      const maxStr = typeof p.max === "number" && Number.isFinite(p.max) ? String(p.max) : "100";
      const stepStr = typeof p.step === "number" && Number.isFinite(p.step) ? String(p.step) : "1";
      if (input.min !== minStr) input.min = minStr;
      if (input.max !== maxStr) input.max = maxStr;
      if (input.step !== stepStr) input.step = stepStr;
      setAttrIfChanged(input, "aria-valuetext", `${labelText}: ${valText}`);

      // Section 8.2.3: never overwrite `value` on an input the user is actively holding.
      if (
        document.activeElement !== input &&
        typeof p.value === "number" &&
        Number.isFinite(p.value)
      ) {
        const nextVal = String(p.value);
        if (input.value !== nextVal) input.value = nextVal;
      }

      const actionId = typeof p.onChange === "string" ? p.onChange : null;
      actionBindings.set(input, { actionId, onAction });
      return;
    }

    case "Tabs": {
      const options = Array.isArray(p.options) ? (p.options as string[]) : [];
      const current = String(p.value ?? "");
      const actionId = typeof p.onChange === "string" ? p.onChange : null;

      const existingBtns = new Map<string, HTMLButtonElement>();
      for (const child of Array.from(el.children)) {
        if (child instanceof HTMLButtonElement && child.dataset.iuiTab !== undefined) {
          existingBtns.set(child.dataset.iuiTab, child);
        }
      }

      const desired: HTMLButtonElement[] = [];
      for (const opt of options) {
        let btn = existingBtns.get(opt);
        if (btn) {
          existingBtns.delete(opt);
        } else {
          btn = document.createElement("button");
          btn.type = "button";
          btn.dataset.iuiTab = opt;
          btn.addEventListener("click", () => {
            const binding = tabBindings.get(btn!);
            if (binding?.actionId) binding.onAction(binding.actionId, binding.option);
          });
        }
        const active = opt === current;
        setClassIfChanged(btn, `iui-tab${active ? " is-active" : ""}`);
        setTextIfChanged(btn, opt);
        setAttrIfChanged(btn, "aria-pressed", active ? "true" : "false");
        tabBindings.set(btn, { option: opt, actionId, onAction });
        desired.push(btn);
      }

      reconcileChildNodes(el, 0, desired);
      return;
    }

    case "Table": {
      const table = el.children[0] as HTMLTableElement;
      const more = el.children[1] as HTMLElement;
      const thead = table.children[0] as HTMLTableSectionElement;
      const tbody = table.children[1] as HTMLTableSectionElement;

      const columns = Array.isArray(p.columns) ? (p.columns as string[]) : [];
      const headRow = document.createElement("tr");
      for (const col of columns) {
        const th = document.createElement("th");
        th.setAttribute("scope", "col");
        th.textContent = col;
        headRow.append(th);
      }
      thead.replaceChildren(headRow);

      const allRows = node.children.filter((c) => c.type === "Tr");
      const visibleRows = allRows.slice(0, MAX_TABLE_ROWS);
      const frag = document.createDocumentFragment();
      for (const row of visibleRows) {
        const tr = document.createElement("tr");
        const cells = Array.isArray(row.props.cells) ? (row.props.cells as string[]) : [];
        for (const cell of cells) {
          const td = document.createElement("td");
          td.textContent = cell;
          tr.append(td);
        }
        frag.append(tr);
      }
      tbody.replaceChildren(frag);

      if (allRows.length > MAX_TABLE_ROWS) {
        more.hidden = false;
        setTextIfChanged(more, `+${allRows.length - MAX_TABLE_ROWS} more rows`);
      } else {
        more.hidden = true;
      }
      return;
    }

    case "BarChart": {
      const items = Array.isArray(p.items)
        ? (p.items as Array<[string, number | typeof NA]>)
        : [];
      const unit = typeof p.unit === "string" && p.unit.length > 0 ? ` ${p.unit}` : "";
      let maxVal = 0;
      for (const [, val] of items) {
        if (typeof val === "number" && Number.isFinite(val) && val > maxVal) {
          maxVal = val;
        }
      }
      if (maxVal <= 0) maxVal = 1;

      const frag = document.createDocumentFragment();
      for (const [labelText, rawVal] of items) {
        const row = document.createElement("div");
        row.className = "iui-bar-row";

        const labelEl = document.createElement("span");
        labelEl.className = "iui-bar-label";
        labelEl.textContent = labelText;

        const track = document.createElement("div");
        track.className = "iui-bar-track";
        const fill = document.createElement("div");
        fill.className = "iui-bar-fill";
        const pct =
          typeof rawVal === "number" && Number.isFinite(rawVal)
            ? Math.max(0, Math.min(100, Math.round((rawVal / maxVal) * 100)))
            : 0;
        fill.style.width = `${pct}%`;
        track.append(fill);

        const valEl = document.createElement("span");
        valEl.className = "iui-bar-val";
        valEl.textContent = `${formatNumDisplay(rawVal)}${unit}`;

        row.append(labelEl, track, valEl);
        frag.append(row);
      }
      el.replaceChildren(frag);
      return;
    }

    case "Code": {
      const codeText = String(p.code ?? "");
      const lang = typeof p.lang === "string" ? p.lang : "";
      const sig = `${lang}\0${codeText}`;
      if (codeSignatures.get(el) === sig) return;
      codeSignatures.set(el, sig);

      const pre = el.children[0] as HTMLPreElement;
      const codeEl = pre.children[0] as HTMLElement;
      const frag = document.createDocumentFragment();
      const lines = codeText.split("\n");
      lines.forEach((line, idx) => {
        if (idx > 0) frag.append(document.createTextNode("\n"));
        const lineEl = document.createElement("span");
        lineEl.className = "code-line";
        lineEl.append(...tokenizeCodeLine(line, lang));
        frag.append(lineEl);
      });
      codeEl.replaceChildren(frag);
      return;
    }

    case "Progress": {
      const head = el.children[0] as HTMLElement;
      const labelEl = head.children[0] as HTMLElement;
      const pctEl = head.children[1] as HTMLElement;
      const track = el.children[1] as HTMLElement;
      const fill = track.children[0] as HTMLElement;

      const labelText = String(p.label ?? "");
      const rawVal = p.value;
      const rawMax = p.max === undefined ? 100 : p.max;
      const hasNums =
        typeof rawVal === "number" &&
        Number.isFinite(rawVal) &&
        typeof rawMax === "number" &&
        Number.isFinite(rawMax) &&
        rawMax > 0;
      const pct = hasNums ? Math.max(0, Math.min(100, Math.round((rawVal / rawMax) * 100))) : 0;

      setTextIfChanged(labelEl, labelText);
      setTextIfChanged(pctEl, hasNums ? `${pct}%` : "n/a");
      setAttrIfChanged(track, "aria-label", labelText);
      setAttrIfChanged(track, "aria-valuemax", hasNums ? String(rawMax) : "100");
      if (hasNums) {
        setAttrIfChanged(track, "aria-valuenow", String(rawVal));
      } else {
        track.removeAttribute("aria-valuenow");
      }
      const width = `${pct}%`;
      if (fill.style.width !== width) fill.style.width = width;
      return;
    }

    case "Divider":
      return;

    default:
      patchChildren(el, node.children, onAction, tokenizeCodeLine);
  }
}
