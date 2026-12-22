//! The agent's form questions (`ask_user_question`, ACP `session/elicitation`) as clients
//! show them, and the ACP result that a client sends back.
//!
//! The agent sends the questions twice: in full in `_meta["pi/questions"]`, and as a JSON
//! Schema form (`requestedSchema`) that any ACP client can show. A client reads the metadata
//! first and the schema when the metadata is missing.

use serde_json::{Map, Value, json};

/// The metadata key that holds the full questions.
pub const QUESTIONS_META: &str = "pi/questions";

/// One option of a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormOption {
    pub label: String,
    pub description: String,
}

/// One question of a form request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormQuestion {
    /// The property name in the form and in the result's `content` (`q1`, `q2`, ...).
    pub key: String,
    pub question: String,
    /// A short label (a few words).
    pub header: String,
    pub multi_select: bool,
    pub options: Vec<FormOption>,
}

/// The questions of an elicitation request's parameters.
pub fn form_questions(params: &Value) -> Vec<FormQuestion> {
    let keys = schema_keys(params);
    if let Some(meta) = params
        .get("_meta")
        .and_then(|m| m.get(QUESTIONS_META))
        .and_then(Value::as_array)
    {
        let from_meta: Vec<FormQuestion> = meta
            .iter()
            .enumerate()
            .map(|(i, q)| FormQuestion {
                key: keys
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!("q{}", i + 1)),
                question: str_of(q, "question"),
                header: str_of(q, "header"),
                multi_select: q.get("multiSelect").and_then(Value::as_bool) == Some(true),
                options: q
                    .get("options")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|o| FormOption {
                        label: str_of(o, "label"),
                        description: str_of(o, "description"),
                    })
                    .filter(|o| !o.label.is_empty())
                    .collect(),
            })
            .filter(|q| !q.question.is_empty())
            .collect();
        if !from_meta.is_empty() {
            return from_meta;
        }
    }
    let properties = params.pointer("/requestedSchema/properties");
    keys.iter()
        .filter_map(|key| {
            let prop = properties?.get(key)?;
            let multi = prop.get("type").and_then(Value::as_str) == Some("array");
            let choices = if multi {
                prop.pointer("/items/anyOf")
                    .or_else(|| prop.pointer("/items/oneOf"))
            } else {
                prop.get("oneOf").or_else(|| prop.get("anyOf"))
            };
            let mut options: Vec<FormOption> = choices
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|c| {
                    let value = c.get("const").and_then(Value::as_str)?;
                    Some(FormOption {
                        label: value.to_owned(),
                        description: String::new(),
                    })
                })
                .collect();
            if options.is_empty() {
                let plain = if multi {
                    prop.pointer("/items/enum")
                } else {
                    prop.get("enum")
                };
                options = plain
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|v| FormOption {
                        label: v.to_owned(),
                        description: String::new(),
                    })
                    .collect();
            }
            let title = str_of(prop, "title");
            Some(FormQuestion {
                key: key.clone(),
                question: if title.is_empty() { key.clone() } else { title },
                header: str_of(prop, "description"),
                multi_select: multi,
                options,
            })
        })
        .collect()
}

/// The ACP result for the user's answers: `accept` with one value per question (a string for
/// a single choice, a list for a multiple choice). An answer that is not one of the options
/// is text that the user typed.
pub fn accept_result(questions: &[FormQuestion], answers: &[Vec<String>]) -> Value {
    let mut content = Map::new();
    for (q, answer) in questions.iter().zip(answers) {
        let picked: Vec<&String> = answer.iter().filter(|a| !a.trim().is_empty()).collect();
        let value = if q.multi_select {
            json!(picked)
        } else {
            match picked.first() {
                Some(first) => json!(first),
                None => continue,
            }
        };
        content.insert(q.key.clone(), value);
    }
    json!({ "action": "accept", "content": content })
}

/// The ACP result that closes a question with no answer.
pub fn cancel_result() -> Value {
    json!({ "action": "cancel" })
}

/// The property names of the form, in the order of `required` (the order of the questions),
/// else in the order of the properties.
fn schema_keys(params: &Value) -> Vec<String> {
    if let Some(required) = params
        .pointer("/requestedSchema/required")
        .and_then(Value::as_array)
    {
        let keys: Vec<String> = required
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if !keys.is_empty() {
            return keys;
        }
    }
    params
        .pointer("/requestedSchema/properties")
        .and_then(Value::as_object)
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default()
}

fn str_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Value {
        json!({
            "message": "The agent asks 2 questions.",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "q1": {"type": "string", "title": "Which database?", "description": "Database",
                        "oneOf": [{"const": "Postgres", "title": "Postgres"},
                                  {"const": "SQLite", "title": "SQLite"}]},
                    "q2": {"type": "array", "title": "Which checks?", "description": "Checks",
                        "items": {"anyOf": [{"const": "Lint", "title": "Lint"},
                                            {"const": "Tests", "title": "Tests"}]}},
                },
                "required": ["q1", "q2"],
            },
            "_meta": {"pi/questions": [
                {"question": "Which database?", "header": "Database", "multiSelect": false,
                 "options": [{"label": "Postgres", "description": "The server one"},
                             {"label": "SQLite", "description": ""}]},
                {"question": "Which checks?", "header": "Checks", "multiSelect": true,
                 "options": [{"label": "Lint", "description": ""},
                             {"label": "Tests", "description": ""}]},
            ]},
        })
    }

    #[test]
    fn the_metadata_gives_the_questions_with_their_descriptions() {
        let qs = form_questions(&request());
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].key, "q1");
        assert_eq!(qs[0].options[0].description, "The server one");
        assert!(qs[1].multi_select);
    }

    #[test]
    fn without_metadata_the_schema_gives_the_questions() {
        let mut params = request();
        params.as_object_mut().unwrap().remove("_meta");
        let qs = form_questions(&params);
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].question, "Which database?");
        assert_eq!(qs[0].header, "Database");
        assert_eq!(qs[1].options.len(), 2);
        assert!(qs[1].multi_select);
    }

    #[test]
    fn the_result_has_a_string_for_one_choice_and_a_list_for_many() {
        let qs = form_questions(&request());
        let result = accept_result(
            &qs,
            &[
                vec!["My own text".into()],
                vec!["Lint".into(), "Tests".into()],
            ],
        );
        assert_eq!(
            result,
            json!({"action": "accept", "content": {"q1": "My own text", "q2": ["Lint", "Tests"]}})
        );
    }
}
