/**
 * Intelligent UI streaming parser and zero-`eval` reactive runtime
 * (`docs/specs/2026-12-24-intelligent-ui-design.md`).
 *
 * Parses fenced ```` ```iui ```` blocks containing React-style `useState`
 * declarations and a fixed catalog of 14 JSX primitives into a normalized,
 * platform-agnostic `UiNode[]` IR. Designed for streaming: incomplete trailing
 * tags/expressions are dropped cleanly, unclosed containers are auto-closed,
 * and user-interacted state survives subsequent stream updates.
 */

export interface StateDecl {
  name: string;
  setter: string;
  initialExpr: string;
}

export type TemplatePart =
  | { kind: "text"; value: string }
  | { kind: "expr"; expr: string };

export type PropValue =
  | { kind: "string"; value: string }
  | { kind: "expr"; expr: string }
  | { kind: "template"; parts: TemplatePart[] };

export interface AstNode {
  tag: string;
  props: Record<string, PropValue>;
  children: AstNode[];
}

export interface ParsedUiBlock {
  states: StateDecl[];
  nodes: AstNode[];
}

export interface UiNode {
  type: string;
  props: Record<string, unknown>;
  children: UiNode[];
}

export interface ActionSpec {
  setter: string;
  expr: string | null;
}

const VOID_TAGS = new Set([
  "Metric",
  "Badge",
  "Button",
  "Slider",
  "Tabs",
  "Tr",
  "BarChart",
  "Diff",
  "Progress",
  "Divider",
]);

const FORBIDDEN_KEYS = new Set(["__proto__", "constructor", "prototype"]);
const MAX_EXPR_DEPTH = 32;
const MAX_AST_NODES = 256;

const STATE_RE =
  /^\s*(?:const|let)\s+\[\s*([A-Za-z_$][A-Za-z0-9_$]*)\s*,\s*([A-Za-z_$][A-Za-z0-9_$]*)\s*\]\s*=\s*useState\((.+)\)\s*;?\s*$/;

/** Whether a fenced code block language tag should render as Intelligent UI. */
export function isIntelligentUiLang(lang: string): boolean {
  const normalized = lang.trim().toLowerCase();
  return normalized === "iui" || normalized === "intelligent-ui";
}

/**
 * Parse a single `iui` block (state declarations + JSX tree).
 * Safe to call on partial prefixes during streaming.
 */
export function parseUiBlock(source: string): ParsedUiBlock {
  const states: StateDecl[] = [];
  const jsxLines: string[] = [];

  for (const line of source.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("//")) continue;
    const match = STATE_RE.exec(line);
    if (match) {
      states.push({ name: match[1]!, setter: match[2]!, initialExpr: match[3]!.trim() });
    } else if (/^\s*(?:const|let)\s+\[/.test(line)) {
      // Partial `useState` line still streaming; skip until complete.
      continue;
    } else {
      jsxLines.push(line);
    }
  }

  return { states, nodes: parseJsxStreaming(jsxLines.join("\n")) };
}

function parseJsxStreaming(src: string): AstNode[] {
  const root: AstNode = { tag: "__root__", props: {}, children: [] };
  const stack: AstNode[] = [root];
  let nodeCount = 0;

  let i = 0;
  const n = src.length;

  const pushText = (raw: string): void => {
    if (nodeCount >= MAX_AST_NODES) return;
    const cleaned = raw.replace(/\s+/g, " ").trim();
    if (!cleaned) return;
    stack[stack.length - 1]!.children.push({
      tag: "__text__",
      props: { value: parseTemplate(cleaned) },
      children: [],
    });
    nodeCount++;
  };

  while (i < n && nodeCount < MAX_AST_NODES) {
    const lt = src.indexOf("<", i);
    if (lt === -1) {
      if (stack.length > 1) pushText(src.slice(i));
      break;
    }

    if (lt > i && stack.length > 1) {
      pushText(src.slice(i, lt));
    }

    if (src[lt + 1] === "/") {
      const gt = src.indexOf(">", lt + 2);
      if (gt === -1) break;
      const closeName = src.slice(lt + 2, gt).trim();
      for (let k = stack.length - 1; k >= 1; k--) {
        if (stack[k]!.tag === closeName) {
          stack.length = k;
          break;
        }
      }
      i = gt + 1;
      continue;
    }

    const scanned = scanTag(src, lt);
    if (!scanned) break;

    const node: AstNode = { tag: scanned.tag, props: scanned.props, children: [] };
    stack[stack.length - 1]!.children.push(node);
    nodeCount++;

    if (!scanned.selfClosing && !VOID_TAGS.has(scanned.tag)) {
      stack.push(node);
    }
    i = scanned.nextIndex;
  }

  return root.children;
}

interface ScannedTag {
  tag: string;
  props: Record<string, PropValue>;
  selfClosing: boolean;
  nextIndex: number;
}

function scanTag(src: string, start: number): ScannedTag | null {
  const n = src.length;
  let i = start + 1;
  while (i < n && /\s/.test(src[i]!)) i++;

  const nameStart = i;
  while (i < n && /[A-Za-z0-9_.-]/.test(src[i]!)) i++;
  const tag = src.slice(nameStart, i);
  if (!tag) return null;

  const props: Record<string, PropValue> = {};

  while (i < n) {
    while (i < n && /\s/.test(src[i]!)) i++;
    if (i >= n) return null;

    if (src[i] === "/" && src[i + 1] === ">") {
      return { tag, props, selfClosing: true, nextIndex: i + 2 };
    }
    if (src[i] === ">") {
      return { tag, props, selfClosing: false, nextIndex: i + 1 };
    }

    const attrStart = i;
    while (i < n && /[A-Za-z0-9_-]/.test(src[i]!)) i++;
    const attrName = src.slice(attrStart, i);
    if (!attrName) return null;

    while (i < n && /\s/.test(src[i]!)) i++;
    if (src[i] !== "=") {
      props[attrName] = { kind: "expr", expr: "true" };
      continue;
    }
    i++;
    while (i < n && /\s/.test(src[i]!)) i++;
    if (i >= n) return null;

    const ch = src[i];
    if (ch === '"' || ch === "'") {
      const quote = src[i++]!;
      const valStart = i;
      while (i < n && src[i] !== quote) {
        if (src[i] === "\\") i++;
        i++;
      }
      if (i >= n) return null;
      const raw = src.slice(valStart, i);
      i++;
      props[attrName] = parseTemplate(raw);
    } else if (ch === "{") {
      const endBrace = findMatchingBrace(src, i);
      if (endBrace === -1) return null;
      props[attrName] = { kind: "expr", expr: src.slice(i + 1, endBrace).trim() };
      i = endBrace + 1;
    } else {
      return null;
    }
  }

  return null;
}

function findMatchingBrace(src: string, openIdx: number): number {
  let depth = 0;
  let quote: string | null = null;
  for (let i = openIdx; i < src.length; i++) {
    const ch = src[i]!;
    if (quote) {
      if (ch === "\\") i++;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === "`") {
      quote = ch;
      continue;
    }
    if (ch === "{") depth++;
    else if (ch === "}") {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

export function parseTemplate(raw: string): PropValue {
  if (!raw.includes("{")) {
    return { kind: "string", value: raw };
  }
  const parts: TemplatePart[] = [];
  let i = 0;
  while (i < raw.length) {
    const open = raw.indexOf("{", i);
    if (open === -1) {
      parts.push({ kind: "text", value: raw.slice(i) });
      break;
    }
    if (open > i) {
      parts.push({ kind: "text", value: raw.slice(i, open) });
    }
    const close = findMatchingBrace(raw, open);
    if (close === -1) break;
    parts.push({ kind: "expr", expr: raw.slice(open + 1, close).trim() });
    i = close + 1;
  }
  return { kind: "template", parts };
}

type BuiltinFn = (...args: unknown[]) => unknown;

const BUILTINS: Record<string, BuiltinFn> = {
  round: (x, digits = 0) => {
    const n = Number(x);
    if (!Number.isFinite(n)) return 0;
    const factor = 10 ** Number(digits);
    return Math.round(n * factor) / factor;
  },
  floor: (x) => Math.floor(Number(x)),
  ceil: (x) => Math.ceil(Number(x)),
  abs: (x) => Math.abs(Number(x)),
  min: (...xs) => Math.min(...xs.map(Number)),
  max: (...xs) => Math.max(...xs.map(Number)),
  clamp: (x, lo, hi) => Math.min(Math.max(Number(x), Number(lo)), Number(hi)),
  fixed: (x, d = 1) => Number(x).toFixed(Math.max(0, Math.min(10, Number(d)))),
  pct: (a, b) => (Number(b) === 0 ? 0 : Math.round((Number(a) / Number(b)) * 100)),
  pad2: (x) => String(Math.floor(Number(x))).padStart(2, "0"),
  hour12: (h) => {
    const hr = ((Math.floor(Number(h)) % 24) + 24) % 24;
    const suffix = hr < 12 ? "AM" : "PM";
    const h12 = hr % 12 === 0 ? 12 : hr % 12;
    return `${h12}:00 ${suffix}`;
  },
  len: (x) => (Array.isArray(x) || typeof x === "string" ? x.length : 0),
};

interface ExprToken {
  type: "number" | "string" | "ident" | "punct";
  value: string | number;
}

function tokenizeExpr(src: string): ExprToken[] {
  const tokens: ExprToken[] = [];
  let i = 0;
  const n = src.length;
  const multiOps = ["===", "!==", "==", "!=", "<=", ">=", "&&", "||", "=>"];

  while (i < n) {
    const ch = src[i]!;
    if (/\s/.test(ch)) {
      i++;
      continue;
    }
    if (/[0-9]/.test(ch) || (ch === "." && i + 1 < n && /[0-9]/.test(src[i + 1]!))) {
      const start = i;
      while (i < n && /[0-9.]/.test(src[i]!)) i++;
      tokens.push({ type: "number", value: Number(src.slice(start, i)) });
      continue;
    }
    if (ch === '"' || ch === "'") {
      const quote = src[i++]!;
      let out = "";
      while (i < n && src[i] !== quote) {
        if (src[i] === "\\" && i + 1 < n) {
          i++;
          out += src[i++];
        } else {
          out += src[i++];
        }
      }
      i++;
      tokens.push({ type: "string", value: out });
      continue;
    }
    if (/[A-Za-z_$]/.test(ch)) {
      const start = i;
      while (i < n && /[A-Za-z0-9_$]/.test(src[i]!)) i++;
      tokens.push({ type: "ident", value: src.slice(start, i) });
      continue;
    }
    const op = multiOps.find((candidate) => src.startsWith(candidate, i));
    if (op) {
      tokens.push({ type: "punct", value: op });
      i += op.length;
      continue;
    }
    tokens.push({ type: "punct", value: src[i++]! });
  }

  return tokens;
}

/**
 * Safe recursive-descent expression evaluator (zero `eval`, zero `new Function`).
 * Blocks prototype/constructor/host-global access and caps recursion depth.
 */
export function evalExpr(source: string, scope: Record<string, unknown>): unknown {
  const tokens = tokenizeExpr(source);
  let pos = 0;
  let depth = 0;

  const peek = (): ExprToken | undefined => tokens[pos];
  const next = (): ExprToken | undefined => tokens[pos++];
  const expect = (type: ExprToken["type"], val?: string): ExprToken => {
    const tok = next();
    if (!tok || tok.type !== type || (val !== undefined && tok.value !== val)) {
      throw new Error(`Unexpected token near ${tok ? String(tok.value) : "EOF"}`);
    }
    return tok;
  };
  const guardDepth = <T>(fn: () => T): T => {
    if (++depth > MAX_EXPR_DEPTH) throw new Error("Expression nesting limit exceeded");
    try {
      return fn();
    } finally {
      depth--;
    }
  };

  const parseTernary = (): unknown =>
    guardDepth(() => {
      const cond = parseOr();
      if (peek()?.value === "?") {
        next();
        const yes = parseTernary();
        expect("punct", ":");
        const no = parseTernary();
        return cond ? yes : no;
      }
      return cond;
    });

  const parseOr = (): unknown => {
    let left = parseAnd();
    while (peek()?.value === "||") {
      next();
      const right = parseAnd();
      left = left || right;
    }
    return left;
  };

  const parseAnd = (): unknown => {
    let left = parseEquality();
    while (peek()?.value === "&&") {
      next();
      const right = parseEquality();
      left = left && right;
    }
    return left;
  };

  const parseEquality = (): unknown => {
    let left = parseComparison();
    while (["==", "===", "!=", "!=="].includes(String(peek()?.value ?? ""))) {
      const op = String(next()!.value);
      const right = parseComparison();
      left = op === "==" || op === "===" ? left === right : left !== right;
    }
    return left;
  };

  const parseComparison = (): unknown => {
    let left = parseAdditive();
    while (["<", "<=", ">", ">="].includes(String(peek()?.value ?? ""))) {
      const op = String(next()!.value);
      const right = parseAdditive();
      if (op === "<") left = Number(left) < Number(right);
      else if (op === "<=") left = Number(left) <= Number(right);
      else if (op === ">") left = Number(left) > Number(right);
      else left = Number(left) >= Number(right);
    }
    return left;
  };

  const parseAdditive = (): unknown => {
    let left = parseMultiplicative();
    while (peek()?.value === "+" || peek()?.value === "-") {
      const op = String(next()!.value);
      const right = parseMultiplicative();
      if (op === "+") {
        left =
          typeof left === "string" || typeof right === "string"
            ? `${String(left)}${String(right)}`
            : Number(left) + Number(right);
      } else {
        left = Number(left) - Number(right);
      }
    }
    return left;
  };

  const parseMultiplicative = (): unknown => {
    let left = parseUnary();
    while (peek()?.value === "*" || peek()?.value === "/" || peek()?.value === "%") {
      const op = String(next()!.value);
      const right = parseUnary();
      if (op === "*") left = Number(left) * Number(right);
      else if (op === "/") left = Number(right) === 0 ? 0 : Number(left) / Number(right);
      else left = Number(right) === 0 ? 0 : Number(left) % Number(right);
    }
    return left;
  };

  const parseUnary = (): unknown => {
    if (peek()?.value === "!") {
      next();
      return !parseUnary();
    }
    if (peek()?.value === "-") {
      next();
      return -Number(parseUnary());
    }
    if (peek()?.value === "+") {
      next();
      return Number(parseUnary());
    }
    return parsePostfix();
  };

  const parsePostfix = (): unknown => {
    let val = parsePrimary();
    while (peek()) {
      if (peek()!.value === ".") {
        next();
        const key = String(expect("ident").value);
        val =
          FORBIDDEN_KEYS.has(key) || val === null || val === undefined
            ? undefined
            : (val as Record<string, unknown>)[key];
      } else if (peek()!.value === "[") {
        next();
        const key = String(parseTernary());
        expect("punct", "]");
        val =
          FORBIDDEN_KEYS.has(key) || val === null || val === undefined
            ? undefined
            : (val as Record<string, unknown>)[key];
      } else if (peek()!.value === "(") {
        next();
        const args: unknown[] = [];
        if (peek()?.value !== ")") {
          args.push(parseTernary());
          while (peek()?.value === ",") {
            next();
            if (peek()?.value === ")") break;
            args.push(parseTernary());
          }
        }
        expect("punct", ")");
        if (typeof val !== "function") {
          throw new Error("Attempted to call non-function");
        }
        val = (val as BuiltinFn)(...args);
      } else {
        break;
      }
    }
    return val;
  };

  const parsePrimary = (): unknown => {
    const tok = peek();
    if (!tok) return undefined;
    if (tok.type === "number" || tok.type === "string") {
      next();
      return tok.value;
    }
    if (tok.type === "ident") {
      next();
      const name = String(tok.value);
      if (name === "true") return true;
      if (name === "false") return false;
      if (name === "null") return null;
      if (FORBIDDEN_KEYS.has(name)) return undefined;
      if (Object.prototype.hasOwnProperty.call(scope, name)) return scope[name];
      if (Object.prototype.hasOwnProperty.call(BUILTINS, name)) return BUILTINS[name];
      return undefined;
    }
    if (tok.value === "(") {
      next();
      const inner = parseTernary();
      expect("punct", ")");
      return inner;
    }
    if (tok.value === "[") {
      next();
      const arr: unknown[] = [];
      if (peek()?.value !== "]") {
        arr.push(parseTernary());
        while (peek()?.value === ",") {
          next();
          if (peek()?.value === "]") break;
          arr.push(parseTernary());
        }
      }
      expect("punct", "]");
      return arr;
    }
    if (tok.value === "{") {
      next();
      const obj: Record<string, unknown> = Object.create(null);
      if (peek()?.value !== "}") {
        while (true) {
          const keyTok = next();
          if (!keyTok) throw new Error("Unexpected EOF in object literal");
          const key = String(keyTok.value);
          expect("punct", ":");
          const val = parseTernary();
          if (!FORBIDDEN_KEYS.has(key)) obj[key] = val;
          if (peek()?.value === ",") {
            next();
            if (peek()?.value === "}") break;
          } else {
            break;
          }
        }
      }
      expect("punct", "}");
      return obj;
    }
    throw new Error(`Unexpected token: ${String(tok.value)}`);
  };

  return parseTernary();
}

export function parseActionExpr(expr: string): ActionSpec | null {
  const trimmed = expr.trim();
  if (/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(trimmed)) {
    return { setter: trimmed, expr: null };
  }
  const body = trimmed.replace(/^(?:\([^)]*\)|[A-Za-z_$][A-Za-z0-9_$]*)\s*=>\s*/, "").trim();
  const match = /^([A-Za-z_$][A-Za-z0-9_$]*)\(([\s\S]*)\)$/.exec(body);
  if (match) {
    return { setter: match[1]!, expr: match[2]!.trim() };
  }
  return null;
}

/**
 * Stateful reactive runtime for a single `iui` block.
 * Preserves user-interacted state values across streaming `update()` calls.
 */
export class IntelligentUiRuntime {
  readonly state: Record<string, unknown> = Object.create(null);
  private readonly initialized = new Set<string>();
  private readonly setters = new Map<string, string>();
  private readonly actions = new Map<string, ActionSpec>();
  private parsed: ParsedUiBlock | null = null;

  update(source: string): UiNode[] {
    const parsed = parseUiBlock(source);
    this.parsed = parsed;
    for (const decl of parsed.states) {
      this.setters.set(decl.setter, decl.name);
      if (!this.initialized.has(decl.name)) {
        try {
          this.state[decl.name] = evalExpr(decl.initialExpr, this.state);
        } catch {
          this.state[decl.name] = 0;
        }
        this.initialized.add(decl.name);
      }
    }
    return this.renderTree();
  }

  dispatch(actionId: string, eventValue?: unknown): UiNode[] {
    const spec = this.actions.get(actionId);
    if (!spec) return this.renderTree();
    const stateName = this.setters.get(spec.setter);
    if (!stateName) return this.renderTree();

    if (spec.expr === null) {
      this.state[stateName] = eventValue;
    } else {
      const scope: Record<string, unknown> = { ...this.state, value: eventValue, v: eventValue };
      try {
        this.state[stateName] = evalExpr(spec.expr, scope);
      } catch {
        // Keep previous state on invalid expression.
      }
    }
    return this.renderTree();
  }

  renderTree(): UiNode[] {
    this.actions.clear();
    let actionSeq = 0;
    if (!this.parsed) return [];

    const evalProp = (key: string, prop: PropValue): unknown => {
      if ((key === "onClick" || key === "onChange") && prop.kind === "expr") {
        const spec = parseActionExpr(prop.expr);
        if (!spec) return null;
        const id = `act-${actionSeq++}`;
        this.actions.set(id, spec);
        return id;
      }
      if (prop.kind === "string") return prop.value;
      if (prop.kind === "expr") {
        try {
          return evalExpr(prop.expr, this.state);
        } catch {
          return "";
        }
      }
      return prop.parts
        .map((part) => {
          if (part.kind === "text") return part.value;
          try {
            const val = evalExpr(part.expr, this.state);
            return val === undefined || val === null ? "" : String(val);
          } catch {
            return "";
          }
        })
        .join("");
    };

    const visit = (ast: AstNode): UiNode | null => {
      const props: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(ast.props)) {
        props[k] = evalProp(k, v);
      }
      if (ast.tag === "TabPanel" && !props.when) return null;
      const children: UiNode[] = [];
      for (const child of ast.children) {
        const rendered = visit(child);
        if (rendered) children.push(rendered);
      }
      return { type: ast.tag, props, children };
    };

    const out: UiNode[] = [];
    for (const rootNode of this.parsed.nodes) {
      const rendered = visit(rootNode);
      if (rendered) out.push(rendered);
    }
    return out;
  }
}
