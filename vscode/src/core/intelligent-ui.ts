/**
 * Intelligent UI v1 compiler, static checker, safe evaluator, and plain-text snapshot
 * (`docs/specs/2026-12-24-intelligent-ui-design.md`, revision 2).
 *
 * Architecture:
 *   parse(source, closed) -> IuiDoc     (pure: lex, parse AST + expressions, static check)
 *   IuiRuntime.update(source, closed)   (keeps user-modified state across streaming updates)
 *   IuiRuntime.dispatch(actionId, val)  (applies React-style state setters without `eval`)
 *   IuiRuntime.snapshot()               (plain-text summary for Copy message / TUI)
 *
 * Security & Streaming invariants:
 * - Zero `eval`, zero `new Function`, zero HTML/URLs, prototype-safe maps everywhere.
 * - P1: every prefix of a valid block never errors, and final update equals whole parse.
 * - P2: once a prefix errors, every longer prefix errors too.
 * - P3: nodes keep stable AST-path `id` and `type` as text streams in.
 */
import catalogData from "./iui-catalog-v1.json";

export const IUI_VERSION = catalogData.version;
export const IUI_BASE_COMPONENTS: readonly string[] = catalogData.base;
export const IUI_ALL_COMPONENTS: readonly string[] = Object.keys(catalogData.components);

export const MAX_SOURCE_CHARS = 16_000;
export const MAX_ELEMENTS = 300;
export const MAX_ELEMENT_DEPTH = 12;
export const MAX_DECLS = 48;
export const MAX_EXPR_DEPTH = 24;
export const MAX_EXPR_OPS = 500;
export const MAX_TEXT_CHARS = 2_000;
export const MAX_EVAL_STEPS = 20_000;
export const MAX_TABLE_ROWS = 100;

export type IuiErrorCode =
  | "syntax"
  | "unexpected-end"
  | "unsupported"
  | "unknown-component"
  | "unknown-name"
  | "missing-prop"
  | "bad-prop"
  | "bad-child"
  | "not-constant"
  | "duplicate-name"
  | "too-large"
  | "empty";

export interface IuiError {
  code: IuiErrorCode;
  message: string;
  line: number;
}

export type IuiStatus = "streaming" | "ready" | "error";

export interface UiNode {
  id: string;
  type: string;
  props: Record<string, unknown>;
  children: UiNode[];
}

export interface IuiView {
  status: IuiStatus;
  nodes: UiNode[];
  error: IuiError | null;
  warnings: string[];
}

/** Sentinel representing an uncomputable value (`n/a`). */
export const NA: unique symbol = Symbol("iui.na");
export type IuiValue = number | string | boolean | null | IuiValue[] | typeof NA;

/** Only exact `iui` fences are Intelligent UI (Section 3.1). */
export function isIntelligentUiLang(lang: string): boolean {
  return lang.trim() === "iui";
}

export function formatIuiError(error: IuiError): string {
  return `This view cannot be drawn: ${error.message} (line ${error.line})`;
}

// ============================================================================
// Catalog types & lookup (own keys only — prototype-safe)
// ============================================================================

interface CatalogPropSpec {
  type: "string" | "number" | "enum" | "list" | "pairs" | "action";
  required?: boolean;
  values?: string[];
  min?: number;
  max?: number;
  maxItems?: number;
}

interface CatalogComponentSpec {
  children: "any" | "text" | "none" | string[];
  parent?: string;
  props: Record<string, CatalogPropSpec>;
  prompt?: string;
}

const CATALOG_COMPONENTS = catalogData.components as unknown as Record<string, CatalogComponentSpec>;

function getComponentSpec(name: string): CatalogComponentSpec | undefined {
  return Object.prototype.hasOwnProperty.call(CATALOG_COMPONENTS, name)
    ? CATALOG_COMPONENTS[name]
    : undefined;
}

function getPropSpec(comp: CatalogComponentSpec, name: string): CatalogPropSpec | undefined {
  return Object.prototype.hasOwnProperty.call(comp.props, name) ? comp.props[name] : undefined;
}

// ============================================================================
// Number formatting & deterministic cross-language Math (Section 3.5)
// ============================================================================

const MAX_SAFE_INT = 9_007_199_254_740_991; // 2^53 - 1
const MIN_FIXED_ABS = 1e-6;

function normalizeZero(x: number): number {
  return Object.is(x, -0) || x === 0 ? 0 : x;
}

function formatSci6(x: number): string {
  const s = x.toPrecision(6);
  return s
    .replace(/(\.\d*?[1-9])0+(e)/, "$1$2")
    .replace(/\.0+(e)/, "$1")
    .replace("e+", "e");
}

function stripNegativeZeroText(s: string): string {
  return /^-0(?:\.0+)?$/.test(s) ? s.slice(1) : s;
}

export function formatIuiNumber(x: number): string {
  if (!Number.isFinite(x)) return "n/a";
  const n = normalizeZero(x);
  if (n === 0) return "0";
  const abs = Math.abs(n);
  if (Number.isInteger(n) && abs <= MAX_SAFE_INT) {
    return String(n);
  }
  if (abs > MAX_SAFE_INT || abs < MIN_FIXED_ABS) {
    return formatSci6(n);
  }
  const rounded = normalizeZero(Number(n.toPrecision(12)));
  if (rounded === 0) return "0";
  return String(rounded);
}

export function formatIuiToFixed(x: number, digits = 0): string | typeof NA {
  if (!Number.isFinite(x) || !Number.isFinite(digits) || !Number.isInteger(digits)) return NA;
  if (digits < 0 || digits > 20) return NA;
  const n = normalizeZero(x);
  if (Math.abs(n) > MAX_SAFE_INT) {
    return formatIuiNumber(n);
  }
  return stripNegativeZeroText(n.toFixed(digits));
}

export function formatIuiLocale(x: number): string | typeof NA {
  if (!Number.isFinite(x)) return NA;
  const n = normalizeZero(x);
  if (Math.abs(n) > MAX_SAFE_INT) {
    return formatIuiNumber(n);
  }
  let fixed = stripNegativeZeroText(n.toFixed(3));
  const neg = fixed.startsWith("-");
  if (neg) fixed = fixed.slice(1);
  const dot = fixed.indexOf(".");
  let intPart = dot === -1 ? fixed : fixed.slice(0, dot);
  const fracPart = dot === -1 ? "" : fixed.slice(dot + 1).replace(/0+$/, "");
  intPart = intPart.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const combined = fracPart.length > 0 ? `${intPart}.${fracPart}` : intPart;
  if (combined === "0") return "0";
  return neg ? `-${combined}` : combined;
}

export function formatIuiValue(val: IuiValue): string {
  if (val === NA) return "n/a";
  if (val === null) return "";
  if (typeof val === "boolean") return val ? "true" : "false";
  if (typeof val === "number") return formatIuiNumber(val);
  if (typeof val === "string") return val.length > MAX_TEXT_CHARS ? "n/a" : val;
  return "n/a";
}

// ============================================================================
// AST types
// ============================================================================

type StaticKind = "any" | "number" | "string" | "boolean" | "null" | "list" | "pairs";

type Expr =
  | { k: "num"; v: number; line: number }
  | { k: "str"; v: string; line: number }
  | { k: "bool"; v: boolean; line: number }
  | { k: "null"; line: number }
  | { k: "id"; name: string; line: number }
  | { k: "arr"; items: Expr[]; line: number }
  | { k: "tpl"; quasis: string[]; exprs: Expr[]; line: number }
  | { k: "unary"; op: "!" | "-" | "+"; arg: Expr; line: number }
  | {
      k: "bin";
      op:
        | "||"
        | "??"
        | "&&"
        | "==="
        | "!=="
        | "<"
        | "<="
        | ">"
        | ">="
        | "+"
        | "-"
        | "*"
        | "/"
        | "%";
      left: Expr;
      right: Expr;
      line: number;
    }
  | { k: "tern"; cond: Expr; yes: Expr; no: Expr; line: number }
  | { k: "index"; obj: Expr; idx: Expr; line: number }
  | { k: "len"; obj: Expr; line: number }
  | { k: "toFixed"; obj: Expr; digits: Expr | null; line: number }
  | { k: "toLocale"; obj: Expr; line: number }
  | { k: "math"; fn: MathFnName; args: Expr[]; line: number };

type MathFnName =
  | "round"
  | "floor"
  | "ceil"
  | "abs"
  | "sqrt"
  | "pow"
  | "log2"
  | "log10"
  | "min"
  | "max";

const ALLOWED_MATH_FNS = new Set<MathFnName>([
  "round",
  "floor",
  "ceil",
  "abs",
  "sqrt",
  "pow",
  "log2",
  "log10",
  "min",
  "max",
]);

interface SetterCall {
  setter: string;
  updaterParam: string | null;
  expr: Expr;
  line: number;
}

type ActionAst =
  | { k: "setter"; setter: string; line: number }
  | { k: "arrow"; param: string | null; calls: SetterCall[]; line: number };

type DeclAst =
  | { k: "state"; name: string; setter: string; init: Expr; line: number }
  | { k: "const"; name: string; expr: Expr; line: number };

type PropAst =
  | { k: "str"; v: string; line: number }
  | { k: "expr"; expr: Expr; line: number }
  | { k: "action"; action: ActionAst; line: number };

type ChildAst =
  | { k: "text"; value: string; line: number }
  | { k: "expr"; expr: Expr; line: number }
  | { k: "el"; el: ElementAst }
  | { k: "and"; cond: Expr; el: ElementAst; line: number }
  | { k: "tern"; cond: Expr; yes: ElementAst; no: ElementAst | null; line: number };

interface ElementAst {
  id: string;
  tag: string;
  props: Record<string, PropAst>;
  children: ChildAst[];
  line: number;
}

export interface IuiDoc {
  status: IuiStatus;
  decls: DeclAst[];
  elements: ElementAst[];
  error: IuiError | null;
  warnings: string[];
}

// ============================================================================
// Internal parse control flow
// ============================================================================

class ParseErr extends Error {
  readonly code: IuiErrorCode;
  readonly line: number;
  constructor(code: IuiErrorCode, message: string, line: number) {
    super(message);
    this.code = code;
    this.line = line;
  }
}

class Incomplete extends Error {
  readonly line: number;
  constructor(line: number) {
    super("incomplete");
    this.line = line;
  }
}

// ============================================================================
// Expression & Action Lexer / Parser (strict subset of JS)
// ============================================================================

type ETokKind = "num" | "str" | "tpl" | "id" | "op" | "eof";

interface ETok {
  kind: ETokKind;
  value: string;
  numValue?: number;
  tplQuasis?: string[];
  tplExprRaw?: Array<{ text: string; line: number }>;
  line: number;
}

const MULTI_OPS = ["===", "!==", "==", "!=", "<=", ">=", "&&", "||", "??", "=>"];

function unescapeStringChar(ch: string): string {
  switch (ch) {
    case "n":
      return "\n";
    case "r":
      return "\r";
    case "t":
      return "\t";
    case "\\":
      return "\\";
    case '"':
      return '"';
    case "'":
      return "'";
    case "`":
      return "`";
    case "$":
      return "$";
    default:
      return ch;
  }
}

function scanTemplateLiteral(
  src: string,
  startIdx: number,
  startLine: number,
  closed: boolean,
): { quasis: string[]; exprs: Array<{ text: string; line: number }>; next: number; line: number } {
  const n = src.length;
  let i = startIdx + 1; // skip opening `
  let line = startLine;
  const quasis: string[] = [];
  const exprs: Array<{ text: string; line: number }> = [];
  let current = "";

  while (i < n) {
    const ch = src[i]!;
    if (ch === "\\") {
      if (i + 1 >= n) {
        if (!closed) throw new Incomplete(line);
        throw new ParseErr("unexpected-end", "unterminated template literal", startLine);
      }
      const nextCh = src[i + 1]!;
      if (nextCh === "\n") line++;
      current += unescapeStringChar(nextCh);
      i += 2;
      continue;
    }
    if (ch === "`") {
      quasis.push(current);
      return { quasis, exprs, next: i + 1, line };
    }
    if (ch === "$" && src[i + 1] === "{") {
      quasis.push(current);
      current = "";
      i += 2;
      const exprStart = i;
      const exprLine = line;
      let depth = 1;
      while (i < n && depth > 0) {
        const c = src[i]!;
        if (c === "\n") {
          line++;
          i++;
          continue;
        }
        if (c === '"' || c === "'") {
          const res = scanQuotedString(src, i, line, closed);
          i = res.next;
          line = res.line;
          continue;
        }
        if (c === "`") {
          const res = scanTemplateLiteral(src, i, line, closed);
          i = res.next;
          line = res.line;
          continue;
        }
        if (c === "/" && src[i + 1] === "/") {
          while (i < n && src[i] !== "\n") i++;
          continue;
        }
        if (c === "/" && src[i + 1] === "*") {
          const end = src.indexOf("*/", i + 2);
          if (end === -1) {
            if (!closed) throw new Incomplete(line);
            throw new ParseErr("unexpected-end", "unterminated comment", line);
          }
          line += countNewlines(src, i, end + 2);
          i = end + 2;
          continue;
        }
        if (c === "{") depth++;
        else if (c === "}") depth--;
        i++;
      }
      if (depth > 0) {
        if (!closed) throw new Incomplete(line);
        throw new ParseErr("unexpected-end", "unterminated template expression", exprLine);
      }
      exprs.push({ text: src.slice(exprStart, i - 1), line: exprLine });
      continue;
    }
    if (ch === "\n") line++;
    current += ch;
    i++;
  }
  if (!closed) throw new Incomplete(line);
  throw new ParseErr("unexpected-end", "unterminated template literal", startLine);
}

function scanQuotedString(
  src: string,
  startIdx: number,
  startLine: number,
  closed: boolean,
): { value: string; next: number; line: number } {
  const n = src.length;
  const quote = src[startIdx]!;
  let i = startIdx + 1;
  let line = startLine;
  let out = "";
  while (i < n) {
    const ch = src[i]!;
    if (ch === "\\") {
      if (i + 1 >= n) {
        if (!closed) throw new Incomplete(line);
        throw new ParseErr("unexpected-end", "unterminated string", startLine);
      }
      const nextCh = src[i + 1]!;
      if (nextCh === "\n") line++;
      out += unescapeStringChar(nextCh);
      i += 2;
      continue;
    }
    if (ch === quote) {
      return { value: out, next: i + 1, line };
    }
    if (ch === "\n") {
      throw new ParseErr("syntax", "unterminated string literal", startLine);
    }
    out += ch;
    i++;
  }
  if (!closed) throw new Incomplete(line);
  throw new ParseErr("unexpected-end", "unterminated string literal", startLine);
}

/**
 * Scan a quoted JSX prop value (`"..."` or `'...'`) per spec Section 3.4:
 * read verbatim to the matching quote (backslashes are ordinary characters,
 * newlines are allowed) and decode only HTML entities.
 */
function scanJsxPropString(
  src: string,
  startIdx: number,
  startLine: number,
  closed: boolean,
): { value: string; next: number; line: number } {
  const n = src.length;
  const quote = src[startIdx]!;
  let i = startIdx + 1;
  let line = startLine;
  while (i < n) {
    const ch = src[i]!;
    if (ch === quote) {
      return { value: decodeEntities(src.slice(startIdx + 1, i)), next: i + 1, line };
    }
    if (ch === "\n") line++;
    i++;
  }
  if (!closed) throw new Incomplete(startLine);
  throw new ParseErr("unexpected-end", "unterminated prop string", startLine);
}

function countNewlines(src: string, from: number, to: number): number {
  let count = 0;
  for (let i = from; i < to; i++) {
    if (src[i] === "\n") count++;
  }
  return count;
}

function tokenizeJs(src: string, startLine: number, closed: boolean): ETok[] {
  const tokens: ETok[] = [];
  let i = 0;
  let line = startLine;
  const n = src.length;

  while (i < n) {
    const ch = src[i]!;
    if (ch === " " || ch === "\t" || ch === "\r") {
      i++;
      continue;
    }
    if (ch === "\n") {
      line++;
      i++;
      continue;
    }
    if (ch === "/" && src[i + 1] === "/") {
      i += 2;
      while (i < n && src[i] !== "\n") i++;
      continue;
    }
    if (ch === "/" && src[i + 1] === "*") {
      const end = src.indexOf("*/", i + 2);
      if (end === -1) {
        if (!closed) throw new Incomplete(line);
        throw new ParseErr("unexpected-end", "unterminated comment", line);
      }
      line += countNewlines(src, i, end + 2);
      i = end + 2;
      continue;
    }
    if (ch === '"' || ch === "'") {
      const tokLine = line;
      const res = scanQuotedString(src, i, line, closed);
      tokens.push({ kind: "str", value: res.value, line: tokLine });
      i = res.next;
      line = res.line;
      continue;
    }
    if (ch === "`") {
      const tokLine = line;
      const res = scanTemplateLiteral(src, i, line, closed);
      tokens.push({
        kind: "tpl",
        value: "`",
        tplQuasis: res.quasis,
        tplExprRaw: res.exprs,
        line: tokLine,
      });
      i = res.next;
      line = res.line;
      continue;
    }
    if (/[0-9]/.test(ch) || (ch === "." && i + 1 < n && /[0-9]/.test(src[i + 1]!))) {
      const start = i;
      while (i < n && /[0-9]/.test(src[i]!)) i++;
      if (src[i] === "." && i + 1 < n && /[0-9]/.test(src[i + 1]!)) {
        i++;
        while (i < n && /[0-9]/.test(src[i]!)) i++;
      }
      if ((src[i] === "e" || src[i] === "E") && i + 1 < n) {
        let j = i + 1;
        if (src[j] === "+" || src[j] === "-") j++;
        if (j < n && /[0-9]/.test(src[j]!)) {
          i = j;
          while (i < n && /[0-9]/.test(src[i]!)) i++;
        }
      }
      const raw = src.slice(start, i);
      const num = Number(raw);
      if (!Number.isFinite(num)) {
        throw new ParseErr("syntax", `invalid number "${raw}"`, line);
      }
      tokens.push({ kind: "num", value: raw, numValue: num, line });
      continue;
    }
    if (/[A-Za-z_$]/.test(ch)) {
      const start = i;
      while (i < n && /[A-Za-z0-9_$]/.test(src[i]!)) i++;
      tokens.push({ kind: "id", value: src.slice(start, i), line });
      continue;
    }
    const multi = MULTI_OPS.find((op) => src.startsWith(op, i));
    if (multi) {
      tokens.push({ kind: "op", value: multi, line });
      i += multi.length;
      continue;
    }
    tokens.push({ kind: "op", value: ch, line });
    i++;
  }

  tokens.push({ kind: "eof", value: "", line });
  return tokens;
}

class ExprParser {
  private readonly tokens: ETok[];
  private pos = 0;
  private depth = 0;
  private ops = 0;

  constructor(tokens: ETok[]) {
    this.tokens = tokens;
  }

  peek(offset = 0): ETok {
    return this.tokens[this.pos + offset] ?? this.tokens[this.tokens.length - 1]!;
  }

  next(): ETok {
    const t = this.peek();
    if (t.kind !== "eof") this.pos++;
    return t;
  }

  expectOp(op: string): ETok {
    const t = this.next();
    if (t.kind !== "op" || t.value !== op) {
      throw new ParseErr("syntax", `expected "${op}"`, t.line);
    }
    return t;
  }

  expectId(): ETok {
    const t = this.next();
    if (t.kind !== "id") {
      throw new ParseErr("syntax", `expected identifier`, t.line);
    }
    return t;
  }

  private enterDepth(line: number): void {
    this.depth++;
    if (this.depth > MAX_EXPR_DEPTH) {
      throw new ParseErr("too-large", "expression nesting exceeds limit", line);
    }
  }

  private leaveDepth(): void {
    this.depth--;
  }

  /** A chain (`1 + 1 + ...`, `a[0][0]...`) has no nesting in the source, but one level per link in the AST. */
  private countOp(line: number): void {
    this.ops++;
    if (this.ops > MAX_EXPR_OPS) {
      throw new ParseErr("too-large", "expression has too many operators", line);
    }
  }

  parseFullExpr(): Expr {
    const expr = this.parseTernary();
    const rest = this.peek();
    if (rest.kind !== "eof") {
      throw new ParseErr("syntax", `unexpected token "${rest.value}"`, rest.line);
    }
    return expr;
  }

  parseTernary(): Expr {
    const line = this.peek().line;
    this.enterDepth(line);
    try {
      const cond = this.parseOr();
      if (this.peek().kind === "op" && this.peek().value === "?") {
        const q = this.next();
        const yes = this.parseTernary();
        this.expectOp(":");
        const no = this.parseTernary();
        return { k: "tern", cond, yes, no, line: q.line };
      }
      return cond;
    } finally {
      this.leaveDepth();
    }
  }

  private parseOr(): Expr {
    let left = this.parseAnd();
    while (this.peek().kind === "op" && (this.peek().value === "||" || this.peek().value === "??")) {
      const opTok = this.next();
      this.countOp(opTok.line);
      const right = this.parseAnd();
      left = { k: "bin", op: opTok.value as "||" | "??", left, right, line: opTok.line };
    }
    return left;
  }

  private parseAnd(): Expr {
    let left = this.parseEquality();
    while (this.peek().kind === "op" && this.peek().value === "&&") {
      const opTok = this.next();
      this.countOp(opTok.line);
      const right = this.parseEquality();
      left = { k: "bin", op: "&&", left, right, line: opTok.line };
    }
    return left;
  }

  private parseEquality(): Expr {
    let left = this.parseComparison();
    while (
      this.peek().kind === "op" &&
      (this.peek().value === "==" ||
        this.peek().value === "===" ||
        this.peek().value === "!=" ||
        this.peek().value === "!==")
    ) {
      const opTok = this.next();
      this.countOp(opTok.line);
      const op = opTok.value === "==" || opTok.value === "===" ? "===" : "!==";
      const right = this.parseComparison();
      left = { k: "bin", op, left, right, line: opTok.line };
    }
    return left;
  }

  private parseComparison(): Expr {
    let left = this.parseAdditive();
    while (
      this.peek().kind === "op" &&
      (this.peek().value === "<" ||
        this.peek().value === "<=" ||
        this.peek().value === ">" ||
        this.peek().value === ">=")
    ) {
      const opTok = this.next();
      this.countOp(opTok.line);
      const right = this.parseAdditive();
      left = {
        k: "bin",
        op: opTok.value as "<" | "<=" | ">" | ">=",
        left,
        right,
        line: opTok.line,
      };
    }
    return left;
  }

  private parseAdditive(): Expr {
    let left = this.parseMultiplicative();
    while (this.peek().kind === "op" && (this.peek().value === "+" || this.peek().value === "-")) {
      const opTok = this.next();
      this.countOp(opTok.line);
      const right = this.parseMultiplicative();
      left = { k: "bin", op: opTok.value as "+" | "-", left, right, line: opTok.line };
    }
    return left;
  }

  private parseMultiplicative(): Expr {
    let left = this.parseUnary();
    while (
      this.peek().kind === "op" &&
      (this.peek().value === "*" || this.peek().value === "/" || this.peek().value === "%")
    ) {
      const opTok = this.next();
      this.countOp(opTok.line);
      const right = this.parseUnary();
      left = { k: "bin", op: opTok.value as "*" | "/" | "%", left, right, line: opTok.line };
    }
    return left;
  }

  private parseUnary(): Expr {
    const t = this.peek();
    if (t.kind === "op" && (t.value === "!" || t.value === "-" || t.value === "+")) {
      this.next();
      this.enterDepth(t.line);
      try {
        return { k: "unary", op: t.value as "!" | "-" | "+", arg: this.parseUnary(), line: t.line };
      } finally {
        this.leaveDepth();
      }
    }
    return this.parsePostfix();
  }

  private parsePostfix(): Expr {
    // Handle `Math.<fn>(args)`
    if (
      this.peek().kind === "id" &&
      this.peek().value === "Math" &&
      this.peek(1).kind === "op" &&
      this.peek(1).value === "."
    ) {
      const mathTok = this.next();
      this.next(); // '.'
      const fnTok = this.expectId();
      if (!ALLOWED_MATH_FNS.has(fnTok.value as MathFnName)) {
        throw new ParseErr("unsupported", `Math.${fnTok.value} is not supported`, fnTok.line);
      }
      this.expectOp("(");
      const args: Expr[] = [];
      if (!(this.peek().kind === "op" && this.peek().value === ")")) {
        args.push(this.parseTernary());
        while (this.peek().kind === "op" && this.peek().value === ",") {
          this.next();
          if (this.peek().kind === "op" && this.peek().value === ")") break;
          args.push(this.parseTernary());
        }
      }
      this.expectOp(")");
      const expr: Expr = { k: "math", fn: fnTok.value as MathFnName, args, line: mathTok.line };
      return this.parsePostfixRest(expr);
    }

    const base = this.parsePrimary();
    return this.parsePostfixRest(base);
  }

  private parsePostfixRest(target: Expr): Expr {
    let expr = target;
    while (true) {
      const t = this.peek();
      if (t.kind === "op" && t.value === "[") {
        this.next();
        this.countOp(t.line);
        const idx = this.parseTernary();
        this.expectOp("]");
        expr = { k: "index", obj: expr, idx, line: t.line };
      } else if (t.kind === "op" && t.value === ".") {
        this.next();
        this.countOp(t.line);
        const prop = this.expectId();
        if (prop.value === "length") {
          expr = { k: "len", obj: expr, line: prop.line };
        } else if (prop.value === "toFixed") {
          this.expectOp("(");
          let digits: Expr | null = null;
          if (!(this.peek().kind === "op" && this.peek().value === ")")) {
            digits = this.parseTernary();
          }
          this.expectOp(")");
          expr = { k: "toFixed", obj: expr, digits, line: prop.line };
        } else if (prop.value === "toLocaleString") {
          this.expectOp("(");
          this.expectOp(")");
          expr = { k: "toLocale", obj: expr, line: prop.line };
        } else {
          throw new ParseErr("unsupported", `".${prop.value}" is not supported`, prop.line);
        }
      } else if (t.kind === "op" && t.value === "(") {
        const name = expr.k === "id" ? expr.name : "function call";
        throw new ParseErr("unsupported", `"${name}()" is not supported`, t.line);
      } else {
        break;
      }
    }
    return expr;
  }

  private parsePrimary(): Expr {
    const t = this.peek();
    if (t.kind === "num") {
      this.next();
      return { k: "num", v: t.numValue!, line: t.line };
    }
    if (t.kind === "str") {
      this.next();
      return { k: "str", v: t.value, line: t.line };
    }
    if (t.kind === "tpl") {
      this.next();
      const quasis = t.tplQuasis ?? [""];
      const exprs = (t.tplExprRaw ?? []).map((item) => {
        const subToks = tokenizeJs(item.text, item.line, true);
        const sub = new ExprParser(subToks);
        sub.depth = this.depth;
        sub.ops = this.ops;
        const expr = sub.parseFullExpr();
        this.ops = sub.ops;
        return expr;
      });
      return { k: "tpl", quasis, exprs, line: t.line };
    }
    if (t.kind === "id") {
      this.next();
      if (t.value === "true") return { k: "bool", v: true, line: t.line };
      if (t.value === "false") return { k: "bool", v: false, line: t.line };
      if (t.value === "null") return { k: "null", line: t.line };
      if (t.value === "function" || t.value === "new" || t.value === "typeof") {
        throw new ParseErr("unsupported", `"${t.value}" is not supported`, t.line);
      }
      // Bare function call like `round(n)` or `fetch(...)` -> `unsupported` (checked in parsePostfixRest)
      return { k: "id", name: t.value, line: t.line };
    }
    if (t.kind === "op" && t.value === "(") {
      this.next();
      const inner = this.parseTernary();
      this.expectOp(")");
      return inner;
    }
    if (t.kind === "op" && t.value === "[") {
      this.next();
      const items: Expr[] = [];
      if (!(this.peek().kind === "op" && this.peek().value === "]")) {
        items.push(this.parseTernary());
        while (this.peek().kind === "op" && this.peek().value === ",") {
          this.next();
          if (this.peek().kind === "op" && this.peek().value === "]") break;
          items.push(this.parseTernary());
        }
      }
      this.expectOp("]");
      return { k: "arr", items, line: t.line };
    }
    if (t.kind === "op" && t.value === "{") {
      throw new ParseErr("unsupported", "object literals are not supported", t.line);
    }
    throw new ParseErr("syntax", `unexpected token "${t.value || "end"}"`, t.line);
  }
}

function parseExprString(raw: string, startLine: number): Expr {
  const toks = tokenizeJs(raw, startLine, true);
  if (toks.length === 1 && toks[0]!.kind === "eof") {
    throw new ParseErr("syntax", "empty expression", startLine);
  }
  return new ExprParser(toks).parseFullExpr();
}

function parseActionString(raw: string, startLine: number): ActionAst {
  const toks = tokenizeJs(raw, startLine, true);
  const p = new ExprParser(toks);

  // Bare setter: `setN`
  if (p.peek().kind === "id" && p.peek(1).kind === "eof") {
    const id = p.next();
    return { k: "setter", setter: id.value, line: id.line };
  }

  // Arrow: `params => call` or `params => { call; ... }`
  const arrowLine = p.peek().line;
  let param: string | null = null;
  if (p.peek().kind === "id" && p.peek(1).kind === "op" && p.peek(1).value === "=>") {
    param = p.next().value;
    p.next(); // =>
  } else if (p.peek().kind === "op" && p.peek().value === "(") {
    p.next(); // (
    if (p.peek().kind === "id") {
      param = p.next().value;
    }
    p.expectOp(")");
    p.expectOp("=>");
  } else {
    throw new ParseErr("bad-prop", "expected an event handler or setter", arrowLine);
  }

  const parseOneCall = (): SetterCall => {
    const setterTok = p.expectId();
    p.expectOp("(");
    let updaterParam: string | null = null;
    // Check `p => expr` or `(p) => expr`
    if (p.peek().kind === "id" && p.peek(1).kind === "op" && p.peek(1).value === "=>") {
      updaterParam = p.next().value;
      p.next();
    } else if (
      p.peek().kind === "op" &&
      p.peek().value === "(" &&
      p.peek(1).kind === "id" &&
      p.peek(2).kind === "op" &&
      p.peek(2).value === ")" &&
      p.peek(3).kind === "op" &&
      p.peek(3).value === "=>"
    ) {
      p.next(); // (
      updaterParam = p.next().value;
      p.next(); // )
      p.next(); // =>
    }
    const expr = p.parseTernary();
    p.expectOp(")");
    return { setter: setterTok.value, updaterParam, expr, line: setterTok.line };
  };

  const calls: SetterCall[] = [];
  if (p.peek().kind === "op" && p.peek().value === "{") {
    p.next();
    while (!(p.peek().kind === "op" && p.peek().value === "}")) {
      if (p.peek().kind === "op" && p.peek().value === ";") {
        p.next();
        continue;
      }
      if (p.peek().kind === "eof") {
        throw new ParseErr("syntax", "unterminated action block", arrowLine);
      }
      calls.push(parseOneCall());
      if (p.peek().kind === "op" && p.peek().value === ";") {
        p.next();
      }
    }
    p.expectOp("}");
    if (calls.length === 0) {
      throw new ParseErr("bad-prop", "action block has no setter call", arrowLine);
    }
  } else {
    calls.push(parseOneCall());
  }

  if (p.peek().kind !== "eof") {
    throw new ParseErr("syntax", `unexpected token "${p.peek().value}" in action`, p.peek().line);
  }
  return { k: "arrow", param, calls, line: arrowLine };
}

// ============================================================================
// Block Parser & Static Checker (Streaming-safe, P1 / P2 / P3)
// ============================================================================

const HTML_ENTITIES: Record<string, string> = {
  "&lt;": "<",
  "&gt;": ">",
  "&amp;": "&",
  "&quot;": '"',
  "&apos;": "'",
  "&#39;": "'",
  "&nbsp;": "\u00a0",
};

function decodeEntities(text: string): string {
  return text.replace(/&(lt|gt|amp|quot|apos|#39|nbsp);/g, (m) => HTML_ENTITIES[m] ?? m);
}

function normalizeJsxText(raw: string): string {
  const lines = raw.split(/\r?\n/);
  const parts: string[] = [];
  for (let idx = 0; idx < lines.length; idx++) {
    let line = lines[idx]!;
    if (idx > 0) line = line.replace(/^[ \t]+/, "");
    if (idx < lines.length - 1) line = line.replace(/[ \t]+$/, "");
    if (line.length > 0) parts.push(line);
  }
  return decodeEntities(parts.join(" "));
}

/** Only spaces and tabs: JSX keeps them; blank text with a line break it drops. */
function isJsxSpace(raw: string): boolean {
  return /^[ \t]+$/.test(raw);
}

interface ScopeEntry {
  kind: "state" | "const" | "setter";
  type: StaticKind;
  listLen?: number;
}

class BlockParser {
  private readonly src: string;
  private readonly closed: boolean;
  private pos = 0;
  private line = 1;

  readonly decls: DeclAst[] = [];
  readonly elements: ElementAst[] = [];
  readonly warnings: string[] = [];
  private readonly scope = new Map<string, ScopeEntry>();
  private elementCount = 0;
  private hitIncomplete = false;

  constructor(src: string, closed: boolean) {
    this.src = src;
    this.closed = closed;
  }

  parse(): IuiDoc {
    if (this.src.length > MAX_SOURCE_CHARS) {
      return {
        status: "error",
        decls: [],
        elements: [],
        error: {
          code: "too-large",
          message: `source exceeds ${MAX_SOURCE_CHARS} characters`,
          line: 1,
        },
        warnings: [],
      };
    }

    try {
      this.parseDecls();
      this.parseTopElements();
    } catch (err) {
      if (err instanceof Incomplete) {
        if (this.closed) {
          return {
            status: "error",
            decls: this.decls,
            elements: this.elements,
            error: { code: "unexpected-end", message: "unexpected end of block", line: err.line },
            warnings: this.warnings,
          };
        }
        this.hitIncomplete = true;
      } else if (err instanceof ParseErr) {
        return {
          status: "error",
          decls: this.decls,
          elements: this.elements,
          error: { code: err.code, message: err.message, line: err.line },
          warnings: this.warnings,
        };
      } else {
        throw err;
      }
    }

    if (this.closed && this.elements.length === 0) {
      return {
        status: "error",
        decls: this.decls,
        elements: [],
        error: { code: "empty", message: "block has no elements", line: 1 },
        warnings: this.warnings,
      };
    }

    const status: IuiStatus = this.closed && !this.hitIncomplete ? "ready" : "streaming";
    return {
      status,
      decls: this.decls,
      elements: this.elements,
      error: null,
      warnings: this.warnings,
    };
  }

  private skipWsAndComments(): void {
    const s = this.src;
    const n = s.length;
    while (this.pos < n) {
      const ch = s[this.pos]!;
      if (ch === " " || ch === "\t" || ch === "\r") {
        this.pos++;
        continue;
      }
      if (ch === "\n") {
        this.line++;
        this.pos++;
        continue;
      }
      if (ch === "/") {
        if (this.pos + 1 >= n) {
          if (!this.closed) throw new Incomplete(this.line);
          return;
        }
        if (s[this.pos + 1] === "/") {
          this.pos += 2;
          while (this.pos < n && s[this.pos] !== "\n") this.pos++;
          if (this.pos >= n && !this.closed) throw new Incomplete(this.line);
          continue;
        }
        if (s[this.pos + 1] === "*") {
          const end = s.indexOf("*/", this.pos + 2);
          if (end === -1) {
            if (!this.closed) throw new Incomplete(this.line);
            throw new ParseErr("unexpected-end", "unterminated comment", this.line);
          }
          this.line += countNewlines(s, this.pos, end + 2);
          this.pos = end + 2;
          continue;
        }
      }
      break;
    }
  }

  private parseDecls(): void {
    const s = this.src;
    const n = s.length;

    while (true) {
      this.skipWsAndComments();
      if (this.pos >= n) return;
      if (s[this.pos] === "<") return; // Start of JSX elements

      const startLine = this.line;
      const startPos = this.pos;

      // Scan keyword
      if (!/[A-Za-z_$]/.test(s[this.pos]!)) {
        throw new ParseErr("unsupported", `unexpected "${s[this.pos]}" before elements`, startLine);
      }
      let kwEnd = this.pos;
      while (kwEnd < n && /[A-Za-z0-9_$]/.test(s[kwEnd]!)) kwEnd++;
      const kw = s.slice(this.pos, kwEnd);

      // While streaming, wait if `kw` is a prefix of "const" or "let" right at EOF.
      if (
        !this.closed &&
        kwEnd === n &&
        ("const".startsWith(kw) || "let".startsWith(kw))
      ) {
        throw new Incomplete(startLine);
      }

      if (kw !== "const" && kw !== "let") {
        throw new ParseErr("unsupported", `"${kw}" is not supported`, startLine);
      }

      // Scan declaration until `;` or `\n` at bracket depth 0 (or EOF when closed).
      let i = kwEnd;
      let scanLine = startLine;
      let depth = 0;
      let ended = false;
      let declEnd = n;
      let nextPos = n;
      let nextLine = scanLine;

      while (i < n) {
        const ch = s[i]!;
        if (ch === '"' || ch === "'") {
          const res = scanQuotedString(s, i, scanLine, this.closed);
          i = res.next;
          scanLine = res.line;
          continue;
        }
        if (ch === "`") {
          const res = scanTemplateLiteral(s, i, scanLine, this.closed);
          i = res.next;
          scanLine = res.line;
          continue;
        }
        if (ch === "/" && i + 1 >= n) {
          if (!this.closed) throw new Incomplete(scanLine);
          i++;
          continue;
        }
        if (ch === "/" && s[i + 1] === "/") {
          const nl = s.indexOf("\n", i + 2);
          if (nl === -1) {
            if (!this.closed) throw new Incomplete(scanLine);
            declEnd = i;
            nextPos = n;
            nextLine = scanLine;
            ended = true;
            break;
          }
          if (depth === 0) {
            declEnd = i;
            nextPos = nl + 1;
            nextLine = scanLine + 1;
            ended = true;
            break;
          }
          i = nl + 1;
          scanLine++;
          continue;
        }
        if (ch === "/" && s[i + 1] === "*") {
          const end = s.indexOf("*/", i + 2);
          if (end === -1) {
            if (!this.closed) throw new Incomplete(scanLine);
            throw new ParseErr("unexpected-end", "unterminated comment", scanLine);
          }
          scanLine += countNewlines(s, i, end + 2);
          i = end + 2;
          continue;
        }
        if (ch === "(" || ch === "[" || ch === "{") {
          depth++;
          i++;
          continue;
        }
        if (ch === ")" || ch === "]" || ch === "}") {
          if (depth > 0) depth--;
          i++;
          continue;
        }
        if (depth === 0 && (ch === ";" || ch === "\n")) {
          declEnd = i;
          nextPos = i + 1;
          nextLine = ch === "\n" ? scanLine + 1 : scanLine;
          ended = true;
          break;
        }
        if (ch === "\n") scanLine++;
        i++;
      }

      if (!ended) {
        if (!this.closed) throw new Incomplete(scanLine);
        if (depth > 0) {
          throw new ParseErr("unexpected-end", "unterminated declaration", startLine);
        }
        declEnd = n;
        nextPos = n;
        nextLine = scanLine;
      }

      const declSource = s.slice(startPos, declEnd);
      this.pos = nextPos;
      this.line = nextLine;

      if (this.decls.length >= MAX_DECLS) {
        throw new ParseErr("too-large", `more than ${MAX_DECLS} declarations`, startLine);
      }

      const decl = this.parseSingleDecl(declSource, startLine);
      this.checkAndRegisterDecl(decl);
      this.decls.push(decl);
    }
  }

  private parseSingleDecl(declSource: string, startLine: number): DeclAst {
    const toks = tokenizeJs(declSource, startLine, true);
    const p = new ExprParser(toks);
    p.next(); // const | let

    if (p.peek().kind === "op" && p.peek().value === "[") {
      // State declaration: `const [name, setter] = [React.]useState(expr)`
      p.next();
      const nameTok = p.expectId();
      p.expectOp(",");
      const setterTok = p.expectId();
      p.expectOp("]");
      p.expectOp("=");
      if (p.peek().kind === "id" && p.peek().value === "React") {
        p.next();
        p.expectOp(".");
      }
      const hook = p.expectId();
      if (hook.value !== "useState") {
        throw new ParseErr("unsupported", `hook "${hook.value}" is not supported`, hook.line);
      }
      p.expectOp("(");
      const init = p.parseTernary();
      p.expectOp(")");
      if (p.peek().kind !== "eof") {
        throw new ParseErr("syntax", `unexpected token "${p.peek().value}"`, p.peek().line);
      }
      return { k: "state", name: nameTok.value, setter: setterTok.value, init, line: startLine };
    }

    // Derived const: `const name = expr`
    const nameTok = p.expectId();
    p.expectOp("=");
    const expr = p.parseFullExpr();
    return { k: "const", name: nameTok.value, expr, line: startLine };
  }

  private checkAndRegisterDecl(decl: DeclAst): void {
    if (decl.k === "state") {
      if (this.scope.has(decl.name)) {
        throw new ParseErr("duplicate-name", `duplicate name "${decl.name}"`, decl.line);
      }
      if (decl.setter === decl.name || this.scope.has(decl.setter)) {
        throw new ParseErr("duplicate-name", `duplicate name "${decl.setter}"`, decl.line);
      }
      const initType = this.checkExpr(decl.init, new Set(), true);
      const listLen = decl.init.k === "arr" ? decl.init.items.length : undefined;
      this.scope.set(decl.name, { kind: "state", type: initType, listLen });
      this.scope.set(decl.setter, { kind: "setter", type: "any" });
    } else {
      if (this.scope.has(decl.name)) {
        throw new ParseErr("duplicate-name", `duplicate name "${decl.name}"`, decl.line);
      }
      const exprType = this.checkExpr(decl.expr, new Set(), false);
      const listLen = decl.expr.k === "arr" ? decl.expr.items.length : undefined;
      this.scope.set(decl.name, { kind: "const", type: exprType, listLen });
    }
  }

  private parseTopElements(): void {
    const s = this.src;
    const n = s.length;
    while (true) {
      this.skipWsAndComments();
      if (this.pos >= n) return;
      if (s[this.pos] !== "<") {
        // Late declaration or trailing non-JSX token
        let kwEnd = this.pos;
        while (kwEnd < n && /[A-Za-z0-9_$]/.test(s[kwEnd]!)) kwEnd++;
        const word = s.slice(this.pos, kwEnd) || s[this.pos]!;
        throw new ParseErr(
          "unsupported",
          `unexpected "${word}" after elements (declarations must come first)`,
          this.line,
        );
      }
      const idx = this.elements.length;
      const el = this.parseElement(String(idx), null, 1);
      this.elements.push(el);
      if (this.hitIncomplete) return;
    }
  }

  private parseElement(
    id: string,
    parent: { tag: string; spec: CatalogComponentSpec; tableCols?: number } | null,
    depth: number,
  ): ElementAst {
    const s = this.src;
    const n = s.length;
    const tagLine = this.line;

    if (depth > MAX_ELEMENT_DEPTH) {
      throw new ParseErr("too-large", `nesting exceeds ${MAX_ELEMENT_DEPTH} levels`, tagLine);
    }

    // Consume '<'
    this.pos++;
    if (this.pos >= n) throw new Incomplete(this.line);

    // Fragment `<>`
    if (s[this.pos] === ">") {
      throw new ParseErr("unsupported", "JSX fragments are not supported", tagLine);
    }
    // Stray closing tag `</...>`
    if (s[this.pos] === "/") {
      throw new ParseErr("syntax", "unexpected closing tag", tagLine);
    }

    // Tag name
    const nameStart = this.pos;
    if (!/[A-Za-z_$]/.test(s[this.pos]!)) {
      throw new ParseErr("syntax", `invalid tag start "${s[this.pos]}"`, tagLine);
    }
    while (this.pos < n && /[A-Za-z0-9_$-]/.test(s[this.pos]!)) this.pos++;
    if (this.pos >= n) throw new Incomplete(this.line);
    const tag = s.slice(nameStart, this.pos);

    // Parse props until `>` or `/>`
    const rawProps: Array<{ name: string; value: PropAst; line: number }> = [];
    const seenProps = new Set<string>();
    let selfClosing = false;

    while (true) {
      this.skipWsAndComments();
      if (this.pos >= n) throw new Incomplete(this.line);

      if (s[this.pos] === "/" && this.pos + 1 >= n) {
        throw new Incomplete(this.line);
      }
      if (s[this.pos] === "/" && s[this.pos + 1] === ">") {
        selfClosing = true;
        this.pos += 2;
        break;
      }
      if (s[this.pos] === ">") {
        this.pos += 1;
        break;
      }

      const propLine = this.line;
      if (!/[A-Za-z_$]/.test(s[this.pos]!)) {
        throw new ParseErr("syntax", `unexpected "${s[this.pos]}" in <${tag}>`, propLine);
      }
      const pStart = this.pos;
      while (this.pos < n && /[A-Za-z0-9_$-]/.test(s[this.pos]!)) this.pos++;
      if (this.pos >= n) throw new Incomplete(this.line);
      const propName = s.slice(pStart, this.pos);

      this.skipWsAndComments();
      if (this.pos >= n) throw new Incomplete(this.line);

      if (seenProps.has(propName)) {
        throw new ParseErr("syntax", `duplicate prop "${propName}" on <${tag}>`, propLine);
      }
      seenProps.add(propName);

      if (s[this.pos] !== "=") {
        // Boolean shorthand prop `<Tag foo />`
        rawProps.push({
          name: propName,
          value: { k: "expr", expr: { k: "bool", v: true, line: propLine }, line: propLine },
          line: propLine,
        });
        continue;
      }
      this.pos++; // skip '='
      this.skipWsAndComments();
      if (this.pos >= n) throw new Incomplete(this.line);

      const ch = s[this.pos]!;
      if (ch === '"' || ch === "'") {
        const res = scanJsxPropString(s, this.pos, this.line, this.closed);
        this.pos = res.next;
        this.line = res.line;
        rawProps.push({
          name: propName,
          value: { k: "str", v: res.value, line: propLine },
          line: propLine,
        });
      } else if (ch === "{") {
        const brace = this.scanBracedContent();
        rawProps.push({
          name: propName,
          value: this.parsePropBrace(tag, propName, brace.content, brace.line),
          line: propLine,
        });
      } else {
        throw new ParseErr("syntax", `expected prop value for "${propName}"`, propLine);
      }
    }

    // Start tag is complete! Now statically check component, parent, and props.
    this.elementCount++;
    if (this.elementCount > MAX_ELEMENTS) {
      throw new ParseErr("too-large", `more than ${MAX_ELEMENTS} elements`, tagLine);
    }

    const spec = getComponentSpec(tag);
    if (!spec) {
      throw new ParseErr("unknown-component", `unknown component "${tag}"`, tagLine);
    }

    // Parent / child rules
    if (spec.parent) {
      if (!parent || parent.tag !== spec.parent) {
        throw new ParseErr("bad-child", `<${tag}> must be inside <${spec.parent}>`, tagLine);
      }
    }
    if (parent) {
      const allowed = parent.spec.children;
      if (allowed === "none" || allowed === "text") {
        throw new ParseErr("bad-child", `<${parent.tag}> cannot contain <${tag}>`, tagLine);
      }
      if (Array.isArray(allowed) && !allowed.includes(tag)) {
        throw new ParseErr("bad-child", `<${parent.tag}> cannot contain <${tag}>`, tagLine);
      }
    }

    // Validate props against catalog
    const props: Record<string, PropAst> = Object.create(null);
    let tableCols: number | undefined;

    for (const rp of rawProps) {
      const pSpec = getPropSpec(spec, rp.name);
      if (!pSpec) {
        this.warnings.push(`unknown-prop ${tag}.${rp.name}`);
        continue;
      }
      const checked = this.checkProp(tag, rp.name, pSpec, rp.value, parent?.tableCols);
      if (checked !== null) {
        props[rp.name] = checked;
        if (tag === "Table" && rp.name === "columns" && checked.k === "expr") {
          tableCols = this.staticListLength(checked.expr);
        }
      }
    }

    for (const [pName, pSpec] of Object.entries(spec.props)) {
      if (pSpec.required && !Object.prototype.hasOwnProperty.call(props, pName)) {
        throw new ParseErr("missing-prop", `missing required prop "${pName}" on <${tag}>`, tagLine);
      }
    }

    const element: ElementAst = { id, tag, props, children: [], line: tagLine };
    if (selfClosing) return element;

    // Parse children until `</tag>` (or auto-close on Incomplete when !closed)
    const parentCtx = { tag, spec, tableCols };
    try {
      this.parseChildren(element, parentCtx, depth);
    } catch (err) {
      if (err instanceof Incomplete && !this.closed) {
        // Auto-close this open element for now and signal outer elements to auto-close too.
        this.hitIncomplete = true;
        return element;
      }
      throw err;
    }
    return element;
  }

  private parseChildren(
    element: ElementAst,
    parentCtx: { tag: string; spec: CatalogComponentSpec; tableCols?: number },
    depth: number,
  ): void {
    const s = this.src;
    const n = s.length;
    const allowed = parentCtx.spec.children;
    const allowsValues = allowed !== "none" && !Array.isArray(allowed);
    let astSlot = 0;

    while (true) {
      if (this.pos >= n) {
        throw new Incomplete(this.line);
      }

      const ch = s[this.pos]!;
      // Closing tag `</Name>`
      if (ch === "<" && this.pos + 1 < n && s[this.pos + 1] === "/") {
        const closeLine = this.line;
        this.pos += 2;
        while (this.pos < n && /[ \t\r\n]/.test(s[this.pos]!)) {
          if (s[this.pos] === "\n") this.line++;
          this.pos++;
        }
        const cStart = this.pos;
        while (this.pos < n && /[A-Za-z0-9_$-]/.test(s[this.pos]!)) this.pos++;
        const closeName = s.slice(cStart, this.pos);
        while (this.pos < n && /[ \t\r\n]/.test(s[this.pos]!)) {
          if (s[this.pos] === "\n") this.line++;
          this.pos++;
        }
        if (this.pos >= n) throw new Incomplete(closeLine);
        if (s[this.pos] !== ">") {
          throw new ParseErr("syntax", `expected ">" in </${closeName}>`, closeLine);
        }
        this.pos++;
        if (closeName !== element.tag) {
          throw new ParseErr(
            "syntax",
            `mismatched closing tag </${closeName}> for <${element.tag}>`,
            closeLine,
          );
        }
        return;
      }

      // Opening tag or fragment (`<` followed by non-text char)
      if (ch === "<") {
        if (this.pos + 1 >= n) throw new Incomplete(this.line);
        const nextCh = s[this.pos + 1]!;
        if (!isTextLessThanFollower(nextCh)) {
          const childId = `${element.id}.${astSlot++}`;
          const childEl = this.parseElement(childId, parentCtx, depth + 1);
          element.children.push({ k: "el", el: childEl });
          if (this.hitIncomplete) return;
          continue;
        }
      }

      // Braced child `{ ... }`
      if (ch === "{") {
        const childSlot = astSlot++;
        const child = this.parseBracedChild(`${element.id}.${childSlot}`, parentCtx, depth);
        if (child !== null) {
          element.children.push(child);
        }
        if (this.hitIncomplete) return;
        continue;
      }

      // Text run until next tag `<` or `{`
      const textStart = this.pos;
      const textLine = this.line;
      let hitTrailingLt = false;
      while (this.pos < n) {
        const c = s[this.pos]!;
        if (c === "{") break;
        if (c === "<") {
          if (this.pos + 1 >= n) {
            // Trailing `<` at EOF while streaming: emit text before `<`, then wait.
            if (!this.closed) {
              hitTrailingLt = true;
              break;
            }
            // When closed, `<` at EOF is an incomplete tag -> break to handle as tag/EOF.
            break;
          }
          if (!isTextLessThanFollower(s[this.pos + 1]!)) break;
        }
        if (c === "\n") this.line++;
        this.pos++;
      }

      const rawText = s.slice(textStart, this.pos);
      const trimmedOnly = rawText.trim();
      if (trimmedOnly.length > 0) {
        if (allowed === "none" || Array.isArray(allowed)) {
          throw new ParseErr("bad-child", `<${element.tag}> cannot contain text`, textLine);
        }
        element.children.push({ k: "text", value: normalizeJsxText(rawText), line: textLine });
      } else if (
        isJsxSpace(rawText) &&
        allowsValues &&
        element.children.at(-1)?.k === "expr" &&
        s[this.pos] === "{"
      ) {
        // `{n} {unit}`: JSX keeps a space between two values of one line. Without it, `{5} {3}`
        // would show 53.
        element.children.push({ k: "text", value: rawText, line: textLine });
      }
      if (hitTrailingLt) {
        throw new Incomplete(this.line);
      }
    }
  }

  /**
   * Parse `{ ... }` inside an element.
   * Supports:
   * - `{}` / `{/* comment *\/}` (empty)
   * - `{cond && [(]<El>...</El>[)]}` (parses `<El>` in place via `parseElement`)
   * - `{cond ? [(]<A>...</A>[)] : (null | [(]<B>...</B>[)])}` (parses `<A>`/`<B>` in place via `parseElement`)
   * - `{expr}` (waits for `}` when streaming)
   */
  private parseBracedChild(
    childId: string,
    parentCtx: { tag: string; spec: CatalogComponentSpec; tableCols?: number },
    depth: number,
  ): ChildAst | null {
    const s = this.src;
    const n = s.length;
    const braceLine = this.line;
    this.pos++; // skip '{'

    const probe = this.findConditionalJsx(braceLine);
    if (probe !== null) {
      const condExpr = parseExprString(probe.condText, braceLine);
      this.checkExpr(condExpr, new Set(), false);
      this.pos = probe.elemPos;
      this.line = probe.elemLine;

      if (probe.kind === "and") {
        const el = this.parseElement(childId, parentCtx, depth + 1);
        if (this.hitIncomplete) {
          return { k: "and", cond: condExpr, el, line: braceLine };
        }
        this.consumeConditionalClosing(probe.hasParen);
        return { k: "and", cond: condExpr, el, line: braceLine };
      }

      // Ternary JSX: `{cond ? [(]<Yes>[)] : (null | [(]<No>[)])}`
      const yesEl = this.parseElement(childId, parentCtx, depth + 1);
      if (this.hitIncomplete) {
        return { k: "tern", cond: condExpr, yes: yesEl, no: null, line: braceLine };
      }
      const partialYes = (): ChildAst => {
        this.hitIncomplete = true;
        return { k: "tern", cond: condExpr, yes: yesEl, no: null, line: braceLine };
      };

      if (!this.skipWsStreaming()) return partialYes();
      if (probe.hasParen) {
        if (this.pos >= n) {
          if (!this.closed) return partialYes();
          throw new Incomplete(this.line);
        }
        if (s[this.pos] !== ")") {
          throw new ParseErr("syntax", 'expected ")" after ternary branch', this.line);
        }
        this.pos++;
        if (!this.skipWsStreaming()) return partialYes();
      }

      if (this.pos >= n) {
        if (!this.closed) return partialYes();
        throw new Incomplete(this.line);
      }
      if (s[this.pos] !== ":") {
        throw new ParseErr("syntax", 'expected ":" in ternary expression', this.line);
      }
      this.pos++;

      if (!this.skipWsStreaming()) return partialYes();
      if (this.pos >= n) {
        if (!this.closed) return partialYes();
        throw new Incomplete(this.line);
      }

      let noEl: ElementAst | null = null;
      let noHasParen = false;
      if (s[this.pos] === "(" || s[this.pos] === "<") {
        if (s[this.pos] === "(") {
          noHasParen = true;
          this.pos++;
          if (!this.skipWsStreaming()) return partialYes();
          if (this.pos >= n) {
            if (!this.closed) return partialYes();
            throw new Incomplete(this.line);
          }
          if (s[this.pos] !== "<") {
            throw new ParseErr("syntax", 'expected JSX element after "(" in ternary', this.line);
          }
        }
        try {
          noEl = this.parseElement(childId, parentCtx, depth + 1);
        } catch (err) {
          if (err instanceof Incomplete && !this.closed) {
            return partialYes();
          }
          throw err;
        }
        if (this.hitIncomplete) {
          return { k: "tern", cond: condExpr, yes: yesEl, no: noEl, line: braceLine };
        }
      } else {
        const wStart = this.pos;
        while (this.pos < n && /[A-Za-z0-9_$]/.test(s[this.pos]!)) this.pos++;
        const word = s.slice(wStart, this.pos);
        if (word.length > 0 && this.pos >= n && !this.closed && "null".startsWith(word)) {
          return partialYes();
        }
        if (word !== "null") {
          throw new ParseErr(
            "syntax",
            'expected JSX element or "null" in ternary false branch',
            this.line,
          );
        }
      }

      this.consumeConditionalClosing(noHasParen);
      return { k: "tern", cond: condExpr, yes: yesEl, no: noEl, line: braceLine };
    }

    // Otherwise scan to matching `}` (throws Incomplete if !closed).
    this.pos--; // rewind to '{' for scanBracedContent
    const brace = this.scanBracedContent();
    const inner = brace.content.trim();
    if (inner.length === 0 || isOnlyComments(inner)) {
      return null;
    }

    // Value expression `{expr}`
    const expr = parseExprString(brace.content, brace.line);
    if (parentCtx.spec.children === "none") {
      throw new ParseErr("bad-child", `<${parentCtx.tag}> cannot contain expressions`, brace.line);
    }
    this.checkExpr(expr, new Set(), false);
    if (Array.isArray(parentCtx.spec.children)) {
      throw new ParseErr(
        "bad-child",
        `<${parentCtx.tag}> cannot contain expression children`,
        brace.line,
      );
    }
    return { k: "expr", expr, line: brace.line };
  }

  private skipWsStreaming(): boolean {
    try {
      this.skipWsAndComments();
      return true;
    } catch (err) {
      if (err instanceof Incomplete && !this.closed) {
        this.hitIncomplete = true;
        return false;
      }
      throw err;
    }
  }

  private consumeConditionalClosing(hasParen: boolean): boolean {
    const s = this.src;
    const n = s.length;
    if (!this.skipWsStreaming()) return false;
    if (hasParen) {
      if (this.pos >= n) {
        if (!this.closed) {
          this.hitIncomplete = true;
          return false;
        }
        throw new Incomplete(this.line);
      }
      if (s[this.pos] !== ")") {
        throw new ParseErr("syntax", 'expected ")" after conditional element', this.line);
      }
      this.pos++;
      if (!this.skipWsStreaming()) return false;
    }
    if (this.pos >= n) {
      if (!this.closed) {
        this.hitIncomplete = true;
        return false;
      }
      throw new Incomplete(this.line);
    }
    if (s[this.pos] !== "}") {
      throw new ParseErr("syntax", 'expected "}" after conditional element', this.line);
    }
    this.pos++;
    return true;
  }

  /**
   * Scan from right after `{` for top-level `&&` or `?` followed by optional `(` and `<`.
   * Stops before the JSX element so `parseElement` parses the element in place without
   * ever scanning JSX text with a JS lexer.
   */
  private findConditionalJsx(braceLine: number): {
    kind: "and" | "tern";
    condText: string;
    hasParen: boolean;
    elemPos: number;
    elemLine: number;
  } | null {
    const s = this.src;
    const n = s.length;
    const startPos = this.pos;
    let i = startPos;
    let line = this.line;
    let depth = 0;

    const skipWsAndCommentsFrom = (
      pos0: number,
      line0: number,
    ): { pos: number; line: number; incomplete: boolean } => {
      let j = pos0;
      let jLine = line0;
      while (j < n) {
        const c = s[j]!;
        if (c === " " || c === "\t" || c === "\r") {
          j++;
          continue;
        }
        if (c === "\n") {
          jLine++;
          j++;
          continue;
        }
        if (c === "/") {
          if (j + 1 >= n) {
            return { pos: j, line: jLine, incomplete: !this.closed };
          }
          if (s[j + 1] === "/") {
            j += 2;
            while (j < n && s[j] !== "\n") j++;
            if (j >= n) return { pos: j, line: jLine, incomplete: !this.closed };
            continue;
          }
          if (s[j + 1] === "*") {
            const end = s.indexOf("*/", j + 2);
            if (end === -1) return { pos: j, line: jLine, incomplete: !this.closed };
            jLine += countNewlines(s, j, end + 2);
            j = end + 2;
            continue;
          }
        }
        break;
      }
      return { pos: j, line: jLine, incomplete: j >= n && !this.closed };
    };

    const probeElementStart = (
      kind: "and" | "tern",
      opPos: number,
      afterOpPos: number,
      afterOpLine: number,
    ):
      | { kind: "and" | "tern"; condText: string; hasParen: boolean; elemPos: number; elemLine: number }
      | "incomplete"
      | "none" => {
      const ws1 = skipWsAndCommentsFrom(afterOpPos, afterOpLine);
      if (ws1.incomplete) return "incomplete";
      let j = ws1.pos;
      let jLine = ws1.line;
      let hasParen = false;
      if (j < n && s[j] === "(") {
        hasParen = true;
        const ws2 = skipWsAndCommentsFrom(j + 1, jLine);
        if (ws2.incomplete) return "incomplete";
        j = ws2.pos;
        jLine = ws2.line;
      }
      if (j < n && s[j] === "<") {
        if (j + 1 >= n && !this.closed) return "incomplete";
        return {
          kind,
          condText: s.slice(startPos, opPos),
          hasParen,
          elemPos: j,
          elemLine: jLine,
        };
      }
      return "none";
    };

    while (i < n) {
      const ch = s[i]!;
      if (ch === '"' || ch === "'") {
        try {
          const res = scanQuotedString(s, i, line, this.closed);
          i = res.next;
          line = res.line;
        } catch {
          return null;
        }
        continue;
      }
      if (ch === "`") {
        try {
          const res = scanTemplateLiteral(s, i, line, this.closed);
          i = res.next;
          line = res.line;
        } catch {
          return null;
        }
        continue;
      }
      if (ch === "/" && s[i + 1] === "/") {
        while (i < n && s[i] !== "\n") i++;
        continue;
      }
      if (ch === "/" && s[i + 1] === "*") {
        const end = s.indexOf("*/", i + 2);
        if (end === -1) return null;
        line += countNewlines(s, i, end + 2);
        i = end + 2;
        continue;
      }
      if (ch === "(" || ch === "[" || ch === "{") {
        depth++;
        i++;
        continue;
      }
      if (ch === ")" || ch === "]") {
        if (depth === 0) return null;
        depth--;
        i++;
        continue;
      }
      if (ch === "}") {
        if (depth === 0) return null;
        depth--;
        i++;
        continue;
      }
      if (depth === 0 && ch === "?" && s[i + 1] === "?") {
        i += 2;
        continue;
      }
      if (depth === 0 && ch === "?") {
        const res = probeElementStart("tern", i, i + 1, line);
        if (res === "incomplete") throw new Incomplete(braceLine);
        if (res !== "none") return res;
        return null; // Value ternary, not JSX ternary
      }
      if (depth === 0 && ch === "&" && s[i + 1] === "&") {
        const res = probeElementStart("and", i, i + 2, line);
        if (res === "incomplete") throw new Incomplete(braceLine);
        if (res !== "none") return res;
        i += 2;
        continue;
      }
      if (ch === "\n") line++;
      i++;
    }
    return null;
  }

  private scanBracedContent(): { content: string; line: number } {
    const s = this.src;
    const n = s.length;
    const startLine = this.line;
    this.pos++; // skip '{'
    const contentStart = this.pos;
    let depth = 1;

    while (this.pos < n && depth > 0) {
      const ch = s[this.pos]!;
      if (ch === '"' || ch === "'") {
        const res = scanQuotedString(s, this.pos, this.line, this.closed);
        this.pos = res.next;
        this.line = res.line;
        continue;
      }
      if (ch === "`") {
        const res = scanTemplateLiteral(s, this.pos, this.line, this.closed);
        this.pos = res.next;
        this.line = res.line;
        continue;
      }
      if (ch === "/" && this.pos + 1 < n && s[this.pos + 1] === "/") {
        while (this.pos < n && s[this.pos] !== "\n") this.pos++;
        continue;
      }
      if (ch === "/" && this.pos + 1 < n && s[this.pos + 1] === "*") {
        const end = s.indexOf("*/", this.pos + 2);
        if (end === -1) {
          if (!this.closed) throw new Incomplete(this.line);
          throw new ParseErr("unexpected-end", "unterminated comment", this.line);
        }
        this.line += countNewlines(s, this.pos, end + 2);
        this.pos = end + 2;
        continue;
      }
      if (ch === "{") depth++;
      else if (ch === "}") depth--;
      else if (ch === "\n") this.line++;
      this.pos++;
    }

    if (depth > 0) {
      throw new Incomplete(startLine);
    }
    return { content: s.slice(contentStart, this.pos - 1), line: startLine };
  }

  private parsePropBrace(tag: string, propName: string, content: string, line: number): PropAst {
    const comp = getComponentSpec(tag);
    const pSpec = comp ? getPropSpec(comp, propName) : undefined;
    if (pSpec?.type === "action") {
      return { k: "action", action: parseActionString(content, line), line };
    }
    return { k: "expr", expr: parseExprString(content, line), line };
  }

  private checkProp(
    tag: string,
    propName: string,
    spec: CatalogPropSpec,
    prop: PropAst,
    tableCols?: number,
  ): PropAst | null {
    switch (spec.type) {
      case "action": {
        if (prop.k !== "action") {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be an event handler`, prop.line);
        }
        const act = prop.action;
        if (tag === "Button" && propName === "onClick" && act.k === "setter") {
          throw new ParseErr(
            "bad-prop",
            `Button.onClick cannot be a bare setter "${act.setter}"`,
            act.line,
          );
        }
        if (act.k === "setter") {
          const entry = this.scope.get(act.setter);
          if (!entry || entry.kind !== "setter") {
            throw new ParseErr("unknown-name", `unknown setter "${act.setter}"`, act.line);
          }
        } else {
          for (const call of act.calls) {
            const entry = this.scope.get(call.setter);
            if (!entry || entry.kind !== "setter") {
              throw new ParseErr("unknown-name", `unknown setter "${call.setter}"`, call.line);
            }
            const locals = new Set<string>();
            if (act.param) locals.add(act.param);
            if (call.updaterParam) locals.add(call.updaterParam);
            this.checkExpr(call.expr, locals, false);
          }
        }
        return prop;
      }

      case "string": {
        if (prop.k === "str") return prop;
        if (prop.k !== "expr") {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be text`, prop.line);
        }
        const t = this.checkExpr(prop.expr, new Set(), false);
        if (t === "list" || t === "pairs") {
          throw new ParseErr("bad-prop", `${tag}.${propName} cannot be a list`, prop.line);
        }
        return prop;
      }

      case "enum": {
        const values = spec.values ?? [];
        if (prop.k === "str") {
          if (!values.includes(prop.v)) {
            this.warnings.push(`bad-value ${tag}.${propName}`);
            return null;
          }
          return prop;
        }
        if (prop.k !== "expr") {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be a string`, prop.line);
        }
        const t = this.checkExpr(prop.expr, new Set(), false);
        if (t === "list" || t === "pairs") {
          throw new ParseErr("bad-prop", `${tag}.${propName} cannot be a list`, prop.line);
        }
        if (prop.expr.k === "str" && !values.includes(prop.expr.v)) {
          this.warnings.push(`bad-value ${tag}.${propName}`);
          return null;
        }
        return prop;
      }

      case "number": {
        if (prop.k !== "expr") {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be a number`, prop.line);
        }
        const t = this.checkExpr(prop.expr, new Set(), false);
        if (t !== "number" && t !== "any") {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be a number`, prop.line);
        }
        return prop;
      }

      case "list": {
        if (prop.k !== "expr") {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be a list`, prop.line);
        }
        this.checkExpr(prop.expr, new Set(), false);
        if (!this.isListExpr(prop.expr)) {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be a list`, prop.line);
        }
        const len = this.staticListLength(prop.expr);
        if (spec.maxItems !== undefined && len !== undefined && len > spec.maxItems) {
          throw new ParseErr(
            "too-large",
            `${tag}.${propName} exceeds ${spec.maxItems} items`,
            prop.line,
          );
        }
        if (tag === "Tr" && propName === "cells" && tableCols !== undefined && len !== undefined && len > tableCols) {
          throw new ParseErr(
            "bad-prop",
            `Tr.cells has ${len} items, more than ${tableCols} columns`,
            prop.line,
          );
        }
        return prop;
      }

      case "pairs": {
        if (prop.k !== "expr") {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be a list of [label, number] pairs`, prop.line);
        }
        this.checkExpr(prop.expr, new Set(), false);
        if (!this.isPairsExpr(prop.expr)) {
          throw new ParseErr("bad-prop", `${tag}.${propName} must be a list of [label, number] pairs`, prop.line);
        }
        const len = this.staticListLength(prop.expr);
        if (spec.maxItems !== undefined && len !== undefined && len > spec.maxItems) {
          throw new ParseErr(
            "too-large",
            `${tag}.${propName} exceeds ${spec.maxItems} items`,
            prop.line,
          );
        }
        return prop;
      }
    }
  }

  private isListExpr(expr: Expr): boolean {
    if (expr.k === "arr") return true;
    if (expr.k === "id") {
      const entry = this.scope.get(expr.name);
      return entry !== undefined && (entry.type === "list" || entry.type === "pairs");
    }
    if (expr.k === "tern") return this.isListExpr(expr.yes) && this.isListExpr(expr.no);
    return false;
  }

  private isPairsExpr(expr: Expr): boolean {
    if (expr.k === "arr") {
      return expr.items.every((item) => item.k === "arr" && item.items.length === 2);
    }
    if (expr.k === "id") {
      const entry = this.scope.get(expr.name);
      return entry !== undefined && entry.type === "pairs";
    }
    if (expr.k === "tern") return this.isPairsExpr(expr.yes) && this.isPairsExpr(expr.no);
    return false;
  }

  private staticListLength(expr: Expr): number | undefined {
    if (expr.k === "arr") return expr.items.length;
    if (expr.k === "id") return this.scope.get(expr.name)?.listLen;
    if (expr.k === "tern") {
      const a = this.staticListLength(expr.yes);
      const b = this.staticListLength(expr.no);
      return a !== undefined && b !== undefined ? Math.max(a, b) : undefined;
    }
    return undefined;
  }

  private checkExpr(expr: Expr, locals: Set<string>, mustBeConstant: boolean): StaticKind {
    switch (expr.k) {
      case "num":
        return "number";
      case "str":
        return "string";
      case "bool":
        return "boolean";
      case "null":
        return "null";
      case "id": {
        if (mustBeConstant) {
          throw new ParseErr(
            "not-constant",
            `initial state cannot reference "${expr.name}"`,
            expr.line,
          );
        }
        if (locals.has(expr.name)) return "any";
        const entry = this.scope.get(expr.name);
        if (!entry || entry.kind === "setter") {
          throw new ParseErr("unknown-name", `unknown name "${expr.name}"`, expr.line);
        }
        return entry.type;
      }
      case "arr": {
        let allPairs = expr.items.length > 0;
        for (const item of expr.items) {
          this.checkExpr(item, locals, mustBeConstant);
          if (!(item.k === "arr" && item.items.length === 2)) allPairs = false;
        }
        return allPairs ? "pairs" : "list";
      }
      case "tpl": {
        for (const e of expr.exprs) this.checkExpr(e, locals, mustBeConstant);
        return "string";
      }
      case "unary": {
        this.checkExpr(expr.arg, locals, mustBeConstant);
        return expr.op === "!" ? "boolean" : "number";
      }
      case "bin": {
        const lt = this.checkExpr(expr.left, locals, mustBeConstant);
        const rt = this.checkExpr(expr.right, locals, mustBeConstant);
        if (expr.op === "+" && (lt === "string" || rt === "string")) return "string";
        if (expr.op === "+" || expr.op === "-" || expr.op === "*" || expr.op === "/" || expr.op === "%") {
          return "number";
        }
        if (
          expr.op === "===" ||
          expr.op === "!==" ||
          expr.op === "<" ||
          expr.op === "<=" ||
          expr.op === ">" ||
          expr.op === ">="
        ) {
          return "boolean";
        }
        return "any";
      }
      case "tern": {
        this.checkExpr(expr.cond, locals, mustBeConstant);
        const yt = this.checkExpr(expr.yes, locals, mustBeConstant);
        const nt = this.checkExpr(expr.no, locals, mustBeConstant);
        return yt === nt ? yt : "any";
      }
      case "index": {
        this.checkExpr(expr.obj, locals, mustBeConstant);
        this.checkExpr(expr.idx, locals, mustBeConstant);
        return "any";
      }
      case "len": {
        this.checkExpr(expr.obj, locals, mustBeConstant);
        return "number";
      }
      case "toFixed": {
        this.checkExpr(expr.obj, locals, mustBeConstant);
        if (expr.digits) this.checkExpr(expr.digits, locals, mustBeConstant);
        return "string";
      }
      case "toLocale": {
        this.checkExpr(expr.obj, locals, mustBeConstant);
        return "string";
      }
      case "math": {
        for (const a of expr.args) this.checkExpr(a, locals, mustBeConstant);
        return "number";
      }
    }
  }
}

function isTextLessThanFollower(ch: string): boolean {
  return ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "=" || (ch >= "0" && ch <= "9");
}

function isOnlyComments(s: string): boolean {
  try {
    const toks = tokenizeJs(s, 1, true);
    return toks.length === 1 && toks[0]!.kind === "eof";
  } catch {
    return false; // Not only comments: the parser of the expression reports it, with its line.
  }
}

/** Pure parse + static check of an `iui` block. */
export function parse(source: string, closed = true): IuiDoc {
  return new BlockParser(source, closed).parse();
}

// ============================================================================
// Safe Evaluator (bounded steps, bounded strings, deterministic Math)
// ============================================================================

interface EvalBudget {
  steps: number;
}

function isTruthy(val: IuiValue): boolean {
  if (val === NA || val === null || val === false || val === 0 || val === "") return false;
  return true;
}

function evalAstExpr(
  expr: Expr,
  env: Map<string, IuiValue>,
  budget: EvalBudget,
): IuiValue {
  if (++budget.steps > MAX_EVAL_STEPS) return NA;

  switch (expr.k) {
    case "num":
      return normalizeZero(expr.v);
    case "str":
      return expr.v.length > MAX_TEXT_CHARS ? NA : expr.v;
    case "bool":
      return expr.v;
    case "null":
      return null;
    case "id":
      return env.has(expr.name) ? env.get(expr.name)! : NA;
    case "arr": {
      const out: IuiValue[] = [];
      for (const item of expr.items) {
        out.push(evalAstExpr(item, env, budget));
      }
      return out;
    }
    case "tpl": {
      let out = expr.quasis[0] ?? "";
      if (out.length > MAX_TEXT_CHARS) return NA;
      for (let i = 0; i < expr.exprs.length; i++) {
        const val = evalAstExpr(expr.exprs[i]!, env, budget);
        const piece = formatIuiValue(val);
        out += piece + (expr.quasis[i + 1] ?? "");
        if (out.length > MAX_TEXT_CHARS) return NA;
      }
      return out;
    }
    case "unary": {
      const v = evalAstExpr(expr.arg, env, budget);
      if (v === NA) return NA;
      if (expr.op === "!") return !isTruthy(v);
      if (typeof v !== "number") return NA;
      return expr.op === "-" ? normalizeZero(-v) : normalizeZero(v);
    }
    case "bin": {
      if (expr.op === "&&") {
        const l = evalAstExpr(expr.left, env, budget);
        if (l === NA) return NA;
        return isTruthy(l) ? evalAstExpr(expr.right, env, budget) : l;
      }
      if (expr.op === "||") {
        const l = evalAstExpr(expr.left, env, budget);
        if (l === NA) return NA;
        return isTruthy(l) ? l : evalAstExpr(expr.right, env, budget);
      }
      if (expr.op === "??") {
        const l = evalAstExpr(expr.left, env, budget);
        if (l === NA) return NA;
        return l !== null ? l : evalAstExpr(expr.right, env, budget);
      }
      const l = evalAstExpr(expr.left, env, budget);
      const r = evalAstExpr(expr.right, env, budget);
      if (l === NA || r === NA) return NA;

      switch (expr.op) {
        case "===":
          return l === r;
        case "!==":
          return l !== r;
        case "<":
        case "<=":
        case ">":
        case ">=": {
          if (typeof l === "number" && typeof r === "number") {
            if (expr.op === "<") return l < r;
            if (expr.op === "<=") return l <= r;
            if (expr.op === ">") return l > r;
            return l >= r;
          }
          if (typeof l === "string" && typeof r === "string") {
            if (expr.op === "<") return l < r;
            if (expr.op === "<=") return l <= r;
            if (expr.op === ">") return l > r;
            return l >= r;
          }
          return NA;
        }
        case "+": {
          if (typeof l === "string" || typeof r === "string") {
            const ls = typeof l === "string" ? l : formatIuiValue(l);
            const rs = typeof r === "string" ? r : formatIuiValue(r);
            const combined = ls + rs;
            return combined.length > MAX_TEXT_CHARS ? NA : combined;
          }
          if (typeof l === "number" && typeof r === "number") {
            const res = l + r;
            return Number.isFinite(res) ? normalizeZero(res) : NA;
          }
          return NA;
        }
        case "-":
        case "*":
        case "/":
        case "%": {
          if (typeof l !== "number" || typeof r !== "number") return NA;
          if ((expr.op === "/" || expr.op === "%") && r === 0) return NA;
          const res =
            expr.op === "-"
              ? l - r
              : expr.op === "*"
                ? l * r
                : expr.op === "/"
                  ? l / r
                  : l % r;
          return Number.isFinite(res) ? normalizeZero(res) : NA;
        }
      }
    }
    case "tern": {
      const c = evalAstExpr(expr.cond, env, budget);
      return isTruthy(c) ? evalAstExpr(expr.yes, env, budget) : evalAstExpr(expr.no, env, budget);
    }
    case "index": {
      const obj = evalAstExpr(expr.obj, env, budget);
      const idx = evalAstExpr(expr.idx, env, budget);
      if (obj === NA || idx === NA) return NA;
      if (typeof idx !== "number" || !Number.isInteger(idx) || idx < 0) return NA;
      if (Array.isArray(obj)) {
        return idx < obj.length ? obj[idx]! : NA;
      }
      if (typeof obj === "string") {
        return idx < obj.length ? obj[idx]! : NA;
      }
      return NA;
    }
    case "len": {
      const obj = evalAstExpr(expr.obj, env, budget);
      if (Array.isArray(obj) || typeof obj === "string") return obj.length;
      return NA;
    }
    case "toFixed": {
      const obj = evalAstExpr(expr.obj, env, budget);
      if (typeof obj !== "number") return NA;
      const digits = expr.digits ? evalAstExpr(expr.digits, env, budget) : 0;
      if (typeof digits !== "number") return NA;
      return formatIuiToFixed(obj, digits);
    }
    case "toLocale": {
      const obj = evalAstExpr(expr.obj, env, budget);
      if (typeof obj !== "number") return NA;
      return formatIuiLocale(obj);
    }
    case "math": {
      const vals: number[] = [];
      for (const a of expr.args) {
        const v = evalAstExpr(a, env, budget);
        if (typeof v !== "number") return NA;
        vals.push(v);
      }
      if (vals.length === 0) return NA;
      let res: number;
      switch (expr.fn) {
        case "round":
          res = Math.round(vals[0]!);
          break;
        case "floor":
          res = Math.floor(vals[0]!);
          break;
        case "ceil":
          res = Math.ceil(vals[0]!);
          break;
        case "abs":
          res = Math.abs(vals[0]!);
          break;
        case "sqrt":
          res = Math.sqrt(vals[0]!);
          break;
        case "pow":
          if (vals.length < 2) return NA;
          res = Math.pow(vals[0]!, vals[1]!);
          break;
        case "log2":
          res = Math.log2(vals[0]!);
          break;
        case "log10":
          res = Math.log10(vals[0]!);
          break;
        case "min":
          res = Math.min(...vals);
          break;
        case "max":
          res = Math.max(...vals);
          break;
      }
      return Number.isFinite(res) ? normalizeZero(res) : NA;
    }
  }
}

// ============================================================================
// Runtime & Plain-Text Snapshot (Sections 2, 3.5, 6, 8.1)
// ============================================================================

export class IntelligentUiRuntime {
  readonly state = new Map<string, IuiValue>();
  private readonly initialState = new Map<string, IuiValue>();
  private readonly initialized = new Set<string>();
  private readonly setterToState = new Map<string, string>();
  private readonly actions = new Map<string, ActionAst>();
  private doc: IuiDoc | null = null;
  private lastSource = "";
  private lastClosed = false;
  private lastView: IuiView = { status: "streaming", nodes: [], error: null, warnings: [] };

  update(source: string, closed = true): IuiView {
    if (this.doc !== null && source === this.lastSource && closed === this.lastClosed) {
      return this.lastView;
    }
    this.lastSource = source;
    this.lastClosed = closed;
    // If `parse` throws, the next call must not return the view of an older source.
    this.doc = null;

    const doc = parse(source, closed);
    this.doc = doc;
    if (doc.status === "error") {
      this.lastView = {
        status: "error",
        nodes: [],
        error: doc.error,
        warnings: [...doc.warnings],
      };
      return this.lastView;
    }

    const budget: EvalBudget = { steps: 0 };
    for (const decl of doc.decls) {
      if (decl.k === "state") {
        this.setterToState.set(decl.setter, decl.name);
        if (!this.initialized.has(decl.name)) {
          const val = evalAstExpr(decl.init, new Map(), budget);
          this.state.set(decl.name, val);
          this.initialState.set(decl.name, val);
          this.initialized.add(decl.name);
        }
      }
    }

    this.lastView = this.evaluateView(doc, this.state, true);
    return this.lastView;
  }

  dispatch(actionId: string, eventValue?: unknown): IuiView {
    if (!this.doc || this.doc.status === "error") return this.lastView;
    const action = this.actions.get(actionId);
    if (!action) return this.lastView;

    this.applyAction(this.doc, this.state, action, coerceEventValue(eventValue));
    this.lastView = this.evaluateView(this.doc, this.state, true);
    return this.lastView;
  }

  /**
   * Format state values that differ from their initial values for Section 8.4
   * ("Use these values"), mapping a setter to a unique static `<Slider label="...">`
   * when one exists, or falling back to the state variable name.
   */
  changedValuesSummary(): string | null {
    if (!this.doc || this.doc.status === "error") return null;

    const setterLabels = new Map<string, string | null>();
    const visitEl = (el: ElementAst): void => {
      if (el.tag === "Slider") {
        const onChange = el.props.onChange;
        const label = el.props.label;
        if (
          onChange?.k === "action" &&
          onChange.action.k === "setter" &&
          label?.k === "str"
        ) {
          const trimmed = label.v.trim();
          if (trimmed.length > 0) {
            const setter = onChange.action.setter;
            if (!setterLabels.has(setter)) {
              setterLabels.set(setter, trimmed);
            } else if (setterLabels.get(setter) !== trimmed) {
              setterLabels.set(setter, null);
            }
          }
        }
      }
      for (const ch of el.children) {
        if (ch.k === "el" || ch.k === "and") {
          visitEl(ch.el);
        } else if (ch.k === "tern") {
          visitEl(ch.yes);
          if (ch.no) visitEl(ch.no);
        }
      }
    };
    for (const el of this.doc.elements) visitEl(el);

    const parts: string[] = [];
    for (const decl of this.doc.decls) {
      if (decl.k !== "state") continue;
      if (!this.initialState.has(decl.name)) continue;
      const cur = this.state.get(decl.name);
      const init = this.initialState.get(decl.name);
      if (cur === undefined || cur === NA || init === undefined) continue;
      const same =
        typeof cur === "number" && typeof init === "number"
          ? Object.is(normalizeZero(cur), normalizeZero(init))
          : cur === init;
      if (same) continue;
      const label = setterLabels.get(decl.setter) ?? decl.name;
      parts.push(`${label} = ${formatIuiValue(cur)}`);
    }
    return parts.length > 0 ? parts.join(", ") : null;
  }

  snapshot(): string {
    if (!this.doc || this.doc.status === "error") return "";
    const view = this.evaluateView(this.doc, this.state, false);
    const tabsInfo: Array<{ actionId: string; current: string; options: string[] }> = [];
    const baseLines = renderNodesToSnapshotLines(view.nodes, tabsInfo);
    const baseSet = new Set(baseLines);

    const out = [...baseLines];
    for (const tab of tabsInfo) {
      const action = this.actions.get(tab.actionId);
      if (!action) continue;
      for (const opt of tab.options) {
        if (opt === tab.current) continue;
        const simState = new Map(this.state);
        this.applyAction(this.doc, simState, action, opt);
        const simView = this.evaluateView(this.doc, simState, false);
        const simLines = renderNodesToSnapshotLines(simView.nodes, []);
        const header = `[${opt}]`;
        const diff = simLines.filter((line) => line !== header && !baseSet.has(line));
        if (diff.length > 0) {
          out.push(header, ...diff);
        }
      }
    }
    return out.join("\n");
  }

  private buildEnv(doc: IuiDoc, stateMap: Map<string, IuiValue>, budget: EvalBudget): Map<string, IuiValue> {
    const env = new Map<string, IuiValue>();
    for (const decl of doc.decls) {
      if (decl.k === "state") {
        env.set(decl.name, stateMap.has(decl.name) ? stateMap.get(decl.name)! : NA);
      } else {
        env.set(decl.name, evalAstExpr(decl.expr, env, budget));
      }
    }
    return env;
  }

  private applyAction(
    doc: IuiDoc,
    stateMap: Map<string, IuiValue>,
    action: ActionAst,
    eventValue: IuiValue,
  ): void {
    const budget: EvalBudget = { steps: 0 };
    const oldEnv = this.buildEnv(doc, stateMap, budget);
    const nextUpdates = new Map<string, IuiValue>();

    if (action.k === "setter") {
      const stateName = this.setterToState.get(action.setter);
      if (stateName && eventValue !== NA) {
        nextUpdates.set(stateName, eventValue);
      }
    } else {
      for (const call of action.calls) {
        const stateName = this.setterToState.get(call.setter);
        if (!stateName) continue;
        const callEnv = new Map(oldEnv);
        if (action.param) callEnv.set(action.param, eventValue);
        if (call.updaterParam) {
          const prev = nextUpdates.has(stateName)
            ? nextUpdates.get(stateName)!
            : (stateMap.get(stateName) ?? NA);
          callEnv.set(call.updaterParam, prev);
        }
        const computed = evalAstExpr(call.expr, callEnv, budget);
        if (computed !== NA) {
          nextUpdates.set(stateName, computed);
        }
      }
    }

    for (const [k, v] of nextUpdates) {
      stateMap.set(k, v);
    }
  }

  private evaluateView(doc: IuiDoc, stateMap: Map<string, IuiValue>, recordActions: boolean): IuiView {
    if (recordActions) this.actions.clear();
    const budget: EvalBudget = { steps: 0 };
    const env = this.buildEnv(doc, stateMap, budget);
    const warnings = [...doc.warnings];

    const evalEl = (el: ElementAst): UiNode => {
      const spec = getComponentSpec(el.tag)!;
      const props: Record<string, unknown> = {};

      for (const [k, propAst] of Object.entries(el.props)) {
        const pSpec = getPropSpec(spec, k);
        if (!pSpec) continue;

        if (propAst.k === "action") {
          const actionId = `${el.id}:${k}`;
          if (recordActions) this.actions.set(actionId, propAst.action);
          props[k] = actionId;
        } else if (propAst.k === "str") {
          props[k] = propAst.v;
        } else {
          const raw = evalAstExpr(propAst.expr, env, budget);
          if (pSpec.type === "string") {
            props[k] = formatIuiValue(raw);
          } else if (pSpec.type === "enum") {
            const str = formatIuiValue(raw);
            if (pSpec.values && !pSpec.values.includes(str)) {
              warnings.push(`bad-value ${el.tag}.${k}`);
            } else {
              props[k] = str;
            }
          } else if (pSpec.type === "number") {
            props[k] = typeof raw === "number" ? raw : NA;
          } else if (pSpec.type === "list") {
            if (Array.isArray(raw)) {
              const limited = pSpec.maxItems !== undefined ? raw.slice(0, pSpec.maxItems) : raw;
              props[k] = limited.map((item) => formatIuiValue(item));
            } else {
              props[k] = [];
            }
          } else if (pSpec.type === "pairs") {
            if (Array.isArray(raw)) {
              const limited = pSpec.maxItems !== undefined ? raw.slice(0, pSpec.maxItems) : raw;
              const pairs: Array<[string, number | typeof NA]> = [];
              for (const entry of limited) {
                if (Array.isArray(entry) && entry.length === 2) {
                  pairs.push([
                    formatIuiValue(entry[0]!),
                    typeof entry[1] === "number" ? entry[1] : NA,
                  ]);
                }
              }
              props[k] = pairs;
            } else {
              props[k] = [];
            }
          }
        }
      }

      const children: UiNode[] = [];
      let textParts: string[] = [];
      const flushText = (): void => {
        if (textParts.length > 0) {
          const joined = textParts.join("");
          if (joined.length > 0) {
            children.push({
              id: `${el.id}.t${children.length}`,
              type: "__text__",
              props: { value: joined },
              children: [],
            });
          }
          textParts = [];
        }
      };

      for (const ch of el.children) {
        if (ch.k === "text") {
          textParts.push(ch.value);
        } else if (ch.k === "expr") {
          const val = evalAstExpr(ch.expr, env, budget);
          // React rule (Section 3.4): null, true, false draw nothing as a child.
          if (val !== null && typeof val !== "boolean") {
            textParts.push(formatIuiValue(val));
          }
        } else if (ch.k === "el") {
          flushText();
          children.push(evalEl(ch.el));
        } else if (ch.k === "and") {
          const c = evalAstExpr(ch.cond, env, budget);
          if (isTruthy(c)) {
            flushText();
            children.push(evalEl(ch.el));
          }
        } else if (ch.k === "tern") {
          const c = evalAstExpr(ch.cond, env, budget);
          const chosen = isTruthy(c) ? ch.yes : ch.no;
          if (chosen) {
            flushText();
            children.push(evalEl(chosen));
          }
        }
      }
      flushText();

      return { id: el.id, type: el.tag, props, children };
    };

    const nodes = doc.elements.map(evalEl);
    return { status: doc.status, nodes, error: null, warnings };
  }
}

function coerceEventValue(value: unknown): IuiValue {
  if (typeof value === "number") return Number.isFinite(value) ? normalizeZero(value) : NA;
  if (typeof value === "string") return value.length > MAX_TEXT_CHARS ? NA : value;
  if (typeof value === "boolean") return value;
  if (value === null || value === undefined) return null;
  return NA;
}

function renderNodesToSnapshotLines(
  nodes: readonly UiNode[],
  tabsOut: Array<{ actionId: string; current: string; options: string[] }>,
): string[] {
  const lines: string[] = [];

  const visit = (node: UiNode): void => {
    const p = node.props;
    switch (node.type) {
      case "__text__": {
        const txt = String(p.value ?? "");
        if (txt.length > 0) lines.push(txt);
        return;
      }
      case "Card": {
        const title = typeof p.title === "string" && p.title.length > 0 ? p.title : "";
        const sub = typeof p.subtitle === "string" && p.subtitle.length > 0 ? p.subtitle : "";
        if (title && sub) lines.push(`${title}: ${sub}`);
        else if (title) lines.push(title);
        else if (sub) lines.push(sub);
        for (const c of node.children) visit(c);
        return;
      }
      case "Row":
      case "Col":
      case "Grid":
        for (const c of node.children) visit(c);
        return;
      case "Text": {
        const text = node.children
          .map((c) => (c.type === "__text__" ? String(c.props.value ?? "") : ""))
          .join("");
        if (text.length > 0) lines.push(text);
        return;
      }
      case "Badge":
        lines.push(`(${String(p.label ?? "")})`);
        return;
      case "Metric": {
        const label = String(p.label ?? "");
        const value = String(p.value ?? "");
        const delta = typeof p.delta === "string" && p.delta.length > 0 ? p.delta : "";
        lines.push(delta ? `${label}: ${value} (${delta})` : `${label}: ${value}`);
        return;
      }
      case "Button":
      case "Divider":
        return;
      case "Slider": {
        const label = String(p.label ?? "");
        const val = formatIuiValue(p.value as IuiValue);
        const min = formatIuiValue(p.min as IuiValue);
        const max = formatIuiValue(p.max as IuiValue);
        lines.push(`${label}: ${val} (${min} to ${max})`);
        return;
      }
      case "Tabs": {
        const current = String(p.value ?? "");
        const options = Array.isArray(p.options) ? (p.options as string[]) : [];
        const actionId = typeof p.onChange === "string" ? p.onChange : "";
        lines.push(`[${current}]`);
        if (actionId && options.length > 1) {
          tabsOut.push({ actionId, current, options });
        }
        return;
      }
      case "Table": {
        const cols = Array.isArray(p.columns) ? (p.columns as string[]) : [];
        lines.push(cols.join(" | "));
        const rows = node.children.filter((c) => c.type === "Tr");
        const shown = rows.slice(0, MAX_TABLE_ROWS);
        for (const row of shown) {
          const cells = Array.isArray(row.props.cells) ? (row.props.cells as string[]) : [];
          lines.push(cells.join(" | "));
        }
        if (rows.length > MAX_TABLE_ROWS) {
          lines.push(`+${rows.length - MAX_TABLE_ROWS} more rows`);
        }
        return;
      }
      case "BarChart": {
        const items = Array.isArray(p.items)
          ? (p.items as Array<[string, number | typeof NA]>)
          : [];
        const unit = typeof p.unit === "string" && p.unit.length > 0 ? ` ${p.unit}` : "";
        for (const [label, num] of items) {
          lines.push(`${label}: ${formatIuiValue(num)}${unit}`);
        }
        return;
      }
      case "Code": {
        const code = String(p.code ?? "");
        if (code.length > 0) lines.push(...code.split("\n"));
        return;
      }
      case "Progress": {
        const label = String(p.label ?? "");
        const val = formatIuiValue(p.value as IuiValue);
        const max = p.max !== undefined ? formatIuiValue(p.max as IuiValue) : "100";
        lines.push(`${label}: ${val}/${max}`);
        return;
      }
    }
  };

  for (const node of nodes) visit(node);
  return lines;
}

/**
 * Replace every fenced ```` ```iui ```` block in an assistant Markdown reply with its
 * runtime `snapshot()` for "Copy message" (Section 8.1).
 */
export function replaceIuiBlocksWithSnapshots(
  markdown: string,
  snapshotForOrdinal: (ordinal: number) => string | undefined,
): string {
  const lines = markdown.split("\n");
  const out: string[] = [];
  let i = 0;
  let ordinal = 0;

  while (i < lines.length) {
    const line = lines[i]!;
    const open = /^([ \t>]*)(`{3,}|~{3,})[ \t]*([^\s]*).*$/.exec(line);
    if (!open) {
      out.push(line);
      i++;
      continue;
    }
    const prefix = open[1]!;
    const fenceChar = open[2]![0]!;
    const fenceLen = open[2]!.length;
    const lang = open[3]!;
    const closeRe = new RegExp(`^[ \\t>]*${fenceChar}{${fenceLen},}[ \\t]*$`);
    let j = i + 1;
    while (j < lines.length && !closeRe.test(lines[j]!)) j++;

    if (lang === "iui") {
      const snap = snapshotForOrdinal(ordinal++);
      if (snap !== undefined && snap.length > 0) {
        if (prefix.length > 0) {
          out.push(
            snap
              .split("\n")
              .map((l) => `${prefix}${l}`)
              .join("\n"),
          );
        } else {
          out.push(snap);
        }
      } else {
        for (let k = i; k <= Math.min(j, lines.length - 1); k++) out.push(lines[k]!);
      }
    } else {
      for (let k = i; k <= Math.min(j, lines.length - 1); k++) out.push(lines[k]!);
    }
    i = j < lines.length ? j + 1 : lines.length;
  }

  return out.join("\n");
}
