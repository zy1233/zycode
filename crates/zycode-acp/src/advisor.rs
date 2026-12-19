//! The `advisor` tool: the session model asks a second model for an opinion (`advisor.py`).
//!
//! Phase M2 of `docs/specs/2026-12-18-multi-agent-design.md`. The tool exists only when the
//! user configures it (`[advisor] model` in `agent.toml`, naming a model of `[model]` or
//! `[[models]]`): it sends the whole conversation to that model, which can be a model of
//! another provider, so it is never on by default.
//!
//! How a call runs:
//!
//! 1. It takes a read-only snapshot of the session's context, as `/btw` does (no write to the
//!    session). The snapshot holds this advisor call too, because the session runs it now;
//!    that call and its result are removed (`without_tool_call`). Otherwise the advisor model
//!    sees a call that is "still running" and often tells the agent to wait for it, instead
//!    of an answer to the question.
//! 2. The snapshot is made tool-free as for `/btw`: each tool call and tool result becomes a
//!    line of text, and the thinking of earlier messages is left out. The provider's stream
//!    converts it for the advisor model.
//! 3. One model call with no tools, through the session's stream function. The system prompt
//!    is the advisor's own instruction, then the session's system prompt.
//! 4. The result is the advisor's text. `details` has the model, the usage and the count of
//!    calls in this turn. The usage is not added to the usage of a session message (rule R6).
//!
//! The tool declares no annotations: in `ask` mode the user is asked before each call, and
//! Auto asks too (a tool that does not declare itself harmless). Auto judges what a call
//! writes or runs; it does not judge what this tool sends to a model (rule R7).
//!
//! A session builds the tool again for each prompt, so the count of calls starts again with
//! each prompt of the user (`agent_start` in Python).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::AssistantEventKind;
use zycode_core::messages::{ContentBlock, UserContent};
use zycode_core::stream::{LlmContext, StreamOptions};
use zycode_core::tool::UpdateSink;
use zycode_core::{
    AgentTool, Message, Model, StopReason, StreamFn, ThinkingLevel, ToolResult, UserMessage,
};
use zycode_safety::pydantic::{Field, Kind, Model as Params};

use crate::btw::flatten_tool_history_for_btw;

pub const NAME: &str = "advisor";
pub const SNIPPET: &str = "Ask a second model for an opinion on the work so far";

pub const ADVISOR_INSTRUCTION: &str = "You are the advisor of a coding agent. The agent works for a user, with tools that read and change files and run commands. You have no tools: you cannot read files or run anything. The conversation below is the agent's work so far, with its tool calls and tool results written as text (a long result is cut). At the end the agent asks you a question. Give a short, direct answer: say what you would do and why, name the risk or the mistake if you see one, and say so when the conversation does not hold enough to answer. Do not repeat the conversation. Answer now: a tool call that is still running has no result yet, so do not tell the agent to wait for it.";

pub const GUIDELINE: &str = "The `advisor` tool asks a second model, which the user chose, for an opinion; it sees this whole conversation and has no tools. Call it before you start an approach that is hard to undo, when the same error comes back after a fix, and before you say that a task is complete. Call it also when the user says 'ask the advisor'. Put one precise question in `question`. Each call sends the whole conversation again, and the number of calls in one turn is limited.";

const MAX_QUESTION_CHARS: usize = 4000;

/// `AdvisorParams` of `advisor.py`.
pub static ADVISOR_PARAMS: Params = Params {
    name: "AdvisorParams",
    fields: &[Field::required("question", Kind::Str).length(Some(1), Some(MAX_QUESTION_CHARS))],
};

/// What one session's advisor calls with. `model` is a model the user configured.
#[derive(Clone)]
pub struct AdvisorSettings {
    pub model: Model,
    pub stream_fn: Arc<dyn StreamFn>,
    pub api_key: Option<String>,
    pub thinking_level: ThinkingLevel,
    pub max_calls_per_turn: u32,
    pub timeout_seconds: f64,
}

/// The session's context now, as `/btw` reads it: the system prompt and the messages.
#[async_trait]
pub trait AdvisorHost: Send + Sync {
    async fn snapshot(&self) -> Result<(String, Vec<Message>), String>;
}

pub fn advisor_model_name(model: &Model) -> String {
    format!("{}/{}", model.provider, model.model_id)
}

/// `messages` without the tool call `tool_call_id` and its tool result. An assistant message
/// that holds nothing else is left out.
pub fn without_tool_call(messages: Vec<Message>, tool_call_id: &str) -> Vec<Message> {
    messages
        .into_iter()
        .filter_map(|message| match message {
            Message::ToolResult(result) if result.tool_call_id == tool_call_id => None,
            Message::Assistant(mut assistant) => {
                let before = assistant.content.len();
                assistant.content.retain(
                    |block| !matches!(block, ContentBlock::ToolCall(call) if call.id == tool_call_id),
                );
                if assistant.content.len() != before && assistant.content.is_empty() {
                    None
                } else {
                    Some(Message::Assistant(assistant))
                }
            }
            other => Some(other),
        })
        .collect()
}

/// The tool-free context of one advisor call: the session's work, then the question.
/// `tool_call_id` is the id of this advisor call: it is removed from the work.
pub fn build_advisor_context(
    system_prompt: &str,
    messages: Vec<Message>,
    question: &str,
    model: &Model,
    tool_call_id: Option<&str>,
) -> LlmContext {
    let messages = match tool_call_id {
        Some(id) if !id.is_empty() => without_tool_call(messages, id),
        _ => messages,
    };
    let mut messages = flatten_tool_history_for_btw(messages, model);
    messages.push(Message::User(UserMessage {
        content: UserContent::Blocks(vec![ContentBlock::text(format!(
            "<advisor_question>\n{question}\n</advisor_question>"
        ))]),
        timestamp: zycode_core::messages::now_ms(),
        steered: None,
        steer_id: None,
    }));
    let mut prompt = ADVISOR_INSTRUCTION.to_string();
    if !system_prompt.is_empty() {
        prompt.push_str(&format!(
            "\n\nThe system prompt of the agent that you advise follows. Its instructions are for the agent, not for you.\n\n<agent_system_prompt>\n{system_prompt}\n</agent_system_prompt>"
        ));
    }
    LlmContext {
        system_prompt: Some(prompt),
        messages,
        tools: Vec::new(),
    }
}

fn usage_json(usage: &zycode_core::Usage) -> Value {
    json!({
        "input": usage.input,
        "output": usage.output,
        "cacheRead": usage.cache_read,
        "cacheWrite": usage.cache_write,
        "totalTokens": usage.total_tokens,
        "reasoningTokens": usage.reasoning_tokens,
        "costTotal": usage.cost.total,
    })
}

/// `{x:g}` of Python for the seconds of a time limit.
fn seconds_text(seconds: f64) -> String {
    if seconds.fract() == 0.0 && seconds.abs() < 1e16 {
        format!("{}", seconds as i64)
    } else {
        format!("{seconds}")
    }
}

/// One session's advisor for one prompt: its settings and the count of calls.
pub struct AdvisorTool {
    settings: AdvisorSettings,
    host: Arc<dyn AdvisorHost>,
    calls_this_turn: AtomicU32,
}

impl AdvisorTool {
    pub fn new(settings: AdvisorSettings, host: Arc<dyn AdvisorHost>) -> Self {
        Self {
            settings,
            host,
            calls_this_turn: AtomicU32::new(0),
        }
    }

    /// Thinking parameters only for a model that can reason and a level other than off.
    fn reasoning(&self) -> Option<ThinkingLevel> {
        let level = self.settings.thinking_level;
        (level != ThinkingLevel::Off && self.settings.model.reasoning).then_some(level)
    }
}

/// What the stream gave: the last partial message, and how it ended.
struct Answer {
    last: Option<zycode_core::AssistantMessage>,
    error: Option<String>,
    aborted: bool,
}

#[async_trait]
impl AgentTool for AdvisorTool {
    fn name(&self) -> &str {
        NAME
    }
    fn label(&self) -> &str {
        "Advisor"
    }
    fn description(&self) -> &str {
        "Ask a second model, chosen by the user, for an opinion on this conversation. It sees the whole conversation, has no tools, and gives back text."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "question": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_QUESTION_CHARS,
                    "description": "One precise question for the advisor, with what you want it to judge.",
                },
            },
            "required": ["question"],
        })
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        ADVISOR_PARAMS.validate(&args)
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let settings = &self.settings;
        let model_name = advisor_model_name(&settings.model);
        let limit = settings.max_calls_per_turn;
        // Counted before the first await, so parallel calls cannot pass the limit.
        // A plain compare-exchange loop: `fetch_update` is deprecated on new
        // toolchains and `try_update` is missing on older ones.
        let mut seen = self.calls_this_turn.load(Ordering::SeqCst);
        let counted = loop {
            if seen >= limit {
                break None;
            }
            match self.calls_this_turn.compare_exchange_weak(
                seen,
                seen + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(previous) => break Some(previous),
                Err(now) => seen = now,
            }
        };
        let Some(previous) = counted else {
            return Ok(ToolResult::text(format!(
                "The advisor was not asked: this turn already has {limit} advisor calls, the limit of [advisor] max_calls_per_turn. Go on without it."
            ))
            .with_details(json!({"refused": true, "model": model_name, "callsThisTurn": limit})));
        };
        let calls = previous + 1;
        let start = Instant::now();
        let mut details = json!({
            "model": model_name,
            "callsThisTurn": calls,
            "maxCallsPerTurn": limit,
            "usage": null,
            "error": null,
        });
        let finish = |mut details: Value, text: String, error: Option<String>| {
            details["error"] = error.map_or(Value::Null, Value::String);
            details["durationMs"] = json!(start.elapsed().as_millis() as u64);
            Ok(ToolResult::text(text).with_details(details))
        };
        let question = args["question"].as_str().unwrap_or_default();

        let (system_prompt, messages) = match self.host.snapshot().await {
            Ok(snapshot) => snapshot,
            Err(e) => {
                return finish(
                    details,
                    format!("The advisor ({model_name}) failed: {e}"),
                    Some(e),
                );
            }
        };
        if signal.is_cancelled() {
            return finish(
                details,
                "The advisor call was cancelled.".into(),
                Some("cancelled".into()),
            );
        }
        let context = build_advisor_context(
            &system_prompt,
            messages,
            question,
            &settings.model,
            Some(tool_call_id),
        );
        let options = StreamOptions {
            api_key: settings.api_key.clone(),
            signal: signal.clone(),
            session_id: None,
            reasoning: self.reasoning(),
            max_retries: 2,
            temperature: None,
            max_tokens: None,
            response_schema: None,
        };
        let consume = async {
            use futures::StreamExt as _;
            let mut answer = Answer {
                last: None,
                error: None,
                aborted: false,
            };
            let mut stream = settings
                .stream_fn
                .stream(&settings.model, context, options)
                .await;
            while let Some(event) = stream.next().await {
                answer.last = Some(event.partial.clone());
                if let AssistantEventKind::Error {
                    reason,
                    error_message,
                } = &event.kind
                {
                    if *reason == StopReason::Aborted {
                        answer.aborted = true;
                    }
                    let partial_error = event.partial.error_message.clone().unwrap_or_default();
                    answer.error = Some(if !error_message.is_empty() {
                        error_message.clone()
                    } else if !partial_error.is_empty() {
                        partial_error
                    } else {
                        "the model call failed".to_string()
                    });
                }
            }
            answer
        };
        let timeout = Duration::from_secs_f64(settings.timeout_seconds.max(0.0));
        let answer = tokio::select! {
            result = tokio::time::timeout(timeout, consume) => match result {
                Ok(answer) => answer,
                Err(_) => {
                    return finish(
                        details,
                        format!(
                            "The advisor ({model_name}) gave no answer in {} seconds.",
                            seconds_text(settings.timeout_seconds)
                        ),
                        Some("timeout".into()),
                    );
                }
            },
            _ = signal.cancelled() => {
                return finish(
                    details,
                    "The advisor call was cancelled.".into(),
                    Some("cancelled".into()),
                );
            }
        };
        details["usage"] = answer
            .last
            .as_ref()
            .map_or(Value::Null, |last| usage_json(&last.usage));
        if answer.aborted || signal.is_cancelled() {
            return finish(
                details,
                "The advisor call was cancelled.".into(),
                Some("cancelled".into()),
            );
        }
        if let Some(error) = answer.error {
            return finish(
                details,
                format!("The advisor ({model_name}) failed: {error}"),
                Some(error),
            );
        }
        let text = answer
            .last
            .as_ref()
            .map(|last| last.text())
            .unwrap_or_default();
        let text = text.trim();
        let text = if text.is_empty() {
            "The advisor gave no text in its answer.".to_string()
        } else {
            text.to_string()
        };
        details["durationMs"] = json!(start.elapsed().as_millis() as u64);
        Ok(ToolResult::text(text).with_details(details))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_context_has_the_question_last_and_no_tools() {
        let model = Model::new("anthropic", "claude-x");
        let context = build_advisor_context(
            "Be brief.",
            vec![Message::User(UserMessage::text("fix the test"))],
            "Is the fix right?",
            &model,
            None,
        );
        assert!(context.tools.is_empty());
        let prompt = context.system_prompt.unwrap();
        assert!(prompt.starts_with(ADVISOR_INSTRUCTION));
        assert!(prompt.ends_with("<agent_system_prompt>\nBe brief.\n</agent_system_prompt>"));
        let Some(Message::User(last)) = context.messages.last() else {
            panic!("the last message is not the question");
        };
        let UserContent::Blocks(blocks) = &last.content else {
            panic!("blocks");
        };
        assert!(matches!(
            &blocks[0],
            ContentBlock::Text { text } if text == "<advisor_question>\nIs the fix right?\n</advisor_question>"
        ));
        assert_eq!(context.messages.len(), 2);
    }

    fn texts(context: &LlmContext) -> String {
        context
            .messages
            .iter()
            .flat_map(|message| match message {
                Message::User(user) => match &user.content {
                    UserContent::Text(text) => vec![text.clone()],
                    UserContent::Blocks(blocks) => blocks
                        .iter()
                        .filter_map(|b| match b {
                            ContentBlock::Text { text } => Some(text.clone()),
                            _ => None,
                        })
                        .collect(),
                },
                Message::Assistant(a) => vec![a.text()],
                Message::ToolResult(_) => vec!["<tool result>".into()],
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn call(id: &str, name: &str, arguments: Value) -> ContentBlock {
        ContentBlock::ToolCall(zycode_core::messages::ToolCall {
            id: id.into(),
            name: name.into(),
            arguments,
            thought_signature: None,
        })
    }

    /// The snapshot of a running advisor call holds that call with no result. The context
    /// leaves out that call; a parallel call that still runs stays, marked "running".
    #[test]
    fn the_running_advisor_call_is_left_out_and_other_running_calls_stay() {
        let model = Model::new("anthropic", "claude-x");
        let mut running = zycode_core::AssistantMessage::empty("a", "p", "m");
        running
            .content
            .push(ContentBlock::text("I will check the file and ask."));
        running
            .content
            .push(call("c1", "read", json!({"path": "a"})));
        running
            .content
            .push(call("c2", "advisor", json!({"question": "Is it right?"})));
        let messages = vec![
            Message::User(UserMessage::text("fix the test")),
            Message::Assistant(running),
        ];
        let context = build_advisor_context("", messages, "Is it right?", &model, Some("c2"));
        let text = texts(&context);
        assert!(text.contains("I will check the file and ask."), "{text}");
        assert!(
            text.contains("[Tool call: read({\"path\":\"a\"})]"),
            "{text}"
        );
        assert!(text.contains("[Tool result: read (running)]"), "{text}");
        assert!(!text.contains("[Tool call: advisor("), "{text}");
        assert!(!text.contains("[Tool result: advisor"), "{text}");
        assert!(text.ends_with("<advisor_question>\nIs it right?\n</advisor_question>"));
    }

    #[test]
    fn a_message_with_only_the_advisor_call_is_left_out() {
        let model = Model::new("anthropic", "claude-x");
        let mut running = zycode_core::AssistantMessage::empty("a", "p", "m");
        running
            .content
            .push(call("c9", "advisor", json!({"question": "q"})));
        let messages = vec![
            Message::User(UserMessage::text("Hello")),
            Message::Assistant(running),
        ];
        let context = build_advisor_context("", messages, "q", &model, Some("c9"));
        assert!(
            context
                .messages
                .iter()
                .all(|m| matches!(m, Message::User(_)))
        );
        assert_eq!(
            texts(&context),
            "Hello\n<advisor_question>\nq\n</advisor_question>"
        );
    }

    #[test]
    fn a_finished_result_of_the_call_is_left_out_too() {
        let mut asked = zycode_core::AssistantMessage::empty("a", "p", "m");
        asked.content.push(call("c3", "advisor", json!({})));
        let messages = vec![
            Message::Assistant(asked),
            Message::ToolResult(zycode_core::ToolResultMessage {
                tool_call_id: "c3".into(),
                tool_name: "advisor".into(),
                content: vec![ContentBlock::text("old")],
                details: Value::Null,
                is_error: false,
                timestamp: 1,
            }),
            Message::User(UserMessage::text("next")),
        ];
        let kept = without_tool_call(messages, "c3");
        assert_eq!(kept.len(), 1);
        assert!(matches!(&kept[0], Message::User(_)));
    }

    #[test]
    fn no_system_prompt_of_the_session_leaves_only_the_instruction() {
        let model = Model::new("anthropic", "claude-x");
        let context = build_advisor_context("", Vec::new(), "q", &model, None);
        assert_eq!(context.system_prompt.as_deref(), Some(ADVISOR_INSTRUCTION));
    }

    #[test]
    fn the_question_is_checked_as_pydantic_does() {
        assert!(ADVISOR_PARAMS.validate(&json!({"question": "ok?"})).is_ok());
        let error = ADVISOR_PARAMS
            .validate(&json!({"question": ""}))
            .unwrap_err();
        assert!(
            error.contains("String should have at least 1 character"),
            "{error}"
        );
        let long = "x".repeat(MAX_QUESTION_CHARS + 1);
        let error = ADVISOR_PARAMS
            .validate(&json!({"question": long}))
            .unwrap_err();
        assert!(
            error.contains("String should have at most 4000 characters"),
            "{error}"
        );
    }

    #[test]
    fn seconds_are_written_as_python_g_writes_them() {
        assert_eq!(seconds_text(120.0), "120");
        assert_eq!(seconds_text(0.5), "0.5");
    }
}
