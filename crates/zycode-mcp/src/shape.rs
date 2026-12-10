//! What comes back from a tool call, ready for the model (`tools.py` `shape_result`, and the
//! conversion that `langchain-mcp-adapters` and `from_langchain_tool` do in `pi-python`).

use serde_json::{Value, json};
use zycode_core::{ContentBlock, ToolResult};
use zycode_safety::{pyjson, pytext};
use zycode_tools::truncate::format_size;

use crate::settings::MAX_RESULT_BYTES;

const NO_OUTPUT: &str = "(The tool returned no content.)";

/// The content of a `tools/call` result as the model gets it, and its `structuredContent`.
/// `Err`: the text of the error that the call ends with (not cleaned of secrets yet).
///
/// - `text` and a text resource become text; `image` and an image resource become images.
/// - Other resources become a line that names them, as `pi-python` writes them (without the
///   random `id` that LangChain adds).
/// - `audio`, and a binary resource without a MIME type, end the call with an error, as in
///   `pi-python`.
/// - `isError`: the text blocks, joined with a space, are the error text.
/// - A tool with an output schema must give `structuredContent` (the MCP SDK checks it).
pub fn convert_call_result(
    raw: &Value,
    tool: &str,
    has_output_schema: bool,
) -> Result<(Vec<ContentBlock>, Option<Value>), String> {
    let items = raw
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut blocks = Vec::with_capacity(items.len());
    for item in &items {
        blocks.push(convert_block(item)?);
    }
    if raw.get("isError").and_then(Value::as_bool) == Some(true) {
        if blocks.is_empty() {
            return Err("MCP tool returned an error with empty content.".into());
        }
        let text = text_of(&blocks);
        return Err(if text.is_empty() {
            format!("Tool {tool} failed")
        } else {
            text
        });
    }
    let structured = raw
        .get("structuredContent")
        .filter(|v| !v.is_null())
        .cloned();
    if has_output_schema && structured.is_none() {
        return Err(format!(
            "Tool {tool} has an output schema but did not return structured content"
        ));
    }
    if blocks.is_empty() {
        blocks.push(ContentBlock::text(""));
    }
    Ok((blocks, structured))
}

/// `_text_of`: the text blocks joined with a space, stripped.
fn text_of(blocks: &[ContentBlock]) -> String {
    let texts: Vec<&str> = blocks.iter().filter_map(ContentBlock::as_text).collect();
    pytext::strip(&texts.join(" ")).to_string()
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// A dict of LangChain, as `str()` writes it (the `id` left out).
fn py_dict(pairs: &[(&str, &str)]) -> String {
    let inner: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}: {}", pytext::repr(k), pytext::repr(v)))
        .collect();
    format!("{{{}}}", inner.join(", "))
}

fn convert_block(item: &Value) -> Result<ContentBlock, String> {
    let kind = str_field(item, "type").unwrap_or("");
    let mime = str_field(item, "mimeType").filter(|m| !m.is_empty());
    match kind {
        "text" => Ok(ContentBlock::text(str_field(item, "text").unwrap_or(""))),
        "image" => Ok(ContentBlock::Image {
            data: str_field(item, "data").unwrap_or("").to_string(),
            mime_type: mime.unwrap_or("image/png").to_string(),
        }),
        "audio" => Err(format!(
            "AudioContent conversion to LangChain content blocks is not yet supported. Received audio with mime type: {}",
            str_field(item, "mimeType").unwrap_or("")
        )),
        "resource_link" => {
            let uri = str_field(item, "uri").unwrap_or("");
            Ok(ContentBlock::text(match mime {
                Some(m) if m.starts_with("image/") => {
                    py_dict(&[("type", "image"), ("url", uri), ("mime_type", m)])
                }
                Some(m) => py_dict(&[("type", "file"), ("url", uri), ("mime_type", m)]),
                None => py_dict(&[("type", "file"), ("url", uri)]),
            }))
        }
        "resource" => {
            let resource = item.get("resource").cloned().unwrap_or(Value::Null);
            if let Some(text) = str_field(&resource, "text") {
                return Ok(ContentBlock::text(text));
            }
            let Some(blob) = str_field(&resource, "blob") else {
                return Err("Unknown embedded resource type".into());
            };
            match str_field(&resource, "mimeType").filter(|m| !m.is_empty()) {
                Some(m) if m.starts_with("image/") => Ok(ContentBlock::Image {
                    data: blob.to_string(),
                    mime_type: m.to_string(),
                }),
                Some(m) => Ok(ContentBlock::text(py_dict(&[
                    ("type", "file"),
                    ("base64", blob),
                    ("mime_type", m),
                ]))),
                None => Err("mime_type is required when using base64 data".into()),
            }
        }
        other => Err(format!("Unknown MCP content type: {other}")),
    }
}

/// Make a result ready for the model.
///
/// - Only `structuredContent`, no text: the JSON of it is the text. The model would see nothing
///   otherwise. When there is text, `structuredContent` is dropped: it says the same and would
///   make the session file twice as large.
/// - More than `limit` bytes of text: the first part is kept, and a line says what was cut.
///   Images stay as they are.
/// - `details` tell where the result came from: `{"mcp": {"server": ..., "tool": ...}}`.
pub fn shape_result(
    blocks: Vec<ContentBlock>,
    structured: Option<Value>,
    server: &str,
    tool: &str,
    limit: usize,
) -> ToolResult {
    let mut blocks = blocks;
    let has_text = |blocks: &[ContentBlock]| {
        blocks
            .iter()
            .filter_map(ContentBlock::as_text)
            .any(|t| !pytext::strip(t).is_empty())
    };
    if !has_text(&blocks)
        && let Some(structured) = structured
    {
        blocks.retain(|b| b.as_text().is_none());
        blocks.push(ContentBlock::text(pyjson::dumps_unsorted(&structured)));
    }
    if !has_text(&blocks) && blocks.iter().all(|b| b.as_text().is_some()) {
        blocks = vec![ContentBlock::text(NO_OUTPUT)];
    }
    ToolResult {
        content: limit_text(blocks, limit),
        details: json!({"mcp": {"server": server, "tool": tool}}),
        terminate: None,
        event_details: None,
    }
}

/// [`shape_result`] at the limit of the built-in `read` tool.
pub fn shape(
    blocks: Vec<ContentBlock>,
    structured: Option<Value>,
    server: &str,
    tool: &str,
) -> ToolResult {
    shape_result(blocks, structured, server, tool, MAX_RESULT_BYTES)
}

fn cut(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn limit_text(blocks: Vec<ContentBlock>, limit: usize) -> Vec<ContentBlock> {
    let total: usize = blocks
        .iter()
        .filter_map(ContentBlock::as_text)
        .map(str::len)
        .sum();
    if total <= limit {
        return blocks;
    }
    let mut kept = Vec::new();
    let mut room = limit;
    for block in blocks {
        let Some(text) = block.as_text() else {
            kept.push(block);
            continue;
        };
        if room == 0 {
            continue; // the budget is spent: later text is dropped
        }
        let part = cut(text, room).to_string();
        room -= part.len();
        kept.push(ContentBlock::text(part));
    }
    let note = ContentBlock::text(format!(
        "[Output cut: the first {} of {} are shown.]",
        format_size(limit),
        format_size(total)
    ));
    let at = kept
        .iter()
        .rposition(|b| b.as_text().is_some())
        .map(|i| i + 1)
        .unwrap_or(0);
    kept.insert(at, note);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(result: &ToolResult) -> Vec<String> {
        result
            .content
            .iter()
            .map(|b| b.as_text().unwrap_or("<image>").to_string())
            .collect()
    }

    #[test]
    fn shapes() {
        let r = shape(vec![ContentBlock::text("hello")], None, "s", "t");
        assert_eq!(texts(&r), ["hello"]);
        assert_eq!(r.details, json!({"mcp": {"server": "s", "tool": "t"}}));
        let r = shape(
            vec![ContentBlock::text("")],
            Some(json!({"b": 1, "a": "é"})),
            "s",
            "t",
        );
        assert_eq!(texts(&r), ["{\"b\": 1, \"a\": \"é\"}"]);
        let r = shape(
            vec![ContentBlock::text("said")],
            Some(json!({"a": 1})),
            "s",
            "t",
        );
        assert_eq!(texts(&r), ["said"]);
        let r = shape(vec![ContentBlock::text("  ")], None, "s", "t");
        assert_eq!(texts(&r), [NO_OUTPUT]);
        let image = ContentBlock::Image {
            data: "x".into(),
            mime_type: "image/png".into(),
        };
        let r = shape(vec![image.clone()], None, "s", "t");
        assert_eq!(r.content, std::slice::from_ref(&image));
        let r = shape_result(
            vec![
                ContentBlock::text("a".repeat(600)),
                ContentBlock::text("b".repeat(600)),
                image.clone(),
                ContentBlock::text("c".repeat(10)),
            ],
            None,
            "s",
            "t",
            1000,
        );
        let t = texts(&r);
        assert_eq!(t[0], "a".repeat(600));
        assert_eq!(t[1], "b".repeat(400));
        // the note comes after the last text that is kept (as in `pi-mcp`), the image after it
        assert_eq!(t[2], "[Output cut: the first 1000B of 1.2KB are shown.]");
        assert_eq!(t[3], "<image>");
        assert_eq!(t.len(), 4);
        let r = shape_result(
            vec![ContentBlock::text("é".repeat(100))],
            None,
            "s",
            "t",
            101,
        );
        assert_eq!(texts(&r)[0], "é".repeat(50));
    }

    #[test]
    fn conversions() {
        let ok = |raw: Value| convert_call_result(&raw, "t", false);
        assert_eq!(
            ok(json!({"content": []})).unwrap().0,
            [ContentBlock::text("")]
        );
        assert_eq!(
            ok(
                json!({"content": [{"type": "resource_link", "uri": "file:///a.txt", "name": "a"}]})
            )
            .unwrap()
            .0,
            [ContentBlock::text(
                "{'type': 'file', 'url': 'file:///a.txt'}"
            )]
        );
        assert_eq!(
            ok(json!({"content": [{"type": "resource", "resource": {"uri": "f", "blob": "QUJD", "mimeType": "application/pdf"}}]})).unwrap().0,
            [ContentBlock::text("{'type': 'file', 'base64': 'QUJD', 'mime_type': 'application/pdf'}")]
        );
        assert!(
            ok(json!({"content": [{"type": "audio", "data": "x", "mimeType": "audio/wav"}]}))
                .unwrap_err()
                .starts_with("AudioContent")
        );
        assert_eq!(ok(json!({"content": [{"type": "text", "text": " a "}, {"type": "text", "text": "b"}], "isError": true})).unwrap_err(), "a  b");
        assert_eq!(
            ok(json!({"content": [], "isError": true})).unwrap_err(),
            "MCP tool returned an error with empty content."
        );
        assert_eq!(ok(json!({"content": [{"type": "image", "data": "x", "mimeType": "image/png"}], "isError": true})).unwrap_err(), "Tool t failed");
        assert!(
            convert_call_result(&json!({"content": []}), "t", true)
                .unwrap_err()
                .contains("output schema")
        );
    }
}
