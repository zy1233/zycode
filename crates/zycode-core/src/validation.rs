//! Tool argument validation against the tool's JSON schema.
//!
//! `pi-python` validates with pydantic models. This checks the subset of JSON schema that the
//! built-in tools use: `type: object`, `required`, and the `type` of each property (with
//! `integer` also taking a whole float). The error text differs from pydantic's.

use serde_json::Value;

pub fn validate_arguments(tool_name: &str, schema: &Value, args: &Value) -> Result<(), String> {
    let Some(object) = args.as_object() else {
        return Err(format!(
            "Invalid arguments for {tool_name}: expected an object"
        ));
    };
    let mut problems = Vec::new();
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if !object.contains_key(key) {
                problems.push(format!("{key}: field required"));
            }
        }
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (key, value) in object {
            let Some(expected) = properties.get(key).and_then(|p| p.get("type")) else {
                continue;
            };
            if value.is_null() && !is_required(schema, key) {
                continue;
            }
            if !matches_type(expected, value) {
                problems.push(format!("{key}: expected {}", type_name(expected)));
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Invalid arguments for {tool_name}: {}",
            problems.join("; ")
        ))
    }
}

fn is_required(schema: &Value, key: &str) -> bool {
    schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|r| r.iter().any(|k| k == key))
}

fn type_name(expected: &Value) -> String {
    match expected {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" or "),
        _ => "a value".into(),
    }
}

fn matches_type(expected: &Value, value: &Value) -> bool {
    match expected {
        Value::String(name) => matches_one(name, value),
        Value::Array(names) => names
            .iter()
            .filter_map(Value::as_str)
            .any(|name| matches_one(name, value)),
        _ => true,
    }
}

fn matches_one(name: &str, value: &Value) -> bool {
    match name {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|f| f.fract() == 0.0)
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_required_and_types() {
        let schema = json!({
            "type": "object",
            "properties": {"path": {"type": "string"}, "limit": {"type": "integer"}},
            "required": ["path"]
        });
        assert!(validate_arguments("read", &schema, &json!({"path": "a"})).is_ok());
        assert!(validate_arguments("read", &schema, &json!({"path": "a", "limit": 3.0})).is_ok());
        let err = validate_arguments("read", &schema, &json!({"limit": "x"})).unwrap_err();
        assert!(err.contains("path: field required"), "{err}");
        assert!(err.contains("limit: expected integer"), "{err}");
    }
}
