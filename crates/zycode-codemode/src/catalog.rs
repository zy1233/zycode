//! What a script can find out about the tools: the names it uses, one-line signatures, and
//! the schemas (`signatures.py` of `pi-codemode`, in TypeScript instead of Python).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A tool that a script can call, as the session knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolMeta {
    pub name: String,
    pub description: String,
    /// The JSON schema of its arguments.
    pub parameters: Value,
    /// The TypeScript type of what a call gives, for example `string`.
    pub returns: String,
}

/// One tool in the script's world (`ALL_TOOLS`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolEntry {
    /// The real name: what the host gets.
    pub name: String,
    /// The name after `tools.`: an identifier, and no two are the same.
    pub call_name: String,
    /// One line.
    pub description: String,
    pub signature: String,
    pub parameters: Value,
}

/// The most characters of a description in the list. `describeTool` has the schema as well.
const MAX_DESCRIPTION_CHARS: usize = 280;
/// The most values of an `enum` in a signature.
const MAX_ENUM_VALUES: usize = 5;
/// How deep a signature goes into nested arrays and unions.
const MAX_TYPE_DEPTH: usize = 4;

/// The entries for `tools`, in their order.
pub fn catalog(tools: &[ToolMeta]) -> Vec<ToolEntry> {
    let mut taken = HashSet::new();
    tools
        .iter()
        .map(|tool| {
            let call_name = identifier(&tool.name, &mut taken);
            ToolEntry {
                signature: signature(&call_name, &tool.parameters, &tool.returns),
                call_name,
                name: tool.name.clone(),
                description: one_line(&tool.description),
                parameters: tool.parameters.clone(),
            }
        })
        .collect()
}

/// `name` as an identifier that no earlier tool has: each character that is not a letter, a
/// digit or `_` becomes `_`, and a second tool with the same result gets `_2`.
fn identifier(name: &str, taken: &mut HashSet<String>) -> String {
    let mut base: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if base.is_empty() || base.starts_with(|c: char| c.is_ascii_digit()) {
        base.insert(0, '_');
    }
    let mut candidate = base.clone();
    let mut suffix = 2;
    while !taken.insert(candidate.clone()) {
        candidate = format!("{base}_{suffix}");
        suffix += 1;
    }
    candidate
}

fn one_line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= MAX_DESCRIPTION_CHARS {
        return text;
    }
    let kept: String = text.chars().take(MAX_DESCRIPTION_CHARS - 3).collect();
    format!("{}...", kept.trim_end())
}

/// `read({ path: string; offset?: number }): Promise<string>`: the required arguments first.
pub fn signature(call_name: &str, parameters: &Value, returns: &str) -> String {
    let required: HashSet<&str> = parameters
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut fields: Vec<(bool, String)> = parameters
        .get("properties")
        .and_then(Value::as_object)
        .map(|properties| {
            properties
                .iter()
                .map(|(name, schema)| {
                    let needed = required.contains(name.as_str());
                    let mark = if needed { "" } else { "?" };
                    (
                        !needed,
                        format!("{}{mark}: {}", property(name), type_of(schema, 0)),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    fields.sort_by_key(|(optional, _)| *optional);
    let fields: Vec<String> = fields.into_iter().map(|(_, field)| field).collect();
    let args = if fields.is_empty() {
        String::new()
    } else {
        format!("{{ {} }}", fields.join("; "))
    };
    format!("{call_name}({args}): Promise<{returns}>")
}

/// A property name, in quotes when it is no identifier.
fn property(name: &str) -> String {
    let plain = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if plain {
        name.to_string()
    } else {
        Value::from(name).to_string()
    }
}

fn type_of(schema: &Value, depth: usize) -> String {
    if depth >= MAX_TYPE_DEPTH {
        return "unknown".into();
    }
    if let Some(values) = schema.get("enum").and_then(Value::as_array)
        && !values.is_empty()
    {
        let mut shown: Vec<String> = values
            .iter()
            .take(MAX_ENUM_VALUES)
            .map(Value::to_string)
            .collect();
        if values.len() > MAX_ENUM_VALUES {
            shown.push("...".into());
        }
        return shown.join(" | ");
    }
    if let Some(constant) = schema.get("const") {
        return constant.to_string();
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(options) = schema.get(key).and_then(Value::as_array) {
            return union(options.iter().map(|option| type_of(option, depth + 1)));
        }
    }
    match schema.get("type") {
        Some(Value::String(name)) => named(name, schema, depth),
        Some(Value::Array(names)) => union(
            names
                .iter()
                .filter_map(Value::as_str)
                .map(|name| named(name, schema, depth)),
        ),
        _ => "unknown".into(),
    }
}

fn named(name: &str, schema: &Value, depth: usize) -> String {
    match name {
        "string" => "string".into(),
        "integer" | "number" => "number".into(),
        "boolean" => "boolean".into(),
        "null" => "null".into(),
        "object" => "object".into(),
        "array" => {
            let item = schema
                .get("items")
                .map_or("unknown".into(), |items| type_of(items, depth + 1));
            if item.contains(" | ") {
                format!("({item})[]")
            } else {
                format!("{item}[]")
            }
        }
        _ => "unknown".into(),
    }
}

fn union(types: impl Iterator<Item = String>) -> String {
    let mut kept: Vec<String> = Vec::new();
    for name in types {
        if !kept.contains(&name) {
            kept.push(name);
        }
    }
    if kept.is_empty() {
        "unknown".into()
    } else {
        kept.join(" | ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    fn tool(name: &str) -> ToolMeta {
        ToolMeta {
            name: name.into(),
            description: String::new(),
            parameters: json!({}),
            returns: "string".into(),
        }
    }

    #[test]
    fn names_become_identifiers_and_stay_apart() {
        let entries = catalog(&[
            tool("read"),
            tool("mcp__dev-radius__search"),
            tool("mcp__dev_radius__search"),
            tool("3d"),
            tool("é"),
        ]);
        let names: Vec<&str> = entries.iter().map(|e| e.call_name.as_str()).collect();
        assert_eq!(
            names,
            [
                "read",
                "mcp__dev_radius__search",
                "mcp__dev_radius__search_2",
                "_3d",
                "_"
            ]
        );
        assert_eq!(entries[1].name, "mcp__dev-radius__search");
    }

    #[test]
    fn a_signature_shows_types_and_what_is_needed() {
        let schema = json!({
            "properties": {
                "limit": {"type": "integer"},
                "path": {"type": "string"},
                "mode": {"enum": ["a", "b"]},
                "tags": {"type": "array", "items": {"type": ["string", "null"]}},
                "when": {"anyOf": [{"type": "number"}, {"type": "null"}, {"type": "number"}]},
                "x-y": {},
            },
            "required": ["path"],
        });
        assert_eq!(
            signature("find", &schema, "string"),
            "find({ path: string; limit?: number; mode?: \"a\" | \"b\"; tags?: (string | null)[]; when?: number | null; \"x-y\"?: unknown }): Promise<string>"
        );
        assert_eq!(
            signature("now", &json!({}), "object"),
            "now(): Promise<object>"
        );
    }

    #[test]
    fn a_schema_that_nests_for_ever_gives_a_short_type() {
        let mut schema = json!({"type": "string"});
        for _ in 0..50 {
            schema = json!({"type": "array", "items": schema});
        }
        assert_eq!(type_of(&schema, 0), "unknown[][][][]");
    }

    #[test]
    fn a_long_description_is_one_short_line() {
        let mut long = tool("t");
        long.description = format!("a\n  b {}", "x".repeat(400));
        let entry = &catalog(&[long])[0];
        assert!(entry.description.starts_with("a b xxx") && entry.description.ends_with("..."));
        assert_eq!(entry.description.chars().count(), MAX_DESCRIPTION_CHARS);
    }

    proptest! {
        #[test]
        fn every_call_name_is_an_identifier_and_no_two_are_the_same(names in prop::collection::vec(".{0,12}", 0..20)) {
            let entries = catalog(&names.iter().map(|n| tool(n)).collect::<Vec<_>>());
            let mut seen = HashSet::new();
            for entry in &entries {
                prop_assert!(entry.call_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
                prop_assert!(!entry.call_name.starts_with(|c: char| c.is_ascii_digit()));
                prop_assert!(!entry.call_name.is_empty());
                prop_assert!(seen.insert(entry.call_name.clone()));
            }
        }
    }
}
