import { cleanCodeLine, codeLanguageLabel } from "../core/copy.js";
import { isIntelligentUiLang } from "../core/intelligent-ui.js";
import { inlineText, type Align, type Block, type Inline } from "../core/markdown.js";
import { isSafeLink } from "../core/protocol.js";
import { reconcileChildNodes, renderIntelligentUiBlock, type IntelligentUiStore } from "./intelligent-ui-dom.js";

type Child = Node | string | null | undefined | false;

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: {
    id?: string;
    for?: string;
    class?: string;
    text?: string;
    title?: string;
    type?: string;
    disabled?: boolean;
    hidden?: boolean;
    ariaLabel?: string;
    ariaHidden?: boolean;
    ariaExpanded?: string;
    ariaControls?: string;
    ariaSelected?: string;
    ariaAutocomplete?: string;
    ariaActiveDescendant?: string;
    role?: string;
    dataset?: Record<string, string>;
  } = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (props.id) node.id = props.id;
  if (props.for) node.setAttribute("for", props.for);
  if (props.class) node.className = props.class;
  if (props.text !== undefined) node.textContent = props.text;
  if (props.title) node.title = props.title;
  if (props.type) node.setAttribute("type", props.type);
  if (props.disabled) node.setAttribute("disabled", "");
  if (props.hidden) node.hidden = true;
  if (props.ariaLabel) node.setAttribute("aria-label", props.ariaLabel);
  if (props.ariaHidden) node.setAttribute("aria-hidden", "true");
  if (props.ariaExpanded !== undefined) node.setAttribute("aria-expanded", props.ariaExpanded);
  if (props.ariaControls) node.setAttribute("aria-controls", props.ariaControls);
  if (props.ariaSelected !== undefined) node.setAttribute("aria-selected", props.ariaSelected);
  if (props.ariaAutocomplete) node.setAttribute("aria-autocomplete", props.ariaAutocomplete);
  if (props.ariaActiveDescendant) node.setAttribute("aria-activedescendant", props.ariaActiveDescendant);
  if (props.role) node.setAttribute("role", props.role);
  for (const [key, value] of Object.entries(props.dataset ?? {})) node.dataset[key] = value;
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child);
  }
  return node;
}

/** Splits `text` into text nodes and `<mark class="match">` spans using `textContent` only. */
export function highlightedText(text: string, indices?: readonly number[]): Node[] {
  if (!indices || indices.length === 0 || text === "") {
    return [document.createTextNode(text)];
  }
  const matched = new Set<number>();
  for (const idx of indices) {
    if (idx >= 0 && idx < text.length) matched.add(idx);
  }
  if (matched.size === 0) {
    return [document.createTextNode(text)];
  }
  const nodes: Node[] = [];
  let i = 0;
  while (i < text.length) {
    const isHit = matched.has(i);
    let j = i + 1;
    while (j < text.length && matched.has(j) === isHit) j++;
    const slice = text.slice(i, j);
    nodes.push(isHit ? el("mark", { class: "match", text: slice }) : document.createTextNode(slice));
    i = j;
  }
  return nodes;
}

/**
 * Icon + CSS-rendered label copy button. It intentionally contains no text nodes so `textContent`
 * of surrounding prose/code blocks stays clean and drag-selection never captures button labels.
 */
export function copyButton(text: string, ariaLabel = "Copy", extraClass = "", label = "Copy"): HTMLButtonElement {
  return el(
    "button",
    {
      type: "button",
      class: ["copy-btn", extraClass].filter(Boolean).join(" "),
      ariaLabel,
      title: ariaLabel,
      dataset: { copy: text, label },
    },
    el("span", { class: "copy-icon", ariaHidden: true }),
  );
}

/** A link. The click goes to the host (see `main.ts`), which opens only http, https and mailto. */
function anchor(url: string, label: Node[]): HTMLAnchorElement {
  const link = el("a", { title: url, dataset: { url } }, ...label);
  link.setAttribute("href", "#");
  return link;
}

function inlineNodes(inline: Inline[]): Node[] {
  return inline.flatMap((part): Node[] => {
    switch (part.t) {
      case "text":
        return [document.createTextNode(part.text)];
      case "code":
        return [el("code", { class: "inline-code", text: part.text, title: "Click to copy", dataset: { copy: part.text } })];
      case "br":
        return [document.createElement("br")];
      case "strong":
        return [el("strong", {}, ...inlineNodes(part.children))];
      case "em":
        return [el("em", {}, ...inlineNodes(part.children))];
      case "del":
        return [el("del", {}, ...inlineNodes(part.children))];
      case "link": {
        const label = inlineNodes(part.children);
        if (isSafeLink(part.url)) return [anchor(part.url, label)];
        // There is no link for an address that the host refuses. The address stays visible.
        return inlineText(part.children) === part.url ? label : [...label, document.createTextNode(` (${part.url})`)];
      }
      case "image": {
        // An image is never loaded: the page has no remote content (CSP), and a model can name any address.
        const name = part.alt !== "" ? part.alt : undefined;
        return isSafeLink(part.url)
          ? [anchor(part.url, [document.createTextNode(name ?? part.url)])]
          : [document.createTextNode(name ?? "image")];
      }
    }
  });
}

function cellNode(tag: "th" | "td", inline: Inline[], align: Align | undefined): HTMLTableCellElement {
  const cell = el(tag, align ? { class: `align-${align}` } : {}, ...inlineNodes(inline));
  if (tag === "th") cell.setAttribute("scope", "col");
  return cell;
}

const CODE_KEYWORDS = new Set([
  "as",
  "async",
  "await",
  "break",
  "case",
  "catch",
  "class",
  "const",
  "continue",
  "crate",
  "def",
  "default",
  "delete",
  "do",
  "elif",
  "else",
  "enum",
  "except",
  "export",
  "extends",
  "false",
  "False",
  "finally",
  "fn",
  "for",
  "from",
  "function",
  "if",
  "impl",
  "import",
  "in",
  "instanceof",
  "interface",
  "lambda",
  "let",
  "match",
  "mod",
  "mut",
  "new",
  "None",
  "null",
  "of",
  "pass",
  "pub",
  "raise",
  "readonly",
  "return",
  "static",
  "struct",
  "super",
  "switch",
  "this",
  "throw",
  "true",
  "True",
  "try",
  "type",
  "typeof",
  "undefined",
  "use",
  "var",
  "void",
  "where",
  "while",
  "with",
  "yield",
]);

const HASH_COMMENT_LANGS = new Set([
  "py",
  "python",
  "sh",
  "bash",
  "zsh",
  "shell",
  "yaml",
  "yml",
  "toml",
  "rb",
  "ruby",
  "makefile",
  "dockerfile",
  "conf",
  "ini",
]);

function isIdentStart(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || ch === "_" || ch === "$";
}

function isIdentPart(ch: string): boolean {
  return isIdentStart(ch) || (ch >= "0" && ch <= "9");
}

function isDigit(ch: string): boolean {
  return ch >= "0" && ch <= "9";
}

function isHexDigit(ch: string): boolean {
  return isDigit(ch) || (ch >= "a" && ch <= "f") || (ch >= "A" && ch <= "F");
}

/**
 * Splits a single line of code into text nodes and `<span class="tok-*">` elements using
 * `textContent` only (never `innerHTML`). The concatenated `textContent` of the returned nodes
 * always equals `line` byte-for-byte.
 */
export function tokenizeCodeLine(line: string, lang?: string): Node[] {
  if (line === "") return [document.createTextNode("")];
  const lowerLang = (lang ?? "").trim().toLowerCase();
  if (lowerLang === "text" || lowerLang === "plain" || lowerLang === "plaintext" || lowerLang === "txt") {
    return [document.createTextNode(line)];
  }
  const allowHashComment = lowerLang === "" || HASH_COMMENT_LANGS.has(lowerLang);
  const nodes: Node[] = [];
  let plain = "";
  const flushPlain = () => {
    if (plain !== "") {
      nodes.push(document.createTextNode(plain));
      plain = "";
    }
  };

  let i = 0;
  const n = line.length;
  while (i < n) {
    const ch = line[i]!;
    const prev = i > 0 ? line[i - 1]! : "";

    // Line comments: // (when not part of ://) or # (in shell/python/config or at start/after space)
    if (ch === "/" && line[i + 1] === "/" && prev !== ":") {
      flushPlain();
      nodes.push(el("span", { class: "tok-com", text: line.slice(i) }));
      return nodes;
    }
    if (ch === "#" && allowHashComment && (i === 0 || prev === " " || prev === "\t")) {
      flushPlain();
      nodes.push(el("span", { class: "tok-com", text: line.slice(i) }));
      return nodes;
    }

    // Quoted strings: "...", '...', `...`
    if ((ch === '"' || ch === "'" || ch === "`") && !(ch === "'" && isIdentPart(prev))) {
      let j = i + 1;
      while (j < n) {
        const c = line[j]!;
        if (c === "\\" && j + 1 < n) {
          j += 2;
          continue;
        }
        j++;
        if (c === ch) break;
      }
      flushPlain();
      nodes.push(el("span", { class: "tok-str", text: line.slice(i, j) }));
      i = j;
      continue;
    }

    // Identifiers and keywords
    if (isIdentStart(ch) && !isIdentPart(prev)) {
      let j = i + 1;
      while (j < n && isIdentPart(line[j]!)) j++;
      const word = line.slice(i, j);
      if (CODE_KEYWORDS.has(word)) {
        flushPlain();
        nodes.push(el("span", { class: "tok-kw", text: word }));
      } else {
        plain += word;
      }
      i = j;
      continue;
    }

    // Numeric literals
    if (isDigit(ch) && !isIdentPart(prev)) {
      let j = i + 1;
      if (ch === "0" && (line[j] === "x" || line[j] === "X")) {
        j++;
        while (j < n && (isHexDigit(line[j]!) || line[j] === "_")) j++;
      } else {
        while (j < n && (isDigit(line[j]!) || line[j] === "_")) j++;
        if (line[j] === "." && j + 1 < n && isDigit(line[j + 1]!)) {
          j++;
          while (j < n && (isDigit(line[j]!) || line[j] === "_")) j++;
        }
      }
      if (j >= n || !isIdentStart(line[j]!)) {
        flushPlain();
        nodes.push(el("span", { class: "tok-num", text: line.slice(i, j) }));
        i = j;
        continue;
      }
    }

    plain += ch;
    i++;
  }

  flushPlain();
  return nodes;
}

export interface RenderBlocksOptions {
  iuiStore?: IntelligentUiStore;
  /** Mutable counter of `iui` fences seen so far in this assistant message (spec Section 6). */
  iuiOrdinal?: { count: number };
  /** True once the assistant message has ended (stop, token limit, or replay). */
  messageClosed?: boolean;
}

function blockNodes(block: Block, opts?: RenderBlocksOptions): Node[] {
  switch (block.t) {
    case "p":
      return block.tight ? inlineNodes(block.inline) : [el("p", {}, ...inlineNodes(block.inline))];
    case "heading": {
      const tag = `h${block.level}` as const;
      return [el(tag, {}, ...inlineNodes(block.inline))];
    }
    case "code": {
      if (opts?.iuiStore !== undefined && isIntelligentUiLang(block.lang)) {
        const ordinal = opts.iuiOrdinal ? opts.iuiOrdinal.count++ : 0;
        const closed = block.closed || opts.messageClosed === true;
        return [renderIntelligentUiBlock(block.text, closed, ordinal, opts.iuiStore, tokenizeCodeLine)];
      }
      const langLabel = codeLanguageLabel(block.lang);
      const copyAria = block.lang ? `Copy ${block.lang} code` : "Copy code";
      const head = el(
        "div",
        { class: "code-head" },
        el("span", { class: "code-lang", dataset: { lang: langLabel } }),
        copyButton(block.text, copyAria, "code-copy", "Copy"),
      );
      const codeEl = el("code");
      const lines = block.text.split("\n");
      lines.forEach((line, lineIndex) => {
        if (lineIndex > 0) codeEl.append(document.createTextNode("\n"));
        const lineEl = el("span", { class: "code-line" }, ...tokenizeCodeLine(line, block.lang));
        if (line.trim() !== "") {
          lineEl.append(copyButton(cleanCodeLine(line, block.lang), "Copy line", "line-copy", ""));
        }
        codeEl.append(lineEl);
      });
      return [el("div", { class: "code-block" }, head, el("pre", { class: "code" }, codeEl))];
    }
    case "list": {
      const list = el(block.ordered ? "ol" : "ul", {}, ...block.items.map((item) => el("li", {}, ...renderBlocks(item, opts))));
      if (block.ordered && block.start !== 1) list.setAttribute("start", String(block.start));
      return [list];
    }
    case "quote":
      return [el("blockquote", {}, ...renderBlocks(block.blocks, opts))];
    case "table": {
      const head = el("thead", {}, el("tr", {}, ...block.head.map((cell, i) => cellNode("th", cell, block.align[i]))));
      const body = el("tbody", {}, ...block.rows.map((row) => el("tr", {}, ...row.map((cell, i) => cellNode("td", cell, block.align[i])))));
      // The wrapper scrolls a wide table by itself: the side bar is narrow.
      return [el("div", { class: "table-wrap" }, el("table", {}, head, body))];
    }
    case "hr":
      return [document.createElement("hr")];
  }
}

/** Builds DOM nodes from parsed Markdown. It never sets `innerHTML`. */
export function renderBlocks(blocks: Block[], opts?: RenderBlocksOptions): Node[] {
  return blocks.flatMap((block) => blockNodes(block, opts));
}

function containsIuiBlock(block: Block): boolean {
  if (block.t === "code") return isIntelligentUiLang(block.lang);
  if (block.t === "list") return block.items.some((item) => item.some(containsIuiBlock));
  if (block.t === "quote") return block.blocks.some(containsIuiBlock);
  return false;
}

function findContainerWithIui(
  parent: HTMLElement,
  fromIndex: number,
  tagName: string,
  targetOrdinal: number,
  store: IntelligentUiStore,
  claimed: Set<Node>,
): HTMLElement | undefined {
  const root = store.entries.get(targetOrdinal)?.root;
  if (!root) return undefined;
  for (let i = fromIndex; i < parent.childNodes.length; i++) {
    const child = parent.childNodes[i];
    if (
      child instanceof HTMLElement &&
      !claimed.has(child) &&
      child.tagName === tagName &&
      child.contains(root)
    ) {
      claimed.add(child);
      return child;
    }
  }
  return undefined;
}

/**
 * Reconciles `blocks` into `parent` starting at `fromIndex` without detaching any live
 * Intelligent UI root element — including inside lists and blockquotes (spec Section 8.2.2).
 */
export function patchBlocks(
  parent: HTMLElement,
  fromIndex: number,
  blocks: readonly Block[],
  opts?: RenderBlocksOptions,
  countPrefixBlocks = 0,
): { prefixNodes: number; prefixIuiCount: number } {
  const desired: Node[] = [];
  const claimed = new Set<Node>();
  let prefixNodes = 0;
  let prefixIuiCount = opts?.iuiOrdinal?.count ?? 0;

  for (let bIdx = 0; bIdx < blocks.length; bIdx++) {
    const block = blocks[bIdx]!;
    if (opts?.iuiStore !== undefined && block.t === "list" && containsIuiBlock(block)) {
      const tag = block.ordered ? "OL" : "UL";
      const targetOrdinal = opts.iuiOrdinal?.count ?? 0;
      const existingList = findContainerWithIui(parent, fromIndex, tag, targetOrdinal, opts.iuiStore, claimed);
      const listEl = existingList ?? el(block.ordered ? "ol" : "ul");
      if (block.ordered && block.start !== 1) listEl.setAttribute("start", String(block.start));
      else listEl.removeAttribute("start");

      const desiredItems: HTMLElement[] = [];
      const claimedItems = new Set<Node>();
      for (const item of block.items) {
        const hasIui = item.some(containsIuiBlock);
        const itemOrd = opts.iuiOrdinal?.count ?? 0;
        const existingLi =
          existingList && hasIui
            ? findContainerWithIui(existingList, 0, "LI", itemOrd, opts.iuiStore, claimedItems)
            : undefined;
        const li = existingLi ?? document.createElement("li");
        if (existingLi) {
          patchBlocks(existingLi, 0, item, opts);
        } else {
          li.append(...renderBlocks(item, opts));
        }
        desiredItems.push(li);
      }
      reconcileChildNodes(listEl, 0, desiredItems);
      desired.push(listEl);
    } else if (opts?.iuiStore !== undefined && block.t === "quote" && containsIuiBlock(block)) {
      const targetOrdinal = opts.iuiOrdinal?.count ?? 0;
      const existingQuote = findContainerWithIui(parent, fromIndex, "BLOCKQUOTE", targetOrdinal, opts.iuiStore, claimed);
      if (existingQuote) {
        patchBlocks(existingQuote, 0, block.blocks, opts);
        desired.push(existingQuote);
      } else {
        const quoteEl = document.createElement("blockquote");
        quoteEl.append(...renderBlocks(block.blocks, opts));
        desired.push(quoteEl);
      }
    } else {
      desired.push(...blockNodes(block, opts));
    }

    if (bIdx + 1 === countPrefixBlocks) {
      prefixNodes = desired.length;
      prefixIuiCount = opts?.iuiOrdinal?.count ?? 0;
    }
  }

  reconcileChildNodes(parent, fromIndex, desired);
  return { prefixNodes, prefixIuiCount };
}
