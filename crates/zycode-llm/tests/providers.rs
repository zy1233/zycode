//! Anthropic, Gemini, and the Gemini thinking format of the OpenAI path, against a fake server
//! that records each request's path, headers and body.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zycode_core::stream::{LlmContext, StreamOptions, ToolSpec};
use zycode_core::{
    AssistantEventKind, AssistantMessage, ContentBlock, Message, Model, StopReason, StreamFn,
    ThinkingLevel, UserMessage,
};
use zycode_llm::{AnthropicStream, GeminiStream, OpenAiStream};

#[derive(Debug, Clone)]
struct Seen {
    head: String,
    body: Value,
}

async fn fake_server(answers: Vec<(u16, String)>) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    tokio::spawn(async move {
        for (status, body) in answers {
            let mut tmp = [0u8; 8192];
            // A client that closes without a request (a cancelled one) gets no answer.
            let (mut socket, mut buf, start) = 'conn: loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                loop {
                    let n = socket.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        continue 'conn;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break 'conn (socket, buf, p + 4);
                    }
                }
            };
            let head = String::from_utf8_lossy(&buf[..start]).to_string();
            let len: usize = head
                .to_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map(|v| v.trim().parse().unwrap())
                .unwrap_or(0);
            while buf.len() < start + len {
                let n = socket.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            record.lock().unwrap().push(Seen {
                head,
                body: serde_json::from_slice(&buf[start..start + len]).unwrap(),
            });
            let kind = if status == 200 {
                "text/event-stream"
            } else {
                "application/json"
            };
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
            let _ = socket.shutdown().await;
        }
    });
    (url, seen)
}

fn sse_events(events: &[(&str, Value)]) -> String {
    events
        .iter()
        .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
        .collect()
}

fn sse_data(chunks: &[Value]) -> String {
    chunks.iter().map(|c| format!("data: {c}\n\n")).collect()
}

fn context() -> LlmContext {
    LlmContext {
        system_prompt: Some("sys".into()),
        messages: vec![Message::User(UserMessage::text("hi"))],
        tools: vec![ToolSpec {
            name: "read".into(),
            description: "Read a file".into(),
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}),
        }],
    }
}

fn thinking(level: ThinkingLevel) -> StreamOptions {
    StreamOptions {
        api_key: Some("k-test".into()),
        reasoning: Some(level),
        ..Default::default()
    }
}

async fn collect(
    stream_fn: &dyn StreamFn,
    model: &Model,
    ctx: LlmContext,
    options: StreamOptions,
) -> (Vec<AssistantEventKind>, AssistantMessage) {
    let mut stream = stream_fn.stream(model, ctx, options).await;
    let mut kinds = Vec::new();
    let mut last = None;
    while let Some(e) = stream.next().await {
        kinds.push(e.kind);
        last = Some(e.partial);
    }
    (kinds, last.unwrap())
}

#[tokio::test]
async fn anthropic_streams_thinking_with_signature_text_and_tool_use() {
    let body = sse_events(&[
        (
            "message_start",
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 10, "cache_read_input_tokens": 5, "cache_creation_input_tokens": 2, "output_tokens": 1}}}),
        ),
        (
            "content_block_start",
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "let me look"}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "SIG=="}}),
        ),
        (
            "content_block_stop",
            json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "content_block_start",
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Reading."}}),
        ),
        (
            "content_block_stop",
            json!({"type": "content_block_stop", "index": 1}),
        ),
        (
            "content_block_start",
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "toolu_9", "name": "read", "input": {}}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":"}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "\"a.txt\"}"}}),
        ),
        (
            "content_block_stop",
            json!({"type": "content_block_stop", "index": 2}),
        ),
        ("ping", json!({"type": "ping"})),
        (
            "message_delta",
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 42}}),
        ),
        ("message_stop", json!({"type": "message_stop"})),
    ]);
    let (url, seen) = fake_server(vec![(200, body)]).await;
    let mut model = Model::new("anthropic", "claude-test");
    model.base_url = Some(url);
    model.reasoning = true;
    let (kinds, message) = collect(
        &AnthropicStream::default(),
        &model,
        context(),
        thinking(ThinkingLevel::Medium),
    )
    .await;

    assert!(matches!(
        kinds.last(),
        Some(AssistantEventKind::Done {
            reason: StopReason::ToolUse
        })
    ));
    assert_eq!(
        message.content[0],
        ContentBlock::Thinking {
            thinking: "let me look".into(),
            signature: Some("SIG==".into())
        }
    );
    assert_eq!(message.content[1].as_text(), Some("Reading."));
    let call = message.tool_calls().next().unwrap();
    assert_eq!(
        (call.id.as_str(), call.arguments.clone()),
        ("toolu_9", json!({"path": "a.txt"}))
    );
    assert_eq!(
        (
            message.usage.input,
            message.usage.output,
            message.usage.cache_read
        ),
        (17, 42, 5)
    );

    let req = seen.lock().unwrap()[0].clone();
    assert!(req.head.starts_with("POST /v1/messages "), "{}", req.head);
    let head = req.head.to_lowercase();
    assert!(head.contains("x-api-key: k-test") && head.contains("anthropic-version: 2023-06-01"));
    assert_eq!(
        req.body["thinking"],
        json!({"type": "enabled", "budget_tokens": 10000})
    );
    assert_eq!(req.body["max_tokens"], 18192);
    assert_eq!(
        req.body["system"][0]["cache_control"],
        json!({"type": "ephemeral"})
    );
    assert_eq!(
        req.body["tools"][0]["input_schema"]["required"],
        json!(["path"])
    );
}

#[tokio::test]
async fn anthropic_error_event_and_refusal_fail_the_message() {
    let overloaded = sse_events(&[
        (
            "message_start",
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 1}}}),
        ),
        (
            "error",
            json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}),
        ),
    ]);
    let refused = sse_events(&[
        (
            "message_start",
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 1}}}),
        ),
        (
            "message_delta",
            json!({"type": "message_delta", "delta": {"stop_reason": "refusal"}, "usage": {"output_tokens": 1}}),
        ),
        ("message_stop", json!({"type": "message_stop"})),
    ]);
    let (url, _) = fake_server(vec![(200, overloaded), (200, refused)]).await;
    let mut model = Model::new("anthropic", "claude-test");
    model.base_url = Some(url);
    let s = AnthropicStream::default();
    let (_, m) = collect(&s, &model, context(), StreamOptions::default()).await;
    assert_eq!(
        (m.stop_reason, m.error_message.as_deref()),
        (StopReason::Error, Some("Overloaded"))
    );
    let (_, m) = collect(&s, &model, context(), StreamOptions::default()).await;
    assert_eq!(m.stop_reason, StopReason::Error);
    assert!(m.error_message.unwrap().contains("refused"));
}

#[tokio::test]
async fn anthropic_retries_529_then_streams() {
    let ok = sse_events(&[
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "ok"}}),
        ),
        (
            "message_delta",
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
        ),
        ("message_stop", json!({"type": "message_stop"})),
    ]);
    let (url, seen) =
        fake_server(vec![(529, "{\"error\":\"overloaded\"}".into()), (200, ok)]).await;
    let mut model = Model::new("anthropic", "claude-test");
    model.base_url = Some(url);
    let mut s = AnthropicStream::default();
    s.http.retry_base_delay = Duration::from_millis(5);
    let options = StreamOptions {
        max_retries: 1,
        ..Default::default()
    };
    let (_, m) = collect(&s, &model, context(), options).await;
    assert_eq!(
        (m.stop_reason, m.text()),
        (StopReason::Stop, "ok".to_string())
    );
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn gemini_streams_thoughts_text_and_a_signed_function_call() {
    let body = sse_data(&[
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "plan", "thought": true}]}}]}),
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "Reading."}]}}]}),
        json!({"candidates": [{"content": {"role": "model", "parts": [{"functionCall": {"name": "read", "args": {"path": "a.txt"}}, "thoughtSignature": "GSIG"}]}, "finishReason": "STOP"}],
               "usageMetadata": {"promptTokenCount": 20, "candidatesTokenCount": 5, "thoughtsTokenCount": 7, "totalTokenCount": 32}}),
    ]);
    let (url, seen) = fake_server(vec![(200, body)]).await;
    let mut model = Model::new("google_genai", "gemini-3-pro");
    model.base_url = Some(format!("{url}/v1beta"));
    model.reasoning = true;
    let (kinds, message) = collect(
        &GeminiStream::default(),
        &model,
        context(),
        thinking(ThinkingLevel::Xhigh),
    )
    .await;

    assert!(matches!(
        kinds.last(),
        Some(AssistantEventKind::Done {
            reason: StopReason::ToolUse
        })
    ));
    assert_eq!(
        message.content[0],
        ContentBlock::Thinking {
            thinking: "plan".into(),
            signature: None
        }
    );
    assert_eq!(message.content[1].as_text(), Some("Reading."));
    let call = message.tool_calls().next().unwrap();
    assert!(call.id.starts_with("call_"));
    assert_eq!(call.arguments, json!({"path": "a.txt"}));
    assert_eq!(call.thought_signature.as_deref(), Some("GSIG"));
    assert_eq!(
        (message.usage.output, message.usage.reasoning_tokens),
        (12, 7)
    );

    let req = seen.lock().unwrap()[0].clone();
    assert!(
        req.head
            .starts_with("POST /v1beta/models/gemini-3-pro:streamGenerateContent?alt=sse "),
        "{}",
        req.head
    );
    assert!(req.head.to_lowercase().contains("x-goog-api-key: k-test"));
    assert_eq!(
        req.body["generationConfig"]["thinkingConfig"],
        json!({"includeThoughts": true, "thinkingLevel": "HIGH"})
    );
    assert_eq!(req.body["systemInstruction"]["parts"][0]["text"], "sys");
    assert_eq!(
        req.body["tools"][0]["functionDeclarations"][0]["name"],
        "read"
    );
}

#[tokio::test]
async fn gemini_safety_stop_is_an_error() {
    let body = sse_data(&[
        json!({"candidates": [{"content": {"parts": [{"text": "x"}]}, "finishReason": "SAFETY"}]}),
    ]);
    let (url, _) = fake_server(vec![(200, body)]).await;
    let mut model = Model::new("gemini", "gemini-3-flash");
    model.base_url = Some(url);
    let (_, m) = collect(
        &GeminiStream::default(),
        &model,
        context(),
        StreamOptions::default(),
    )
    .await;
    assert_eq!(m.stop_reason, StopReason::Error);
    assert_eq!(m.error_message.as_deref(), Some("Gemini stopped: SAFETY"));
}

#[tokio::test]
async fn openai_format_with_gemini_thinking_splits_thought_tags() {
    let body = format!(
        "{}data: [DONE]\n\n",
        sse_data(&[
            json!({"choices": [{"delta": {"content": "<thought>check", "extra_content": {"google": {"thought": true}}}}]}),
            json!({"choices": [{"delta": {"content": " it</thought>Answer"}}]}),
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_g", "function": {"name": "read", "arguments": "{}"}, "extra_content": {"google": {"thought_signature": "OSIG"}}}]}, "finish_reason": "tool_calls"}]}),
        ])
    );
    let (url, seen) = fake_server(vec![(200, body)]).await;
    let mut model = Model::new("openai", "gemini-3-flash");
    model.base_url = Some(format!("{url}/v1beta/openai"));
    model.reasoning = true;
    model.thinking_format = Some(zycode_core::model::ThinkingFormat::Gemini);
    let (_, m) = collect(
        &OpenAiStream::new(),
        &model,
        context(),
        thinking(ThinkingLevel::Minimal),
    )
    .await;
    assert_eq!(
        m.content[0],
        ContentBlock::Thinking {
            thinking: "check it".into(),
            signature: None
        }
    );
    assert_eq!(m.content[1].as_text(), Some("Answer"));
    assert_eq!(
        m.tool_calls().next().unwrap().thought_signature.as_deref(),
        Some("OSIG")
    );

    let req = seen.lock().unwrap()[0].clone();
    assert!(req.body.get("reasoning_effort").is_none());
    assert_eq!(
        req.body["extra_body"],
        json!({"google": {"thinking_config": {"include_thoughts": true, "thinking_level": "minimal"}}})
    );
}

#[test]
fn google_hosts_pick_the_gemini_format_except_for_gemini_2_5() {
    use zycode_core::model::ThinkingFormat;
    use zycode_llm::openai::thinking_format;
    let mut m = Model::new("openai", "gemini-3-pro");
    m.base_url = Some("https://generativelanguage.googleapis.com/v1beta/openai/".into());
    assert_eq!(thinking_format(&m), ThinkingFormat::Gemini);
    m.model_id = "gemini-2.5-flash".into();
    assert_eq!(thinking_format(&m), ThinkingFormat::Openai);
    m.base_url = Some("https://us-central1-aiplatform.googleapis.com/v1".into());
    m.model_id = "gemini-3-pro".into();
    assert_eq!(thinking_format(&m), ThinkingFormat::Gemini);
    m.base_url = Some("https://my-gateway.example/v1".into());
    assert_eq!(thinking_format(&m), ThinkingFormat::Openai);
}

// Structured output (Invariant 7): the instruction goes into the system prompt of every
// format; only the OpenAI format sends `response_format`, and only without tools.

fn schema() -> Value {
    json!({"type": "object", "properties": {"name": {"type": "string"}, "age": {"type": "integer"}}, "required": ["name", "age"]})
}

fn instruction() -> String {
    zycode_core::structured::schema_instruction(&schema())
}

fn with_schema() -> StreamOptions {
    StreamOptions {
        response_schema: Some(schema()),
        ..Default::default()
    }
}

fn openai_text(text: &str) -> String {
    let mut body = sse_data(&[
        json!({"choices": [{"delta": {"content": text}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
    ]);
    body.push_str("data: [DONE]\n\n");
    body
}

fn no_tools() -> LlmContext {
    LlmContext {
        tools: vec![],
        ..context()
    }
}

#[tokio::test]
async fn structured_output_on_the_openai_format_binds_and_parses() {
    let (url, seen) =
        fake_server(vec![(200, openai_text("{\"name\": \"Ada\", \"age\": 36}"))]).await;
    let mut model = Model::new("openai", "gpt-x");
    model.base_url = Some(url);
    let (_, message) = collect(&OpenAiStream::new(), &model, no_tools(), with_schema()).await;

    assert_eq!(
        message.structured_output,
        Some(json!({"name": "Ada", "age": 36}))
    );
    let body = &seen.lock().unwrap()[0].body;
    assert_eq!(
        body["response_format"],
        json!({"type": "json_schema", "json_schema": {"name": "response", "schema": schema()}})
    );
    assert_eq!(
        body["messages"][0],
        json!({"role": "system", "content": format!("sys\n\n{}", instruction())})
    );
}

#[tokio::test]
async fn structured_output_with_tools_uses_the_instruction_only() {
    let (url, seen) =
        fake_server(vec![(200, openai_text("{\"name\": \"Ada\", \"age\": 36}"))]).await;
    let mut model = Model::new("deepseek", "deepseek-chat");
    model.base_url = Some(url);
    let (_, message) = collect(&OpenAiStream::new(), &model, context(), with_schema()).await;

    assert_eq!(
        message.structured_output,
        Some(json!({"name": "Ada", "age": 36}))
    );
    let body = &seen.lock().unwrap()[0].body;
    assert!(body.get("tools").is_some());
    assert!(body.get("response_format").is_none(), "{body}");
    assert!(
        body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .ends_with(&instruction())
    );
}

#[tokio::test]
async fn structured_output_that_is_not_json_is_none() {
    let (url, _) = fake_server(vec![(200, openai_text("I cannot answer in JSON, sorry."))]).await;
    let mut model = Model::new("openai", "gpt-x");
    model.base_url = Some(url);
    let (_, message) = collect(&OpenAiStream::new(), &model, no_tools(), with_schema()).await;
    assert_eq!(message.stop_reason, StopReason::Stop);
    assert_eq!(message.structured_output, None);
    assert_eq!(
        message.content[0].as_text(),
        Some("I cannot answer in JSON, sorry.")
    );
}

#[tokio::test]
async fn without_a_schema_nothing_changes() {
    let (url, seen) = fake_server(vec![(200, openai_text("{\"a\": 1}"))]).await;
    let mut model = Model::new("openai", "gpt-x");
    model.base_url = Some(url);
    let (_, message) = collect(
        &OpenAiStream::new(),
        &model,
        no_tools(),
        StreamOptions::default(),
    )
    .await;
    assert_eq!(message.structured_output, None);
    let body = &seen.lock().unwrap()[0].body;
    assert!(body.get("response_format").is_none());
    assert_eq!(
        body["messages"][0],
        json!({"role": "system", "content": "sys"})
    );
}

#[tokio::test]
async fn structured_output_on_anthropic_is_the_instruction_and_a_fenced_answer_parses() {
    let body = sse_events(&[
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "```json\n{\"name\": \"Bob\", "}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "\"age\": 7}\n```"}}),
        ),
        (
            "message_delta",
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
        ),
        ("message_stop", json!({"type": "message_stop"})),
    ]);
    let (url, seen) = fake_server(vec![(200, body)]).await;
    let mut model = Model::new("anthropic", "claude-x");
    model.base_url = Some(url);
    let ctx = LlmContext {
        system_prompt: None,
        ..no_tools()
    };
    let (_, message) = collect(&AnthropicStream::default(), &model, ctx, with_schema()).await;

    assert_eq!(
        message.structured_output,
        Some(json!({"name": "Bob", "age": 7}))
    );
    let body = &seen.lock().unwrap()[0].body;
    assert!(body.get("response_format").is_none());
    assert_eq!(body["system"][0]["text"], instruction());
}

#[tokio::test]
async fn structured_output_on_gemini_is_the_instruction_and_a_tool_turn_is_not_parsed() {
    let body = sse_data(&[
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "{\"x\": 1}"}, {"functionCall": {"name": "read", "args": {"path": "a"}}}]}, "finishReason": "STOP"}]}),
    ]);
    let (url, seen) = fake_server(vec![(200, body)]).await;
    let mut model = Model::new("google_genai", "gemini-3-pro");
    model.base_url = Some(format!("{url}/v1beta"));
    let (_, message) = collect(&GeminiStream::default(), &model, context(), with_schema()).await;

    assert_eq!(message.stop_reason, StopReason::ToolUse);
    assert_eq!(
        message.structured_output, None,
        "a tool turn is not the answer"
    );
    let body = &seen.lock().unwrap()[0].body;
    assert_eq!(
        body["systemInstruction"]["parts"][0]["text"],
        format!("sys\n\n{}", instruction())
    );
    assert!(body.get("response_format").is_none());
}

/// Settings whose client sends `openrouter.ai` to the fake server, so a request goes to an
/// OpenRouter URL without leaving the machine.
fn openrouter_http(url: &str) -> (zycode_llm::http::HttpSettings, String) {
    let addr: std::net::SocketAddr = url.trim_start_matches("http://").parse().unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve("openrouter.ai", addr)
        .build()
        .unwrap();
    let http = zycode_llm::http::HttpSettings {
        client,
        ..Default::default()
    };
    (http, format!("http://openrouter.ai:{}/api", addr.port()))
}

fn assert_attribution(head: &str, present: bool) {
    let head = head.to_lowercase();
    for line in [
        "http-referer: https://zycode.dev",
        "x-openrouter-title: zycode",
        "x-openrouter-categories: cli-agent,ide-extension",
    ] {
        assert_eq!(head.contains(line), present, "{line} in {head}");
    }
    assert!(!head.contains("x-openrouter-app-visibility"), "{head}");
}

#[tokio::test]
async fn openai_format_names_zycode_to_openrouter_only() {
    let body =
        sse_data(&[json!({"choices": [{"delta": {"content": "hi"}, "finish_reason": "stop"}]})]);
    let (url, seen) = fake_server(vec![(200, body.clone()), (200, body)]).await;
    let (http, openrouter) = openrouter_http(&url);
    let stream = OpenAiStream { http };

    let mut model = Model::new("openai", "deepseek/deepseek-v4.1-flash");
    model.base_url = Some(format!("{openrouter}/v1"));
    collect(&stream, &model, context(), thinking(ThinkingLevel::Off)).await;
    model.base_url = Some(format!("{url}/v1"));
    collect(&stream, &model, context(), thinking(ThinkingLevel::Off)).await;

    let seen = seen.lock().unwrap();
    assert!(
        seen[0].head.starts_with("POST /api/v1/chat/completions "),
        "{}",
        seen[0].head
    );
    assert_attribution(&seen[0].head, true);
    assert!(
        seen[0]
            .head
            .to_lowercase()
            .contains("authorization: bearer k-test")
    );
    assert_attribution(&seen[1].head, false);
}

#[tokio::test]
async fn anthropic_format_names_zycode_to_openrouter() {
    let body = sse_events(&[
        (
            "message_start",
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 1, "output_tokens": 1}}}),
        ),
        ("message_stop", json!({"type": "message_stop"})),
    ]);
    let (url, seen) = fake_server(vec![(200, body)]).await;
    let (http, openrouter) = openrouter_http(&url);
    let stream = AnthropicStream { http };
    let mut model = Model::new("anthropic", "anthropic/claude-x");
    model.base_url = Some(openrouter);
    collect(&stream, &model, context(), thinking(ThinkingLevel::Off)).await;

    let seen = seen.lock().unwrap();
    assert!(
        seen[0].head.starts_with("POST /api/v1/messages "),
        "{}",
        seen[0].head
    );
    assert_attribution(&seen[0].head, true);
}
