//! `OpenAiStream` against a local fake server.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use zycode_core::stream::{LlmContext, StreamOptions};
use zycode_core::{
    AssistantEventKind, AssistantMessage, ContentBlock, Message, Model, StopReason, StreamFn,
    UserMessage,
};
use zycode_llm::OpenAiStream;

/// One canned answer: a status and a body (SSE text for 200).
#[derive(Clone)]
struct Answer {
    status: u16,
    body: String,
    /// Wait this long before the body.
    stall: Duration,
}

/// Serves the answers in order, one per connection; records each request body.
async fn fake_server(answers: Vec<Answer>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    tokio::spawn(async move {
        for answer in answers {
            let mut tmp = [0u8; 4096];
            // A client that closes without a request (a cancelled one) gets no answer.
            let (mut socket, mut buf, body_start) = 'conn: loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                loop {
                    let n = socket.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        continue 'conn;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break 'conn (socket, buf, pos + 4);
                    }
                }
            };
            let head = String::from_utf8_lossy(&buf[..body_start]).to_lowercase();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map(|v| v.trim().parse().unwrap())
                .unwrap_or(0);
            while buf.len() < body_start + length {
                let n = socket.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            seen.lock()
                .unwrap()
                .push(serde_json::from_slice(&buf[body_start..]).unwrap());
            let kind = if answer.status == 200 {
                "text/event-stream"
            } else {
                "application/json"
            };
            let head = format!(
                "HTTP/1.1 {} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                answer.status,
                answer.body.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            tokio::time::sleep(answer.stall).await;
            let _ = socket.write_all(answer.body.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    (url, bodies)
}

fn sse(chunks: &[Value]) -> String {
    let mut out: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    out.push_str("data: [DONE]\n\n");
    out
}

fn ok(body: String) -> Answer {
    Answer {
        status: 200,
        body,
        stall: Duration::ZERO,
    }
}

fn fast_stream() -> OpenAiStream {
    let mut s = OpenAiStream::new();
    s.http.retry_base_delay = Duration::from_millis(5);
    s
}

fn context() -> LlmContext {
    LlmContext {
        system_prompt: Some("sys".into()),
        messages: vec![Message::User(UserMessage::text("hi"))],
        tools: vec![],
    }
}

async fn run(
    stream_fn: &OpenAiStream,
    model: &Model,
    options: StreamOptions,
) -> (Vec<AssistantEventKind>, AssistantMessage) {
    let mut stream = stream_fn.stream(model, context(), options).await;
    let mut kinds = Vec::new();
    let mut last = None;
    while let Some(event) = stream.next().await {
        kinds.push(event.kind.clone());
        last = Some(event.partial);
    }
    (kinds, last.unwrap())
}

#[tokio::test]
async fn streams_thinking_text_tool_calls_and_usage() {
    let body = sse(&[
        json!({"choices": [{"delta": {"reasoning_content": "let me "}}]}),
        json!({"choices": [{"delta": {"reasoning_content": "see"}}]}),
        json!({"choices": [{"delta": {"content": "Reading."}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_1", "function": {"name": "read", "arguments": "{\"pa"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": "th\":\"a.txt\"}"}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        json!({"choices": [], "usage": {"prompt_tokens": 12, "completion_tokens": 7, "total_tokens": 19, "completion_tokens_details": {"reasoning_tokens": 3}}}),
    ]);
    let (url, bodies) = fake_server(vec![ok(body)]).await;
    let mut model = Model::new("openai", "gpt-test");
    model.base_url = Some(url);
    let (kinds, message) = run(&fast_stream(), &model, StreamOptions::default()).await;

    assert!(matches!(kinds.first(), Some(AssistantEventKind::Start)));
    assert!(matches!(
        kinds.last(),
        Some(AssistantEventKind::Done {
            reason: StopReason::ToolUse
        })
    ));
    assert_eq!(message.stop_reason, StopReason::ToolUse);
    assert_eq!(
        message.content[0],
        ContentBlock::Thinking {
            thinking: "let me see".into(),
            signature: None
        }
    );
    assert_eq!(message.content[1].as_text(), Some("Reading."));
    let call = message.tool_calls().next().unwrap();
    assert_eq!((call.id.as_str(), call.name.as_str()), ("call_1", "read"));
    assert_eq!(call.arguments, json!({"path": "a.txt"}));
    assert_eq!(
        (
            message.usage.input,
            message.usage.output,
            message.usage.reasoning_tokens
        ),
        (12, 7, 3)
    );

    let request = &bodies.lock().unwrap()[0];
    assert_eq!(request["model"], "gpt-test");
    assert_eq!(request["stream"], true);
    assert_eq!(
        request["messages"][0],
        json!({"role": "system", "content": "sys"})
    );
}

#[tokio::test]
async fn tool_call_chunks_are_merged_by_index() {
    // The id first and the name later; two calls whose chunks interleave; a reasoning delta
    // between argument chunks; a call with no id at all.
    let body = sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_a"}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"name": "read", "arguments": "{\"path\""}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 1, "id": "call_b", "function": {"name": "ls", "arguments": "{\"path\":"}}]}}]}),
        json!({"choices": [{"delta": {"reasoning": "thinking on"}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": ":\"a.txt\"}"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 1, "function": {"arguments": "\".\"}"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 2, "function": {"name": "find", "arguments": "{}"}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let (url, _) = fake_server(vec![ok(body)]).await;
    let mut model = Model::new("openai", "gpt-test");
    model.base_url = Some(url);
    let (_, message) = run(&fast_stream(), &model, StreamOptions::default()).await;

    assert_eq!(message.stop_reason, StopReason::ToolUse);
    assert_eq!(
        message.content[0],
        ContentBlock::Thinking {
            thinking: "thinking on".into(),
            signature: None
        }
    );
    let calls: Vec<_> = message
        .tool_calls()
        .map(|c| (c.id.as_str(), c.name.as_str(), c.arguments.clone()))
        .collect();
    assert_eq!(
        calls,
        vec![
            ("call_a", "read", json!({"path": "a.txt"})),
            ("call_b", "ls", json!({"path": "."})),
            ("call_2", "find", json!({})),
        ]
    );
}

#[tokio::test]
async fn tool_call_chunks_without_an_index_follow_the_id() {
    // As in pi and `langchain_stream.py`: a chunk with a new id starts a call, and a chunk
    // without an id continues the open call.
    let body = sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"id": "call_a", "function": {"name": "read", "arguments": ""}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"function": {"arguments": "{\"path\": "}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"function": {"arguments": "\"a.txt\"}"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"id": "call_b", "function": {"name": "read", "arguments": "{\"path\": \"b.txt\"}"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"id": "call_b", "function": {"arguments": ""}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let (url, _) = fake_server(vec![ok(body)]).await;
    let mut model = Model::new("openai", "gpt-test");
    model.base_url = Some(url);
    let (_, message) = run(&fast_stream(), &model, StreamOptions::default()).await;

    assert_eq!(message.stop_reason, StopReason::ToolUse);
    let calls: Vec<_> = message
        .tool_calls()
        .map(|c| (c.id.as_str(), c.name.as_str(), c.arguments.clone()))
        .collect();
    assert_eq!(
        calls,
        vec![
            ("call_a", "read", json!({"path": "a.txt"})),
            ("call_b", "read", json!({"path": "b.txt"})),
        ]
    );
}

#[tokio::test]
async fn retries_a_server_error_before_the_first_chunk() {
    let (url, bodies) = fake_server(vec![
        Answer {
            status: 503,
            body: "{\"error\":\"busy\"}".into(),
            stall: Duration::ZERO,
        },
        ok(sse(&[
            json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]}),
        ])),
    ])
    .await;
    let mut model = Model::new("openai", "m");
    model.base_url = Some(url);
    let options = StreamOptions {
        max_retries: 2,
        ..Default::default()
    };
    let (_, message) = run(&fast_stream(), &model, options).await;
    assert_eq!(message.stop_reason, StopReason::Stop);
    assert_eq!(message.text(), "ok");
    assert_eq!(bodies.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_client_error_fails_at_once_and_says_why() {
    let (url, bodies) = fake_server(vec![Answer {
        status: 400,
        body: "{\"error\":{\"message\":\"bad model\"}}".into(),
        stall: Duration::ZERO,
    }])
    .await;
    let mut model = Model::new("openai", "m");
    model.base_url = Some(url);
    let options = StreamOptions {
        max_retries: 2,
        ..Default::default()
    };
    let (kinds, message) = run(&fast_stream(), &model, options).await;
    assert!(matches!(
        kinds.last(),
        Some(AssistantEventKind::Error {
            reason: StopReason::Error,
            ..
        })
    ));
    assert_eq!(message.stop_reason, StopReason::Error);
    assert!(message.error_message.unwrap().starts_with("HTTP 400: "));
    assert_eq!(bodies.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn cancel_ends_the_stream_as_aborted() {
    let (url, _) = fake_server(vec![Answer {
        status: 200,
        body: sse(&[json!({"choices": [{"delta": {"content": "late"}}]})]),
        stall: Duration::from_secs(5),
    }])
    .await;
    let mut model = Model::new("openai", "m");
    model.base_url = Some(url);
    let signal = CancellationToken::new();
    let options = StreamOptions {
        signal: signal.clone(),
        ..Default::default()
    };
    let canceller = signal.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        canceller.cancel();
    });
    let (_, message) = run(&fast_stream(), &model, options).await;
    assert_eq!(message.stop_reason, StopReason::Aborted);
}

#[tokio::test]
async fn a_cancelled_run_sends_no_request() {
    // The loop asks for one more answer after a cancel; that ask must not reach the server.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut model = Model::new("openai", "m");
    model.base_url = Some(format!("http://{}/v1", listener.local_addr().unwrap()));
    let signal = CancellationToken::new();
    signal.cancel();
    let options = StreamOptions {
        signal,
        ..Default::default()
    };
    for _ in 0..20 {
        let (_, message) = run(&fast_stream(), &model, options.clone()).await;
        assert_eq!(message.stop_reason, StopReason::Aborted);
    }
    let connected = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
    assert!(connected.is_err(), "a cancelled run opened a connection");
}

#[test]
fn a_huge_retry_after_does_not_panic() {
    use zycode_llm::http::parse_retry_after;
    assert_eq!(parse_retry_after("2"), Some(Duration::from_secs(2)));
    assert_eq!(parse_retry_after("1e300"), Some(Duration::MAX));
    assert_eq!(parse_retry_after("-1"), None);
    assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
}

#[tokio::test]
async fn a_cancel_stops_the_read_of_a_stalled_error_body() {
    let (url, _) = fake_server(vec![Answer {
        status: 502,
        body: "{\"error\":\"late\"}".into(),
        stall: Duration::from_secs(10),
    }])
    .await;
    let mut model = Model::new("openai", "m");
    model.base_url = Some(url);
    let signal = CancellationToken::new();
    let options = StreamOptions {
        signal: signal.clone(),
        ..Default::default()
    };
    let canceller = signal.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        canceller.cancel();
    });
    let (_, message) =
        tokio::time::timeout(Duration::from_secs(3), run(&fast_stream(), &model, options))
            .await
            .expect("the cancel ends the stream");
    assert_eq!(message.stop_reason, StopReason::Aborted);
}

#[tokio::test]
async fn an_error_body_is_read_only_up_to_the_cap() {
    // Review finding 32 (b): the server sends 1 MB of a longer error body and stalls. The
    // stream reads 8 KB, ends with the error at once, and keeps only the start of the text.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut tmp = [0u8; 4096];
        let mut buf = Vec::new();
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = socket.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
        }
        let sent = 1024 * 1024;
        let head = format!(
            "HTTP/1.1 400 X\r\ncontent-type: text/plain\r\ncontent-length: {}\r\n\r\n",
            sent * 2
        );
        socket.write_all(head.as_bytes()).await.unwrap();
        let _ = socket.write_all(&vec![b'x'; sent]).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let mut model = Model::new("openai", "m");
    model.base_url = Some(url);
    let (_, message) = tokio::time::timeout(
        Duration::from_secs(5),
        run(&fast_stream(), &model, StreamOptions::default()),
    )
    .await
    .expect("the stream ends without the rest of the body");
    assert_eq!(message.stop_reason, StopReason::Error);
    let error = message.error_message.unwrap_or_default();
    assert!(error.len() < 16 * 1024, "{} bytes", error.len());
}

/// A history whose assistant message thought before its tool call.
fn history() -> LlmContext {
    let mut assistant = AssistantMessage::empty("langchain", "openai", "gw-model");
    assistant.content = vec![
        ContentBlock::Thinking {
            thinking: "plan".into(),
            signature: None,
        },
        ContentBlock::ToolCall(zycode_core::messages::ToolCall {
            id: "call_1".into(),
            name: "read".into(),
            arguments: json!({"path": "a"}),
            thought_signature: None,
        }),
    ];
    LlmContext {
        system_prompt: Some("sys".into()),
        messages: vec![
            Message::User(UserMessage::text("hi")),
            Message::Assistant(assistant),
            Message::ToolResult(zycode_core::messages::ToolResultMessage {
                tool_call_id: "call_1".into(),
                tool_name: "read".into(),
                content: vec![ContentBlock::text("x")],
                details: Value::Null,
                is_error: false,
                timestamp: 0,
            }),
        ],
        tools: vec![],
    }
}

async fn run_history(stream_fn: &OpenAiStream, model: &Model) -> AssistantMessage {
    let options = StreamOptions {
        reasoning: Some(zycode_core::ThinkingLevel::High),
        ..Default::default()
    };
    let mut stream = stream_fn.stream(model, history(), options).await;
    let mut last = None;
    while let Some(event) = stream.next().await {
        last = Some(event.partial);
    }
    last.unwrap()
}

fn replaying_gateway(url: String) -> Model {
    let mut model = Model::new("openai", "gw-model");
    model.base_url = Some(url);
    model.reasoning = true;
    model.replay_reasoning = Some(true);
    model
}

fn reply() -> Answer {
    ok(sse(&[
        json!({"choices": [{"delta": {"content": "ok"}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
    ]))
}

#[tokio::test]
async fn a_refused_replay_is_asked_again_without_thinking_and_remembered() {
    let refusal = Answer {
        status: 400,
        body: r#"{"error": {"message": "Unknown parameter: 'messages[2].reasoning_content'."}}"#
            .into(),
        stall: Duration::ZERO,
    };
    let (url, bodies) = fake_server(vec![refusal, reply(), reply()]).await;
    let model = replaying_gateway(url);
    let stream_fn = fast_stream();

    let message = run_history(&stream_fn, &model).await;
    assert_eq!(message.stop_reason, StopReason::Stop, "{message:?}");
    assert_eq!(message.content[0].as_text(), Some("ok"));
    {
        let bodies = bodies.lock().unwrap();
        assert_eq!(
            bodies.len(),
            2,
            "one refusal, one request without the thinking"
        );
        let replayed = &bodies[0]["messages"][2];
        assert_eq!(replayed["reasoning_content"], "plan");
        assert_eq!(replayed["content"], "");
        let plain = &bodies[1]["messages"][2];
        assert!(plain.get("reasoning_content").is_none(), "{plain}");
        assert_eq!(plain["content"], Value::Null);
    }

    // The next request of this process leaves the thinking out from the start.
    let message = run_history(&stream_fn, &model).await;
    assert_eq!(message.stop_reason, StopReason::Stop);
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 3);
    assert!(bodies[2]["messages"][2].get("reasoning_content").is_none());
}

#[tokio::test]
async fn another_client_error_does_not_drop_the_thinking() {
    let other = Answer {
        status: 400,
        body: r#"{"error": {"message": "This model's maximum context length is 8192 tokens."}}"#
            .into(),
        stall: Duration::ZERO,
    };
    let (url, bodies) = fake_server(vec![other, reply()]).await;
    let model = replaying_gateway(url);
    let stream_fn = fast_stream();

    let message = run_history(&stream_fn, &model).await;
    assert_eq!(message.stop_reason, StopReason::Error);
    assert!(
        message
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("maximum context length"),
        "{message:?}"
    );
    assert_eq!(bodies.lock().unwrap().len(), 1, "not asked again");

    let message = run_history(&stream_fn, &model).await;
    assert_eq!(message.stop_reason, StopReason::Stop);
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies[1]["messages"][2]["reasoning_content"], "plan");
}

#[tokio::test]
async fn a_refusal_of_the_request_without_thinking_is_an_error() {
    let refusal = || Answer {
        status: 422,
        body: r#"{"detail": "reasoning_content: Extra inputs are not permitted"}"#.into(),
        stall: Duration::ZERO,
    };
    let (url, bodies) = fake_server(vec![refusal(), refusal(), reply()]).await;
    let mut model = replaying_gateway(url);
    model.model_id = "gw-model-2".into();
    let message = run_history(&fast_stream(), &model).await;
    assert_eq!(message.stop_reason, StopReason::Error);
    assert_eq!(bodies.lock().unwrap().len(), 2, "asked again once, no more");
}

#[tokio::test]
async fn without_replay_reasoning_no_thinking_goes_back() {
    let (url, bodies) = fake_server(vec![reply()]).await;
    let mut model = replaying_gateway(url);
    model.replay_reasoning = Some(false);
    let message = run_history(&fast_stream(), &model).await;
    assert_eq!(message.stop_reason, StopReason::Stop);
    let bodies = bodies.lock().unwrap();
    let assistant = &bodies[0]["messages"][2];
    assert!(assistant.get("reasoning_content").is_none());
    assert_eq!(assistant["content"], Value::Null);
}

// ---------------------------------------------------------------- reasoning_details

fn encrypted(data: &str) -> Value {
    json!({"type": "reasoning.encrypted", "data": data, "id": null, "format": "meta-responses-v1", "index": 0})
}

/// An answer that calls a tool, with its thinking as a summary in two pieces and as one encrypted
/// entry, as OpenRouter streams it.
fn thinking_call(data: &str) -> Answer {
    let piece = |text: &str| {
        json!({"choices": [{"delta": {"reasoning": text, "reasoning_details": [
            {"type": "reasoning.summary", "summary": text, "format": "meta-responses-v1", "index": 0}
        ]}}]})
    };
    ok(sse(&[
        piece("Short "),
        piece("summary"),
        json!({"choices": [{"delta": {"reasoning_details": [encrypted(data)]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_9", "function":
            {"name": "read", "arguments": "{}"}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}],
            "usage": {"prompt_tokens": 9, "completion_tokens": 3000,
                "completion_tokens_details": {"reasoning_tokens": 2900}}}),
    ]))
}

fn refuses_encrypted() -> Answer {
    Answer {
        status: 400,
        body: r#"{"error": {"message": "Provider returned error", "code": 400, "metadata": {"raw":
            "The encrypted content for item rs_1 could not be verified."}}}"#
            .into(),
        stall: Duration::ZERO,
    }
}

async fn ask(model: &Model, messages: Vec<Message>) -> AssistantMessage {
    ask_with(&fast_stream(), model, messages).await
}

async fn ask_with(
    stream_fn: &OpenAiStream,
    model: &Model,
    messages: Vec<Message>,
) -> AssistantMessage {
    let options = StreamOptions {
        reasoning: Some(zycode_core::ThinkingLevel::High),
        ..Default::default()
    };
    let context = LlmContext {
        system_prompt: None,
        messages,
        tools: vec![],
    };
    let mut stream = stream_fn.stream(model, context, options).await;
    let mut last = None;
    while let Some(event) = stream.next().await {
        last = Some(event.partial);
    }
    last.unwrap()
}

/// `answer` and the result of its call, as the loop puts them in the history.
fn and_result(answer: &AssistantMessage) -> Vec<Message> {
    vec![
        Message::Assistant(answer.clone()),
        Message::ToolResult(zycode_core::ToolResultMessage {
            tool_call_id: "call_9".into(),
            tool_name: "read".into(),
            content: vec![ContentBlock::text("x")],
            details: Value::Null,
            is_error: false,
            timestamp: 0,
        }),
    ]
}

fn details_model(url: &str, id: &str) -> Model {
    let mut model = replaying_gateway(url.to_string());
    model.model_id = id.into();
    model
}

fn sent_details(data: &str) -> Value {
    json!([
        {"type": "reasoning.summary", "summary": "Short summary", "format": "meta-responses-v1", "index": 0},
        encrypted(data)
    ])
}

#[tokio::test]
async fn the_reasoning_details_go_back_as_they_came_also_after_a_reload() {
    let (url, bodies) =
        fake_server(vec![thinking_call("ONE"), thinking_call("TWO"), reply()]).await;
    let model = details_model(&url, "details-1");
    let first = ask(&model, vec![]).await;
    assert_eq!(first.stop_reason, StopReason::ToolUse, "{first:?}");
    assert_eq!(
        first.reasoning_replay.as_ref().unwrap().details,
        *sent_details("ONE").as_array().unwrap()
    );
    let mut history = and_result(&first);
    let second = ask(&model, history.clone()).await;
    history.extend(and_result(&second));
    // The session file: the message is written and read again.
    let line = serde_json::to_string(&history).unwrap();
    let history: Vec<Message> = serde_json::from_str(&line).unwrap();
    ask(&model, history).await;

    let bodies = bodies.lock().unwrap();
    let last = bodies[2]["messages"].as_array().unwrap();
    for (at, data) in [(0, "ONE"), (2, "TWO")] {
        assert_eq!(last[at]["role"], "assistant");
        assert_eq!(last[at]["reasoning_details"], sent_details(data));
        assert_eq!(last[at]["tool_calls"][0]["id"], "call_9");
        assert!(
            last[at].get("reasoning_content").is_none(),
            "the summary does not go as if it were the thinking: {}",
            last[at]
        );
    }
}

#[tokio::test]
async fn without_the_switch_nothing_is_kept_and_nothing_goes_back() {
    let (url, bodies) = fake_server(vec![thinking_call("ONE"), reply()]).await;
    let mut model = details_model(&url, "details-2");
    let mut kept = AssistantMessage::empty("langchain", "openai", "details-2");
    model.replay_reasoning = Some(false);
    let answer = ask(&model, vec![]).await;
    assert_eq!(answer.reasoning_replay, None);
    assert!(
        !serde_json::to_string(&answer)
            .unwrap()
            .contains("reasoningReplay")
    );
    // Also not from a history that has some.
    kept.content = answer.content.clone();
    kept.reasoning_replay = Some(zycode_core::ReasoningReplay {
        endpoint: url.clone(),
        details: vec![encrypted("OLD")],
    });
    ask(&model, and_result(&kept)).await;
    let bodies = bodies.lock().unwrap();
    let sent = bodies[1]["messages"].to_string();
    assert!(!sent.contains("reasoning"), "{sent}");
}

#[tokio::test]
async fn another_model_or_address_never_gets_them() {
    let (url, _) = fake_server(vec![thinking_call("ONE")]).await;
    let answer = ask(&details_model(&url, "details-3"), vec![]).await;
    assert!(answer.reasoning_replay.is_some());

    let (other_url, bodies) = fake_server(vec![reply(), reply()]).await;
    ask(&details_model(&other_url, "details-3"), and_result(&answer)).await;
    // The same address, another model.
    let mut moved = answer.clone();
    moved.reasoning_replay.as_mut().unwrap().endpoint = other_url.clone();
    ask(&details_model(&other_url, "details-4"), and_result(&moved)).await;
    for body in bodies.lock().unwrap().iter() {
        let sent = &body["messages"][0];
        assert!(sent.get("reasoning_details").is_none(), "{sent}");
        assert_eq!(sent["reasoning_content"], "", "nor the summary");
    }
}

/// The error of a server that began its answer before the provider refused the request.
fn error_in_the_stream(message: &str, code: u16) -> Value {
    json!({"error": {"code": code, "message": message},
        "choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "error"}]})
}

/// OpenRouter can hide the words of the provider.
fn hidden_refusal() -> Answer {
    Answer {
        status: 400,
        body: r#"{"error": {"message": "Provider returned error", "code": 400}}"#.into(),
        stall: Duration::ZERO,
    }
}

#[tokio::test]
async fn refused_details_are_left_out_once_and_new_ones_go_back_again() {
    refused_once("details-5", refuses_encrypted()).await;
    refused_once("details-5-hidden", hidden_refusal()).await;
    let late = ok(sse(&[error_in_the_stream("Provider returned error", 400)]));
    refused_once("details-5-in-the-stream", late).await;
}

async fn refused_once(id: &str, refusal: Answer) {
    let (url, bodies) = fake_server(vec![
        thinking_call("AZURE"),
        refusal,
        thinking_call("OPENAI"),
        reply(),
    ])
    .await;
    let model = details_model(&url, id);
    let first = ask(&model, vec![]).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let mut history = and_result(&first);
    let second = ask(&model, history.clone()).await;
    assert_eq!(second.stop_reason, StopReason::ToolUse, "{second:?}");
    history.extend(and_result(&second));
    ask(&model, history).await;

    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 4, "one refusal, one more request");
    assert_eq!(
        bodies[1]["messages"][0]["reasoning_details"],
        sent_details("AZURE")
    );
    assert!(bodies[2]["messages"][0].get("reasoning_details").is_none());
    let last = &bodies[3]["messages"];
    assert!(last[0].get("reasoning_details").is_none(), "the old host's");
    assert_eq!(last[2]["reasoning_details"], sent_details("OPENAI"));
}

#[tokio::test]
async fn another_error_in_the_stream_is_not_a_refusal() {
    let half = json!({"choices": [{"delta": {"content": "Hal"}}]});
    for (id, events) in [
        ("details-9", vec![error_in_the_stream("upstream died", 502)]),
        (
            "details-10",
            vec![half, error_in_the_stream("Provider returned error", 400)],
        ),
    ] {
        let (url, bodies) =
            fake_server(vec![thinking_call("ONE"), ok(sse(&events)), reply()]).await;
        let model = details_model(&url, id);
        let first = ask(&model, vec![]).await;
        let answer = ask(&model, and_result(&first)).await;
        assert_eq!(answer.stop_reason, StopReason::Error, "{answer:?}");
        ask(&model, and_result(&first)).await;
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 3, "not asked again");
        assert_eq!(
            bodies[2]["messages"][0]["reasoning_details"],
            sent_details("ONE")
        );
    }
}

/// The fake server under OpenRouter's name, and a model entry with no `replay_reasoning`.
fn openrouter(url: &str, id: &str) -> (OpenAiStream, Model) {
    let address = url
        .trim_start_matches("http://")
        .trim_end_matches("/v1")
        .to_string();
    let port = address.rsplit(':').next().unwrap();
    let mut model = details_model(&format!("http://openrouter.ai:{port}/api/v1"), id);
    model.replay_reasoning = None;
    let mut stream_fn = fast_stream();
    stream_fn.http.client = reqwest::Client::builder()
        .no_proxy()
        .resolve("openrouter.ai", address.parse().unwrap())
        .build()
        .unwrap();
    (stream_fn, model)
}

#[tokio::test]
async fn openrouter_gets_them_with_no_setting() {
    let (url, bodies) = fake_server(vec![thinking_call("ONE"), reply(), reply()]).await;
    let (stream_fn, unset) = openrouter(&url, "details-11");
    let first = ask_with(&stream_fn, &unset, vec![]).await;
    assert!(first.reasoning_replay.is_some(), "{first:?}");
    // A message whose text is all that there is: nothing says that it is not a summary.
    let mut plain = AssistantMessage::empty("langchain", "openai", "details-11");
    plain.content = vec![
        ContentBlock::Thinking {
            thinking: "a text".into(),
            signature: None,
        },
        ContentBlock::text("Hm."),
    ];
    let mut history = vec![Message::Assistant(plain)];
    history.extend(and_result(&first));
    ask_with(&stream_fn, &unset, history.clone()).await;
    let mut on = unset.clone();
    on.replay_reasoning = Some(true);
    ask_with(&stream_fn, &on, history).await;

    let bodies = bodies.lock().unwrap();
    let sent = &bodies[1]["messages"];
    assert_eq!(sent[0], json!({"role": "assistant", "content": "Hm."}));
    assert_eq!(sent[1]["reasoning_details"], sent_details("ONE"));
    assert!(sent[1].get("reasoning_content").is_none());
    assert_eq!(sent[1]["content"], "");
    // The message is the one that `replay_reasoning = true` sends.
    assert_eq!(sent[1], bodies[2]["messages"][1]);
    assert_eq!(bodies[2]["messages"][0]["reasoning_content"], "a text");
}

#[tokio::test]
async fn a_refusal_with_no_setting_changes_nothing_else() {
    let (url, bodies) = fake_server(vec![
        thinking_call("ONE"),
        hidden_refusal(),
        reply(),
        reply(),
    ])
    .await;
    let (stream_fn, unset) = openrouter(&url, "details-12");
    let first = ask_with(&stream_fn, &unset, vec![]).await;
    let answer = ask_with(&stream_fn, &unset, and_result(&first)).await;
    assert_eq!(answer.stop_reason, StopReason::Stop, "{answer:?}");
    // What an agent sends that never knew the entries.
    let mut off = unset.clone();
    off.replay_reasoning = Some(false);
    ask_with(&stream_fn, &off, and_result(&first)).await;
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies[2], bodies[3]);
}

#[tokio::test]
async fn a_second_refusal_of_the_same_request_is_an_error() {
    let (url, bodies) = fake_server(vec![
        thinking_call("ONE"),
        refuses_encrypted(),
        refuses_encrypted(),
        reply(),
    ])
    .await;
    let model = details_model(&url, "details-6");
    let first = ask(&model, vec![]).await;
    let answer = ask(&model, and_result(&first)).await;
    assert_eq!(answer.stop_reason, StopReason::Error);
    assert_eq!(bodies.lock().unwrap().len(), 3);
    // The request without the entries did not work, so they are not to blame.
    ask(&model, and_result(&first)).await;
    let bodies = bodies.lock().unwrap();
    assert_eq!(
        bodies[3]["messages"][0]["reasoning_details"],
        sent_details("ONE")
    );
}

#[tokio::test]
async fn an_endpoint_that_refuses_both_fields_is_asked_with_neither() {
    let names = |field: &str| Answer {
        status: 422,
        body: format!(r#"{{"detail": "{field}: Extra inputs are not permitted"}}"#),
        stall: Duration::ZERO,
    };
    let (url, bodies) = fake_server(vec![
        thinking_call("ONE"),
        names("reasoning_details"),
        names("reasoning_content"),
        reply(),
    ])
    .await;
    let model = details_model(&url, "details-7");
    let first = ask(&model, vec![]).await;
    let answer = ask(&model, and_result(&first)).await;
    assert_eq!(answer.stop_reason, StopReason::Stop, "{answer:?}");
    let bodies = bodies.lock().unwrap();
    assert!(!bodies[3].to_string().contains("reasoning_details"));
    assert!(!bodies[3].to_string().contains("reasoning_content"));
}

#[tokio::test]
async fn an_answer_that_was_cut_keeps_no_details() {
    let cut = Answer {
        status: 200,
        body: format!(
            "data: {}\n\n",
            json!({"error": {"message": "upstream died"}, "choices": [{"delta":
                {"reasoning_details": [encrypted("HALF")]}}]})
        ),
        stall: Duration::ZERO,
    };
    let (url, _) = fake_server(vec![cut]).await;
    let answer = ask(&details_model(&url, "details-8"), vec![]).await;
    if answer.stop_reason.is_failure() {
        assert_eq!(answer.reasoning_replay, None);
    } else {
        panic!("the test needs a failed answer: {answer:?}");
    }
}
