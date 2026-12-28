//! The agent loop, ported from `pi_agent_core/agent_loop.py` (pi `agent-loop.ts`).
//!
//! Invariants held here (root `AGENTS.md`):
//! 1. Event order: `agent_start → turn_start → message_start/end(prompts) → message_start(assistant)
//!    → message_update* → message_end(assistant) → [tool events] → turn_end → … → agent_end`.
//! 2. Parallel tools: `tool_execution_end` in completion order, `toolResult` messages in source order.
//! 3. The next LLM turn is skipped only when **every** finalized tool result has `terminate = true`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::events::{AgentEvent, AgentEventKind, EventSink};
use crate::messages::{
    AssistantMessage, ContentBlock, Message, StopReason, ToolCall, ToolResultMessage, Usage, now_ms,
};
use crate::model::{Model, ThinkingLevel};
use crate::stream::{AssistantEventKind, LlmContext, PartialBuilder, StreamFn, StreamOptions};
use crate::tool::{ExecutionMode, ToolRef, ToolResult, UpdateSink};

/// The text of a `max_turns` error, up to the number. A caller that must know that the limit
/// stopped the run (the ACP stop reason `max_turn_requests`) finds it by this text.
pub const MAX_TURNS_MESSAGE: &str = "Agent loop exceeded max_turns=";

/// The start of the error of a run that ends because the model answered nothing.
pub const EMPTY_ANSWER_MESSAGE: &str =
    "The model returned an empty answer (no text and no tool call)";

/// Whether `message` ends normally but answers nothing: no text and no tool call. Thinking alone
/// is no answer, because the user asked for one.
///
/// `after_tool_result`: the model was given a tool result last. Then a model that has nothing to
/// add may end its turn with no text (Anthropic documents it: 2 or 3 output tokens and no
/// content). A sign that the model did run, thinking or counted output tokens, makes that a
/// normal end. With no such sign, the provider gave nothing.
fn is_empty_answer(message: &AssistantMessage, after_tool_result: bool) -> bool {
    let answered = message.stop_reason != StopReason::Stop
        || message.tool_calls().next().is_some()
        || !message.text().trim().is_empty();
    let ran = message.usage.output > 0
        || message.content.iter().any(
            |b| matches!(b, ContentBlock::Thinking { thinking, .. } if !thinking.trim().is_empty()),
        );
    !answered && !(after_tool_result && ran)
}

/// What to do with an empty answer.
#[derive(Clone, Copy)]
struct EmptyAnswer {
    after_tool_result: bool,
    /// The model was asked again already.
    asked_again: bool,
    /// There is no other call: an empty answer ends the run with an error.
    last_call: bool,
}

#[derive(Clone)]
pub struct AgentContext {
    pub system_prompt: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolRef>,
}

impl AgentContext {
    fn find_tool(&self, name: &str) -> Option<&ToolRef> {
        self.tools.iter().find(|t| t.name() == name)
    }
}

/// Token budget of the context window, from the usage of the last LLM call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextBudget {
    pub used_tokens: u64,
    pub context_window: u64,
}

impl ContextBudget {
    pub fn from_usage(usage: &Usage, model: &Model) -> Self {
        let used = if usage.total_tokens > 0 {
            usage.total_tokens
        } else {
            usage.input + usage.output
        };
        Self {
            used_tokens: used,
            context_window: model.context_window,
        }
    }

    pub fn fraction(&self) -> f64 {
        if self.context_window == 0 {
            0.0
        } else {
            self.used_tokens as f64 / self.context_window as f64
        }
    }
}

pub struct BeforeToolCallContext<'a> {
    pub assistant_message: &'a AssistantMessage,
    pub tool_call: &'a ToolCall,
    pub args: &'a Value,
    pub context: &'a AgentContext,
}

#[derive(Debug, Clone, Default)]
pub struct BeforeToolCallResult {
    pub block: bool,
    pub reason: Option<String>,
}

pub struct AfterToolCallContext<'a> {
    pub assistant_message: &'a AssistantMessage,
    pub tool_call: &'a ToolCall,
    pub args: &'a Value,
    pub result: &'a ToolResult,
    pub is_error: bool,
    pub context: &'a AgentContext,
}

/// Each field that is set replaces the executed result's field.
#[derive(Debug, Clone, Default)]
pub struct AfterToolCallResult {
    pub content: Option<Vec<crate::messages::ContentBlock>>,
    pub details: Option<Value>,
    pub is_error: Option<bool>,
    pub terminate: Option<bool>,
}

pub struct TurnContext<'a> {
    pub message: &'a AssistantMessage,
    pub tool_results: &'a [ToolResultMessage],
    pub context: &'a AgentContext,
    pub new_messages: &'a [Message],
}

#[derive(Default)]
pub struct TurnUpdate {
    pub context: Option<AgentContext>,
    pub model: Option<Model>,
    pub thinking_level: Option<ThinkingLevel>,
}

/// The loop's extension points. Every method has a default that changes nothing.
#[async_trait]
pub trait LoopHooks: Send + Sync {
    /// Runs on the whole history before every LLM call; the result is not kept.
    async fn transform_context(&self, messages: Vec<Message>) -> Vec<Message> {
        messages
    }
    async fn get_api_key(&self, _provider: &str) -> Option<String> {
        None
    }
    async fn get_steering_messages(&self) -> Vec<Message> {
        Vec::new()
    }
    async fn get_follow_up_messages(&self) -> Vec<Message> {
        Vec::new()
    }
    async fn before_tool_call(
        &self,
        _ctx: BeforeToolCallContext<'_>,
        _signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult> {
        None
    }
    async fn after_tool_call(
        &self,
        _ctx: AfterToolCallContext<'_>,
        _signal: &CancellationToken,
    ) -> Result<Option<AfterToolCallResult>, String> {
        Ok(None)
    }
    async fn should_stop_after_turn(&self, _ctx: TurnContext<'_>) -> bool {
        false
    }
    async fn prepare_next_turn(&self, _ctx: TurnContext<'_>) -> Option<TurnUpdate> {
        None
    }
    /// Fires before every LLM call. A returned context replaces the loop context for good
    /// (the compaction hook point).
    async fn before_llm_call(
        &self,
        _ctx: &AgentContext,
        _budget: Option<ContextBudget>,
    ) -> Option<AgentContext> {
        None
    }
    /// Fires after each complete assistant message; an error stops the run.
    async fn after_llm_call(
        &self,
        _ctx: &AgentContext,
        _message: &AssistantMessage,
    ) -> Result<(), String> {
        Ok(())
    }
    async fn on_agent_end(&self, _new_messages: &[Message]) {}
}

pub struct NoHooks;

#[async_trait]
impl LoopHooks for NoHooks {}

#[derive(Clone)]
pub struct AgentLoopConfig {
    pub model: Model,
    pub stream_fn: Arc<dyn StreamFn>,
    pub hooks: Arc<dyn LoopHooks>,
    pub thinking_level: Option<ThinkingLevel>,
    pub api_key: Option<String>,
    pub session_id: Option<String>,
    pub tool_execution: ExecutionMode,
    /// The most LLM turns of one run, follow-ups included.
    pub max_turns: Option<u32>,
    /// Wall-clock limit of one tool call; a timeout is an error result the model sees.
    pub tool_timeout: Option<Duration>,
    pub max_retries: Option<u32>,
    /// A JSON schema for the answers (Invariant 7): it goes to every LLM call of the run.
    pub response_schema: Option<Value>,
}

impl AgentLoopConfig {
    pub fn new(model: Model, stream_fn: Arc<dyn StreamFn>) -> Self {
        Self {
            model,
            stream_fn,
            hooks: Arc::new(NoHooks),
            thinking_level: None,
            api_key: None,
            session_id: None,
            tool_execution: ExecutionMode::Parallel,
            max_turns: None,
            tool_timeout: None,
            max_retries: None,
            response_schema: None,
        }
    }
}

/// Why a run stopped without `agent_end`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoopError {
    #[error("{MAX_TURNS_MESSAGE}{0}")]
    MaxTurns(u32),
    #[error("{0}")]
    Hook(String),
    #[error("Cannot continue: {0}")]
    CannotContinue(String),
}

/// Stamps `run_id` and `turn_id` on every event.
struct Emitter<'a> {
    sink: &'a dyn EventSink,
    run_id: String,
    turn: AtomicU32,
}

impl Emitter<'_> {
    async fn emit(&self, kind: AgentEventKind) {
        if matches!(kind, AgentEventKind::TurnStart) {
            self.turn.fetch_add(1, Ordering::SeqCst);
        }
        self.sink
            .emit(AgentEvent {
                run_id: self.run_id.clone(),
                turn_id: self.turn.load(Ordering::SeqCst),
                kind,
            })
            .await;
    }
}

/// Run the loop with new prompt messages. Returns the messages that the run added.
pub async fn run_agent_loop(
    prompts: Vec<Message>,
    context: &AgentContext,
    config: &AgentLoopConfig,
    sink: &dyn EventSink,
    signal: CancellationToken,
) -> Result<Vec<Message>, LoopError> {
    let emitter = Emitter {
        sink,
        run_id: uuid::Uuid::new_v4().to_string(),
        turn: AtomicU32::new(0),
    };
    let mut new_messages = prompts.clone();
    let mut current = context.clone();
    current.messages.extend(prompts.iter().cloned());

    emitter.emit(AgentEventKind::AgentStart).await;
    emitter.emit(AgentEventKind::TurnStart).await;
    for prompt in prompts {
        emitter
            .emit(AgentEventKind::MessageStart {
                message: prompt.clone(),
            })
            .await;
        emitter
            .emit(AgentEventKind::MessageEnd { message: prompt })
            .await;
    }
    run_loop(current, &mut new_messages, config, &signal, &emitter).await?;
    Ok(new_messages)
}

/// Continue from the context as it is (its last message must not be an assistant message).
pub async fn run_agent_loop_continue(
    context: &AgentContext,
    config: &AgentLoopConfig,
    sink: &dyn EventSink,
    signal: CancellationToken,
) -> Result<Vec<Message>, LoopError> {
    match context.messages.last() {
        None => return Err(LoopError::CannotContinue("no messages in context".into())),
        Some(Message::Assistant(_)) => {
            return Err(LoopError::CannotContinue(
                "from message role: assistant".into(),
            ));
        }
        _ => {}
    }
    let emitter = Emitter {
        sink,
        run_id: uuid::Uuid::new_v4().to_string(),
        turn: AtomicU32::new(0),
    };
    let mut new_messages = Vec::new();
    emitter.emit(AgentEventKind::AgentStart).await;
    emitter.emit(AgentEventKind::TurnStart).await;
    run_loop(
        context.clone(),
        &mut new_messages,
        config,
        &signal,
        &emitter,
    )
    .await?;
    Ok(new_messages)
}

async fn finish_run(config: &AgentLoopConfig, new_messages: &[Message], emitter: &Emitter<'_>) {
    config.hooks.on_agent_end(new_messages).await;
    emitter
        .emit(AgentEventKind::AgentEnd {
            messages: new_messages.to_vec(),
        })
        .await;
}

async fn run_loop(
    mut current: AgentContext,
    new_messages: &mut Vec<Message>,
    initial_config: &AgentLoopConfig,
    signal: &CancellationToken,
    emitter: &Emitter<'_>,
) -> Result<(), LoopError> {
    let mut config = initial_config.clone();
    let mut first_turn = true;
    let mut turn_count: u32 = 0;
    let mut last_budget: Option<ContextBudget> = None;
    let mut pending = config.hooks.get_steering_messages().await;
    // The last answer was empty and the model is asked once more (`is_empty_answer`).
    let mut asked_again = false;

    loop {
        let mut has_more_tool_calls = true;
        while has_more_tool_calls || !pending.is_empty() {
            turn_count += 1;
            if let Some(max) = config.max_turns
                && turn_count > max
            {
                return Err(LoopError::MaxTurns(max));
            }
            if first_turn {
                first_turn = false;
            } else {
                emitter.emit(AgentEventKind::TurnStart).await;
            }
            for message in std::mem::take(&mut pending) {
                emitter
                    .emit(AgentEventKind::MessageStart {
                        message: message.clone(),
                    })
                    .await;
                emitter
                    .emit(AgentEventKind::MessageEnd {
                        message: message.clone(),
                    })
                    .await;
                current.messages.push(message.clone());
                new_messages.push(message);
            }

            if let Some(replacement) = config.hooks.before_llm_call(&current, last_budget).await {
                current = replacement;
            }

            let empty = EmptyAnswer {
                after_tool_result: matches!(current.messages.last(), Some(Message::ToolResult(_))),
                asked_again,
                last_call: asked_again || config.max_turns.is_some_and(|max| turn_count >= max),
            };
            let message =
                stream_assistant_response(&mut current, &config, signal, emitter, empty).await;
            new_messages.push(Message::Assistant(message.clone()));
            last_budget = Some(ContextBudget::from_usage(&message.usage, &config.model));

            if message.stop_reason.is_failure() {
                emitter
                    .emit(AgentEventKind::TurnEnd {
                        message: Message::Assistant(message),
                        tool_results: Vec::new(),
                    })
                    .await;
                finish_run(&config, new_messages, emitter).await;
                return Ok(());
            }

            config
                .hooks
                .after_llm_call(&current, &message)
                .await
                .map_err(LoopError::Hook)?;

            let tool_calls: Vec<ToolCall> = message.tool_calls().cloned().collect();
            let mut tool_results = Vec::new();
            has_more_tool_calls = false;
            asked_again = is_empty_answer(&message, empty.after_tool_result);
            if asked_again {
                // The empty answer is a turn of its own, so its usage counts and the order of
                // the events holds.
                tracing::warn!("the model returned an empty answer; it is asked once more");
                has_more_tool_calls = true;
            }
            if !tool_calls.is_empty() {
                let (results, terminate) =
                    execute_tool_calls(&current, &message, &tool_calls, &config, signal, emitter)
                        .await;
                has_more_tool_calls = !terminate;
                for result in &results {
                    current.messages.push(Message::ToolResult(result.clone()));
                    new_messages.push(Message::ToolResult(result.clone()));
                }
                tool_results = results;
            }

            emitter
                .emit(AgentEventKind::TurnEnd {
                    message: Message::Assistant(message.clone()),
                    tool_results: tool_results.clone(),
                })
                .await;

            let turn_ctx = TurnContext {
                message: &message,
                tool_results: &tool_results,
                context: &current,
                new_messages,
            };
            if let Some(update) = config.hooks.prepare_next_turn(turn_ctx).await {
                if let Some(model) = update.model {
                    config.model = model;
                }
                if let Some(level) = update.thinking_level {
                    config.thinking_level = Some(level);
                }
                if let Some(context) = update.context {
                    current = context;
                }
            }
            if asked_again && matches!(current.messages.last(), Some(Message::Assistant(_))) {
                // The next call gets the same messages as this one, also when the hook built the
                // context again from the session, which keeps the empty answer.
                current.messages.pop();
            }
            let turn_ctx = TurnContext {
                message: &message,
                tool_results: &tool_results,
                context: &current,
                new_messages,
            };
            if config.hooks.should_stop_after_turn(turn_ctx).await {
                finish_run(&config, new_messages, emitter).await;
                return Ok(());
            }
            pending = config.hooks.get_steering_messages().await;
        }

        let follow_up = config.hooks.get_follow_up_messages().await;
        if follow_up.is_empty() {
            break;
        }
        pending = follow_up;
    }
    finish_run(&config, new_messages, emitter).await;
    Ok(())
}

async fn stream_assistant_response(
    current: &mut AgentContext,
    config: &AgentLoopConfig,
    signal: &CancellationToken,
    emitter: &Emitter<'_>,
    empty: EmptyAnswer,
) -> AssistantMessage {
    let messages = config
        .hooks
        .transform_context(current.messages.clone())
        .await;
    let llm_context = LlmContext {
        system_prompt: Some(current.system_prompt.clone()),
        messages,
        tools: current.tools.iter().map(|t| t.spec()).collect(),
    };
    let api_key = match config.hooks.get_api_key(&config.model.provider).await {
        Some(key) => Some(key),
        None => config.api_key.clone(),
    };
    let options = StreamOptions {
        api_key,
        signal: signal.clone(),
        session_id: config.session_id.clone(),
        reasoning: config.thinking_level,
        max_retries: config.max_retries.unwrap_or(2),
        temperature: None,
        max_tokens: None,
        response_schema: config.response_schema.clone(),
    };
    let mut stream = config
        .stream_fn
        .stream(&config.model, llm_context, options)
        .await;

    let mut added_partial = false;
    while let Some(event) = stream.next().await {
        match &event.kind {
            AssistantEventKind::Start => {
                current
                    .messages
                    .push(Message::Assistant(event.partial.clone()));
                added_partial = true;
                emitter
                    .emit(AgentEventKind::MessageStart {
                        message: Message::Assistant(event.partial),
                    })
                    .await;
            }
            AssistantEventKind::Done { .. } | AssistantEventKind::Error { .. } => {
                let mut final_message = event.partial;
                if empty.last_call && is_empty_answer(&final_message, empty.after_tool_result) {
                    let again = if empty.asked_again {
                        ", also when it was asked again"
                    } else {
                        ""
                    };
                    final_message.stop_reason = StopReason::Error;
                    final_message.error_message = Some(format!(
                        "{EMPTY_ANSWER_MESSAGE}{again}. Send the message again, or use another model."
                    ));
                }
                return finish_message(current, final_message, added_partial, emitter).await;
            }
            _ => {
                if added_partial {
                    let message = Message::Assistant(event.partial.clone());
                    if let Some(last) = current.messages.last_mut() {
                        *last = message.clone();
                    }
                    emitter
                        .emit(AgentEventKind::MessageUpdate {
                            message,
                            assistant_message_event: Box::new(event),
                        })
                        .await;
                }
            }
        }
    }
    // Invariant 4 says a stream ends with `done` or `error`. One that does not is a failure.
    let mut builder = PartialBuilder::new(&config.model);
    let aborted = signal.is_cancelled();
    let message = builder.fail(aborted, "The model stream ended without a final event");
    finish_message(current, message, added_partial, emitter).await
}

async fn finish_message(
    current: &mut AgentContext,
    final_message: AssistantMessage,
    added_partial: bool,
    emitter: &Emitter<'_>,
) -> AssistantMessage {
    let message = Message::Assistant(final_message.clone());
    if added_partial {
        if let Some(last) = current.messages.last_mut() {
            *last = message.clone();
        }
    } else {
        current.messages.push(message.clone());
        emitter
            .emit(AgentEventKind::MessageStart {
                message: message.clone(),
            })
            .await;
    }
    emitter.emit(AgentEventKind::MessageEnd { message }).await;
    final_message
}

struct Finalized {
    tool_call: ToolCall,
    result: ToolResult,
    is_error: bool,
}

enum Preparation {
    Immediate(Finalized),
    Prepared {
        tool_call: ToolCall,
        tool: ToolRef,
        args: Value,
    },
}

fn immediate(tool_call: &ToolCall, message: impl Into<String>) -> Preparation {
    Preparation::Immediate(Finalized {
        tool_call: tool_call.clone(),
        result: ToolResult::error(message),
        is_error: true,
    })
}

/// Runs `fut`; a panic comes back as `Err(text)`. Python catches `Exception` around the prepare
/// step with the before hook, the tool call and the after hook, and makes it an error result
/// that the model sees; a panic in a tool (a bad argument value) must not end the run instead.
/// The future runs in an agent scope (`panic_scope`), so a program that embeds the agent lets
/// the panic come here.
async fn guarded<T>(fut: impl std::future::Future<Output = T>) -> Result<T, String> {
    crate::panic_scope::catch_future(fut)
        .await
        .map_err(|payload| crate::panic_scope::panic_text(payload.as_ref()))
}

async fn prepare_tool_call(
    current: &AgentContext,
    assistant_message: &AssistantMessage,
    tool_call: &ToolCall,
    config: &AgentLoopConfig,
    signal: &CancellationToken,
) -> Preparation {
    guarded(prepare_tool_call_unguarded(
        current,
        assistant_message,
        tool_call,
        config,
        signal,
    ))
    .await
    .unwrap_or_else(|text| {
        immediate(
            tool_call,
            format!("Tool {} panicked: {text}", tool_call.name),
        )
    })
}

async fn prepare_tool_call_unguarded(
    current: &AgentContext,
    assistant_message: &AssistantMessage,
    tool_call: &ToolCall,
    config: &AgentLoopConfig,
    signal: &CancellationToken,
) -> Preparation {
    let Some(tool) = current.find_tool(&tool_call.name) else {
        return immediate(tool_call, format!("Tool {} not found", tool_call.name));
    };
    let args = tool.prepare_arguments(tool_call.arguments.clone());
    // As `validate_tool_arguments`: the hooks and the tool get the checked arguments.
    let args = match tool.validate_arguments(args) {
        Ok(args) => args,
        Err(message) => return immediate(tool_call, message),
    };
    let before = config
        .hooks
        .before_tool_call(
            BeforeToolCallContext {
                assistant_message,
                tool_call,
                args: &args,
                context: current,
            },
            signal,
        )
        .await;
    if signal.is_cancelled() {
        return immediate(tool_call, "Operation aborted");
    }
    if let Some(before) = before
        && before.block
    {
        let reason = before
            .reason
            .unwrap_or_else(|| "Tool execution was blocked".into());
        return immediate(tool_call, reason);
    }
    Preparation::Prepared {
        tool_call: tool_call.clone(),
        tool: tool.clone(),
        args,
    }
}

async fn execute_prepared(
    tool_call: &ToolCall,
    tool: &ToolRef,
    args: Value,
    signal: &CancellationToken,
    emitter: &Emitter<'_>,
    timeout: Option<Duration>,
) -> (ToolResult, bool) {
    let (tx, mut rx) = mpsc::unbounded_channel::<ToolResult>();
    let on_update: UpdateSink = Arc::new(move |partial| {
        let _ = tx.send(partial);
    });
    let exec = async {
        let fut = async {
            guarded(tool.execute(&tool_call.id, args, signal.clone(), on_update))
                .await
                .unwrap_or_else(|text| Err(format!("Tool {} panicked: {text}", tool_call.name)))
        };
        match timeout {
            Some(limit) => match tokio::time::timeout(limit, fut).await {
                Ok(result) => result.map_err(Some),
                Err(_) => Err(None),
            },
            None => fut.await.map_err(Some),
        }
    };
    tokio::pin!(exec);
    let outcome = loop {
        tokio::select! {
            biased;
            outcome = &mut exec => break outcome,
            Some(partial) = rx.recv() => emit_update(emitter, tool_call, partial).await,
        }
    };
    // Updates sent before the tool returned are delivered; later ones are dropped.
    while let Ok(partial) = rx.try_recv() {
        emit_update(emitter, tool_call, partial).await;
    }
    match outcome {
        Ok(result) => (result, false),
        Err(Some(message)) => (ToolResult::error(message), true),
        Err(None) => (
            ToolResult::error(format!(
                "Tool execution timed out after {}s",
                timeout.map(|t| t.as_secs_f64()).unwrap_or_default()
            )),
            true,
        ),
    }
}

async fn emit_update(emitter: &Emitter<'_>, tool_call: &ToolCall, partial: ToolResult) {
    emitter
        .emit(AgentEventKind::ToolExecutionUpdate {
            tool_call_id: tool_call.id.clone(),
            tool_name: tool_call.name.clone(),
            args: tool_call.arguments.clone(),
            partial_result: partial,
        })
        .await;
}

#[allow(
    clippy::too_many_arguments,
    reason = "the steps of one tool call, kept as in the Python loop"
)]
async fn finalize(
    current: &AgentContext,
    assistant_message: &AssistantMessage,
    tool_call: ToolCall,
    args: &Value,
    result: ToolResult,
    is_error: bool,
    config: &AgentLoopConfig,
    signal: &CancellationToken,
) -> Finalized {
    let after = guarded(config.hooks.after_tool_call(
        AfterToolCallContext {
            assistant_message,
            tool_call: &tool_call,
            args,
            result: &result,
            is_error,
            context: current,
        },
        signal,
    ))
    .await
    .unwrap_or_else(|text| Err(format!("Tool {} panicked: {text}", tool_call.name)));
    match after {
        Ok(None) => Finalized {
            tool_call,
            result,
            is_error,
        },
        Ok(Some(after)) => {
            // Each field falls back to the executed result on its own (pi's `??`).
            let keep_event_details = after.details.is_none();
            let merged = ToolResult {
                content: after.content.unwrap_or(result.content),
                details: after.details.unwrap_or(result.details),
                terminate: after.terminate.or(result.terminate),
                event_details: if keep_event_details {
                    result.event_details
                } else {
                    None
                },
            };
            Finalized {
                tool_call,
                result: merged,
                is_error: after.is_error.unwrap_or(is_error),
            }
        }
        Err(message) => Finalized {
            tool_call,
            result: ToolResult::error(message),
            is_error: true,
        },
    }
}

async fn emit_end(emitter: &Emitter<'_>, finalized: &Finalized) {
    emitter
        .emit(AgentEventKind::ToolExecutionEnd {
            tool_call_id: finalized.tool_call.id.clone(),
            tool_name: finalized.tool_call.name.clone(),
            result: finalized.result.clone(),
            is_error: finalized.is_error,
        })
        .await;
}

fn result_message(finalized: &Finalized) -> ToolResultMessage {
    ToolResultMessage {
        tool_call_id: finalized.tool_call.id.clone(),
        tool_name: finalized.tool_call.name.clone(),
        content: finalized.result.content.clone(),
        details: finalized.result.details.clone(),
        is_error: finalized.is_error,
        timestamp: now_ms(),
    }
}

async fn emit_result_message(emitter: &Emitter<'_>, message: &ToolResultMessage) {
    let message = Message::ToolResult(message.clone());
    emitter
        .emit(AgentEventKind::MessageStart {
            message: message.clone(),
        })
        .await;
    emitter.emit(AgentEventKind::MessageEnd { message }).await;
}

/// Invariant 3: skip the next turn only when every finalized result asks to terminate.
fn should_terminate(finalized: &[Finalized]) -> bool {
    !finalized.is_empty() && finalized.iter().all(|f| f.result.terminate == Some(true))
}

async fn execute_tool_calls(
    current: &AgentContext,
    assistant_message: &AssistantMessage,
    tool_calls: &[ToolCall],
    config: &AgentLoopConfig,
    signal: &CancellationToken,
    emitter: &Emitter<'_>,
) -> (Vec<ToolResultMessage>, bool) {
    let has_sequential = tool_calls.iter().any(|call| {
        current
            .find_tool(&call.name)
            .is_some_and(|t| t.execution_mode() == Some(ExecutionMode::Sequential))
    });
    if config.tool_execution == ExecutionMode::Sequential || has_sequential {
        execute_sequential(
            current,
            assistant_message,
            tool_calls,
            config,
            signal,
            emitter,
        )
        .await
    } else {
        execute_parallel(
            current,
            assistant_message,
            tool_calls,
            config,
            signal,
            emitter,
        )
        .await
    }
}

async fn execute_sequential(
    current: &AgentContext,
    assistant_message: &AssistantMessage,
    tool_calls: &[ToolCall],
    config: &AgentLoopConfig,
    signal: &CancellationToken,
    emitter: &Emitter<'_>,
) -> (Vec<ToolResultMessage>, bool) {
    let mut finalized_calls = Vec::new();
    let mut messages = Vec::new();
    for tool_call in tool_calls {
        emit_start(emitter, tool_call).await;
        let finalized =
            match prepare_tool_call(current, assistant_message, tool_call, config, signal).await {
                Preparation::Immediate(f) => f,
                Preparation::Prepared {
                    tool_call,
                    tool,
                    args,
                } => {
                    let (result, is_error) = execute_prepared(
                        &tool_call,
                        &tool,
                        args.clone(),
                        signal,
                        emitter,
                        config.tool_timeout,
                    )
                    .await;
                    finalize(
                        current,
                        assistant_message,
                        tool_call,
                        &args,
                        result,
                        is_error,
                        config,
                        signal,
                    )
                    .await
                }
            };
        emit_end(emitter, &finalized).await;
        let message = result_message(&finalized);
        emit_result_message(emitter, &message).await;
        messages.push(message);
        finalized_calls.push(finalized);
        if signal.is_cancelled() {
            break;
        }
    }
    let terminate = should_terminate(&finalized_calls);
    (messages, terminate)
}

async fn emit_start(emitter: &Emitter<'_>, tool_call: &ToolCall) {
    emitter
        .emit(AgentEventKind::ToolExecutionStart {
            tool_call_id: tool_call.id.clone(),
            tool_name: tool_call.name.clone(),
            args: tool_call.arguments.clone(),
        })
        .await;
}

async fn execute_parallel(
    current: &AgentContext,
    assistant_message: &AssistantMessage,
    tool_calls: &[ToolCall],
    config: &AgentLoopConfig,
    signal: &CancellationToken,
    emitter: &Emitter<'_>,
) -> (Vec<ToolResultMessage>, bool) {
    enum Entry {
        Done(Finalized),
        Run(ToolCall, ToolRef, Value),
    }
    let mut entries = Vec::new();
    for tool_call in tool_calls {
        emit_start(emitter, tool_call).await;
        match prepare_tool_call(current, assistant_message, tool_call, config, signal).await {
            Preparation::Immediate(finalized) => {
                emit_end(emitter, &finalized).await;
                entries.push(Entry::Done(finalized));
            }
            Preparation::Prepared {
                tool_call,
                tool,
                args,
            } => entries.push(Entry::Run(tool_call, tool, args)),
        }
        if signal.is_cancelled() {
            break;
        }
    }

    // All prepared calls run at once; each emits its end when it completes.
    let futures = entries.into_iter().map(|entry| async move {
        match entry {
            Entry::Done(finalized) => finalized,
            Entry::Run(tool_call, tool, args) => {
                let (result, is_error) = execute_prepared(
                    &tool_call,
                    &tool,
                    args.clone(),
                    signal,
                    emitter,
                    config.tool_timeout,
                )
                .await;
                let finalized = finalize(
                    current,
                    assistant_message,
                    tool_call,
                    &args,
                    result,
                    is_error,
                    config,
                    signal,
                )
                .await;
                emit_end(emitter, &finalized).await;
                finalized
            }
        }
    });
    let ordered = futures::future::join_all(futures).await;

    let mut messages = Vec::new();
    for finalized in &ordered {
        let message = result_message(finalized);
        emit_result_message(emitter, &message).await;
        messages.push(message);
    }
    let terminate = should_terminate(&ordered);
    (messages, terminate)
}
