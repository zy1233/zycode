//! Structured output (Invariant 7; `langchain_stream.py`, audit #7).
//!
//! With `StreamOptions::response_schema`, every provider adds an instruction with the schema
//! to the system prompt; the OpenAI format (`openai`, `deepseek`) also sends `response_format`
//! when the request has no tools. The final text of a message that ends with `stop` is then
//! parsed into `AssistantMessage::structured_output`. There is no `with_structured_output`:
//! the answer stays an ordinary message.

use std::borrow::Cow;
use std::io;

use serde_json::Value;

use crate::stream::{LlmContext, StreamOptions};

/// Writes JSON as Python's `json.dumps` does by default: `", "` between items and `": "`
/// after a key. The instruction then has the same bytes in both agents.
struct PythonFormatter;

impl serde_json::ser::Formatter for PythonFormatter {
    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }
}

/// `json.dumps(value, ensure_ascii=False)`. Key order is kept (`preserve_order`).
pub fn python_json(value: &Value) -> String {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, PythonFormatter);
    serde::Serialize::serialize(value, &mut ser).expect("a JSON value serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// The instruction that goes into the system prompt (`_schema_instruction`).
pub fn schema_instruction(schema: &Value) -> String {
    format!(
        "You must answer with a single JSON object that conforms to this JSON Schema \
         (no markdown fences, no explanations, JSON only):\n{}",
        python_json(schema)
    )
}

/// The system prompt of the request: the context's, with the schema instruction after it
/// when `response_schema` is set (an empty or missing prompt gives the instruction alone).
pub fn system_prompt<'a>(context: &'a LlmContext, options: &StreamOptions) -> Option<Cow<'a, str>> {
    let base = context.system_prompt.as_deref().filter(|s| !s.is_empty());
    match &options.response_schema {
        None => base.map(Cow::Borrowed),
        Some(schema) => {
            let instruction = schema_instruction(schema);
            Some(Cow::Owned(match base {
                Some(system) => format!("{system}\n\n{instruction}"),
                None => instruction,
            }))
        }
    }
}

/// The JSON of a final answer (`_parse_structured_output`): a markdown fence around it is
/// taken away; text that is not JSON gives `None` and a warning.
pub fn parse_structured_output(text: &str) -> Option<Value> {
    let mut stripped = text.trim();
    if stripped.starts_with("```") {
        if let Some(newline) = stripped.find('\n') {
            stripped = &stripped[newline + 1..];
        }
        stripped = stripped.strip_suffix("```").unwrap_or(stripped).trim();
    }
    match serde_json::from_str(stripped) {
        Ok(value) => Some(value),
        Err(_) => {
            let shown: String = text.chars().take(200).collect();
            tracing::warn!(text = %shown, "response_schema set but final text is not valid JSON");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_instruction_has_the_bytes_of_json_dumps() {
        let schema = json!({
            "type": "object",
            "properties": {"name": {"type": "string"}, "tags": {"type": "array", "items": {}}},
            "required": ["name", "tags"],
            "title": "Përson",
        });
        assert_eq!(
            schema_instruction(&schema),
            "You must answer with a single JSON object that conforms to this JSON Schema \
             (no markdown fences, no explanations, JSON only):\n\
             {\"type\": \"object\", \"properties\": {\"name\": {\"type\": \"string\"}, \
             \"tags\": {\"type\": \"array\", \"items\": {}}}, \"required\": [\"name\", \"tags\"], \
             \"title\": \"Përson\"}"
        );
        assert_eq!(python_json(&json!([])), "[]");
        assert_eq!(python_json(&json!({"a": "x\"\n"})), "{\"a\": \"x\\\"\\n\"}");
    }

    #[test]
    fn the_instruction_follows_the_system_prompt() {
        let mut context = LlmContext::default();
        let mut options = StreamOptions::default();
        assert_eq!(system_prompt(&context, &options), None);
        context.system_prompt = Some(String::new());
        assert_eq!(system_prompt(&context, &options), None);
        context.system_prompt = Some("sys".into());
        assert_eq!(system_prompt(&context, &options).as_deref(), Some("sys"));

        options.response_schema = Some(json!({"type": "object"}));
        let instruction = schema_instruction(&json!({"type": "object"}));
        assert_eq!(
            system_prompt(&context, &options).as_deref(),
            Some(format!("sys\n\n{instruction}").as_str())
        );
        context.system_prompt = Some(String::new());
        assert_eq!(
            system_prompt(&context, &options).as_deref(),
            Some(instruction.as_str())
        );
    }

    #[test]
    fn parses_plain_and_fenced_json() {
        assert_eq!(
            parse_structured_output(" {\"name\": \"Ada\", \"age\": 36} "),
            Some(json!({"name": "Ada", "age": 36}))
        );
        assert_eq!(
            parse_structured_output("```json\n{\"name\": \"Bob\", \"age\": 7}\n```"),
            Some(json!({"name": "Bob", "age": 7}))
        );
        assert_eq!(
            parse_structured_output("```\n[1, 2]```"),
            Some(json!([1, 2]))
        );
        assert_eq!(parse_structured_output("42"), Some(json!(42)));
        assert_eq!(
            parse_structured_output("I cannot answer in JSON, sorry."),
            None
        );
        assert_eq!(parse_structured_output("```json"), None);
    }
}
