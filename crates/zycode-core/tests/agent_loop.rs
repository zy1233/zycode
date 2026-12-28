//! Invariants 1–4 of the root `AGENTS.md`, held by the Rust loop.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::agent_loop::{LoopHooks, TurnContext, TurnUpdate};
use zycode_core::stream::{LlmContext, PartialBuilder, StreamOptions, stream_of};
use zycode_core::tool::UpdateSink;
use zycode_core::{
    AgentContext, AgentEvent, AgentEventKind, AgentLoopConfig, AgentTool, AssistantStream,
    EventSink, ExecutionMode, LoopError, Message, Model, StopReason, StreamFn, ToolResult, Usage,
    UserMessage, run_agent_loop,
};

/// Plays one scripted reply per LLM call: text, or tool calls `(id, name, args)`.
enum Reply {
    Text(&'static str),
    Calls(Vec<(&'static str, &'static str, Value)>),
    Fail(&'static str),
    /// No tool call: `(text, thinking, output tokens, stop reason)`.
    Ends(&'static str, &'static str, u64, StopReason),
}

/// What a provider sent on 2026-12-27: HTTP 200, `finish_reason: "stop"`, no content, no usage.
const NOTHING: Reply = Reply::Ends("", "", 0, StopReason::Stop);

struct Scripted {
    replies: Mutex<Vec<Reply>>,
    seen: Mutex<Vec<LlmContext>>,
    schemas: Mutex<Vec<Option<Value>>>,
}

impl Scripted {
    fn new(mut replies: Vec<Reply>) -> Arc<Self> {
        replies.reverse();
        Arc::new(Self {
            replies: Mutex::new(replies),
            seen: Mutex::new(Vec::new()),
            schemas: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl StreamFn for Scripted {
    async fn stream(
        &self,
        model: &Model,
        context: LlmContext,
        options: StreamOptions,
    ) -> AssistantStream {
        self.seen.lock().unwrap().push(context);
        self.schemas.lock().unwrap().push(options.response_schema);
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop()
            .unwrap_or(Reply::Text("end"));
        let mut b = PartialBuilder::new(model);
        b.start();
        match reply {
            Reply::Text(text) => {
                b.text_delta(text);
                b.done(StopReason::Stop);
            }
            Reply::Calls(calls) => {
                for (id, name, args) in calls {
                    b.tool_call_start(id, name);
                    b.tool_call_delta(&args.to_string());
                }
                b.done(StopReason::Stop);
            }
            Reply::Fail(text) => {
                b.fail(false, text);
            }
            Reply::Ends(text, thinking, output, reason) => {
                b.thinking_delta(thinking);
                b.text_delta(text);
                b.set_usage(&Usage {
                    output,
                    ..Usage::default()
                });
                b.done(reason);
            }
        }
        stream_of(b.drain())
    }
}

/// Sleeps `ms`, then answers `name:<ms>`; terminates when `terminate` is true.
struct Sleeper;

#[async_trait]
impl AgentTool for Sleeper {
    fn name(&self) -> &str {
        "sleep"
    }
    fn description(&self) -> &str {
        "sleep"
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {"ms": {"type": "integer"}, "terminate": {"type": "boolean"}}, "required": ["ms"]})
    }
    /// As a pydantic model in lax mode: `"5"` becomes `5`, other keys are dropped.
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        let ms = match &args["ms"] {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
        .ok_or("ms: not an integer")?;
        let terminate = args.get("terminate").and_then(Value::as_bool);
        Ok(json!({"ms": ms, "terminate": terminate}))
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        _signal: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let ms = args["ms"].as_u64().unwrap();
        on_update(ToolResult::text("working"));
        tokio::time::sleep(Duration::from_millis(ms)).await;
        let mut result = ToolResult::text(format!("slept {ms}"));
        result.terminate = args.get("terminate").and_then(Value::as_bool);
        Ok(result)
    }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<AgentEvent>>);

#[async_trait]
impl EventSink for Recorder {
    async fn emit(&self, event: AgentEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Recorder {
    fn names(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|e| match &e.kind {
                AgentEventKind::MessageStart { message }
                | AgentEventKind::MessageEnd { message } => {
                    format!("{}({})", e.kind.type_name(), message.role())
                }
                AgentEventKind::ToolExecutionEnd { tool_call_id, .. } => {
                    format!("tool_execution_end({tool_call_id})")
                }
                other => other.type_name().to_string(),
            })
            .collect()
    }
}

fn context(tools: Vec<Arc<dyn AgentTool>>) -> AgentContext {
    AgentContext {
        system_prompt: "sys".into(),
        messages: Vec::new(),
        tools,
    }
}

fn prompt(text: &str) -> Vec<Message> {
    vec![Message::User(UserMessage::text(text))]
}

#[tokio::test]
async fn invariant_1_event_order_without_tools() {
    let llm = Scripted::new(vec![Reply::Text("hi")]);
    let config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
    let rec = Recorder::default();
    let new = run_agent_loop(
        prompt("hello"),
        &context(vec![]),
        &config,
        &rec,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let names = rec.names();
    let without_updates: Vec<_> = names.iter().filter(|n| *n != "message_update").collect();
    assert_eq!(
        without_updates,
        [
            "agent_start",
            "turn_start",
            "message_start(user)",
            "message_end(user)",
            "message_start(assistant)",
            "message_end(assistant)",
            "turn_end",
            "agent_end"
        ]
    );
    assert!(names.contains(&"message_update".to_string()));
    assert_eq!(new.len(), 2);
    assert_eq!(new[1].as_assistant().unwrap().text(), "hi");
}

#[tokio::test]
async fn invariant_2_parallel_end_in_completion_order_results_in_source_order() {
    let llm = Scripted::new(vec![
        Reply::Calls(vec![
            ("slow", "sleep", json!({"ms": 80})),
            ("fast", "sleep", json!({"ms": 5})),
        ]),
        Reply::Text("done"),
    ]);
    let config = AgentLoopConfig::new(Model::new("mock", "mock"), llm.clone());
    let rec = Recorder::default();
    let new = run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &rec,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let ends: Vec<_> = rec
        .names()
        .into_iter()
        .filter(|n| n.starts_with("tool_execution_end"))
        .collect();
    assert_eq!(
        ends,
        ["tool_execution_end(fast)", "tool_execution_end(slow)"]
    );
    let result_ids: Vec<_> = new
        .iter()
        .filter_map(|m| match m {
            Message::ToolResult(r) => Some(r.tool_call_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(result_ids, ["slow", "fast"]);
    // The second LLM call saw both results, in source order.
    let seen = llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].messages.len(), 4);
    // Updates reached the sink.
    assert!(rec.names().iter().any(|n| n == "tool_execution_update"));
}

#[tokio::test]
async fn sequential_mode_runs_calls_in_source_order() {
    let llm = Scripted::new(vec![
        Reply::Calls(vec![
            ("slow", "sleep", json!({"ms": 40})),
            ("fast", "sleep", json!({"ms": 1})),
        ]),
        Reply::Text("done"),
    ]);
    let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
    config.tool_execution = ExecutionMode::Sequential;
    let rec = Recorder::default();
    run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &rec,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let ends: Vec<_> = rec
        .names()
        .into_iter()
        .filter(|n| n.starts_with("tool_execution_end"))
        .collect();
    assert_eq!(
        ends,
        ["tool_execution_end(slow)", "tool_execution_end(fast)"]
    );
}

#[tokio::test]
async fn invariant_3_terminate_only_when_every_result_says_so() {
    // One of two results terminates: the loop goes on.
    let llm = Scripted::new(vec![
        Reply::Calls(vec![
            ("a", "sleep", json!({"ms": 1, "terminate": true})),
            ("b", "sleep", json!({"ms": 1})),
        ]),
        Reply::Text("after"),
    ]);
    let config = AgentLoopConfig::new(Model::new("mock", "mock"), llm.clone());
    let new = run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &Recorder::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(llm.seen.lock().unwrap().len(), 2);
    assert_eq!(new.last().unwrap().as_assistant().unwrap().text(), "after");

    // Both terminate: no second LLM call.
    let llm = Scripted::new(vec![Reply::Calls(vec![
        ("a", "sleep", json!({"ms": 1, "terminate": true})),
        ("b", "sleep", json!({"ms": 1, "terminate": true})),
    ])]);
    let config = AgentLoopConfig::new(Model::new("mock", "mock"), llm.clone());
    run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &Recorder::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(llm.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn invariant_4_a_failed_stream_ends_the_run_with_agent_end() {
    let llm = Scripted::new(vec![Reply::Fail("boom")]);
    let config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
    let rec = Recorder::default();
    let new = run_agent_loop(
        prompt("go"),
        &context(vec![]),
        &config,
        &rec,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let last = new.last().unwrap().as_assistant().unwrap();
    assert_eq!(last.stop_reason, StopReason::Error);
    assert_eq!(last.error_message.as_deref(), Some("boom"));
    assert_eq!(rec.names().last().unwrap(), "agent_end");
}

#[tokio::test]
async fn unknown_tool_and_bad_arguments_are_error_results() {
    let llm = Scripted::new(vec![
        Reply::Calls(vec![
            ("x", "nope", json!({})),
            ("y", "sleep", json!({"ms": "soon"})),
        ]),
        Reply::Text("ok"),
    ]);
    let config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
    let new = run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &Recorder::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let results: Vec<_> = new
        .iter()
        .filter_map(|m| match m {
            Message::ToolResult(r) => Some(r),
            _ => None,
        })
        .collect();
    assert!(results.iter().all(|r| r.is_error));
    assert_eq!(results[0].content[0].as_text(), Some("Tool nope not found"));
    assert!(
        results[1].content[0]
            .as_text()
            .unwrap()
            .contains("ms: not an integer")
    );
}

/// Record the arguments that the `before_tool_call` hook gets.
#[derive(Default)]
struct ArgsSeen(Mutex<Vec<Value>>);

#[async_trait]
impl LoopHooks for ArgsSeen {
    async fn before_tool_call(
        &self,
        ctx: zycode_core::agent_loop::BeforeToolCallContext<'_>,
        _signal: &CancellationToken,
    ) -> Option<zycode_core::agent_loop::BeforeToolCallResult> {
        self.0.lock().unwrap().push(ctx.args.clone());
        None
    }
}

#[tokio::test]
async fn the_hooks_and_the_tool_get_the_checked_arguments() {
    // As `validate_tool_arguments` of pi-python: the converted values go on, not the raw ones.
    let llm = Scripted::new(vec![
        Reply::Calls(vec![("a", "sleep", json!({"ms": "1", "other": true}))]),
        Reply::Text("ok"),
    ]);
    let hooks = Arc::new(ArgsSeen::default());
    let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
    config.hooks = hooks.clone();
    let new = run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &Recorder::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        *hooks.0.lock().unwrap(),
        vec![json!({"ms": 1, "terminate": null})]
    );
    let result = new
        .iter()
        .find_map(|m| match m {
            Message::ToolResult(r) => Some(r),
            _ => None,
        })
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(result.content[0].as_text(), Some("slept 1"));
}

#[tokio::test]
async fn max_turns_is_an_error() {
    let llm = Scripted::new(vec![
        Reply::Calls(vec![("a", "sleep", json!({"ms": 1}))]),
        Reply::Calls(vec![("b", "sleep", json!({"ms": 1}))]),
    ]);
    let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
    config.max_turns = Some(1);
    let err = run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &Recorder::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert_eq!(err, LoopError::MaxTurns(1));
    assert_eq!(err.to_string(), "Agent loop exceeded max_turns=1");
}

#[tokio::test]
async fn tool_timeout_is_an_error_result() {
    let llm = Scripted::new(vec![
        Reply::Calls(vec![("a", "sleep", json!({"ms": 500}))]),
        Reply::Text("ok"),
    ]);
    let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
    config.tool_timeout = Some(Duration::from_millis(20));
    let new = run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &Recorder::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let Message::ToolResult(result) = &new[2] else {
        panic!()
    };
    assert!(result.is_error);
    assert_eq!(
        result.content[0].as_text(),
        Some("Tool execution timed out after 0.02s")
    );
}

/// Steering messages enter at the next turn boundary; follow-ups after the loop would stop.
struct Queues {
    steer: Mutex<Vec<Message>>,
    follow: Mutex<Vec<Message>>,
}

#[async_trait]
impl LoopHooks for Queues {
    async fn get_steering_messages(&self) -> Vec<Message> {
        std::mem::take(&mut *self.steer.lock().unwrap())
    }
    async fn get_follow_up_messages(&self) -> Vec<Message> {
        std::mem::take(&mut *self.follow.lock().unwrap())
    }
    async fn should_stop_after_turn(&self, _ctx: TurnContext<'_>) -> bool {
        false
    }
}

#[tokio::test]
async fn steering_and_follow_up_messages_start_new_turns() {
    let llm = Scripted::new(vec![
        Reply::Calls(vec![("a", "sleep", json!({"ms": 1}))]),
        Reply::Text("after steer"),
        Reply::Text("after follow-up"),
    ]);
    let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm.clone());
    let hooks = Arc::new(Queues {
        steer: Mutex::new(Vec::new()),
        follow: Mutex::new(prompt("follow")),
    });
    config.hooks = hooks.clone();
    // A steer queued before the run starts goes into the first turn, after the prompt.
    let new = {
        let rec = Recorder::default();
        let ctx = context(vec![Arc::new(Sleeper)]);
        let run = run_agent_loop(prompt("go"), &ctx, &config, &rec, CancellationToken::new());
        hooks.steer.lock().unwrap().extend(prompt("steer"));
        run.await.unwrap()
    };
    let roles: Vec<_> = new.iter().map(Message::role).collect();
    assert_eq!(
        roles,
        [
            "user",
            "user",
            "assistant",
            "toolResult",
            "assistant",
            "user",
            "assistant"
        ]
    );
    assert_eq!(llm.seen.lock().unwrap().len(), 3);
}

/// Panics like a tool with an overflow on a value from the model.
struct Panicker;

#[async_trait]
impl AgentTool for Panicker {
    fn name(&self) -> &str {
        "boom"
    }
    fn description(&self) -> &str {
        "boom"
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    async fn execute(
        &self,
        _id: &str,
        _args: Value,
        _signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        panic!("attempt to add with overflow");
    }
}

#[tokio::test]
async fn a_tool_that_panics_gives_an_error_result_and_the_run_goes_on() {
    // Python catches the exception of a tool and gives the model an error result.
    for mode in [ExecutionMode::Parallel, ExecutionMode::Sequential] {
        let llm = Scripted::new(vec![
            Reply::Calls(vec![
                ("p", "boom", json!({})),
                ("s", "sleep", json!({"ms": 1})),
            ]),
            Reply::Text("ok"),
        ]);
        let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
        config.tool_execution = mode;
        let events = Recorder::default();
        let new = run_agent_loop(
            prompt("go"),
            &context(vec![Arc::new(Panicker), Arc::new(Sleeper)]),
            &config,
            &events,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let results: Vec<_> = new
            .iter()
            .filter_map(|m| match m {
                Message::ToolResult(r) => Some(r),
                _ => None,
            })
            .collect();
        assert!(results[0].is_error);
        assert_eq!(
            results[0].content[0].as_text(),
            Some("Tool boom panicked: attempt to add with overflow")
        );
        assert!(!results[1].is_error);
        assert_eq!(events.names().last().unwrap(), "agent_end");
    }
}

struct PanickyHooks {
    before: bool,
}

#[async_trait]
impl LoopHooks for PanickyHooks {
    async fn before_tool_call(
        &self,
        _ctx: zycode_core::agent_loop::BeforeToolCallContext<'_>,
        _signal: &CancellationToken,
    ) -> Option<zycode_core::agent_loop::BeforeToolCallResult> {
        if self.before {
            panic!("before hook broke");
        }
        None
    }
    async fn after_tool_call(
        &self,
        _ctx: zycode_core::agent_loop::AfterToolCallContext<'_>,
        _signal: &CancellationToken,
    ) -> Result<Option<zycode_core::agent_loop::AfterToolCallResult>, String> {
        panic!("after hook broke");
    }
}

#[tokio::test]
async fn a_hook_that_panics_gives_an_error_result() {
    for before in [true, false] {
        let llm = Scripted::new(vec![
            Reply::Calls(vec![("a", "sleep", json!({"ms": 1}))]),
            Reply::Text("ok"),
        ]);
        let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm);
        config.hooks = Arc::new(PanickyHooks { before });
        let events = Recorder::default();
        let new = run_agent_loop(
            prompt("go"),
            &context(vec![Arc::new(Sleeper)]),
            &config,
            &events,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let result = new
            .iter()
            .find_map(|m| match m {
                Message::ToolResult(r) => Some(r),
                _ => None,
            })
            .unwrap();
        assert!(result.is_error);
        let text = result.content[0].as_text().unwrap();
        // One text for the three places (plan row 17; review finding 37).
        assert!(text.starts_with("Tool "), "{text}");
        assert!(text.contains(" panicked: "), "{text}");
        assert!(
            text.contains(if before {
                "before hook broke"
            } else {
                "after hook broke"
            }),
            "{text}"
        );
        assert_eq!(events.names().last().unwrap(), "agent_end");
    }
}

#[tokio::test]
async fn invariant_7_the_response_schema_goes_to_every_llm_call() {
    let llm = Scripted::new(vec![
        Reply::Calls(vec![("a", "sleep", json!({"ms": 1}))]),
        Reply::Text("{}"),
    ]);
    let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm.clone());
    let schema = json!({"type": "object"});
    config.response_schema = Some(schema.clone());
    run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &Recorder::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        *llm.schemas.lock().unwrap(),
        vec![Some(schema.clone()), Some(schema)]
    );
    // The loop does not touch the system prompt: the stream function adds the instruction.
    assert_eq!(
        llm.seen.lock().unwrap()[0].system_prompt.as_deref(),
        Some("sys")
    );
}

struct EmptyRun {
    llm: Arc<Scripted>,
    names: Vec<String>,
    /// The stop reason and the error of each assistant message.
    ends: Vec<(StopReason, Option<String>)>,
    outcome: Result<Vec<Message>, LoopError>,
}

/// Runs a prompt with a tool against `replies`.
async fn run_replies(replies: Vec<Reply>, max_turns: Option<u32>) -> EmptyRun {
    let llm = Scripted::new(replies);
    let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm.clone());
    config.max_turns = max_turns;
    let rec = Recorder::default();
    let outcome = run_agent_loop(
        prompt("go"),
        &context(vec![Arc::new(Sleeper)]),
        &config,
        &rec,
        CancellationToken::new(),
    )
    .await;
    let ends = outcome
        .iter()
        .flatten()
        .filter_map(Message::as_assistant)
        .map(|m| (m.stop_reason, m.error_message.clone()))
        .collect();
    EmptyRun {
        llm,
        names: rec.names(),
        ends,
        outcome,
    }
}

const EMPTY_TWICE: &str = "The model returned an empty answer (no text and no tool call), also when it was asked again. Send the message again, or use another model.";

fn one_call() -> Reply {
    Reply::Calls(vec![("a", "sleep", json!({"ms": 1}))])
}

#[tokio::test]
async fn an_empty_answer_is_asked_again_with_the_same_messages() {
    let run = run_replies(vec![NOTHING, Reply::Text("hi")], None).await;
    let seen = run.llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].messages, seen[0].messages);
    // The empty answer is a turn of its own: its usage counts, and invariant 1 holds.
    let names: Vec<_> = run
        .names
        .iter()
        .filter(|n| *n != "message_update")
        .collect();
    assert_eq!(
        names,
        [
            "agent_start",
            "turn_start",
            "message_start(user)",
            "message_end(user)",
            "message_start(assistant)",
            "message_end(assistant)",
            "turn_end",
            "turn_start",
            "message_start(assistant)",
            "message_end(assistant)",
            "turn_end",
            "agent_end"
        ]
    );
    assert_eq!(
        run.ends,
        [(StopReason::Stop, None), (StopReason::Stop, None)]
    );
}

#[tokio::test]
async fn a_second_empty_answer_is_an_error() {
    // Blank text and thinking alone are no answer either.
    for empty in [
        || NOTHING,
        || Reply::Ends(" \n", "", 2, StopReason::Stop),
        || Reply::Ends("", "The user wants...", 40, StopReason::Stop),
    ] {
        let run = run_replies(vec![empty(), empty(), Reply::Text("not asked")], None).await;
        assert_eq!(run.llm.seen.lock().unwrap().len(), 2);
        assert_eq!(
            run.ends,
            [
                (StopReason::Stop, None),
                (StopReason::Error, Some(EMPTY_TWICE.to_string()))
            ]
        );
        assert_eq!(run.names.last().unwrap(), "agent_end");
    }
}

#[tokio::test]
async fn a_model_may_end_with_no_text_after_a_tool_result() {
    for silent in [
        Reply::Ends("", "", 3, StopReason::Stop),
        Reply::Ends("", "All done.", 0, StopReason::Stop),
    ] {
        let run = run_replies(vec![one_call(), silent, Reply::Text("not asked")], None).await;
        assert_eq!(run.llm.seen.lock().unwrap().len(), 2);
        assert_eq!(run.ends.last().unwrap(), &(StopReason::Stop, None));
    }
    // With no sign that the model ran, it is asked again there too. Each empty answer has its
    // own second try.
    let run = run_replies(
        vec![NOTHING, one_call(), NOTHING, Reply::Text("done")],
        None,
    )
    .await;
    assert_eq!(run.llm.seen.lock().unwrap().len(), 4);
    assert!(run.ends.iter().all(|(stop, _)| *stop != StopReason::Error));
    let run = run_replies(vec![one_call(), NOTHING, NOTHING], None).await;
    assert_eq!(
        run.ends.last().unwrap(),
        &(StopReason::Error, Some(EMPTY_TWICE.to_string()))
    );
}

#[tokio::test]
async fn an_empty_answer_in_the_last_turn_says_so() {
    let run = run_replies(vec![NOTHING], Some(1)).await;
    assert!(run.outcome.is_ok(), "{:?}", run.outcome);
    assert_eq!(
        run.ends,
        [(
            StopReason::Error,
            Some("The model returned an empty answer (no text and no tool call). Send the message again, or use another model.".to_string())
        )]
    );
}

#[tokio::test]
async fn an_answer_cut_at_the_token_limit_is_not_asked_again() {
    let cut = Reply::Ends("", "long thoughts", 9, StopReason::Length);
    let run = run_replies(vec![cut, Reply::Text("not asked")], None).await;
    assert_eq!(run.ends, [(StopReason::Length, None)]);
}

/// Builds the context of the next turn from everything the run made, as a session does.
struct FromSession;

#[async_trait]
impl LoopHooks for FromSession {
    async fn prepare_next_turn(&self, ctx: TurnContext<'_>) -> Option<TurnUpdate> {
        Some(TurnUpdate {
            context: Some(AgentContext {
                messages: ctx.new_messages.to_vec(),
                ..ctx.context.clone()
            }),
            ..TurnUpdate::default()
        })
    }
}

#[tokio::test]
async fn the_second_try_has_no_empty_answer_from_the_session() {
    let llm = Scripted::new(vec![NOTHING, Reply::Text("hi")]);
    let mut config = AgentLoopConfig::new(Model::new("mock", "mock"), llm.clone());
    config.hooks = Arc::new(FromSession);
    run_agent_loop(
        prompt("go"),
        &context(vec![]),
        &config,
        &Recorder::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let seen = llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].messages, seen[0].messages);
}
