//! Tool arguments checked and converted as `pi-python` does it: `Model.model_validate(arguments)`
//! of pydantic 2 in lax mode (`pi_agent_core.validation.validate_tool_arguments`).
//!
//! A tool declares the model of its `pi-python` counterpart (the same fields, kinds, defaults
//! and limits). [`Model::validate`] gives what the tool and the hooks then get: every field of
//! the model, in its order, with the converted value or the default (`"5"` becomes `5` for an
//! `int`, `"yes"` becomes `true` for a `bool`); keys that the model does not have are dropped.
//! A call that does not pass gets the text of `str(ValidationError)`, which is what the model
//! sees in `pi-python`.
//!
//! The rules are those of the pydantic of the packaged agent (`packaging/agent/constraints.txt`),
//! checked by `tests/conformance/tool_arguments/vectors.json`. Two inputs cannot give the same
//! answer, because a JSON value cannot hold it: a string that pydantic reads as an infinite
//! float or as not a number, and an integer that does not fit in 64 bits. `pi-rust` answers both
//! with an error in pydantic's form (`finite_number`, `int_parsing_size`).

use serde_json::{Map, Number, Value};

use crate::pyjson::float_repr;
use crate::pytext;

/// The `major.minor` of pydantic in the links of its error text.
pub const DOCS_VERSION: &str = "2.14";

/// The kind of a field, as its type annotation in the `pi-python` model.
#[derive(Debug)]
pub enum Kind {
    Str,
    Int,
    Float,
    Bool,
    /// `Literal["a", "b"]`.
    Literal(&'static [&'static str]),
    /// `list[...]`.
    List(&'static Kind),
    /// A nested model.
    Model(&'static Model),
}

/// The default of a field.
#[derive(Debug, Clone, Copy)]
pub enum DefaultValue {
    /// No default: the field must be there.
    Required,
    None,
    Bool(bool),
    Int(i64),
}

impl DefaultValue {
    fn value(self) -> Value {
        match self {
            DefaultValue::Required | DefaultValue::None => Value::Null,
            DefaultValue::Bool(b) => Value::Bool(b),
            DefaultValue::Int(i) => Value::from(i),
        }
    }
}

/// One field of a model.
#[derive(Debug)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    /// `T | None`: the field takes `None`.
    pub nullable: bool,
    pub default: DefaultValue,
    /// `Field(ge=...)` of an `int`.
    pub ge: Option<i64>,
    /// `Field(le=...)` of an `int`.
    pub le: Option<i64>,
    /// `Field(min_length=...)` of a `str`, in characters.
    pub min_length: Option<usize>,
    /// `Field(max_length=...)` of a `str`, in characters.
    pub max_length: Option<usize>,
}

impl Field {
    /// `name: T`.
    pub const fn required(name: &'static str, kind: Kind) -> Self {
        Field {
            name,
            kind,
            nullable: false,
            default: DefaultValue::Required,
            ge: None,
            le: None,
            min_length: None,
            max_length: None,
        }
    }

    /// `name: T | None = None`.
    pub const fn optional(name: &'static str, kind: Kind) -> Self {
        Field {
            name,
            kind,
            nullable: true,
            default: DefaultValue::None,
            ge: None,
            le: None,
            min_length: None,
            max_length: None,
        }
    }

    /// `name: T = default`.
    pub const fn with_default(name: &'static str, kind: Kind, default: DefaultValue) -> Self {
        Field {
            name,
            kind,
            nullable: false,
            default,
            ge: None,
            le: None,
            min_length: None,
            max_length: None,
        }
    }

    /// `Field(ge=ge, le=le)`.
    pub const fn range(self, ge: i64, le: i64) -> Self {
        Field {
            ge: Some(ge),
            le: Some(le),
            ..self
        }
    }

    /// `Field(min_length=min, max_length=max)` of a `str`.
    pub const fn length(self, min: Option<usize>, max: Option<usize>) -> Self {
        Field {
            min_length: min,
            max_length: max,
            ..self
        }
    }
}

/// A pydantic model: its class name (it is in the error text) and its fields.
#[derive(Debug)]
pub struct Model {
    pub name: &'static str,
    pub fields: &'static [Field],
}

#[derive(Debug, Clone)]
enum Loc {
    Key(&'static str),
    Index(usize),
}

#[derive(Debug)]
struct LineError {
    loc: Vec<Loc>,
    kind: &'static str,
    message: String,
    input: Value,
}

type Problem = (&'static str, String);

impl Model {
    /// `Model.model_validate(input)`, then `model_dump()`; or `str(ValidationError)`.
    pub fn validate(&self, input: &Value) -> Result<Value, String> {
        validate_fields(self.name, self.fields, input)
    }

    fn validate_at(
        &self,
        input: &Value,
        loc: &mut Vec<Loc>,
        errors: &mut Vec<LineError>,
    ) -> Option<Value> {
        validate_fields_at(self.name, self.fields, input, loc, errors)
    }
}

/// Validate `input` against a dynamic slice of [`Field`]s using the same pydantic rules as
/// [`Model::validate`].
pub fn validate_fields(
    name: &'static str,
    fields: &[Field],
    input: &Value,
) -> Result<Value, String> {
    let mut errors = Vec::new();
    let out = validate_fields_at(name, fields, input, &mut Vec::new(), &mut errors);
    match out {
        Some(value) if errors.is_empty() => Ok(value),
        _ => Err(error_text(name, &errors)),
    }
}

fn validate_fields_at(
    name: &'static str,
    fields: &[Field],
    input: &Value,
    loc: &mut Vec<Loc>,
    errors: &mut Vec<LineError>,
) -> Option<Value> {
    let Some(object) = input.as_object() else {
        errors.push(LineError {
            loc: loc.clone(),
            kind: "model_type",
            message: format!("Input should be a valid dictionary or instance of {name}"),
            input: input.clone(),
        });
        return None;
    };
    let mut out = Map::new();
    let mut ok = true;
    for field in fields {
        loc.push(Loc::Key(field.name));
        match object.get(field.name) {
            None => match field.default {
                DefaultValue::Required => {
                    errors.push(LineError {
                        loc: loc.clone(),
                        kind: "missing",
                        message: "Field required".into(),
                        input: input.clone(),
                    });
                    ok = false;
                }
                default => {
                    out.insert(field.name.into(), default.value());
                }
            },
            Some(value) => match field.check(value, loc, errors) {
                Some(value) => {
                    out.insert(field.name.into(), value);
                }
                None => ok = false,
            },
        }
        loc.pop();
    }
    ok.then_some(Value::Object(out))
}

impl Field {
    fn check(
        &self,
        value: &Value,
        loc: &mut Vec<Loc>,
        errors: &mut Vec<LineError>,
    ) -> Option<Value> {
        if value.is_null() && self.nullable {
            return Some(Value::Null);
        }
        let converted = self.kind.convert(value, loc, errors)?;
        if let Value::String(text) = &converted {
            let count = text.chars().count();
            let plural = |n: usize| if n == 1 { "" } else { "s" };
            let problem = match (self.min_length, self.max_length) {
                (Some(min), _) if count < min => Some((
                    "string_too_short",
                    format!("String should have at least {min} character{}", plural(min)),
                )),
                (_, Some(max)) if count > max => Some((
                    "string_too_long",
                    format!("String should have at most {max} character{}", plural(max)),
                )),
                _ => None,
            };
            if let Some((kind, message)) = problem {
                errors.push(LineError {
                    loc: loc.clone(),
                    kind,
                    message,
                    input: value.clone(),
                });
                return None;
            }
        }
        if let Some(n) = int_of(&converted) {
            let problem = match (self.ge, self.le) {
                (Some(ge), _) if n < i128::from(ge) => Some((
                    "greater_than_equal",
                    format!("Input should be greater than or equal to {ge}"),
                )),
                (_, Some(le)) if n > i128::from(le) => Some((
                    "less_than_equal",
                    format!("Input should be less than or equal to {le}"),
                )),
                _ => None,
            };
            if let Some((kind, message)) = problem {
                errors.push(LineError {
                    loc: loc.clone(),
                    kind,
                    message,
                    input: value.clone(),
                });
                return None;
            }
        }
        Some(converted)
    }
}

impl Kind {
    fn convert(
        &self,
        value: &Value,
        loc: &mut Vec<Loc>,
        errors: &mut Vec<LineError>,
    ) -> Option<Value> {
        let scalar = match self {
            Kind::Str => to_str(value),
            Kind::Int => to_int(value),
            Kind::Float => to_float(value),
            Kind::Bool => to_bool(value),
            Kind::Literal(options) => to_literal(value, options),
            Kind::List(item) => {
                let Some(items) = value.as_array() else {
                    errors.push(LineError {
                        loc: loc.clone(),
                        kind: "list_type",
                        message: "Input should be a valid list".into(),
                        input: value.clone(),
                    });
                    return None;
                };
                let mut out = Vec::with_capacity(items.len());
                let mut ok = true;
                for (index, element) in items.iter().enumerate() {
                    loc.push(Loc::Index(index));
                    match item.convert(element, loc, errors) {
                        Some(element) => out.push(element),
                        None => ok = false,
                    }
                    loc.pop();
                }
                return ok.then_some(Value::Array(out));
            }
            Kind::Model(model) => return model.validate_at(value, loc, errors),
        };
        match scalar {
            Ok(value) => Some(value),
            Err((kind, message)) => {
                errors.push(LineError {
                    loc: loc.clone(),
                    kind,
                    message,
                    input: value.clone(),
                });
                None
            }
        }
    }
}

fn int_of(value: &Value) -> Option<i128> {
    match value {
        Value::Number(n) if !n.is_f64() => n
            .as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from)),
        _ => None,
    }
}

fn to_str(value: &Value) -> Result<Value, Problem> {
    match value {
        Value::String(_) => Ok(value.clone()),
        _ => Err(("string_type", "Input should be a valid string".into())),
    }
}

fn too_big() -> Problem {
    (
        "int_parsing_size",
        "Unable to parse input string as an integer, exceeded maximum size".into(),
    )
}

fn number_of(value: i128) -> Result<Value, Problem> {
    if let Ok(i) = i64::try_from(value) {
        Ok(Value::from(i))
    } else if let Ok(u) = u64::try_from(value) {
        Ok(Value::from(u))
    } else {
        Err(too_big())
    }
}

fn to_int(value: &Value) -> Result<Value, Problem> {
    let parsing = || {
        (
            "int_parsing",
            "Input should be a valid integer, unable to parse string as an integer".to_string(),
        )
    };
    match value {
        Value::Bool(b) => Ok(Value::from(i64::from(*b))),
        Value::Number(n) if !n.is_f64() => Ok(value.clone()),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(f64::NAN);
            if !f.is_finite() {
                Err(("finite_number", "Input should be a finite number".into()))
            } else if f.fract() != 0.0 {
                Err((
                    "int_from_float",
                    "Input should be a valid integer, got a number with a fractional part".into(),
                ))
            } else if let Some(i) = i64_of_whole_float(f) {
                Ok(Value::from(i))
            } else {
                Err(too_big())
            }
        }
        Value::String(s) => parse_int(s).ok_or_else(parsing).and_then(number_of),
        _ => Err(("int_type", "Input should be a valid integer".into())),
    }
}

/// A finite float with no fractional part strictly between -2^63 and 2^63, as that `i64`
/// (pydantic refuses -2^63 itself as a float, though it is an `i64`).
fn i64_of_whole_float(f: f64) -> Option<i64> {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    (f.is_finite() && f.fract() == 0.0 && -LIMIT < f && f < LIMIT).then_some(f as i64)
}

/// pydantic's `str_as_int`: the text without white space at its ends and without a decimal
/// part of zeros (`5.0`); an optional sign, then digits with single `_` between them.
fn parse_int(text: &str) -> Option<i128> {
    let text = text.trim();
    let text = match text.rfind('.') {
        Some(dot) if dot + 1 < text.len() && text[dot + 1..].bytes().all(|b| b == b'0') => {
            &text[..dot]
        }
        _ => text,
    };
    let (negative, body) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if !digits_with_underscores(body) {
        return None;
    }
    let mut n: i128 = 0;
    for b in body.bytes().filter(|b| *b != b'_') {
        // Past the 128 bits, the number is too big for pi-rust anyway: say so.
        n = n.checked_mul(10)?.checked_add(i128::from(b - b'0'))?;
    }
    Some(if negative { -n } else { n })
}

fn digits_with_underscores(body: &str) -> bool {
    let bytes = body.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_digit()
        && bytes[bytes.len() - 1].is_ascii_digit()
        && bytes.iter().all(|b| b.is_ascii_digit() || *b == b'_')
        && !body.contains("__")
}

fn to_float(value: &Value) -> Result<Value, Problem> {
    let finite = |f: f64| {
        Number::from_f64(f).map(Value::Number).ok_or((
            "finite_number",
            "Input should be a finite number".to_string(),
        ))
    };
    match value {
        Value::Bool(b) => finite(if *b { 1.0 } else { 0.0 }),
        Value::Number(n) => finite(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => match parse_float(s) {
            Some(f) => finite(f),
            None => Err((
                "float_parsing",
                "Input should be a valid number, unable to parse string as a number".into(),
            )),
        },
        _ => Err(("float_type", "Input should be a valid number".into())),
    }
}

/// pydantic's float from a string: the text without white space at its ends; `_` only
/// between other characters and never two together, then dropped.
fn parse_float(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.contains('_') {
        if text.starts_with('_') || text.ends_with('_') || text.contains("__") {
            return None;
        }
        return text.replace('_', "").parse().ok();
    }
    text.parse().ok()
}

fn to_bool(value: &Value) -> Result<Value, Problem> {
    let parsing = || {
        Err((
            "bool_parsing",
            "Input should be a valid boolean, unable to interpret input".to_string(),
        ))
    };
    let bool_type = || Err(("bool_type", "Input should be a valid boolean".to_string()));
    match value {
        Value::Bool(_) => Ok(value.clone()),
        // A number is read as an `i64` first (a float only when it is whole): 0 and 1 are
        // booleans, another `i64` cannot be read as one, and a number outside the `i64` range is
        // not of a boolean type.
        Value::Number(n) => {
            let whole = match n.as_i64() {
                Some(i) => Some(i),
                None if n.is_f64() => n.as_f64().and_then(i64_of_whole_float),
                None => None,
            };
            match whole {
                Some(0) => Ok(Value::Bool(false)),
                Some(1) => Ok(Value::Bool(true)),
                Some(_) => parsing(),
                None => bool_type(),
            }
        }
        Value::String(s) => match s.to_ascii_lowercase().as_str() {
            "0" | "off" | "f" | "false" | "n" | "no" => Ok(Value::Bool(false)),
            "1" | "on" | "t" | "true" | "y" | "yes" => Ok(Value::Bool(true)),
            _ => parsing(),
        },
        _ => bool_type(),
    }
}

fn to_literal(value: &Value, options: &[&str]) -> Result<Value, Problem> {
    if let Value::String(s) = value
        && options.contains(&s.as_str())
    {
        return Ok(value.clone());
    }
    let shown: Vec<String> = options.iter().map(|o| pytext::repr(o)).collect();
    let expected = match shown.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    };
    Err(("literal_error", format!("Input should be {expected}")))
}

/// `str(ValidationError)`.
fn error_text(model: &str, errors: &[LineError]) -> String {
    let count = errors.len();
    let mut out = format!(
        "{count} validation error{} for {model}",
        if count == 1 { "" } else { "s" }
    );
    for error in errors {
        if !error.loc.is_empty() {
            out.push('\n');
            let parts: Vec<String> = error
                .loc
                .iter()
                .map(|part| match part {
                    Loc::Key(key) => (*key).to_string(),
                    Loc::Index(index) => index.to_string(),
                })
                .collect();
            out.push_str(&parts.join("."));
        }
        out.push_str(&format!(
            "\n  {} [type={}, input_value={}, input_type={}]\n    For further information visit https://errors.pydantic.dev/{DOCS_VERSION}/v/{}",
            error.message,
            error.kind,
            truncated(&repr(&error.input)),
            type_name(&error.input),
            error.kind,
        ));
    }
    out
}

/// pydantic cuts a shown input longer than 50 bytes to its first 25 and last 24 bytes, at
/// whole characters (fewer at the start, fewer at the end).
fn truncated(text: &str) -> String {
    if text.len() <= 50 {
        return text.to_string();
    }
    let mut start = 25;
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = text.len() - 24;
    while !text.is_char_boundary(end) {
        end += 1;
    }
    format!("{}...{}", &text[..start], &text[end..])
}

/// Python's `repr` of the value that `json.loads` makes of this JSON value.
fn repr(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) if n.is_f64() => float_repr(n.as_f64().unwrap_or(f64::NAN)),
        Value::Number(n) => n.to_string(),
        Value::String(s) => pytext::repr(s),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", pytext::repr(k), repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    static ITEM: Model = Model {
        name: "Item",
        fields: &[Field::required("a", Kind::Str)],
    };
    static PARAMS: Model = Model {
        name: "Params",
        fields: &[
            Field::required("path", Kind::Str),
            Field::optional("limit", Kind::Int),
            Field::with_default("count", Kind::Int, DefaultValue::Int(5)).range(1, 20),
            Field::optional("status", Kind::Literal(&["x", "y"])),
            Field::required("items", Kind::List(&Kind::Model(&ITEM))),
        ],
    };

    #[test]
    fn converts_and_fills_every_field() {
        let got = PARAMS
            .validate(
                &json!({"items": [{"a": "b", "c": 1}], "path": "p", "limit": " 5.0", "extra": 1}),
            )
            .unwrap();
        assert_eq!(
            serde_json::to_string(&got).unwrap(),
            r#"{"path":"p","limit":5,"count":5,"status":null,"items":[{"a":"b"}]}"#
        );
    }

    /// The text is the one pydantic 2.14 gives for the same model and input.
    #[test]
    fn writes_every_error_as_pydantic_does() {
        let err = PARAMS
            .validate(&json!({"limit": "x", "count": "0", "status": "z", "items": [{}, 3]}))
            .unwrap_err();
        let link = |kind: &str| {
            format!("    For further information visit https://errors.pydantic.dev/2.14/v/{kind}")
        };
        let expected = [
            "6 validation errors for Params".to_string(),
            "path".into(),
            "  Field required [type=missing, input_value={'limit': 'x', 'count': '...: 'z', 'items': [{}, 3]}, input_type=dict]".into(),
            link("missing"),
            "limit".into(),
            "  Input should be a valid integer, unable to parse string as an integer [type=int_parsing, input_value='x', input_type=str]".into(),
            link("int_parsing"),
            "count".into(),
            "  Input should be greater than or equal to 1 [type=greater_than_equal, input_value='0', input_type=str]".into(),
            link("greater_than_equal"),
            "status".into(),
            "  Input should be 'x' or 'y' [type=literal_error, input_value='z', input_type=str]".into(),
            link("literal_error"),
            "items.0.a".into(),
            "  Field required [type=missing, input_value={}, input_type=dict]".into(),
            link("missing"),
            "items.1".into(),
            "  Input should be a valid dictionary or instance of Item [type=model_type, input_value=3, input_type=int]".into(),
            link("model_type"),
        ]
        .join("\n");
        assert_eq!(err, expected);
    }

    #[test]
    fn a_long_input_is_cut_at_whole_characters() {
        assert_eq!(truncated(&"x".repeat(50)), "x".repeat(50));
        let cut = truncated(&format!("'a{}'", "中".repeat(20)));
        assert_eq!(cut, format!("'a{}...{}'", "中".repeat(7), "中".repeat(7)));
    }
    /// `Field(min_length=..., max_length=...)` of a `str`: pydantic 2.14 text (`TaskParams`
    /// of `pi_dynamic_workflows/task_tool.py`).
    #[test]
    fn checks_the_length_of_a_string_as_pydantic_does() {
        static TASK: Model = Model {
            name: "TaskParams",
            fields: &[
                Field::required("description", Kind::Str).length(Some(1), Some(120)),
                Field::required("prompt", Kind::Str).length(Some(1), None),
            ],
        };
        assert_eq!(
            TASK.validate(&json!({"description": "", "prompt": "x"}))
                .unwrap_err(),
            "1 validation error for TaskParams\ndescription\n  String should have at least 1 character [type=string_too_short, input_value='', input_type=str]\n    For further information visit https://errors.pydantic.dev/2.14/v/string_too_short"
        );
        assert_eq!(
            TASK.validate(&json!({"description": "x".repeat(121), "prompt": "p"}))
                .unwrap_err(),
            "1 validation error for TaskParams\ndescription\n  String should have at most 120 characters [type=string_too_long, input_value='xxxxxxxxxxxxxxxxxxxxxxxx...xxxxxxxxxxxxxxxxxxxxxxx', input_type=str]\n    For further information visit https://errors.pydantic.dev/2.14/v/string_too_long"
        );
        // Characters, not bytes.
        assert!(
            TASK.validate(&json!({"description": "é".repeat(120), "prompt": "p"}))
                .is_ok()
        );
    }
}
