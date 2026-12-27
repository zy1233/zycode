//! Intelligent UI v1 parser, static checker, safe evaluator, and plain-text snapshot for `zypi`.
//!
//! Faithful Rust port of `vscode/src/core/intelligent-ui.ts` (revision 2,
//! `docs/specs/2026-12-24-intelligent-ui-design.md` sections 3–7 and 8.1/8.5).
//! Zero `unsafe`, zero regex crate, only `serde` + `serde_json`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use serde::Deserialize;
use serde_json::Value as JsonValue;

/// Embedded v1 catalog (kept byte-equal to `crates/zycode-protocol/data/iui-catalog-v1.json`).
pub const IUI_CATALOG_JSON: &str = include_str!("../data/iui-catalog-v1.json");

pub const MAX_SOURCE_CHARS: usize = 16_000;
pub const MAX_ELEMENTS: usize = 300;
pub const MAX_ELEMENT_DEPTH: usize = 12;
pub const MAX_DECLS: usize = 48;
pub const MAX_EXPR_DEPTH: usize = 24;
pub const MAX_EXPR_OPS: usize = 500;
pub const MAX_TEXT_CHARS: usize = 2_000;
pub const MAX_EVAL_STEPS: usize = 20_000;
pub const MAX_TABLE_ROWS: usize = 100;

const MAX_SAFE_INT: f64 = 9_007_199_254_740_991.0; // 2^53 - 1
const MIN_FIXED_ABS: f64 = 1e-6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IuiError {
    pub code: String,
    pub message: String,
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IuiStatus {
    Streaming,
    Ready,
    Error,
}

#[derive(Debug, Clone)]
pub struct IuiView {
    pub status: IuiStatus,
    pub error: Option<IuiError>,
    pub warnings: Vec<String>,
    /// `(id, component_type)` pairs in tree order (for P3 streaming identity tests).
    pub node_identities: Vec<(String, String)>,
}

pub fn format_iui_error(err: &IuiError) -> String {
    format!(
        "This view cannot be drawn: {} (line {})",
        err.message, err.line
    )
}

// ============================================================================
// Catalog
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
struct RawCatalog {
    components: HashMap<String, CatalogComponentSpec>,
}

#[derive(Debug, Clone, Deserialize)]
struct CatalogComponentSpec {
    children: CatalogChildren,
    #[serde(default)]
    parent: Option<String>,
    /// In the order of the catalog: an error names the first missing prop, as the TypeScript core.
    #[serde(deserialize_with = "props_in_order")]
    props: CatalogProps,
}

type CatalogProps = Vec<(String, CatalogPropSpec)>;

fn props_in_order<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<CatalogProps, D::Error> {
    struct Props;
    impl<'de> serde::de::Visitor<'de> for Props {
        type Value = CatalogProps;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of props")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<CatalogProps, A::Error> {
            let mut props = Vec::new();
            while let Some(entry) = map.next_entry()? {
                props.push(entry);
            }
            Ok(props)
        }
    }
    deserializer.deserialize_map(Props)
}

impl CatalogComponentSpec {
    fn prop(&self, name: &str) -> Option<&CatalogPropSpec> {
        self.props
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, spec)| spec)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum CatalogChildren {
    Mode(String),
    Tags(Vec<String>),
}

#[derive(Debug, Clone, Deserialize)]
struct CatalogPropSpec {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    values: Vec<String>,
    #[serde(rename = "maxItems", default)]
    max_items: Option<usize>,
}

fn catalog_components() -> &'static HashMap<String, CatalogComponentSpec> {
    static CATALOG: OnceLock<HashMap<String, CatalogComponentSpec>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let raw: RawCatalog =
            serde_json::from_str(IUI_CATALOG_JSON).expect("iui-catalog-v1.json must be valid JSON");
        raw.components
    })
}

// ============================================================================
// Deterministic ECMA-262 Number Rules (Section 3.5)
// ============================================================================

#[inline]
fn normalize_zero(x: f64) -> f64 {
    if x == 0.0 { 0.0 } else { x }
}

/// JavaScript `Math.round(x)` (ties toward `+Infinity`), with `-0` normalized to `0`.
pub fn js_math_round(x: f64) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return 0.0;
    }
    let f = x.floor();
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    normalize_zero(r)
}

fn format_sci_6(x: f64) -> String {
    let raw = format!("{x:.5e}");
    let Some(e_pos) = raw.find('e') else {
        return raw;
    };
    let (mant, exp) = raw.split_at(e_pos);
    let mant_trimmed = if mant.contains('.') {
        mant.trim_end_matches('0').trim_end_matches('.')
    } else {
        mant
    };
    format!("{mant_trimmed}{exp}")
}

fn strip_negative_zero_text(s: String) -> String {
    if let Some(rest) = s.strip_prefix("-0")
        && (rest.is_empty() || (rest.starts_with('.') && rest[1..].bytes().all(|b| b == b'0')))
    {
        return format!("0{rest}");
    }
    s
}

pub fn format_iui_number(x: f64) -> String {
    if !x.is_finite() {
        return "n/a".to_string();
    }
    let n = normalize_zero(x);
    if n == 0.0 {
        return "0".to_string();
    }
    let abs = n.abs();
    if n.fract() == 0.0 && abs <= MAX_SAFE_INT {
        return format!("{}", n as i64);
    }
    if abs > MAX_SAFE_INT || abs < MIN_FIXED_ABS {
        return format_sci_6(n);
    }
    // Emulate `String(Number(n.toPrecision(12)))`.
    let prec12 = format!("{n:.11e}");
    let rounded = normalize_zero(prec12.parse::<f64>().unwrap_or(n));
    if rounded == 0.0 {
        return "0".to_string();
    }
    format!("{rounded}")
}

/// Exact ECMA-262 `Number.prototype.toFixed(digits)` for `|x| <= 2^53 - 1`, `0 <= digits <= 20`.
/// Falls back to `format_iui_number(x)` when `|x| > MAX_SAFE_INT`, matching TS core.
pub fn format_iui_to_fixed(x: f64, digits: u32) -> Option<String> {
    if !x.is_finite() || digits > 20 {
        return None;
    }
    let n = normalize_zero(x);
    let abs = n.abs();
    if abs > MAX_SAFE_INT {
        return Some(format_iui_number(n));
    }
    if n == 0.0 {
        return Some(if digits == 0 {
            "0".to_string()
        } else {
            format!("0.{}", "0".repeat(digits as usize))
        });
    }
    if n.fract() == 0.0 {
        let sign = if n < 0.0 { "-" } else { "" };
        let int_val = abs as u64;
        return Some(if digits == 0 {
            format!("{sign}{int_val}")
        } else {
            format!("{sign}{int_val}.{}", "0".repeat(digits as usize))
        });
    }

    let bits = abs.to_bits();
    let exp_bits = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (mant, e2) = if exp_bits == 0 {
        (frac, -1074)
    } else {
        ((1u64 << 52) | frac, exp_bits - 1075)
    };

    // Since |n| <= 2^53 - 1 and digits <= 20, mant * 5^digits < 2^100 and scaled < 2^120.
    let num: u128 = (mant as u128) * 5u128.pow(digits);
    let shift = e2 + (digits as i32);
    let scaled: u128 = if shift >= 0 {
        num << (shift as u32)
    } else {
        let k = (-shift) as u32;
        if k > 127 {
            0
        } else if k == 127 {
            u128::from(num >= (1u128 << 126))
        } else {
            (num + (1u128 << (k - 1))) >> k
        }
    };

    let d = digits as usize;
    let mut s = scaled.to_string();
    if d == 0 {
        let out = if n < 0.0 && scaled != 0 {
            format!("-{s}")
        } else {
            s
        };
        return Some(strip_negative_zero_text(out));
    }
    if s.len() <= d {
        let zeros = "0".repeat(d + 1 - s.len());
        s = format!("{zeros}{s}");
    }
    let split = s.len() - d;
    let formatted = format!("{}.{}", &s[..split], &s[split..]);
    let out = if n < 0.0 && scaled != 0 {
        format!("-{formatted}")
    } else {
        formatted
    };
    Some(strip_negative_zero_text(out))
}

pub fn format_iui_locale(x: f64) -> Option<String> {
    if !x.is_finite() {
        return None;
    }
    let n = normalize_zero(x);
    if n.abs() > MAX_SAFE_INT {
        return Some(format_iui_number(n));
    }
    let mut fixed = format_iui_to_fixed(n, 3)?;
    let neg = if let Some(rest) = fixed.strip_prefix('-') {
        fixed = rest.to_string();
        true
    } else {
        false
    };
    let (int_raw, frac_raw) = match fixed.split_once('.') {
        Some((i, f)) => (i, f.trim_end_matches('0')),
        None => (fixed.as_str(), ""),
    };
    let mut int_grouped = String::with_capacity(int_raw.len() + int_raw.len() / 3);
    for (idx, ch) in int_raw.chars().enumerate() {
        if idx > 0 && (int_raw.len() - idx).is_multiple_of(3) {
            int_grouped.push(',');
        }
        int_grouped.push(ch);
    }
    let combined = if frac_raw.is_empty() {
        int_grouped
    } else {
        format!("{int_grouped}.{frac_raw}")
    };
    if combined == "0" {
        return Some("0".to_string());
    }
    Some(if neg {
        format!("-{combined}")
    } else {
        combined
    })
}

// ============================================================================
// Values & Helpers
// ============================================================================

#[derive(Debug, Clone)]
enum Val {
    Na,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    /// Shared, so that `===` compares identity, as in JavaScript.
    List(Arc<Vec<Val>>),
}

impl Val {
    fn from_json(v: Option<JsonValue>) -> Self {
        match v {
            None | Some(JsonValue::Null) => Val::Null,
            Some(JsonValue::Bool(b)) => Val::Bool(b),
            Some(JsonValue::Number(num)) => match num.as_f64() {
                Some(f) if f.is_finite() => Val::Num(normalize_zero(f)),
                _ => Val::Na,
            },
            Some(JsonValue::String(s)) => {
                if char_len(&s) > MAX_TEXT_CHARS {
                    Val::Na
                } else {
                    Val::Str(s)
                }
            }
            Some(_) => Val::Na,
        }
    }

    fn is_truthy(&self) -> bool {
        match self {
            Val::Na | Val::Null | Val::Bool(false) => false,
            Val::Num(n) => *n != 0.0,
            Val::Str(s) => !s.is_empty(),
            Val::Bool(true) | Val::List(_) => true,
        }
    }

    fn strict_eq(&self, other: &Val) -> bool {
        match (self, other) {
            (Val::Null, Val::Null) => true,
            (Val::Bool(a), Val::Bool(b)) => a == b,
            (Val::Num(a), Val::Num(b)) => a == b,
            (Val::Str(a), Val::Str(b)) => a == b,
            (Val::List(a), Val::List(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn format_value(&self) -> String {
        match self {
            Val::Na | Val::List(_) => "n/a".to_string(),
            Val::Null => String::new(),
            Val::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Val::Num(n) => format_iui_number(*n),
            Val::Str(s) => {
                if char_len(s) > MAX_TEXT_CHARS {
                    "n/a".to_string()
                } else {
                    s.clone()
                }
            }
        }
    }
}

/// The length of a text as JavaScript counts it: UTF-16 units (an emoji is 2).
fn char_len(s: &str) -> usize {
    s.encode_utf16().count()
}

// ============================================================================
// Internal errors & AST
// ============================================================================

enum InternalErr {
    Incomplete(usize),
    Parse(IuiError),
}

impl From<Box<InternalErr>> for InternalErr {
    fn from(error: Box<InternalErr>) -> Self {
        *error
    }
}

fn parse_err(code: &str, message: impl Into<String>, line: usize) -> InternalErr {
    InternalErr::Parse(IuiError {
        code: code.to_string(),
        message: message.into(),
        line,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StaticKind {
    Any,
    Number,
    String,
    Boolean,
    Null,
    List,
    Pairs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MathFn {
    Round,
    Floor,
    Ceil,
    Abs,
    Sqrt,
    Pow,
    Log2,
    Log10,
    Min,
    Max,
}

impl MathFn {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "round" => Some(Self::Round),
            "floor" => Some(Self::Floor),
            "ceil" => Some(Self::Ceil),
            "abs" => Some(Self::Abs),
            "sqrt" => Some(Self::Sqrt),
            "pow" => Some(Self::Pow),
            "log2" => Some(Self::Log2),
            "log10" => Some(Self::Log10),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
enum Expr {
    Num(f64, usize),
    Str(String, usize),
    Bool(bool, usize),
    Null(usize),
    Id(String, usize),
    Arr(Vec<Expr>, usize),
    Tpl(Vec<String>, Vec<Expr>, usize),
    Unary(&'static str, Box<Expr>, usize),
    Bin(&'static str, Box<Expr>, Box<Expr>, usize),
    Tern(Box<Expr>, Box<Expr>, Box<Expr>, usize),
    Index(Box<Expr>, Box<Expr>, usize),
    Len(Box<Expr>, usize),
    ToFixed(Box<Expr>, Option<Box<Expr>>, usize),
    ToLocale(Box<Expr>, usize),
    Math(MathFn, Vec<Expr>, usize),
}

#[derive(Debug, Clone)]
struct SetterCall {
    setter: String,
    updater_param: Option<String>,
    expr: Expr,
    line: usize,
}

#[derive(Debug, Clone)]
enum ActionAst {
    Setter {
        setter: String,
        line: usize,
    },
    Arrow {
        param: Option<String>,
        calls: Vec<SetterCall>,
    },
}

#[derive(Debug, Clone)]
enum DeclAst {
    State {
        name: String,
        setter: String,
        init: Expr,
        line: usize,
    },
    Const {
        name: String,
        expr: Expr,
        line: usize,
    },
}

#[derive(Debug, Clone)]
enum PropAst {
    Str(String, usize),
    Expr(Expr, usize),
    Action(ActionAst, usize),
}

impl PropAst {
    fn line(&self) -> usize {
        match self {
            PropAst::Str(_, l) | PropAst::Expr(_, l) | PropAst::Action(_, l) => *l,
        }
    }
}

#[derive(Debug, Clone)]
enum ChildAst {
    Text(String),
    Expr(Expr),
    El(ElementAst),
    And(Expr, ElementAst),
    Tern(Expr, ElementAst, Option<ElementAst>),
}

#[derive(Debug, Clone)]
struct ElementAst {
    id: String,
    tag: String,
    props: BTreeMap<String, PropAst>,
    children: Vec<ChildAst>,
}

#[derive(Debug, Clone)]
struct IuiDoc {
    status: IuiStatus,
    decls: Vec<DeclAst>,
    elements: Vec<ElementAst>,
    error: Option<IuiError>,
    warnings: Vec<String>,
}

// ============================================================================
// JS Expression Lexer & Parser
// ============================================================================

#[derive(Debug, Clone)]
struct TplExprRaw {
    text: String,
    line: usize,
}

#[derive(Debug, Clone)]
enum TokKind {
    Num(f64),
    Str,
    Tpl {
        quasis: Vec<String>,
        exprs: Vec<TplExprRaw>,
    },
    Id,
    Op,
    Eof,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    value: String,
    line: usize,
}

fn is_id_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$'
}

fn is_id_part(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

fn is_tag_part(c: char) -> bool {
    is_id_part(c) || c == '-'
}

fn unescape_char(c: char) -> char {
    match c {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        '\\' => '\\',
        '"' => '"',
        '\'' => '\'',
        '`' => '`',
        '$' => '$',
        other => other,
    }
}

fn slice_str(chars: &[char], from: usize, to: usize) -> String {
    chars[from..to].iter().collect()
}

fn count_newlines(chars: &[char], from: usize, to: usize) -> usize {
    chars[from..to].iter().filter(|&&c| c == '\n').count()
}

fn find_block_comment_end(chars: &[char], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < chars.len() {
        if chars[i] == '*' && chars[i + 1] == '/' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn scan_quoted_string(
    chars: &[char],
    start: usize,
    start_line: usize,
    closed: bool,
) -> Result<(String, usize, usize), InternalErr> {
    let n = chars.len();
    let quote = chars[start];
    let mut i = start + 1;
    let mut line = start_line;
    let mut out = String::new();
    while i < n {
        let ch = chars[i];
        if ch == '\\' {
            if i + 1 >= n {
                return if !closed {
                    Err(InternalErr::Incomplete(line))
                } else {
                    Err(parse_err(
                        "unexpected-end",
                        "unterminated string",
                        start_line,
                    ))
                };
            }
            let next_ch = chars[i + 1];
            if next_ch == '\n' {
                line += 1;
            }
            out.push(unescape_char(next_ch));
            i += 2;
            continue;
        }
        if ch == quote {
            return Ok((out, i + 1, line));
        }
        if ch == '\n' {
            return Err(parse_err(
                "syntax",
                "unterminated string literal",
                start_line,
            ));
        }
        out.push(ch);
        i += 1;
    }
    if !closed {
        Err(InternalErr::Incomplete(line))
    } else {
        Err(parse_err(
            "unexpected-end",
            "unterminated string literal",
            start_line,
        ))
    }
}

fn scan_template_literal(
    chars: &[char],
    start: usize,
    start_line: usize,
    closed: bool,
) -> Result<(Vec<String>, Vec<TplExprRaw>, usize, usize), InternalErr> {
    let n = chars.len();
    let mut i = start + 1;
    let mut line = start_line;
    let mut quasis = Vec::new();
    let mut exprs = Vec::new();
    let mut current = String::new();

    while i < n {
        let ch = chars[i];
        if ch == '\\' {
            if i + 1 >= n {
                return if !closed {
                    Err(InternalErr::Incomplete(line))
                } else {
                    Err(parse_err(
                        "unexpected-end",
                        "unterminated template literal",
                        start_line,
                    ))
                };
            }
            let next_ch = chars[i + 1];
            if next_ch == '\n' {
                line += 1;
            }
            current.push(unescape_char(next_ch));
            i += 2;
            continue;
        }
        if ch == '`' {
            quasis.push(current);
            return Ok((quasis, exprs, i + 1, line));
        }
        if ch == '$' && i + 1 < n && chars[i + 1] == '{' {
            quasis.push(std::mem::take(&mut current));
            i += 2;
            let expr_start = i;
            let expr_line = line;
            let mut depth = 1usize;
            while i < n && depth > 0 {
                let c = chars[i];
                if c == '\n' {
                    line += 1;
                    i += 1;
                    continue;
                }
                if c == '"' || c == '\'' {
                    let (_, next, nl) = scan_quoted_string(chars, i, line, closed)?;
                    i = next;
                    line = nl;
                    continue;
                }
                if c == '`' {
                    let (_, _, next, nl) = scan_template_literal(chars, i, line, closed)?;
                    i = next;
                    line = nl;
                    continue;
                }
                if c == '/' && i + 1 < n && chars[i + 1] == '/' {
                    while i < n && chars[i] != '\n' {
                        i += 1;
                    }
                    continue;
                }
                if c == '/' && i + 1 < n && chars[i + 1] == '*' {
                    let Some(end) = find_block_comment_end(chars, i + 2) else {
                        return if !closed {
                            Err(InternalErr::Incomplete(line))
                        } else {
                            Err(parse_err("unexpected-end", "unterminated comment", line))
                        };
                    };
                    line += count_newlines(chars, i, end + 2);
                    i = end + 2;
                    continue;
                }
                if c == '{' {
                    depth += 1;
                } else if c == '}' {
                    depth -= 1;
                }
                i += 1;
            }
            if depth > 0 {
                return if !closed {
                    Err(InternalErr::Incomplete(line))
                } else {
                    Err(parse_err(
                        "unexpected-end",
                        "unterminated template expression",
                        expr_line,
                    ))
                };
            }
            exprs.push(TplExprRaw {
                text: slice_str(chars, expr_start, i - 1),
                line: expr_line,
            });
            continue;
        }
        if ch == '\n' {
            line += 1;
        }
        current.push(ch);
        i += 1;
    }

    if !closed {
        Err(InternalErr::Incomplete(line))
    } else {
        Err(parse_err(
            "unexpected-end",
            "unterminated template literal",
            start_line,
        ))
    }
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let matched = [
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&amp;", "&"),
            ("&quot;", "\""),
            ("&apos;", "'"),
            ("&#39;", "'"),
            ("&nbsp;", "\u{00a0}"),
        ]
        .into_iter()
        .find_map(|(ent, rep)| rest.strip_prefix(ent).map(|tail| (rep, tail)));
        if let Some((rep, tail)) = matched {
            out.push_str(rep);
            rest = tail;
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn scan_jsx_prop_string(
    chars: &[char],
    start: usize,
    start_line: usize,
    closed: bool,
) -> Result<(String, usize, usize), InternalErr> {
    let quote = chars[start];
    let mut i = start + 1;
    let mut line = start_line;
    while i < chars.len() {
        let ch = chars[i];
        if ch == quote {
            return Ok((
                decode_entities(&slice_str(chars, start + 1, i)),
                i + 1,
                line,
            ));
        }
        if ch == '\n' {
            line += 1;
        }
        i += 1;
    }
    if !closed {
        Err(InternalErr::Incomplete(start_line))
    } else {
        Err(parse_err(
            "unexpected-end",
            "unterminated prop string",
            start_line,
        ))
    }
}

fn tokenize_js(src: &str, start_line: usize, closed: bool) -> Result<Vec<Tok>, InternalErr> {
    const MULTI_OPS: [&str; 10] = ["===", "!==", "==", "!=", "<=", ">=", "&&", "||", "??", "=>"];
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let mut line = start_line;

    while i < n {
        let ch = chars[i];
        if ch == ' ' || ch == '\t' || ch == '\r' {
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < n && chars[i + 1] == '/' {
            i += 2;
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < n && chars[i + 1] == '*' {
            let Some(end) = find_block_comment_end(&chars, i + 2) else {
                return if !closed {
                    Err(InternalErr::Incomplete(line))
                } else {
                    Err(parse_err("unexpected-end", "unterminated comment", line))
                };
            };
            line += count_newlines(&chars, i, end + 2);
            i = end + 2;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let tok_line = line;
            let (val, next, nl) = scan_quoted_string(&chars, i, line, closed)?;
            tokens.push(Tok {
                kind: TokKind::Str,
                value: val,
                line: tok_line,
            });
            i = next;
            line = nl;
            continue;
        }
        if ch == '`' {
            let tok_line = line;
            let (quasis, exprs, next, nl) = scan_template_literal(&chars, i, line, closed)?;
            tokens.push(Tok {
                kind: TokKind::Tpl { quasis, exprs },
                value: "`".to_string(),
                line: tok_line,
            });
            i = next;
            line = nl;
            continue;
        }
        if ch.is_ascii_digit() || (ch == '.' && i + 1 < n && chars[i + 1].is_ascii_digit()) {
            let start = i;
            while i < n && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i < n && chars[i] == '.' && i + 1 < n && chars[i + 1].is_ascii_digit() {
                i += 1;
                while i < n && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < n && (chars[i] == 'e' || chars[i] == 'E') && i + 1 < n {
                let mut j = i + 1;
                if j < n && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < n && chars[j].is_ascii_digit() {
                    i = j;
                    while i < n && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let raw = slice_str(&chars, start, i);
            let num: f64 = raw
                .parse()
                .ok()
                .filter(|v: &f64| v.is_finite())
                .ok_or_else(|| parse_err("syntax", format!("invalid number \"{raw}\""), line))?;
            tokens.push(Tok {
                kind: TokKind::Num(num),
                value: raw,
                line,
            });
            continue;
        }
        if is_id_start(ch) {
            let start = i;
            while i < n && is_id_part(chars[i]) {
                i += 1;
            }
            tokens.push(Tok {
                kind: TokKind::Id,
                value: slice_str(&chars, start, i),
                line,
            });
            continue;
        }
        let multi = MULTI_OPS.into_iter().find(|op| {
            let op_len = op.len();
            i + op_len <= n
                && op
                    .bytes()
                    .enumerate()
                    .all(|(k, b)| chars[i + k] == b as char)
        });
        if let Some(op) = multi {
            tokens.push(Tok {
                kind: TokKind::Op,
                value: op.to_string(),
                line,
            });
            i += op.len();
            continue;
        }
        tokens.push(Tok {
            kind: TokKind::Op,
            value: ch.to_string(),
            line,
        });
        i += 1;
    }

    tokens.push(Tok {
        kind: TokKind::Eof,
        value: String::new(),
        line,
    });
    Ok(tokens)
}

struct ExprParser {
    tokens: Vec<Tok>,
    pos: usize,
    depth: usize,
    ops: usize,
}

impl ExprParser {
    fn new(tokens: Vec<Tok>) -> Self {
        Self {
            tokens,
            pos: 0,
            depth: 0,
            ops: 0,
        }
    }

    fn peek(&self, offset: usize) -> &Tok {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("eof token"))
    }

    fn next_tok(&mut self) -> Tok {
        let t = self.peek(0).clone();
        if !matches!(t.kind, TokKind::Eof) {
            self.pos += 1;
        }
        t
    }

    fn is_op(&self, offset: usize, op: &str) -> bool {
        matches!(self.peek(offset).kind, TokKind::Op) && self.peek(offset).value == op
    }

    fn expect_op(&mut self, op: &str) -> Result<Tok, InternalErr> {
        let t = self.next_tok();
        if !matches!(t.kind, TokKind::Op) || t.value != op {
            return Err(parse_err("syntax", format!("expected \"{op}\""), t.line));
        }
        Ok(t)
    }

    fn expect_id(&mut self) -> Result<Tok, InternalErr> {
        let t = self.next_tok();
        if !matches!(t.kind, TokKind::Id) {
            return Err(parse_err("syntax", "expected identifier", t.line));
        }
        Ok(t)
    }

    fn enter_depth(&mut self, line: usize) -> Result<(), InternalErr> {
        self.depth += 1;
        if self.depth > MAX_EXPR_DEPTH {
            return Err(parse_err(
                "too-large",
                "expression nesting exceeds limit",
                line,
            ));
        }
        Ok(())
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// A chain (`1 + 1 + ...`, `a[0][0]...`) has no nesting in the source, but one level per
    /// link in the AST, and `eval_expr` is recursive: without a limit it can use up the stack.
    fn count_op(&mut self, line: usize) -> Result<(), InternalErr> {
        self.ops += 1;
        if self.ops > MAX_EXPR_OPS {
            return Err(parse_err(
                "too-large",
                "expression has too many operators",
                line,
            ));
        }
        Ok(())
    }

    fn parse_full_expr(&mut self) -> Result<Expr, InternalErr> {
        let expr = self.parse_ternary()?;
        let rest = self.peek(0);
        if !matches!(rest.kind, TokKind::Eof) {
            return Err(parse_err(
                "syntax",
                format!("unexpected token \"{}\"", rest.value),
                rest.line,
            ));
        }
        Ok(expr)
    }

    fn parse_ternary(&mut self) -> Result<Expr, InternalErr> {
        let line = self.peek(0).line;
        self.enter_depth(line)?;
        let res = (|| {
            let cond = self.parse_or()?;
            if self.is_op(0, "?") {
                let q = self.next_tok();
                let yes = self.parse_ternary()?;
                self.expect_op(":")?;
                let no = self.parse_ternary()?;
                Ok(Expr::Tern(
                    Box::new(cond),
                    Box::new(yes),
                    Box::new(no),
                    q.line,
                ))
            } else {
                Ok(cond)
            }
        })();
        self.leave_depth();
        res
    }

    fn parse_or(&mut self) -> Result<Expr, InternalErr> {
        let mut left = self.parse_and()?;
        while self.is_op(0, "||") || self.is_op(0, "??") {
            let op_tok = self.next_tok();
            self.count_op(op_tok.line)?;
            let op: &'static str = if op_tok.value == "||" { "||" } else { "??" };
            let right = self.parse_and()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right), op_tok.line);
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, InternalErr> {
        let mut left = self.parse_equality()?;
        while self.is_op(0, "&&") {
            let op_tok = self.next_tok();
            self.count_op(op_tok.line)?;
            let right = self.parse_equality()?;
            left = Expr::Bin("&&", Box::new(left), Box::new(right), op_tok.line);
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, InternalErr> {
        let mut left = self.parse_comparison()?;
        while self.is_op(0, "==")
            || self.is_op(0, "===")
            || self.is_op(0, "!=")
            || self.is_op(0, "!==")
        {
            let op_tok = self.next_tok();
            self.count_op(op_tok.line)?;
            let op: &'static str = if op_tok.value == "==" || op_tok.value == "===" {
                "==="
            } else {
                "!=="
            };
            let right = self.parse_comparison()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right), op_tok.line);
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, InternalErr> {
        let mut left = self.parse_additive()?;
        while self.is_op(0, "<") || self.is_op(0, "<=") || self.is_op(0, ">") || self.is_op(0, ">=")
        {
            let op_tok = self.next_tok();
            self.count_op(op_tok.line)?;
            let op: &'static str = match op_tok.value.as_str() {
                "<" => "<",
                "<=" => "<=",
                ">" => ">",
                _ => ">=",
            };
            let right = self.parse_additive()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right), op_tok.line);
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, InternalErr> {
        let mut left = self.parse_multiplicative()?;
        while self.is_op(0, "+") || self.is_op(0, "-") {
            let op_tok = self.next_tok();
            self.count_op(op_tok.line)?;
            let op: &'static str = if op_tok.value == "+" { "+" } else { "-" };
            let right = self.parse_multiplicative()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right), op_tok.line);
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, InternalErr> {
        let mut left = self.parse_unary()?;
        while self.is_op(0, "*") || self.is_op(0, "/") || self.is_op(0, "%") {
            let op_tok = self.next_tok();
            self.count_op(op_tok.line)?;
            let op: &'static str = match op_tok.value.as_str() {
                "*" => "*",
                "/" => "/",
                _ => "%",
            };
            let right = self.parse_unary()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right), op_tok.line);
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, InternalErr> {
        if self.is_op(0, "!") || self.is_op(0, "-") || self.is_op(0, "+") {
            let t = self.next_tok();
            let op: &'static str = match t.value.as_str() {
                "!" => "!",
                "-" => "-",
                _ => "+",
            };
            self.enter_depth(t.line)?;
            let arg = self.parse_unary();
            self.leave_depth();
            return Ok(Expr::Unary(op, Box::new(arg?), t.line));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, InternalErr> {
        if matches!(self.peek(0).kind, TokKind::Id)
            && self.peek(0).value == "Math"
            && self.is_op(1, ".")
        {
            let math_tok = self.next_tok();
            let _dot = self.next_tok();
            let fn_tok = self.expect_id()?;
            let Some(mfn) = MathFn::from_name(&fn_tok.value) else {
                return Err(parse_err(
                    "unsupported",
                    format!("Math.{} is not supported", fn_tok.value),
                    fn_tok.line,
                ));
            };
            self.expect_op("(")?;
            let mut args = Vec::new();
            if !self.is_op(0, ")") {
                args.push(self.parse_ternary()?);
                while self.is_op(0, ",") {
                    let _ = self.next_tok();
                    if self.is_op(0, ")") {
                        break;
                    }
                    args.push(self.parse_ternary()?);
                }
            }
            self.expect_op(")")?;
            return self.parse_postfix_rest(Expr::Math(mfn, args, math_tok.line));
        }
        let base = self.parse_primary()?;
        self.parse_postfix_rest(base)
    }

    fn parse_postfix_rest(&mut self, mut expr: Expr) -> Result<Expr, InternalErr> {
        loop {
            if self.is_op(0, "[") {
                let t = self.next_tok();
                self.count_op(t.line)?;
                let idx = self.parse_ternary()?;
                self.expect_op("]")?;
                expr = Expr::Index(Box::new(expr), Box::new(idx), t.line);
            } else if self.is_op(0, ".") {
                let dot = self.next_tok();
                self.count_op(dot.line)?;
                let prop = self.expect_id()?;
                if prop.value == "length" {
                    expr = Expr::Len(Box::new(expr), prop.line);
                } else if prop.value == "toFixed" {
                    self.expect_op("(")?;
                    let digits = if self.is_op(0, ")") {
                        None
                    } else {
                        Some(Box::new(self.parse_ternary()?))
                    };
                    self.expect_op(")")?;
                    expr = Expr::ToFixed(Box::new(expr), digits, prop.line);
                } else if prop.value == "toLocaleString" {
                    self.expect_op("(")?;
                    self.expect_op(")")?;
                    expr = Expr::ToLocale(Box::new(expr), prop.line);
                } else {
                    return Err(parse_err(
                        "unsupported",
                        format!("\".{}\" is not supported", prop.value),
                        prop.line,
                    ));
                }
            } else if self.is_op(0, "(") {
                let t = self.peek(0);
                let name = match &expr {
                    Expr::Id(n, _) => n.as_str(),
                    _ => "function call",
                };
                return Err(parse_err(
                    "unsupported",
                    format!("\"{name}()\" is not supported"),
                    t.line,
                ));
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, InternalErr> {
        let t = self.peek(0).clone();
        match t.kind {
            TokKind::Num(v) => {
                let _ = self.next_tok();
                Ok(Expr::Num(v, t.line))
            }
            TokKind::Str => {
                let _ = self.next_tok();
                Ok(Expr::Str(t.value, t.line))
            }
            TokKind::Tpl { quasis, exprs } => {
                let _ = self.next_tok();
                let mut parsed_exprs = Vec::with_capacity(exprs.len());
                for item in exprs {
                    let sub_toks = tokenize_js(&item.text, item.line, true)?;
                    let mut sub = ExprParser::new(sub_toks);
                    sub.depth = self.depth;
                    sub.ops = self.ops;
                    parsed_exprs.push(sub.parse_full_expr()?);
                    self.ops = sub.ops;
                }
                Ok(Expr::Tpl(quasis, parsed_exprs, t.line))
            }
            TokKind::Id => {
                let _ = self.next_tok();
                match t.value.as_str() {
                    "true" => Ok(Expr::Bool(true, t.line)),
                    "false" => Ok(Expr::Bool(false, t.line)),
                    "null" => Ok(Expr::Null(t.line)),
                    "function" | "new" | "typeof" => Err(parse_err(
                        "unsupported",
                        format!("\"{}\" is not supported", t.value),
                        t.line,
                    )),
                    _ => Ok(Expr::Id(t.value, t.line)),
                }
            }
            TokKind::Op if t.value == "(" => {
                let _ = self.next_tok();
                let inner = self.parse_ternary()?;
                self.expect_op(")")?;
                Ok(inner)
            }
            TokKind::Op if t.value == "[" => {
                let _ = self.next_tok();
                let mut items = Vec::new();
                if !self.is_op(0, "]") {
                    items.push(self.parse_ternary()?);
                    while self.is_op(0, ",") {
                        let _ = self.next_tok();
                        if self.is_op(0, "]") {
                            break;
                        }
                        items.push(self.parse_ternary()?);
                    }
                }
                self.expect_op("]")?;
                Ok(Expr::Arr(items, t.line))
            }
            TokKind::Op if t.value == "{" => Err(parse_err(
                "unsupported",
                "object literals are not supported",
                t.line,
            )),
            _ => Err(parse_err(
                "syntax",
                format!(
                    "unexpected token \"{}\"",
                    if t.value.is_empty() { "end" } else { &t.value }
                ),
                t.line,
            )),
        }
    }
}

fn parse_expr_string(raw: &str, start_line: usize) -> Result<Expr, InternalErr> {
    let toks = tokenize_js(raw, start_line, true)?;
    if toks.len() == 1 && matches!(toks[0].kind, TokKind::Eof) {
        return Err(parse_err("syntax", "empty expression", start_line));
    }
    ExprParser::new(toks).parse_full_expr()
}

fn parse_action_string(raw: &str, start_line: usize) -> Result<ActionAst, InternalErr> {
    let toks = tokenize_js(raw, start_line, true)?;
    let mut p = ExprParser::new(toks);

    if matches!(p.peek(0).kind, TokKind::Id) && matches!(p.peek(1).kind, TokKind::Eof) {
        let id = p.next_tok();
        return Ok(ActionAst::Setter {
            setter: id.value,
            line: id.line,
        });
    }

    let arrow_line = p.peek(0).line;
    let param = if matches!(p.peek(0).kind, TokKind::Id) && p.is_op(1, "=>") {
        let p_tok = p.next_tok();
        let _ = p.next_tok(); // =>
        Some(p_tok.value)
    } else if p.is_op(0, "(") {
        let _ = p.next_tok();
        let p_name = if matches!(p.peek(0).kind, TokKind::Id) {
            Some(p.next_tok().value)
        } else {
            None
        };
        p.expect_op(")")?;
        p.expect_op("=>")?;
        p_name
    } else {
        return Err(parse_err(
            "bad-prop",
            "expected an event handler or setter",
            arrow_line,
        ));
    };

    let parse_one_call = |p: &mut ExprParser| -> Result<SetterCall, InternalErr> {
        let setter_tok = p.expect_id()?;
        p.expect_op("(")?;
        let updater_param = if matches!(p.peek(0).kind, TokKind::Id) && p.is_op(1, "=>") {
            let u = p.next_tok().value;
            let _ = p.next_tok();
            Some(u)
        } else if p.is_op(0, "(")
            && matches!(p.peek(1).kind, TokKind::Id)
            && p.is_op(2, ")")
            && p.is_op(3, "=>")
        {
            let _ = p.next_tok();
            let u = p.next_tok().value;
            let _ = p.next_tok();
            let _ = p.next_tok();
            Some(u)
        } else {
            None
        };
        let expr = p.parse_ternary()?;
        p.expect_op(")")?;
        Ok(SetterCall {
            setter: setter_tok.value,
            updater_param,
            expr,
            line: setter_tok.line,
        })
    };

    let mut calls = Vec::new();
    if p.is_op(0, "{") {
        let _ = p.next_tok();
        while !p.is_op(0, "}") {
            if p.is_op(0, ";") {
                let _ = p.next_tok();
                continue;
            }
            if matches!(p.peek(0).kind, TokKind::Eof) {
                return Err(parse_err("syntax", "unterminated action block", arrow_line));
            }
            calls.push(parse_one_call(&mut p)?);
            if p.is_op(0, ";") {
                let _ = p.next_tok();
            }
        }
        p.expect_op("}")?;
        if calls.is_empty() {
            return Err(parse_err(
                "bad-prop",
                "action block has no setter call",
                arrow_line,
            ));
        }
    } else {
        calls.push(parse_one_call(&mut p)?);
    }

    if !matches!(p.peek(0).kind, TokKind::Eof) {
        let rest = p.peek(0);
        return Err(parse_err(
            "syntax",
            format!("unexpected token \"{}\" in action", rest.value),
            rest.line,
        ));
    }

    Ok(ActionAst::Arrow { param, calls })
}

// ============================================================================
// Block Parser & Static Checker (Streaming-safe, P1/P2/P3)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    State,
    Const,
    Setter,
}

#[derive(Debug, Clone)]
struct ScopeEntry {
    kind: ScopeKind,
    ty: StaticKind,
    list_len: Option<usize>,
}

fn is_text_lt_follower(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '=') || c.is_ascii_digit()
}

fn normalize_jsx_text(raw: &str) -> String {
    let lines: Vec<&str> = raw.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut parts = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let mut s = *line;
        if idx > 0 {
            s = s.trim_start_matches([' ', '\t']);
        }
        if idx + 1 < lines.len() {
            s = s.trim_end_matches([' ', '\t']);
        }
        if !s.is_empty() {
            parts.push(s);
        }
    }
    decode_entities(&parts.join(" "))
}

fn is_only_comments(s: &str) -> bool {
    match tokenize_js(s, 1, true) {
        Ok(toks) => toks.len() == 1 && matches!(toks[0].kind, TokKind::Eof),
        Err(_) => false,
    }
}

struct CondProbe {
    is_tern: bool,
    cond_text: String,
    has_paren: bool,
    elem_pos: usize,
    elem_line: usize,
}

struct BlockParser {
    chars: Vec<char>,
    closed: bool,
    pos: usize,
    line: usize,
    decls: Vec<DeclAst>,
    elements: Vec<ElementAst>,
    warnings: Vec<String>,
    scope: HashMap<String, ScopeEntry>,
    element_count: usize,
    hit_incomplete: bool,
}

impl BlockParser {
    fn new(src: &str, closed: bool) -> Self {
        Self {
            chars: src.chars().collect(),
            closed,
            pos: 0,
            line: 1,
            decls: Vec::new(),
            elements: Vec::new(),
            warnings: Vec::new(),
            scope: HashMap::new(),
            element_count: 0,
            hit_incomplete: false,
        }
    }

    fn parse(mut self) -> IuiDoc {
        if self.chars.iter().map(|c| c.len_utf16()).sum::<usize>() > MAX_SOURCE_CHARS {
            return IuiDoc {
                status: IuiStatus::Error,
                decls: Vec::new(),
                elements: Vec::new(),
                error: Some(IuiError {
                    code: "too-large".to_string(),
                    message: format!("source exceeds {MAX_SOURCE_CHARS} characters"),
                    line: 1,
                }),
                warnings: Vec::new(),
            };
        }

        let res = (|| {
            self.parse_decls()?;
            self.parse_top_elements()
        })();

        match res {
            Ok(()) => {}
            Err(InternalErr::Incomplete(err_line)) => {
                if self.closed {
                    return IuiDoc {
                        status: IuiStatus::Error,
                        decls: self.decls,
                        elements: self.elements,
                        error: Some(IuiError {
                            code: "unexpected-end".to_string(),
                            message: "unexpected end of block".to_string(),
                            line: err_line,
                        }),
                        warnings: self.warnings,
                    };
                }
                self.hit_incomplete = true;
            }
            Err(InternalErr::Parse(err)) => {
                return IuiDoc {
                    status: IuiStatus::Error,
                    decls: self.decls,
                    elements: self.elements,
                    error: Some(err),
                    warnings: self.warnings,
                };
            }
        }

        if self.closed && self.elements.is_empty() {
            return IuiDoc {
                status: IuiStatus::Error,
                decls: self.decls,
                elements: Vec::new(),
                error: Some(IuiError {
                    code: "empty".to_string(),
                    message: "block has no elements".to_string(),
                    line: 1,
                }),
                warnings: self.warnings,
            };
        }

        let status = if self.closed && !self.hit_incomplete {
            IuiStatus::Ready
        } else {
            IuiStatus::Streaming
        };
        IuiDoc {
            status,
            decls: self.decls,
            elements: self.elements,
            error: None,
            warnings: self.warnings,
        }
    }

    fn skip_ws_and_comments(&mut self) -> Result<(), InternalErr> {
        let n = self.chars.len();
        while self.pos < n {
            let ch = self.chars[self.pos];
            if ch == ' ' || ch == '\t' || ch == '\r' {
                self.pos += 1;
                continue;
            }
            if ch == '\n' {
                self.line += 1;
                self.pos += 1;
                continue;
            }
            if ch == '/' {
                if self.pos + 1 >= n {
                    if !self.closed {
                        return Err(InternalErr::Incomplete(self.line));
                    }
                    return Ok(());
                }
                if self.chars[self.pos + 1] == '/' {
                    self.pos += 2;
                    while self.pos < n && self.chars[self.pos] != '\n' {
                        self.pos += 1;
                    }
                    if self.pos >= n && !self.closed {
                        return Err(InternalErr::Incomplete(self.line));
                    }
                    continue;
                }
                if self.chars[self.pos + 1] == '*' {
                    let Some(end) = find_block_comment_end(&self.chars, self.pos + 2) else {
                        return if !self.closed {
                            Err(InternalErr::Incomplete(self.line))
                        } else {
                            Err(parse_err(
                                "unexpected-end",
                                "unterminated comment",
                                self.line,
                            ))
                        };
                    };
                    self.line += count_newlines(&self.chars, self.pos, end + 2);
                    self.pos = end + 2;
                    continue;
                }
            }
            break;
        }
        Ok(())
    }

    fn skip_ws_streaming(&mut self) -> Result<bool, InternalErr> {
        match self.skip_ws_and_comments() {
            Ok(()) => Ok(true),
            Err(InternalErr::Incomplete(_)) if !self.closed => {
                self.hit_incomplete = true;
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    fn parse_decls(&mut self) -> Result<(), InternalErr> {
        let n = self.chars.len();
        loop {
            self.skip_ws_and_comments()?;
            if self.pos >= n || self.chars[self.pos] == '<' {
                return Ok(());
            }

            let start_line = self.line;
            let start_pos = self.pos;
            if !is_id_start(self.chars[self.pos]) {
                return Err(parse_err(
                    "unsupported",
                    format!("unexpected \"{}\" before elements", self.chars[self.pos]),
                    start_line,
                ));
            }
            let mut kw_end = self.pos;
            while kw_end < n && is_id_part(self.chars[kw_end]) {
                kw_end += 1;
            }
            let kw = slice_str(&self.chars, self.pos, kw_end);
            if !self.closed && kw_end == n && ("const".starts_with(&kw) || "let".starts_with(&kw)) {
                return Err(InternalErr::Incomplete(start_line));
            }
            if kw != "const" && kw != "let" {
                return Err(parse_err(
                    "unsupported",
                    format!("\"{kw}\" is not supported"),
                    start_line,
                ));
            }

            let mut i = kw_end;
            let mut scan_line = start_line;
            let mut depth = 0usize;
            let mut ended = false;
            let mut decl_end = n;
            let mut next_pos = n;
            let mut next_line = scan_line;

            while i < n {
                let ch = self.chars[i];
                if ch == '"' || ch == '\'' {
                    let (_, next, nl) = scan_quoted_string(&self.chars, i, scan_line, self.closed)?;
                    i = next;
                    scan_line = nl;
                    continue;
                }
                if ch == '`' {
                    let (_, _, next, nl) =
                        scan_template_literal(&self.chars, i, scan_line, self.closed)?;
                    i = next;
                    scan_line = nl;
                    continue;
                }
                if ch == '/' && i + 1 >= n {
                    if !self.closed {
                        return Err(InternalErr::Incomplete(scan_line));
                    }
                    i += 1;
                    continue;
                }
                if ch == '/' && self.chars[i + 1] == '/' {
                    let nl_pos = self.chars[i + 2..]
                        .iter()
                        .position(|&c| c == '\n')
                        .map(|p| i + 2 + p);
                    match nl_pos {
                        None => {
                            if !self.closed {
                                return Err(InternalErr::Incomplete(scan_line));
                            }
                            decl_end = i;
                            next_pos = n;
                            next_line = scan_line;
                            ended = true;
                            break;
                        }
                        Some(nl) if depth == 0 => {
                            decl_end = i;
                            next_pos = nl + 1;
                            next_line = scan_line + 1;
                            ended = true;
                            break;
                        }
                        Some(nl) => {
                            i = nl + 1;
                            scan_line += 1;
                            continue;
                        }
                    }
                }
                if ch == '/' && self.chars[i + 1] == '*' {
                    let Some(end) = find_block_comment_end(&self.chars, i + 2) else {
                        return if !self.closed {
                            Err(InternalErr::Incomplete(scan_line))
                        } else {
                            Err(parse_err(
                                "unexpected-end",
                                "unterminated comment",
                                scan_line,
                            ))
                        };
                    };
                    scan_line += count_newlines(&self.chars, i, end + 2);
                    i = end + 2;
                    continue;
                }
                if matches!(ch, '(' | '[' | '{') {
                    depth += 1;
                    i += 1;
                    continue;
                }
                if matches!(ch, ')' | ']' | '}') {
                    depth = depth.saturating_sub(1);
                    i += 1;
                    continue;
                }
                if depth == 0 && (ch == ';' || ch == '\n') {
                    decl_end = i;
                    next_pos = i + 1;
                    next_line = if ch == '\n' { scan_line + 1 } else { scan_line };
                    ended = true;
                    break;
                }
                if ch == '\n' {
                    scan_line += 1;
                }
                i += 1;
            }

            if !ended {
                if !self.closed {
                    return Err(InternalErr::Incomplete(scan_line));
                }
                if depth > 0 {
                    return Err(parse_err(
                        "unexpected-end",
                        "unterminated declaration",
                        start_line,
                    ));
                }
                decl_end = n;
                next_pos = n;
                next_line = scan_line;
            }

            let decl_src = slice_str(&self.chars, start_pos, decl_end);
            self.pos = next_pos;
            self.line = next_line;

            if self.decls.len() >= MAX_DECLS {
                return Err(parse_err(
                    "too-large",
                    format!("more than {MAX_DECLS} declarations"),
                    start_line,
                ));
            }
            let decl = self.parse_single_decl(&decl_src, start_line)?;
            self.check_and_register_decl(&decl)?;
            self.decls.push(decl);
        }
    }

    fn parse_single_decl(&self, decl_src: &str, start_line: usize) -> Result<DeclAst, InternalErr> {
        let toks = tokenize_js(decl_src, start_line, true)?;
        let mut p = ExprParser::new(toks);
        let _kw = p.next_tok();

        if p.is_op(0, "[") {
            let _ = p.next_tok();
            let name_tok = p.expect_id()?;
            p.expect_op(",")?;
            let setter_tok = p.expect_id()?;
            p.expect_op("]")?;
            p.expect_op("=")?;
            if matches!(p.peek(0).kind, TokKind::Id) && p.peek(0).value == "React" {
                let _ = p.next_tok();
                p.expect_op(".")?;
            }
            let hook = p.expect_id()?;
            if hook.value != "useState" {
                return Err(parse_err(
                    "unsupported",
                    format!("hook \"{}\" is not supported", hook.value),
                    hook.line,
                ));
            }
            p.expect_op("(")?;
            let init = p.parse_ternary()?;
            p.expect_op(")")?;
            if !matches!(p.peek(0).kind, TokKind::Eof) {
                let rest = p.peek(0);
                return Err(parse_err(
                    "syntax",
                    format!("unexpected token \"{}\"", rest.value),
                    rest.line,
                ));
            }
            return Ok(DeclAst::State {
                name: name_tok.value,
                setter: setter_tok.value,
                init,
                line: start_line,
            });
        }

        let name_tok = p.expect_id()?;
        p.expect_op("=")?;
        let expr = p.parse_full_expr()?;
        Ok(DeclAst::Const {
            name: name_tok.value,
            expr,
            line: start_line,
        })
    }

    fn check_and_register_decl(&mut self, decl: &DeclAst) -> Result<(), InternalErr> {
        match decl {
            DeclAst::State {
                name,
                setter,
                init,
                line,
            } => {
                if self.scope.contains_key(name) {
                    return Err(parse_err(
                        "duplicate-name",
                        format!("duplicate name \"{name}\""),
                        *line,
                    ));
                }
                if setter == name || self.scope.contains_key(setter) {
                    return Err(parse_err(
                        "duplicate-name",
                        format!("duplicate name \"{setter}\""),
                        *line,
                    ));
                }
                let init_ty = self.check_expr(init, &HashSet::new(), true)?;
                let list_len = match init {
                    Expr::Arr(items, _) => Some(items.len()),
                    _ => None,
                };
                self.scope.insert(
                    name.clone(),
                    ScopeEntry {
                        kind: ScopeKind::State,
                        ty: init_ty,
                        list_len,
                    },
                );
                self.scope.insert(
                    setter.clone(),
                    ScopeEntry {
                        kind: ScopeKind::Setter,
                        ty: StaticKind::Any,
                        list_len: None,
                    },
                );
            }
            DeclAst::Const { name, expr, line } => {
                if self.scope.contains_key(name) {
                    return Err(parse_err(
                        "duplicate-name",
                        format!("duplicate name \"{name}\""),
                        *line,
                    ));
                }
                let ty = self.check_expr(expr, &HashSet::new(), false)?;
                let list_len = match expr {
                    Expr::Arr(items, _) => Some(items.len()),
                    _ => None,
                };
                self.scope.insert(
                    name.clone(),
                    ScopeEntry {
                        kind: ScopeKind::Const,
                        ty,
                        list_len,
                    },
                );
            }
        }
        Ok(())
    }

    fn parse_top_elements(&mut self) -> Result<(), InternalErr> {
        let n = self.chars.len();
        loop {
            self.skip_ws_and_comments()?;
            if self.pos >= n {
                return Ok(());
            }
            if self.chars[self.pos] != '<' {
                let mut kw_end = self.pos;
                while kw_end < n && is_id_part(self.chars[kw_end]) {
                    kw_end += 1;
                }
                let word = if kw_end > self.pos {
                    slice_str(&self.chars, self.pos, kw_end)
                } else {
                    self.chars[self.pos].to_string()
                };
                return Err(parse_err(
                    "unsupported",
                    format!("unexpected \"{word}\" after elements (declarations must come first)"),
                    self.line,
                ));
            }
            let id = self.elements.len().to_string();
            let el = self.parse_element(id, None, 1)?;
            self.elements.push(el);
            if self.hit_incomplete {
                return Ok(());
            }
        }
    }

    fn parse_element(
        &mut self,
        id: String,
        parent: Option<(&str, &CatalogComponentSpec, Option<usize>)>,
        depth: usize,
    ) -> Result<ElementAst, InternalErr> {
        let n = self.chars.len();
        let tag_line = self.line;
        if depth > MAX_ELEMENT_DEPTH {
            return Err(parse_err(
                "too-large",
                format!("nesting exceeds {MAX_ELEMENT_DEPTH} levels"),
                tag_line,
            ));
        }

        self.pos += 1; // '<'
        if self.pos >= n {
            return Err(InternalErr::Incomplete(self.line));
        }
        if self.chars[self.pos] == '>' {
            return Err(parse_err(
                "unsupported",
                "JSX fragments are not supported",
                tag_line,
            ));
        }
        if self.chars[self.pos] == '/' {
            return Err(parse_err("syntax", "unexpected closing tag", tag_line));
        }
        if !is_id_start(self.chars[self.pos]) {
            return Err(parse_err(
                "syntax",
                format!("invalid tag start \"{}\"", self.chars[self.pos]),
                tag_line,
            ));
        }
        let name_start = self.pos;
        while self.pos < n && is_tag_part(self.chars[self.pos]) {
            self.pos += 1;
        }
        if self.pos >= n {
            return Err(InternalErr::Incomplete(self.line));
        }
        let tag = slice_str(&self.chars, name_start, self.pos);

        let mut raw_props: Vec<(String, PropAst)> = Vec::new();
        let mut seen_props = HashSet::new();
        let mut self_closing = false;

        loop {
            self.skip_ws_and_comments()?;
            if self.pos >= n {
                return Err(InternalErr::Incomplete(self.line));
            }
            if self.chars[self.pos] == '/' && self.pos + 1 >= n {
                return Err(InternalErr::Incomplete(self.line));
            }
            if self.chars[self.pos] == '/' && self.chars[self.pos + 1] == '>' {
                self_closing = true;
                self.pos += 2;
                break;
            }
            if self.chars[self.pos] == '>' {
                self.pos += 1;
                break;
            }

            let prop_line = self.line;
            if !is_id_start(self.chars[self.pos]) {
                return Err(parse_err(
                    "syntax",
                    format!("unexpected \"{}\" in <{tag}>", self.chars[self.pos]),
                    prop_line,
                ));
            }
            let p_start = self.pos;
            while self.pos < n && is_tag_part(self.chars[self.pos]) {
                self.pos += 1;
            }
            if self.pos >= n {
                return Err(InternalErr::Incomplete(self.line));
            }
            let prop_name = slice_str(&self.chars, p_start, self.pos);

            self.skip_ws_and_comments()?;
            if self.pos >= n {
                return Err(InternalErr::Incomplete(self.line));
            }
            if !seen_props.insert(prop_name.clone()) {
                return Err(parse_err(
                    "syntax",
                    format!("duplicate prop \"{prop_name}\" on <{tag}>"),
                    prop_line,
                ));
            }

            if self.chars[self.pos] != '=' {
                raw_props.push((
                    prop_name,
                    PropAst::Expr(Expr::Bool(true, prop_line), prop_line),
                ));
                continue;
            }
            self.pos += 1; // '='
            self.skip_ws_and_comments()?;
            if self.pos >= n {
                return Err(InternalErr::Incomplete(self.line));
            }
            let ch = self.chars[self.pos];
            if ch == '"' || ch == '\'' {
                let (val, next, nl) =
                    scan_jsx_prop_string(&self.chars, self.pos, self.line, self.closed)?;
                self.pos = next;
                self.line = nl;
                raw_props.push((prop_name, PropAst::Str(val, prop_line)));
            } else if ch == '{' {
                let (content, line) = self.scan_braced_content()?;
                let p_ast = self.parse_prop_brace(&tag, &prop_name, &content, line)?;
                raw_props.push((prop_name, p_ast));
            } else {
                return Err(parse_err(
                    "syntax",
                    format!("expected prop value for \"{prop_name}\""),
                    prop_line,
                ));
            }
        }

        self.element_count += 1;
        if self.element_count > MAX_ELEMENTS {
            return Err(parse_err(
                "too-large",
                format!("more than {MAX_ELEMENTS} elements"),
                tag_line,
            ));
        }

        let Some(spec) = catalog_components().get(&tag) else {
            return Err(parse_err(
                "unknown-component",
                format!("unknown component \"{tag}\""),
                tag_line,
            ));
        };

        if let Some(req_parent) = spec.parent.as_deref()
            && parent.is_none_or(|(ptag, _, _)| ptag != req_parent)
        {
            return Err(parse_err(
                "bad-child",
                format!("<{tag}> must be inside <{req_parent}>"),
                tag_line,
            ));
        }
        if let Some((ptag, pspec, _)) = parent {
            match &pspec.children {
                CatalogChildren::Mode(m) if m == "none" || m == "text" => {
                    return Err(parse_err(
                        "bad-child",
                        format!("<{ptag}> cannot contain <{tag}>"),
                        tag_line,
                    ));
                }
                CatalogChildren::Tags(tags) if !tags.iter().any(|t| t == &tag) => {
                    return Err(parse_err(
                        "bad-child",
                        format!("<{ptag}> cannot contain <{tag}>"),
                        tag_line,
                    ));
                }
                _ => {}
            }
        }

        let parent_table_cols = parent.and_then(|(_, _, c)| c);
        let mut props = BTreeMap::new();
        let mut table_cols = None;
        for (rp_name, rp_val) in raw_props {
            let Some(p_spec) = spec.prop(&rp_name) else {
                self.warnings.push(format!("unknown-prop {tag}.{rp_name}"));
                continue;
            };
            if let Some(checked) =
                self.check_prop(&tag, &rp_name, p_spec, rp_val, parent_table_cols)?
            {
                if tag == "Table"
                    && rp_name == "columns"
                    && let PropAst::Expr(ref expr, _) = checked
                {
                    table_cols = self.static_list_length(expr);
                }
                props.insert(rp_name, checked);
            }
        }

        for (p_name, p_spec) in &spec.props {
            if p_spec.required && !props.contains_key(p_name) {
                return Err(parse_err(
                    "missing-prop",
                    format!("missing required prop \"{p_name}\" on <{tag}>"),
                    tag_line,
                ));
            }
        }

        let mut element = ElementAst {
            id,
            tag,
            props,
            children: Vec::new(),
        };
        if self_closing {
            return Ok(element);
        }

        match self.parse_children(&mut element, spec, table_cols, depth) {
            Ok(()) => Ok(element),
            Err(InternalErr::Incomplete(_)) if !self.closed => {
                self.hit_incomplete = true;
                Ok(element)
            }
            Err(e) => Err(e),
        }
    }

    fn parse_children(
        &mut self,
        element: &mut ElementAst,
        spec: &CatalogComponentSpec,
        table_cols: Option<usize>,
        depth: usize,
    ) -> Result<(), InternalErr> {
        let n = self.chars.len();
        let mut ast_slot = 0usize;

        loop {
            if self.pos >= n {
                return Err(InternalErr::Incomplete(self.line));
            }
            let ch = self.chars[self.pos];
            if ch == '<' && self.pos + 1 < n && self.chars[self.pos + 1] == '/' {
                let close_line = self.line;
                self.pos += 2;
                while self.pos < n && matches!(self.chars[self.pos], ' ' | '\t' | '\r' | '\n') {
                    if self.chars[self.pos] == '\n' {
                        self.line += 1;
                    }
                    self.pos += 1;
                }
                let c_start = self.pos;
                while self.pos < n && is_tag_part(self.chars[self.pos]) {
                    self.pos += 1;
                }
                let close_name = slice_str(&self.chars, c_start, self.pos);
                while self.pos < n && matches!(self.chars[self.pos], ' ' | '\t' | '\r' | '\n') {
                    if self.chars[self.pos] == '\n' {
                        self.line += 1;
                    }
                    self.pos += 1;
                }
                if self.pos >= n {
                    return Err(InternalErr::Incomplete(close_line));
                }
                if self.chars[self.pos] != '>' {
                    return Err(parse_err(
                        "syntax",
                        format!("expected \">\" in </{close_name}>"),
                        close_line,
                    ));
                }
                self.pos += 1;
                if close_name != element.tag {
                    return Err(parse_err(
                        "syntax",
                        format!(
                            "mismatched closing tag </{close_name}> for <{}>",
                            element.tag
                        ),
                        close_line,
                    ));
                }
                return Ok(());
            }

            if ch == '<' {
                if self.pos + 1 >= n {
                    return Err(InternalErr::Incomplete(self.line));
                }
                if !is_text_lt_follower(self.chars[self.pos + 1]) {
                    let child_id = format!("{}.{}", element.id, ast_slot);
                    ast_slot += 1;
                    let el = self.parse_element(
                        child_id,
                        Some((&element.tag, spec, table_cols)),
                        depth + 1,
                    )?;
                    element.children.push(ChildAst::El(el));
                    if self.hit_incomplete {
                        return Ok(());
                    }
                    continue;
                }
            }

            if ch == '{' {
                let child_id = format!("{}.{}", element.id, ast_slot);
                ast_slot += 1;
                if let Some(child) =
                    self.parse_braced_child(child_id, &element.tag, spec, table_cols, depth)?
                {
                    element.children.push(child);
                }
                if self.hit_incomplete {
                    return Ok(());
                }
                continue;
            }

            let text_start = self.pos;
            let text_line = self.line;
            let mut hit_trailing_lt = false;
            while self.pos < n {
                let c = self.chars[self.pos];
                if c == '{' {
                    break;
                }
                if c == '<' {
                    if self.pos + 1 >= n {
                        if !self.closed {
                            hit_trailing_lt = true;
                        }
                        break;
                    }
                    if !is_text_lt_follower(self.chars[self.pos + 1]) {
                        break;
                    }
                }
                if c == '\n' {
                    self.line += 1;
                }
                self.pos += 1;
            }
            let raw_text = slice_str(&self.chars, text_start, self.pos);
            if !raw_text.trim().is_empty() {
                match &spec.children {
                    CatalogChildren::Mode(m) if m == "none" => {
                        return Err(parse_err(
                            "bad-child",
                            format!("<{}> cannot contain text", element.tag),
                            text_line,
                        ));
                    }
                    CatalogChildren::Tags(_) => {
                        return Err(parse_err(
                            "bad-child",
                            format!("<{}> cannot contain text", element.tag),
                            text_line,
                        ));
                    }
                    _ => {}
                }
                element
                    .children
                    .push(ChildAst::Text(normalize_jsx_text(&raw_text)));
            } else if !raw_text.is_empty()
                && raw_text.chars().all(|c| c == ' ' || c == '\t')
                && matches!(&spec.children, CatalogChildren::Mode(m) if m != "none")
                && matches!(element.children.last(), Some(ChildAst::Expr(_)))
                && self.chars.get(self.pos) == Some(&'{')
            {
                // `{n} {unit}`: JSX keeps a space between two values of one line (and drops blank
                // text with a line break). Without it, `{5} {3}` would show 53.
                element.children.push(ChildAst::Text(raw_text));
            }
            if hit_trailing_lt {
                return Err(InternalErr::Incomplete(self.line));
            }
        }
    }

    fn parse_braced_child(
        &mut self,
        child_id: String,
        parent_tag: &str,
        parent_spec: &CatalogComponentSpec,
        table_cols: Option<usize>,
        depth: usize,
    ) -> Result<Option<ChildAst>, InternalErr> {
        let n = self.chars.len();
        let brace_line = self.line;
        self.pos += 1; // '{'

        if let Some(probe) = self.find_conditional_jsx(brace_line)? {
            let cond_expr = parse_expr_string(&probe.cond_text, brace_line)?;
            self.check_expr(&cond_expr, &HashSet::new(), false)?;
            self.pos = probe.elem_pos;
            self.line = probe.elem_line;

            if !probe.is_tern {
                let el = self.parse_element(
                    child_id,
                    Some((parent_tag, parent_spec, table_cols)),
                    depth + 1,
                )?;
                if !self.hit_incomplete {
                    let _ = self.consume_conditional_closing(probe.has_paren)?;
                }
                return Ok(Some(ChildAst::And(cond_expr, el)));
            }

            let yes_el = self.parse_element(
                child_id.clone(),
                Some((parent_tag, parent_spec, table_cols)),
                depth + 1,
            )?;
            if self.hit_incomplete {
                return Ok(Some(ChildAst::Tern(cond_expr, yes_el, None)));
            }
            macro_rules! partial_yes {
                () => {{
                    self.hit_incomplete = true;
                    return Ok(Some(ChildAst::Tern(cond_expr, yes_el, None)));
                }};
            }

            if !self.skip_ws_streaming()? {
                partial_yes!();
            }
            if probe.has_paren {
                if self.pos >= n {
                    if !self.closed {
                        partial_yes!();
                    }
                    return Err(InternalErr::Incomplete(self.line));
                }
                if self.chars[self.pos] != ')' {
                    return Err(parse_err(
                        "syntax",
                        "expected \")\" after ternary branch",
                        self.line,
                    ));
                }
                self.pos += 1;
                if !self.skip_ws_streaming()? {
                    partial_yes!();
                }
            }
            if self.pos >= n {
                if !self.closed {
                    partial_yes!();
                }
                return Err(InternalErr::Incomplete(self.line));
            }
            if self.chars[self.pos] != ':' {
                return Err(parse_err(
                    "syntax",
                    "expected \":\" in ternary expression",
                    self.line,
                ));
            }
            self.pos += 1;
            if !self.skip_ws_streaming()? {
                partial_yes!();
            }
            if self.pos >= n {
                if !self.closed {
                    partial_yes!();
                }
                return Err(InternalErr::Incomplete(self.line));
            }

            let mut no_el = None;
            let mut no_has_paren = false;
            if self.chars[self.pos] == '(' || self.chars[self.pos] == '<' {
                if self.chars[self.pos] == '(' {
                    no_has_paren = true;
                    self.pos += 1;
                    if !self.skip_ws_streaming()? {
                        partial_yes!();
                    }
                    if self.pos >= n {
                        if !self.closed {
                            partial_yes!();
                        }
                        return Err(InternalErr::Incomplete(self.line));
                    }
                    if self.chars[self.pos] != '<' {
                        return Err(parse_err(
                            "syntax",
                            "expected JSX element after \"(\" in ternary",
                            self.line,
                        ));
                    }
                }
                match self.parse_element(
                    child_id,
                    Some((parent_tag, parent_spec, table_cols)),
                    depth + 1,
                ) {
                    Ok(el) => no_el = Some(el),
                    Err(InternalErr::Incomplete(_)) if !self.closed => {
                        partial_yes!();
                    }
                    Err(e) => return Err(e),
                }
                if self.hit_incomplete {
                    return Ok(Some(ChildAst::Tern(cond_expr, yes_el, no_el)));
                }
            } else {
                let w_start = self.pos;
                while self.pos < n && is_id_part(self.chars[self.pos]) {
                    self.pos += 1;
                }
                let word = slice_str(&self.chars, w_start, self.pos);
                if !word.is_empty() && self.pos >= n && !self.closed && "null".starts_with(&word) {
                    partial_yes!();
                }
                if word != "null" {
                    return Err(parse_err(
                        "syntax",
                        "expected JSX element or \"null\" in ternary false branch",
                        self.line,
                    ));
                }
            }

            let _ = self.consume_conditional_closing(no_has_paren)?;
            return Ok(Some(ChildAst::Tern(cond_expr, yes_el, no_el)));
        }

        self.pos -= 1; // rewind to '{'
        let (content, line) = self.scan_braced_content()?;
        let inner = content.trim();
        if inner.is_empty() || is_only_comments(inner) {
            return Ok(None);
        }
        let expr = parse_expr_string(&content, line)?;
        match &parent_spec.children {
            CatalogChildren::Mode(m) if m == "none" => {
                return Err(parse_err(
                    "bad-child",
                    format!("<{parent_tag}> cannot contain expressions"),
                    line,
                ));
            }
            _ => {}
        }
        self.check_expr(&expr, &HashSet::new(), false)?;
        if matches!(parent_spec.children, CatalogChildren::Tags(_)) {
            return Err(parse_err(
                "bad-child",
                format!("<{parent_tag}> cannot contain expression children"),
                line,
            ));
        }
        Ok(Some(ChildAst::Expr(expr)))
    }

    fn consume_conditional_closing(&mut self, has_paren: bool) -> Result<bool, InternalErr> {
        let n = self.chars.len();
        if !self.skip_ws_streaming()? {
            return Ok(false);
        }
        if has_paren {
            if self.pos >= n {
                if !self.closed {
                    self.hit_incomplete = true;
                    return Ok(false);
                }
                return Err(InternalErr::Incomplete(self.line));
            }
            if self.chars[self.pos] != ')' {
                return Err(parse_err(
                    "syntax",
                    "expected \")\" after conditional element",
                    self.line,
                ));
            }
            self.pos += 1;
            if !self.skip_ws_streaming()? {
                return Ok(false);
            }
        }
        if self.pos >= n {
            if !self.closed {
                self.hit_incomplete = true;
                return Ok(false);
            }
            return Err(InternalErr::Incomplete(self.line));
        }
        if self.chars[self.pos] != '}' {
            return Err(parse_err(
                "syntax",
                "expected \"}\" after conditional element",
                self.line,
            ));
        }
        self.pos += 1;
        Ok(true)
    }

    fn find_conditional_jsx(&self, brace_line: usize) -> Result<Option<CondProbe>, InternalErr> {
        let n = self.chars.len();
        let start_pos = self.pos;
        let mut i = start_pos;
        let mut line = self.line;
        let mut depth = 0usize;

        let skip_ws = |mut j: usize, mut j_line: usize| -> (usize, usize, bool) {
            while j < n {
                let c = self.chars[j];
                if c == ' ' || c == '\t' || c == '\r' {
                    j += 1;
                    continue;
                }
                if c == '\n' {
                    j_line += 1;
                    j += 1;
                    continue;
                }
                if c == '/' {
                    if j + 1 >= n {
                        return (j, j_line, !self.closed);
                    }
                    if self.chars[j + 1] == '/' {
                        j += 2;
                        while j < n && self.chars[j] != '\n' {
                            j += 1;
                        }
                        if j >= n {
                            return (j, j_line, !self.closed);
                        }
                        continue;
                    }
                    if self.chars[j + 1] == '*' {
                        let Some(end) = find_block_comment_end(&self.chars, j + 2) else {
                            return (j, j_line, !self.closed);
                        };
                        j_line += count_newlines(&self.chars, j, end + 2);
                        j = end + 2;
                        continue;
                    }
                }
                break;
            }
            (j, j_line, j >= n && !self.closed)
        };

        let probe_el = |is_tern: bool, op_pos: usize, after_op: usize, after_line: usize| {
            let (mut j, mut j_line, inc) = skip_ws(after_op, after_line);
            if inc {
                return Err(InternalErr::Incomplete(brace_line));
            }
            let mut has_paren = false;
            if j < n && self.chars[j] == '(' {
                has_paren = true;
                let (j2, jl2, inc2) = skip_ws(j + 1, j_line);
                if inc2 {
                    return Err(InternalErr::Incomplete(brace_line));
                }
                j = j2;
                j_line = jl2;
            }
            if j < n && self.chars[j] == '<' {
                if j + 1 >= n && !self.closed {
                    return Err(InternalErr::Incomplete(brace_line));
                }
                return Ok(Some(CondProbe {
                    is_tern,
                    cond_text: slice_str(&self.chars, start_pos, op_pos),
                    has_paren,
                    elem_pos: j,
                    elem_line: j_line,
                }));
            }
            Ok(None)
        };

        while i < n {
            let ch = self.chars[i];
            if ch == '"' || ch == '\'' {
                match scan_quoted_string(&self.chars, i, line, self.closed) {
                    Ok((_, next, nl)) => {
                        i = next;
                        line = nl;
                        continue;
                    }
                    Err(_) => return Ok(None),
                }
            }
            if ch == '`' {
                match scan_template_literal(&self.chars, i, line, self.closed) {
                    Ok((_, _, next, nl)) => {
                        i = next;
                        line = nl;
                        continue;
                    }
                    Err(_) => return Ok(None),
                }
            }
            if ch == '/' && i + 1 < n && self.chars[i + 1] == '/' {
                while i < n && self.chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if ch == '/' && i + 1 < n && self.chars[i + 1] == '*' {
                let Some(end) = find_block_comment_end(&self.chars, i + 2) else {
                    return Ok(None);
                };
                line += count_newlines(&self.chars, i, end + 2);
                i = end + 2;
                continue;
            }
            if matches!(ch, '(' | '[' | '{') {
                depth += 1;
                i += 1;
                continue;
            }
            if matches!(ch, ')' | ']' | '}') {
                if depth == 0 {
                    return Ok(None);
                }
                depth -= 1;
                i += 1;
                continue;
            }
            if depth == 0 && ch == '?' && i + 1 < n && self.chars[i + 1] == '?' {
                i += 2;
                continue;
            }
            if depth == 0 && ch == '?' {
                return probe_el(true, i, i + 1, line);
            }
            if depth == 0 && ch == '&' && i + 1 < n && self.chars[i + 1] == '&' {
                if let Some(found) = probe_el(false, i, i + 2, line)? {
                    return Ok(Some(found));
                }
                i += 2;
                continue;
            }
            if ch == '\n' {
                line += 1;
            }
            i += 1;
        }
        Ok(None)
    }

    fn scan_braced_content(&mut self) -> Result<(String, usize), InternalErr> {
        let n = self.chars.len();
        let start_line = self.line;
        self.pos += 1; // '{'
        let content_start = self.pos;
        let mut depth = 1usize;
        while self.pos < n && depth > 0 {
            let ch = self.chars[self.pos];
            if ch == '"' || ch == '\'' {
                let (_, next, nl) =
                    scan_quoted_string(&self.chars, self.pos, self.line, self.closed)?;
                self.pos = next;
                self.line = nl;
                continue;
            }
            if ch == '`' {
                let (_, _, next, nl) =
                    scan_template_literal(&self.chars, self.pos, self.line, self.closed)?;
                self.pos = next;
                self.line = nl;
                continue;
            }
            if ch == '/' && self.pos + 1 < n && self.chars[self.pos + 1] == '/' {
                while self.pos < n && self.chars[self.pos] != '\n' {
                    self.pos += 1;
                }
                continue;
            }
            if ch == '/' && self.pos + 1 < n && self.chars[self.pos + 1] == '*' {
                let Some(end) = find_block_comment_end(&self.chars, self.pos + 2) else {
                    return if !self.closed {
                        Err(InternalErr::Incomplete(self.line))
                    } else {
                        Err(parse_err(
                            "unexpected-end",
                            "unterminated comment",
                            self.line,
                        ))
                    };
                };
                self.line += count_newlines(&self.chars, self.pos, end + 2);
                self.pos = end + 2;
                continue;
            }
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
            } else if ch == '\n' {
                self.line += 1;
            }
            self.pos += 1;
        }
        if depth > 0 {
            return Err(InternalErr::Incomplete(start_line));
        }
        Ok((
            slice_str(&self.chars, content_start, self.pos - 1),
            start_line,
        ))
    }

    fn parse_prop_brace(
        &self,
        tag: &str,
        prop_name: &str,
        content: &str,
        line: usize,
    ) -> Result<PropAst, InternalErr> {
        let is_action = catalog_components()
            .get(tag)
            .and_then(|c| c.prop(prop_name))
            .is_some_and(|p| p.kind == "action");
        if is_action {
            Ok(PropAst::Action(parse_action_string(content, line)?, line))
        } else {
            Ok(PropAst::Expr(parse_expr_string(content, line)?, line))
        }
    }

    fn check_prop(
        &mut self,
        tag: &str,
        prop_name: &str,
        spec: &CatalogPropSpec,
        prop: PropAst,
        table_cols: Option<usize>,
    ) -> Result<Option<PropAst>, InternalErr> {
        let line = prop.line();
        match spec.kind.as_str() {
            "action" => {
                let PropAst::Action(ref act, _) = prop else {
                    return Err(parse_err(
                        "bad-prop",
                        format!("{tag}.{prop_name} must be an event handler"),
                        line,
                    ));
                };
                if tag == "Button"
                    && prop_name == "onClick"
                    && let ActionAst::Setter { setter, line: al } = act
                {
                    return Err(parse_err(
                        "bad-prop",
                        format!("Button.onClick cannot be a bare setter \"{setter}\""),
                        *al,
                    ));
                }
                match act {
                    ActionAst::Setter { setter, line: al } => {
                        if !matches!(self.scope.get(setter), Some(e) if e.kind == ScopeKind::Setter)
                        {
                            return Err(parse_err(
                                "unknown-name",
                                format!("unknown setter \"{setter}\""),
                                *al,
                            ));
                        }
                    }
                    ActionAst::Arrow { param, calls } => {
                        for call in calls {
                            if !matches!(self.scope.get(&call.setter), Some(e) if e.kind == ScopeKind::Setter)
                            {
                                return Err(parse_err(
                                    "unknown-name",
                                    format!("unknown setter \"{}\"", call.setter),
                                    call.line,
                                ));
                            }
                            let mut locals = HashSet::new();
                            if let Some(p) = param {
                                locals.insert(p.as_str());
                            }
                            if let Some(u) = &call.updater_param {
                                locals.insert(u.as_str());
                            }
                            self.check_expr(&call.expr, &locals, false)?;
                        }
                    }
                }
                Ok(Some(prop))
            }
            "string" => match &prop {
                PropAst::Str(_, _) => Ok(Some(prop)),
                PropAst::Expr(expr, _) => {
                    let t = self.check_expr(expr, &HashSet::new(), false)?;
                    if matches!(t, StaticKind::List | StaticKind::Pairs) {
                        return Err(parse_err(
                            "bad-prop",
                            format!("{tag}.{prop_name} cannot be a list"),
                            line,
                        ));
                    }
                    Ok(Some(prop))
                }
                _ => Err(parse_err(
                    "bad-prop",
                    format!("{tag}.{prop_name} must be text"),
                    line,
                )),
            },
            "enum" => match &prop {
                PropAst::Str(v, _) => {
                    if !spec.values.iter().any(|allowed| allowed == v) {
                        self.warnings.push(format!("bad-value {tag}.{prop_name}"));
                        Ok(None)
                    } else {
                        Ok(Some(prop))
                    }
                }
                PropAst::Expr(expr, _) => {
                    let t = self.check_expr(expr, &HashSet::new(), false)?;
                    if matches!(t, StaticKind::List | StaticKind::Pairs) {
                        return Err(parse_err(
                            "bad-prop",
                            format!("{tag}.{prop_name} cannot be a list"),
                            line,
                        ));
                    }
                    if let Expr::Str(v, _) = expr
                        && !spec.values.iter().any(|allowed| allowed == v)
                    {
                        self.warnings.push(format!("bad-value {tag}.{prop_name}"));
                        return Ok(None);
                    }
                    Ok(Some(prop))
                }
                _ => Err(parse_err(
                    "bad-prop",
                    format!("{tag}.{prop_name} must be a string"),
                    line,
                )),
            },
            "number" => {
                let PropAst::Expr(expr, _) = &prop else {
                    return Err(parse_err(
                        "bad-prop",
                        format!("{tag}.{prop_name} must be a number"),
                        line,
                    ));
                };
                let t = self.check_expr(expr, &HashSet::new(), false)?;
                if !matches!(t, StaticKind::Number | StaticKind::Any) {
                    return Err(parse_err(
                        "bad-prop",
                        format!("{tag}.{prop_name} must be a number"),
                        line,
                    ));
                }
                Ok(Some(prop))
            }
            "list" => {
                let PropAst::Expr(expr, _) = &prop else {
                    return Err(parse_err(
                        "bad-prop",
                        format!("{tag}.{prop_name} must be a list"),
                        line,
                    ));
                };
                self.check_expr(expr, &HashSet::new(), false)?;
                if !self.is_list_expr(expr) {
                    return Err(parse_err(
                        "bad-prop",
                        format!("{tag}.{prop_name} must be a list"),
                        line,
                    ));
                }
                let len = self.static_list_length(expr);
                if let (Some(max_items), Some(l)) = (spec.max_items, len)
                    && l > max_items
                {
                    return Err(parse_err(
                        "too-large",
                        format!("{tag}.{prop_name} exceeds {max_items} items"),
                        line,
                    ));
                }
                if tag == "Tr"
                    && prop_name == "cells"
                    && let (Some(cols), Some(l)) = (table_cols, len)
                    && l > cols
                {
                    return Err(parse_err(
                        "bad-prop",
                        format!("Tr.cells has {l} items, more than {cols} columns"),
                        line,
                    ));
                }
                Ok(Some(prop))
            }
            "pairs" => {
                let PropAst::Expr(expr, _) = &prop else {
                    return Err(parse_err(
                        "bad-prop",
                        format!("{tag}.{prop_name} must be a list of [label, number] pairs"),
                        line,
                    ));
                };
                self.check_expr(expr, &HashSet::new(), false)?;
                if !self.is_pairs_expr(expr) {
                    return Err(parse_err(
                        "bad-prop",
                        format!("{tag}.{prop_name} must be a list of [label, number] pairs"),
                        line,
                    ));
                }
                if let (Some(max_items), Some(l)) = (spec.max_items, self.static_list_length(expr))
                    && l > max_items
                {
                    return Err(parse_err(
                        "too-large",
                        format!("{tag}.{prop_name} exceeds {max_items} items"),
                        line,
                    ));
                }
                Ok(Some(prop))
            }
            _ => Ok(Some(prop)),
        }
    }

    fn is_list_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Arr(_, _) => true,
            Expr::Id(name, _) => self
                .scope
                .get(name)
                .is_some_and(|e| matches!(e.ty, StaticKind::List | StaticKind::Pairs)),
            Expr::Tern(_, yes, no, _) => self.is_list_expr(yes) && self.is_list_expr(no),
            _ => false,
        }
    }

    fn is_pairs_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Arr(items, _) => items
                .iter()
                .all(|item| matches!(item, Expr::Arr(pair, _) if pair.len() == 2)),
            Expr::Id(name, _) => self
                .scope
                .get(name)
                .is_some_and(|e| e.ty == StaticKind::Pairs),
            Expr::Tern(_, yes, no, _) => self.is_pairs_expr(yes) && self.is_pairs_expr(no),
            _ => false,
        }
    }

    fn static_list_length(&self, expr: &Expr) -> Option<usize> {
        match expr {
            Expr::Arr(items, _) => Some(items.len()),
            Expr::Id(name, _) => self.scope.get(name).and_then(|e| e.list_len),
            Expr::Tern(_, yes, no, _) => Some(
                self.static_list_length(yes)?
                    .max(self.static_list_length(no)?),
            ),
            _ => None,
        }
    }

    // The error is in a box: this function calls itself once for each operator of an expression,
    // and in a debug build each `?` keeps room for the error in the frame.
    fn check_expr(
        &self,
        expr: &Expr,
        locals: &HashSet<&str>,
        must_be_constant: bool,
    ) -> Result<StaticKind, Box<InternalErr>> {
        match expr {
            Expr::Num(_, _) => Ok(StaticKind::Number),
            Expr::Str(_, _) => Ok(StaticKind::String),
            Expr::Bool(_, _) => Ok(StaticKind::Boolean),
            Expr::Null(_) => Ok(StaticKind::Null),
            Expr::Id(name, line) => {
                if must_be_constant {
                    return Err(Box::new(parse_err(
                        "not-constant",
                        format!("initial state cannot reference \"{name}\""),
                        *line,
                    )));
                }
                if locals.contains(name.as_str()) {
                    return Ok(StaticKind::Any);
                }
                let Some(entry) = self.scope.get(name) else {
                    return Err(Box::new(parse_err(
                        "unknown-name",
                        format!("unknown name \"{name}\""),
                        *line,
                    )));
                };
                if entry.kind == ScopeKind::Setter {
                    return Err(Box::new(parse_err(
                        "unknown-name",
                        format!("unknown name \"{name}\""),
                        *line,
                    )));
                }
                Ok(entry.ty)
            }
            Expr::Arr(items, _) => {
                let mut all_pairs = !items.is_empty();
                for item in items {
                    self.check_expr(item, locals, must_be_constant)?;
                    if !matches!(item, Expr::Arr(pair, _) if pair.len() == 2) {
                        all_pairs = false;
                    }
                }
                Ok(if all_pairs {
                    StaticKind::Pairs
                } else {
                    StaticKind::List
                })
            }
            Expr::Tpl(_, exprs, _) => {
                for e in exprs {
                    self.check_expr(e, locals, must_be_constant)?;
                }
                Ok(StaticKind::String)
            }
            Expr::Unary(op, arg, _) => {
                self.check_expr(arg, locals, must_be_constant)?;
                Ok(if *op == "!" {
                    StaticKind::Boolean
                } else {
                    StaticKind::Number
                })
            }
            Expr::Bin(op, left, right, _) => {
                let lt = self.check_expr(left, locals, must_be_constant)?;
                let rt = self.check_expr(right, locals, must_be_constant)?;
                Ok(match *op {
                    "+" if matches!(lt, StaticKind::String) || matches!(rt, StaticKind::String) => {
                        StaticKind::String
                    }
                    "+" | "-" | "*" | "/" | "%" => StaticKind::Number,
                    "===" | "!==" | "<" | "<=" | ">" | ">=" => StaticKind::Boolean,
                    _ => StaticKind::Any,
                })
            }
            Expr::Tern(cond, yes, no, _) => {
                self.check_expr(cond, locals, must_be_constant)?;
                let yt = self.check_expr(yes, locals, must_be_constant)?;
                let nt = self.check_expr(no, locals, must_be_constant)?;
                Ok(if yt == nt { yt } else { StaticKind::Any })
            }
            Expr::Index(obj, idx, _) => {
                self.check_expr(obj, locals, must_be_constant)?;
                self.check_expr(idx, locals, must_be_constant)?;
                Ok(StaticKind::Any)
            }
            Expr::Len(obj, _) => {
                self.check_expr(obj, locals, must_be_constant)?;
                Ok(StaticKind::Number)
            }
            Expr::ToFixed(obj, digits, _) => {
                self.check_expr(obj, locals, must_be_constant)?;
                if let Some(d) = digits {
                    self.check_expr(d, locals, must_be_constant)?;
                }
                Ok(StaticKind::String)
            }
            Expr::ToLocale(obj, _) => {
                self.check_expr(obj, locals, must_be_constant)?;
                Ok(StaticKind::String)
            }
            Expr::Math(_, args, _) => {
                for a in args {
                    self.check_expr(a, locals, must_be_constant)?;
                }
                Ok(StaticKind::Number)
            }
        }
    }
}

// ============================================================================
// Safe Evaluator & Runtime
// ============================================================================

struct EvalBudget {
    steps: usize,
}

fn eval_expr(expr: &Expr, env: &HashMap<String, Val>, budget: &mut EvalBudget) -> Val {
    budget.steps += 1;
    if budget.steps > MAX_EVAL_STEPS {
        return Val::Na;
    }
    match expr {
        Expr::Num(v, _) => Val::Num(normalize_zero(*v)),
        Expr::Str(s, _) => {
            if char_len(s) > MAX_TEXT_CHARS {
                Val::Na
            } else {
                Val::Str(s.clone())
            }
        }
        Expr::Bool(b, _) => Val::Bool(*b),
        Expr::Null(_) => Val::Null,
        Expr::Id(name, _) => env.get(name).cloned().unwrap_or(Val::Na),
        Expr::Arr(items, _) => Val::List(Arc::new(
            items.iter().map(|i| eval_expr(i, env, budget)).collect(),
        )),
        Expr::Tpl(quasis, exprs, _) => template_value(quasis, exprs, env, budget),
        Expr::Unary(op, arg, _) => {
            let v = eval_expr(arg, env, budget);
            if matches!(v, Val::Na) {
                return Val::Na;
            }
            if *op == "!" {
                return Val::Bool(!v.is_truthy());
            }
            let Val::Num(n) = v else {
                return Val::Na;
            };
            Val::Num(normalize_zero(if *op == "-" { -n } else { n }))
        }
        Expr::Bin(op, left, right, _) => {
            if *op == "&&" {
                let l = eval_expr(left, env, budget);
                if matches!(l, Val::Na) {
                    return Val::Na;
                }
                return if l.is_truthy() {
                    eval_expr(right, env, budget)
                } else {
                    l
                };
            }
            if *op == "||" {
                let l = eval_expr(left, env, budget);
                if matches!(l, Val::Na) {
                    return Val::Na;
                }
                return if l.is_truthy() {
                    l
                } else {
                    eval_expr(right, env, budget)
                };
            }
            if *op == "??" {
                let l = eval_expr(left, env, budget);
                if matches!(l, Val::Na) {
                    return Val::Na;
                }
                return if !matches!(l, Val::Null) {
                    l
                } else {
                    eval_expr(right, env, budget)
                };
            }

            let l = eval_expr(left, env, budget);
            let r = eval_expr(right, env, budget);
            if matches!(l, Val::Na) || matches!(r, Val::Na) {
                return Val::Na;
            }
            apply_binary(op, l, r)
        }
        Expr::Tern(cond, yes, no, _) => {
            if eval_expr(cond, env, budget).is_truthy() {
                eval_expr(yes, env, budget)
            } else {
                eval_expr(no, env, budget)
            }
        }
        Expr::Index(obj, idx, _) => {
            let o = eval_expr(obj, env, budget);
            let i = eval_expr(idx, env, budget);
            index_value(o, i)
        }
        Expr::Len(obj, _) => match eval_expr(obj, env, budget) {
            Val::List(items) => Val::Num(items.len() as f64),
            Val::Str(s) => Val::Num(char_len(&s) as f64),
            _ => Val::Na,
        },
        Expr::ToFixed(obj, digits, _) => {
            let Val::Num(n) = eval_expr(obj, env, budget) else {
                return Val::Na;
            };
            let d_val = match digits {
                Some(d_expr) => eval_expr(d_expr, env, budget),
                None => Val::Num(0.0),
            };
            fixed_value(n, d_val)
        }
        Expr::ToLocale(obj, _) => {
            let Val::Num(n) = eval_expr(obj, env, budget) else {
                return Val::Na;
            };
            match format_iui_locale(n) {
                Some(s) => Val::Str(s),
                None => Val::Na,
            }
        }
        Expr::Math(mfn, args, _) => {
            let mut vals = Vec::with_capacity(args.len());
            for a in args {
                let Val::Num(v) = eval_expr(a, env, budget) else {
                    return Val::Na;
                };
                vals.push(v);
            }
            math_value(mfn, vals)
        }
    }
}

// The parts of `eval_expr` that do not go down the tree. They are functions of their own (and not
// inlined), because `eval_expr` calls itself once for each operator: its frame must stay small.

#[inline(never)]
fn apply_binary(op: &str, l: Val, r: Val) -> Val {
    match op {
        "===" => Val::Bool(l.strict_eq(&r)),
        "!==" => Val::Bool(!l.strict_eq(&r)),
        "<" | "<=" | ">" | ">=" => match (l, r) {
            (Val::Num(a), Val::Num(b)) => Val::Bool(match op {
                "<" => a < b,
                "<=" => a <= b,
                ">" => a > b,
                _ => a >= b,
            }),
            (Val::Str(a), Val::Str(b)) => Val::Bool(match op {
                "<" => a < b,
                "<=" => a <= b,
                ">" => a > b,
                _ => a >= b,
            }),
            _ => Val::Na,
        },
        "+" => match (l, r) {
            (Val::Str(ls), rs) => {
                let combined = format!("{ls}{}", rs.format_value());
                if char_len(&combined) > MAX_TEXT_CHARS {
                    Val::Na
                } else {
                    Val::Str(combined)
                }
            }
            (ls, Val::Str(rs)) => {
                let combined = format!("{}{rs}", ls.format_value());
                if char_len(&combined) > MAX_TEXT_CHARS {
                    Val::Na
                } else {
                    Val::Str(combined)
                }
            }
            (Val::Num(a), Val::Num(b)) => {
                let res = a + b;
                if res.is_finite() {
                    Val::Num(normalize_zero(res))
                } else {
                    Val::Na
                }
            }
            _ => Val::Na,
        },
        "-" | "*" | "/" | "%" => {
            let (Val::Num(a), Val::Num(b)) = (l, r) else {
                return Val::Na;
            };
            if (op == "/" || op == "%") && b == 0.0 {
                return Val::Na;
            }
            let res = match op {
                "-" => a - b,
                "*" => a * b,
                "/" => a / b,
                _ => a % b,
            };
            if res.is_finite() {
                Val::Num(normalize_zero(res))
            } else {
                Val::Na
            }
        }
        _ => Val::Na,
    }
}

#[inline(never)]
fn index_value(o: Val, i: Val) -> Val {
    let Val::Num(idx_f) = i else {
        return Val::Na;
    };
    if !idx_f.is_finite() || idx_f.fract() != 0.0 || idx_f < 0.0 {
        return Val::Na;
    }
    let ix = idx_f as usize;
    match o {
        Val::List(items) => items.get(ix).cloned().unwrap_or(Val::Na),
        Val::Str(s) => s
            .encode_utf16()
            .nth(ix)
            .map(|unit| Val::Str(String::from_utf16_lossy(&[unit])))
            .unwrap_or(Val::Na),
        _ => Val::Na,
    }
}

#[inline(never)]
fn fixed_value(n: f64, digits: Val) -> Val {
    let Val::Num(df) = digits else {
        return Val::Na;
    };
    if !df.is_finite() || df.fract() != 0.0 || !(0.0..=20.0).contains(&df) {
        return Val::Na;
    }
    match format_iui_to_fixed(n, df as u32) {
        Some(s) => Val::Str(s),
        None => Val::Na,
    }
}

#[inline(never)]
fn math_value(mfn: &MathFn, vals: Vec<f64>) -> Val {
    if vals.is_empty() {
        return Val::Na;
    }
    let res = match mfn {
        MathFn::Round => js_math_round(vals[0]),
        MathFn::Floor => vals[0].floor(),
        MathFn::Ceil => vals[0].ceil(),
        MathFn::Abs => vals[0].abs(),
        MathFn::Sqrt => vals[0].sqrt(),
        MathFn::Pow => {
            if vals.len() < 2 {
                return Val::Na;
            }
            vals[0].powf(vals[1])
        }
        MathFn::Log2 => vals[0].log2(),
        MathFn::Log10 => vals[0].log10(),
        MathFn::Min => vals.into_iter().fold(f64::INFINITY, f64::min),
        MathFn::Max => vals.into_iter().fold(f64::NEG_INFINITY, f64::max),
    };
    if res.is_finite() {
        Val::Num(normalize_zero(res))
    } else {
        Val::Na
    }
}

#[inline(never)]
fn template_value(
    quasis: &[String],
    exprs: &[Expr],
    env: &HashMap<String, Val>,
    budget: &mut EvalBudget,
) -> Val {
    let mut out = quasis.first().cloned().unwrap_or_default();
    if char_len(&out) > MAX_TEXT_CHARS {
        return Val::Na;
    }
    for (idx, e) in exprs.iter().enumerate() {
        let piece = eval_expr(e, env, budget).format_value();
        out.push_str(&piece);
        if let Some(q) = quasis.get(idx + 1) {
            out.push_str(q);
        }
        if char_len(&out) > MAX_TEXT_CHARS {
            return Val::Na;
        }
    }
    Val::Str(out)
}

#[derive(Debug, Clone)]
struct EvalNode {
    id: String,
    tag: String,
    props: BTreeMap<String, PropVal>,
    children: Vec<EvalNode>,
}

#[derive(Debug, Clone)]
enum PropVal {
    Str(String),
    Num(Val),
    List(Vec<String>),
    Pairs(Vec<(String, Val)>),
    Action(String),
}

impl PropVal {
    fn as_str(&self) -> &str {
        match self {
            PropVal::Str(s) => s.as_str(),
            _ => "",
        }
    }
}

struct TabInfo {
    action_id: String,
    current: String,
    options: Vec<String>,
}

fn collect_identities(nodes: &[EvalNode], out: &mut Vec<(String, String)>) {
    for node in nodes {
        if node.tag != "__text__" {
            out.push((node.id.clone(), node.tag.clone()));
        }
        collect_identities(&node.children, out);
    }
}

fn render_snapshot_lines(
    nodes: &[EvalNode],
    tabs_out: &mut Option<&mut Vec<TabInfo>>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for node in nodes {
        visit_snapshot(node, &mut lines, tabs_out);
    }
    lines
}

fn visit_snapshot(
    node: &EvalNode,
    lines: &mut Vec<String>,
    tabs_out: &mut Option<&mut Vec<TabInfo>>,
) {
    let p = &node.props;
    match node.tag.as_str() {
        "__text__" => {
            if let Some(PropVal::Str(txt)) = p.get("value")
                && !txt.is_empty()
            {
                lines.push(txt.clone());
            }
        }
        "Card" => {
            let title = p.get("title").map(PropVal::as_str).unwrap_or("");
            let sub = p.get("subtitle").map(PropVal::as_str).unwrap_or("");
            if !title.is_empty() && !sub.is_empty() {
                lines.push(format!("{title}: {sub}"));
            } else if !title.is_empty() {
                lines.push(title.to_string());
            } else if !sub.is_empty() {
                lines.push(sub.to_string());
            }
            for c in &node.children {
                visit_snapshot(c, lines, tabs_out);
            }
        }
        "Row" | "Col" | "Grid" => {
            for c in &node.children {
                visit_snapshot(c, lines, tabs_out);
            }
        }
        "Text" => {
            let mut text = String::new();
            for c in &node.children {
                if c.tag == "__text__"
                    && let Some(PropVal::Str(s)) = c.props.get("value")
                {
                    text.push_str(s);
                }
            }
            if !text.is_empty() {
                lines.push(text);
            }
        }
        "Badge" => {
            let label = p.get("label").map(PropVal::as_str).unwrap_or("");
            lines.push(format!("({label})"));
        }
        "Metric" => {
            let label = p.get("label").map(PropVal::as_str).unwrap_or("");
            let value = p.get("value").map(PropVal::as_str).unwrap_or("");
            let delta = p.get("delta").map(PropVal::as_str).unwrap_or("");
            if !delta.is_empty() {
                lines.push(format!("{label}: {value} ({delta})"));
            } else {
                lines.push(format!("{label}: {value}"));
            }
        }
        "Button" | "Divider" => {}
        "Slider" => {
            let label = p.get("label").map(PropVal::as_str).unwrap_or("");
            let val = match p.get("value") {
                Some(PropVal::Num(v)) => v.format_value(),
                _ => "n/a".to_string(),
            };
            let min = match p.get("min") {
                Some(PropVal::Num(v)) => v.format_value(),
                _ => "n/a".to_string(),
            };
            let max = match p.get("max") {
                Some(PropVal::Num(v)) => v.format_value(),
                _ => "n/a".to_string(),
            };
            lines.push(format!("{label}: {val} ({min} to {max})"));
        }
        "Tabs" => {
            let current = p
                .get("value")
                .map(PropVal::as_str)
                .unwrap_or("")
                .to_string();
            let options = match p.get("options") {
                Some(PropVal::List(opts)) => opts.clone(),
                _ => Vec::new(),
            };
            let action_id = match p.get("onChange") {
                Some(PropVal::Action(id)) => id.clone(),
                _ => String::new(),
            };
            lines.push(format!("[{current}]"));
            if let Some(out) = tabs_out.as_deref_mut()
                && !action_id.is_empty()
                && options.len() > 1
            {
                out.push(TabInfo {
                    action_id,
                    current,
                    options,
                });
            }
        }
        "Table" => {
            let cols = match p.get("columns") {
                Some(PropVal::List(c)) => c.join(" | "),
                _ => String::new(),
            };
            lines.push(cols);
            let rows: Vec<&EvalNode> = node.children.iter().filter(|c| c.tag == "Tr").collect();
            for row in rows.iter().take(MAX_TABLE_ROWS) {
                let cells = match row.props.get("cells") {
                    Some(PropVal::List(cs)) => cs.join(" | "),
                    _ => String::new(),
                };
                lines.push(cells);
            }
            if rows.len() > MAX_TABLE_ROWS {
                lines.push(format!("+{} more rows", rows.len() - MAX_TABLE_ROWS));
            }
        }
        "BarChart" => {
            let unit = p.get("unit").map(PropVal::as_str).unwrap_or("");
            let suffix = if unit.is_empty() {
                String::new()
            } else {
                format!(" {unit}")
            };
            if let Some(PropVal::Pairs(items)) = p.get("items") {
                for (label, num) in items {
                    lines.push(format!("{label}: {}{suffix}", num.format_value()));
                }
            }
        }
        "Code" => {
            let code = p.get("code").map(PropVal::as_str).unwrap_or("");
            if !code.is_empty() {
                for l in code.split('\n') {
                    lines.push(l.to_string());
                }
            }
        }
        "Progress" => {
            let label = p.get("label").map(PropVal::as_str).unwrap_or("");
            let val = match p.get("value") {
                Some(PropVal::Num(v)) => v.format_value(),
                _ => "n/a".to_string(),
            };
            let max = match p.get("max") {
                Some(PropVal::Num(v)) => v.format_value(),
                _ => "100".to_string(),
            };
            lines.push(format!("{label}: {val}/{max}"));
        }
        _ => {}
    }
}

pub fn parse(source: &str, closed: bool) -> IuiView {
    let mut rt = Runtime::new();
    rt.update(source, closed)
}

#[derive(Debug, Default)]
pub struct Runtime {
    state: HashMap<String, Val>,
    initialized: HashSet<String>,
    setter_to_state: HashMap<String, String>,
    actions: HashMap<String, ActionAst>,
    doc: Option<IuiDoc>,
    last_source: String,
    last_closed: bool,
    last_view: Option<IuiView>,
}

impl Runtime {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, source: &str, closed: bool) -> IuiView {
        if self.doc.is_some()
            && self.last_source == source
            && self.last_closed == closed
            && let Some(ref v) = self.last_view
        {
            return v.clone();
        }
        self.last_source = source.to_string();
        self.last_closed = closed;

        let doc = BlockParser::new(source, closed).parse();
        if doc.status == IuiStatus::Error {
            let view = IuiView {
                status: IuiStatus::Error,
                error: doc.error.clone(),
                warnings: doc.warnings.clone(),
                node_identities: Vec::new(),
            };
            self.doc = Some(doc);
            self.last_view = Some(view.clone());
            return view;
        }

        let mut budget = EvalBudget { steps: 0 };
        let empty_env = HashMap::new();
        for decl in &doc.decls {
            if let DeclAst::State {
                name, setter, init, ..
            } = decl
            {
                self.setter_to_state.insert(setter.clone(), name.clone());
                if self.initialized.insert(name.clone()) {
                    let val = eval_expr(init, &empty_env, &mut budget);
                    self.state.insert(name.clone(), val);
                }
            }
        }

        let (nodes, warnings) = evaluate_doc(&doc, &self.state, &mut self.actions, true);
        let mut node_identities = Vec::new();
        collect_identities(&nodes, &mut node_identities);
        let view = IuiView {
            status: doc.status,
            error: None,
            warnings,
            node_identities,
        };
        self.doc = Some(doc);
        self.last_view = Some(view.clone());
        view
    }

    pub fn dispatch(&mut self, action_id: &str, value: Option<JsonValue>) -> IuiView {
        let Some(doc) = self.doc.clone() else {
            return self.last_view.clone().unwrap_or(IuiView {
                status: IuiStatus::Streaming,
                error: None,
                warnings: Vec::new(),
                node_identities: Vec::new(),
            });
        };
        if doc.status == IuiStatus::Error {
            return self.last_view.clone().unwrap();
        }
        let Some(action) = self.actions.get(action_id).cloned() else {
            return self.last_view.clone().unwrap();
        };

        let ev_val = Val::from_json(value);
        let mut next_state = self.state.clone();
        self.apply_action(&doc, &mut next_state, &action, ev_val);
        self.state = next_state;

        let (nodes, warnings) = evaluate_doc(&doc, &self.state, &mut self.actions, true);
        let mut node_identities = Vec::new();
        collect_identities(&nodes, &mut node_identities);
        let view = IuiView {
            status: doc.status,
            error: None,
            warnings,
            node_identities,
        };
        self.last_view = Some(view.clone());
        view
    }

    pub fn snapshot(&self) -> String {
        let Some(doc) = &self.doc else {
            return String::new();
        };
        if doc.status == IuiStatus::Error {
            return String::new();
        }
        let mut dummy_self_actions = self.actions.clone();
        let (nodes, _) = evaluate_doc(doc, &self.state, &mut dummy_self_actions, false);
        let mut tabs_info = Vec::new();
        let base_lines = {
            let mut slot = Some(&mut tabs_info);
            render_snapshot_lines(&nodes, &mut slot)
        };
        let base_set: HashSet<String> = base_lines.iter().cloned().collect();
        let mut out = base_lines;

        for tab in tabs_info {
            let Some(action) = self.actions.get(&tab.action_id) else {
                continue;
            };
            for opt in tab.options {
                if opt == tab.current {
                    continue;
                }
                let mut sim_state = self.state.clone();
                self.apply_action(doc, &mut sim_state, action, Val::Str(opt.clone()));
                let (sim_nodes, _) = evaluate_doc(doc, &sim_state, &mut dummy_self_actions, false);
                let mut none_slot: Option<&mut Vec<TabInfo>> = None;
                let sim_lines = render_snapshot_lines(&sim_nodes, &mut none_slot);
                let header = format!("[{opt}]");
                let diff: Vec<String> = sim_lines
                    .into_iter()
                    .filter(|l| l != &header && !base_set.contains(l))
                    .collect();
                if !diff.is_empty() {
                    out.push(header);
                    out.extend(diff);
                }
            }
        }
        out.join("\n")
    }

    fn apply_action(
        &self,
        doc: &IuiDoc,
        state_map: &mut HashMap<String, Val>,
        action: &ActionAst,
        event_value: Val,
    ) {
        let mut budget = EvalBudget { steps: 0 };
        let old_env = build_env(doc, state_map, &mut budget);
        let mut next_updates: Vec<(String, Val)> = Vec::new();

        match action {
            ActionAst::Setter { setter, .. } => {
                if let Some(state_name) = self.setter_to_state.get(setter)
                    && !matches!(event_value, Val::Na)
                {
                    next_updates.push((state_name.clone(), event_value));
                }
            }
            ActionAst::Arrow { param, calls } => {
                for call in calls {
                    let Some(state_name) = self.setter_to_state.get(&call.setter) else {
                        continue;
                    };
                    let mut call_env = old_env.clone();
                    if let Some(p) = param {
                        call_env.insert(p.clone(), event_value.clone());
                    }
                    if let Some(u) = &call.updater_param {
                        let prev = next_updates
                            .iter()
                            .rev()
                            .find(|(k, _)| k == state_name)
                            .map(|(_, v)| v.clone())
                            .or_else(|| state_map.get(state_name).cloned())
                            .unwrap_or(Val::Na);
                        call_env.insert(u.clone(), prev);
                    }
                    let computed = eval_expr(&call.expr, &call_env, &mut budget);
                    if !matches!(computed, Val::Na) {
                        next_updates.push((state_name.clone(), computed));
                    }
                }
            }
        }

        for (k, v) in next_updates {
            state_map.insert(k, v);
        }
    }
}

fn build_env(
    doc: &IuiDoc,
    state_map: &HashMap<String, Val>,
    budget: &mut EvalBudget,
) -> HashMap<String, Val> {
    let mut env = HashMap::new();
    for decl in &doc.decls {
        match decl {
            DeclAst::State { name, .. } => {
                env.insert(
                    name.clone(),
                    state_map.get(name).cloned().unwrap_or(Val::Na),
                );
            }
            DeclAst::Const { name, expr, .. } => {
                let val = eval_expr(expr, &env, budget);
                env.insert(name.clone(), val);
            }
        }
    }
    env
}

fn evaluate_doc(
    doc: &IuiDoc,
    state_map: &HashMap<String, Val>,
    actions: &mut HashMap<String, ActionAst>,
    record_actions: bool,
) -> (Vec<EvalNode>, Vec<String>) {
    if record_actions {
        actions.clear();
    }
    let mut budget = EvalBudget { steps: 0 };
    let env = build_env(doc, state_map, &mut budget);
    let mut warnings = doc.warnings.clone();
    let nodes = doc
        .elements
        .iter()
        .map(|el| {
            eval_element(
                el,
                &env,
                &mut budget,
                actions,
                record_actions,
                &mut warnings,
            )
        })
        .collect();
    (nodes, warnings)
}

fn eval_element(
    el: &ElementAst,
    env: &HashMap<String, Val>,
    budget: &mut EvalBudget,
    actions: &mut HashMap<String, ActionAst>,
    record_actions: bool,
    warnings: &mut Vec<String>,
) -> EvalNode {
    let spec = catalog_components().get(&el.tag).expect("checked tag");
    let mut props = BTreeMap::new();

    for (k, prop_ast) in &el.props {
        let Some(p_spec) = spec.prop(k) else {
            continue;
        };
        match prop_ast {
            PropAst::Action(act, _) => {
                let action_id = format!("{}:{k}", el.id);
                if record_actions {
                    actions.insert(action_id.clone(), act.clone());
                }
                props.insert(k.clone(), PropVal::Action(action_id));
            }
            PropAst::Str(s, _) => {
                props.insert(k.clone(), PropVal::Str(s.clone()));
            }
            PropAst::Expr(expr, _) => {
                let raw = eval_expr(expr, env, budget);
                match p_spec.kind.as_str() {
                    "string" => {
                        props.insert(k.clone(), PropVal::Str(raw.format_value()));
                    }
                    "enum" => {
                        let s = raw.format_value();
                        if !p_spec.values.is_empty() && !p_spec.values.iter().any(|v| v == &s) {
                            warnings.push(format!("bad-value {}.{k}", el.tag));
                        } else {
                            props.insert(k.clone(), PropVal::Str(s));
                        }
                    }
                    "number" => {
                        let v = if matches!(raw, Val::Num(_)) {
                            raw
                        } else {
                            Val::Na
                        };
                        props.insert(k.clone(), PropVal::Num(v));
                    }
                    "list" => {
                        let items = match raw {
                            Val::List(arr) => {
                                let lim = p_spec.max_items.unwrap_or(arr.len());
                                arr.iter()
                                    .take(lim)
                                    .map(|item| item.format_value())
                                    .collect()
                            }
                            _ => Vec::new(),
                        };
                        props.insert(k.clone(), PropVal::List(items));
                    }
                    "pairs" => {
                        let mut pairs = Vec::new();
                        if let Val::List(arr) = raw {
                            let lim = p_spec.max_items.unwrap_or(arr.len());
                            for entry in arr.iter().take(lim) {
                                if let Val::List(pair) = entry
                                    && pair.len() == 2
                                {
                                    let num = if matches!(pair[1], Val::Num(_)) {
                                        pair[1].clone()
                                    } else {
                                        Val::Na
                                    };
                                    pairs.push((pair[0].format_value(), num));
                                }
                            }
                        }
                        props.insert(k.clone(), PropVal::Pairs(pairs));
                    }
                    _ => {}
                }
            }
        }
    }

    let mut children = Vec::new();
    let mut text_parts = String::new();
    let flush_text = |text_parts: &mut String, children: &mut Vec<EvalNode>| {
        if !text_parts.is_empty() {
            let joined = std::mem::take(text_parts);
            children.push(EvalNode {
                id: format!("{}.t{}", el.id, children.len()),
                tag: "__text__".to_string(),
                props: BTreeMap::from([("value".to_string(), PropVal::Str(joined))]),
                children: Vec::new(),
            });
        }
    };

    for ch in &el.children {
        match ch {
            ChildAst::Text(t) => text_parts.push_str(t),
            ChildAst::Expr(expr) => {
                let val = eval_expr(expr, env, budget);
                if !matches!(val, Val::Null | Val::Bool(_)) {
                    text_parts.push_str(&val.format_value());
                }
            }
            ChildAst::El(child_el) => {
                flush_text(&mut text_parts, &mut children);
                children.push(eval_element(
                    child_el,
                    env,
                    budget,
                    actions,
                    record_actions,
                    warnings,
                ));
            }
            ChildAst::And(cond, child_el) => {
                if eval_expr(cond, env, budget).is_truthy() {
                    flush_text(&mut text_parts, &mut children);
                    children.push(eval_element(
                        child_el,
                        env,
                        budget,
                        actions,
                        record_actions,
                        warnings,
                    ));
                }
            }
            ChildAst::Tern(cond, yes_el, no_el) => {
                let chosen = if eval_expr(cond, env, budget).is_truthy() {
                    Some(yes_el)
                } else {
                    no_el.as_ref()
                };
                if let Some(target) = chosen {
                    flush_text(&mut text_parts, &mut children);
                    children.push(eval_element(
                        target,
                        env,
                        budget,
                        actions,
                        record_actions,
                        warnings,
                    ));
                }
            }
        }
    }
    flush_text(&mut text_parts, &mut children);

    EvalNode {
        id: el.id.clone(),
        tag: el.tag.clone(),
        props,
        children,
    }
}

/// Replace every fenced ```` ```iui ```` block in an assistant Markdown reply with its
/// `snapshot()` text (matching `vscode/src/core/intelligent-ui.ts`).
pub fn replace_iui_blocks_with_snapshots<F>(markdown: &str, mut snap_for_ordinal: F) -> String
where
    F: FnMut(usize) -> Option<String>,
{
    let lines: Vec<&str> = markdown.split('\n').collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut ordinal = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start_matches([' ', '\t', '>']);
        let prefix_len = line.len() - trimmed_start.len();
        let prefix = &line[..prefix_len];

        let fence_char = if trimmed_start.starts_with("```") {
            Some('`')
        } else if trimmed_start.starts_with("~~~") {
            Some('~')
        } else {
            None
        };

        let Some(fc) = fence_char else {
            out.push(line.to_string());
            i += 1;
            continue;
        };

        let fence_len = trimmed_start.chars().take_while(|&c| c == fc).count();
        let after_fence = trimmed_start[fence_len..].trim_start_matches([' ', '\t']);
        let lang = after_fence.split_whitespace().next().unwrap_or("");

        let mut j = i + 1;
        while j < lines.len() {
            let cand = lines[j].trim_start_matches([' ', '\t', '>']);
            let run = cand.chars().take_while(|&c| c == fc).count();
            if run >= fence_len && cand[run..].trim().is_empty() {
                break;
            }
            j += 1;
        }

        if lang == "iui" {
            let ord = ordinal;
            ordinal += 1;
            if let Some(snap) = snap_for_ordinal(ord)
                && !snap.is_empty()
            {
                if !prefix.is_empty() {
                    for s_line in snap.split('\n') {
                        out.push(format!("{prefix}{s_line}"));
                    }
                } else {
                    out.push(snap);
                }
            } else {
                let end = j.min(lines.len().saturating_sub(1));
                for k in i..=end {
                    out.push(lines[k].to_string());
                }
            }
        } else {
            let end = j.min(lines.len().saturating_sub(1));
            for k in i..=end {
                out.push(lines[k].to_string());
            }
        }

        i = if j < lines.len() { j + 1 } else { lines.len() };
    }

    out.join("\n")
}
