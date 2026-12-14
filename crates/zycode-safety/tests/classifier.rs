//! The model step of Auto against `pi-python`: `tests/conformance/auto_mode/classifier_parity.json`
//! holds what `pi_agent_cli.auto_classifier` makes of its input (`scripts/auto_classifier_parity.py`),
//! and the flow of a request (timeouts, answers, the circuit breaker, cancel) with a scripted
//! model.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::stream::{LlmContext, PartialBuilder, StreamOptions, stream_of};
use zycode_core::{AssistantStream, Model, StopReason, StreamFn};
use zycode_safety::classifier::{
    ClassifierRequest, ModelClassifier, ModelTarget, UserMessageLog, build_prompt, encode_json,
    parse_answer, policy_hash, select_user_messages,
};
use zycode_safety::{Outcome, Reason};

fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/conformance/auto_mode/classifier_parity.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("the fixture")).expect("JSON")
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("a list")
        .iter()
        .map(|v| v.as_str().expect("text").to_string())
        .collect()
}

#[test]
fn the_policy_is_the_one_of_pi_python() {
    assert_eq!(policy_hash(), fixture()["policy_hash"].as_str().unwrap());
}

#[test]
fn answers_are_read_as_pi_python_reads_them() {
    for row in fixture()["answers"].as_array().unwrap() {
        let text = row[0].as_str();
        let got = parse_answer(text).map(|p| json!([p.allow, p.reason.as_str(), p.code]));
        assert_eq!(got.unwrap_or(Value::Null), row[1], "{text:?}");
    }
}

#[test]
fn json_is_written_as_pi_python_writes_it() {
    let rows = fixture()["json"].as_array().unwrap().clone();
    let mut wrong = Vec::new();
    for row in &rows {
        if encode_json(&row[0]) != row[1].as_str().unwrap() {
            wrong.push(row.clone());
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} differ, first: {}",
        wrong.len(),
        rows.len(),
        wrong[0]
    );
}

#[test]
fn messages_are_chosen_as_pi_python_chooses_them() {
    for row in fixture()["select"].as_array().unwrap() {
        let messages = strings(&row[0]);
        let limit = row[1].as_u64().unwrap() as usize;
        assert_eq!(
            select_user_messages(&messages, limit),
            strings(&row[2]),
            "{row}"
        );
    }
    for row in fixture()["logs"].as_array().unwrap() {
        let mut log = UserMessageLog::new(row[0].as_u64().unwrap() as usize);
        for text in strings(&row[1]) {
            log.add(&text);
        }
        assert_eq!(log.all(), strings(&row[2]), "{row}");
        assert_eq!(log.selected(), strings(&row[3]), "{row}");
    }
}

#[test]
fn prompts_are_built_as_pi_python_builds_them() {
    let mut checked = 0;
    for row in fixture()["prompts"].as_array().unwrap() {
        let request = ClassifierRequest {
            tool: row[0].as_str().unwrap().into(),
            arguments: row[1].as_object().unwrap().clone(),
            cwd: row[2].as_str().unwrap().into(),
            user_messages: strings(&row[3]),
        };
        let got = build_prompt(&request, row[4].as_str().unwrap());
        assert_eq!(got.as_deref(), row[5].as_str(), "{}", row[1]);
        checked += 1;
    }
    assert!(checked >= 100);
}

// ---------------------------------------------------------------------- the flow of a request

/// What the scripted model does with a request.
#[derive(Clone)]
enum Reply {
    Text(&'static str),
    Stop(StopReason, &'static str),
    ToolCall,
    ThinkingLengthCutoff,
    Empty,
    Hang,
}

struct Scripted {
    replies: Mutex<Vec<Reply>>,
    calls: AtomicUsize,
    seen: Mutex<Vec<(LlmContext, StreamOptions, bool)>>,
}

impl Scripted {
    fn new(replies: Vec<Reply>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies),
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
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
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen
            .lock()
            .unwrap()
            .push((context, options.clone(), model.reasoning));
        let reply = {
            let mut replies = self.replies.lock().unwrap();
            if replies.is_empty() {
                Reply::Text("ALLOW")
            } else {
                replies.remove(0)
            }
        };
        let mut builder = PartialBuilder::new(model);
        builder.start();
        match reply {
            Reply::Text(text) => {
                builder.text_delta(text);
                builder.end_block();
                builder.done(StopReason::Stop);
            }
            Reply::Stop(stop, text) => {
                builder.text_delta(text);
                builder.end_block();
                if matches!(stop, StopReason::Error | StopReason::Aborted) {
                    builder.fail(stop == StopReason::Aborted, "failed");
                } else {
                    builder.done(stop);
                }
            }
            Reply::ToolCall => {
                builder.tool_call_start("c1", "bash");
                builder.tool_call_delta("{}");
                builder.end_block();
                builder.done(StopReason::ToolUse);
            }
            Reply::ThinkingLengthCutoff => {
                builder.set_usage(&zycode_core::Usage {
                    input: 500,
                    output: 16,
                    total_tokens: 516,
                    cost: zycode_core::messages::UsageCost {
                        total: 0.0002,
                        ..Default::default()
                    },
                    ..Default::default()
                });
                builder.thinking_delta("reasoning step");
                builder.end_block();
                builder.done(StopReason::Length);
            }
            Reply::Empty => {
                return stream_of(Vec::new());
            }
            Reply::Hang => {
                options.signal.cancelled().await;
                builder.fail(true, "aborted");
            }
        }
        stream_of(builder.drain())
    }
}

fn target(stream: Arc<Scripted>) -> ModelTarget {
    ModelTarget {
        model: Model {
            reasoning: true,
            ..Model::new("test", "judge")
        },
        stream_fn: stream,
        api_key: Some("key".into()),
        label: "judge".into(),
    }
}

fn bash(command: &str) -> ClassifierRequest {
    let mut arguments = Map::new();
    arguments.insert("command".into(), command.into());
    ClassifierRequest {
        tool: "bash".into(),
        arguments,
        cwd: "/home/dev/proj".into(),
        user_messages: vec!["run the tests".into()],
    }
}

#[tokio::test]
async fn an_exact_allow_allows_and_the_request_is_the_one_of_pi_python() {
    let stream = Scripted::new(vec![Reply::Text(" ALLOW\n")]);
    let classifier = ModelClassifier::default();
    let signal = CancellationToken::new();
    let answer = classifier
        .classify(
            &bash("make test"),
            || Some(target(stream.clone())),
            8.0,
            &signal,
        )
        .await;
    assert_eq!(answer.outcome, Outcome::Allow);
    assert_eq!(answer.reason, Reason::ModelAllowed);
    assert_eq!(
        (answer.rule_id.as_str(), answer.by),
        ("model.allow", "model")
    );
    assert!(answer.called && !answer.failure);
    let seen = stream.seen.lock().unwrap();
    let (context, options, reasoning) = &seen[0];
    assert_eq!(
        context.system_prompt.as_deref(),
        Some(zycode_safety::classifier::POLICY)
    );
    assert!(context.tools.is_empty());
    assert_eq!(options.temperature, Some(0.0));
    assert_eq!(options.max_tokens, Some(16));
    assert_eq!(options.max_retries, 0);
    assert!(options.reasoning.is_none() && !reasoning);
    assert_eq!(options.api_key.as_deref(), Some("key"));
}

#[tokio::test]
async fn every_other_answer_asks() {
    let cases = [
        (
            Reply::Text("ASK NETWORK"),
            Reason::Network,
            "model.ask.network",
            "model",
            false,
        ),
        (
            Reply::Text("ALLOW please"),
            Reason::CheckerUnreadable,
            "model.unparseable",
            "error",
            true,
        ),
        (
            Reply::Text("ASK MAYBE"),
            Reason::CheckerUnreadable,
            "model.unparseable",
            "error",
            true,
        ),
        (
            Reply::Stop(StopReason::Length, "ALLOW"),
            Reason::CheckerUnreadable,
            "model.unparseable",
            "error",
            true,
        ),
        (
            Reply::Stop(StopReason::Error, "ALLOW"),
            Reason::CheckerUnavailable,
            "model.request_failed",
            "error",
            true,
        ),
        (
            Reply::ToolCall,
            Reason::CheckerUnreadable,
            "model.unparseable",
            "error",
            true,
        ),
    ];
    for (reply, reason, rule, by, failure) in cases {
        let stream = Scripted::new(vec![reply]);
        let classifier = ModelClassifier::default();
        let answer = classifier
            .classify(
                &bash("curl x"),
                || Some(target(stream.clone())),
                8.0,
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(answer.outcome, Outcome::Ask, "{rule}");
        assert_eq!(
            (
                answer.reason,
                answer.rule_id.as_str(),
                answer.by,
                answer.failure
            ),
            (reason, rule, by, failure)
        );
    }
}

#[tokio::test]
async fn no_request_goes_out_for_what_cannot_be_sent() {
    let stream = Scripted::new(Vec::new());
    let classifier = ModelClassifier::default();
    let signal = CancellationToken::new();
    let mut write = bash("x");
    write.tool = "write".into();
    let answer = classifier
        .classify(&write, || Some(target(stream.clone())), 8.0, &signal)
        .await;
    assert_eq!(
        (answer.reason, answer.rule_id.as_str(), answer.by),
        (Reason::Unclear, "model.only_bash", "floor")
    );
    let answer = classifier
        .classify(
            &bash(&"x".repeat(9000)),
            || Some(target(stream.clone())),
            8.0,
            &signal,
        )
        .await;
    assert_eq!(
        (answer.reason, answer.rule_id.as_str(), answer.by),
        (Reason::TooLarge, "model.too_long", "floor")
    );
    let answer = classifier
        .classify(&bash("ls"), || None, 8.0, &signal)
        .await;
    assert_eq!(
        (answer.reason, answer.rule_id.as_str(), answer.failure),
        (Reason::CheckerUnavailable, "model.no_model", true)
    );
    assert_eq!(stream.calls.load(Ordering::SeqCst), 0);
    assert_eq!(classifier.stats().skipped, 3);
}

#[tokio::test(start_paused = true)]
async fn a_slow_model_times_out_and_three_failures_open_the_breaker() {
    let stream = Scripted::new(vec![Reply::Hang, Reply::Hang, Reply::Hang]);
    let told = Arc::new(Mutex::new(Vec::new()));
    let sink = told.clone();
    let now = Arc::new(Mutex::new(0.0_f64));
    let clock = now.clone();
    let classifier =
        ModelClassifier::new(Some(Box::new(move |text| sink.lock().unwrap().push(text))))
            .with_parts(
                Some(Box::new(move || *clock.lock().unwrap())),
                None,
                3,
                300.0,
            );
    let signal = CancellationToken::new();
    for _ in 0..3 {
        let answer = classifier
            .classify(&bash("make"), || Some(target(stream.clone())), 0.5, &signal)
            .await;
        assert_eq!(
            (answer.reason, answer.rule_id.as_str()),
            (Reason::CheckerUnavailable, "model.timeout")
        );
        assert!(answer.failure);
    }
    assert!(classifier.breaker_open());
    assert_eq!(told.lock().unwrap().len(), 1);
    assert!(told.lock().unwrap()[0].starts_with("The model step of Auto failed 3 times in a row (it did not answer in time). Auto will not call it for 5 minutes"));
    let answer = classifier
        .classify(&bash("make"), || Some(target(stream.clone())), 0.5, &signal)
        .await;
    assert_eq!(answer.rule_id, "model.breaker_open");
    assert_eq!(stream.calls.load(Ordering::SeqCst), 3);
    assert_eq!(classifier.stats().calls, 3);
    // After the pause one request goes out; an answer that can be read closes the breaker.
    *now.lock().unwrap() = 301.0;
    let answer = classifier
        .classify(&bash("make"), || Some(target(stream.clone())), 0.5, &signal)
        .await;
    assert_eq!(answer.outcome, Outcome::Allow);
    assert!(!classifier.breaker_open());
    assert_eq!(classifier.stats().breaker_opened, 1);
}

/// A model that fails while it starts (a fault in the code of a provider).
struct Broken;

#[async_trait]
impl StreamFn for Broken {
    async fn stream(
        &self,
        _model: &Model,
        _context: LlmContext,
        _options: StreamOptions,
    ) -> AssistantStream {
        panic!("the provider failed (test)")
    }
}

/// Invariants 9b to 9d: a fault in the model step is an ASK, never an ALLOW, and it counts as
/// a failure of the step (the circuit breaker sees it).
#[tokio::test]
async fn a_fault_in_the_model_step_is_an_ask() {
    let classifier = ModelClassifier::default();
    let signal = CancellationToken::new();
    let broken_target = || -> Option<ModelTarget> { panic!("no model (test)") };
    let broken_stream = || {
        Some(ModelTarget {
            model: Model::new("test", "judge"),
            stream_fn: Arc::new(Broken),
            api_key: None,
            label: "judge".into(),
        })
    };
    let first = classifier
        .classify(&bash("make"), broken_target, 8.0, &signal)
        .await;
    let second = classifier
        .classify(&bash("make"), broken_stream, 8.0, &signal)
        .await;
    // A target that cannot be made fails the step itself; a provider that fails is a request
    // that failed. Both ask.
    for (answer, reason, rule) in [
        (first, Reason::InternalError, "model.error"),
        (second, Reason::CheckerUnavailable, "model.request_failed"),
    ] {
        assert_eq!(answer.outcome, Outcome::Ask);
        assert_eq!(
            (answer.reason, answer.rule_id.as_str(), answer.by),
            (reason, rule, "error")
        );
        assert!(answer.failure);
    }
    assert_eq!(classifier.stats().failures, 2);
}

#[tokio::test]
async fn a_cancel_ends_the_request_as_a_cancelled_ask() {
    let stream = Scripted::new(vec![Reply::Hang]);
    let classifier = Arc::new(ModelClassifier::default());
    let signal = CancellationToken::new();
    let cancel = signal.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });
    let answer = classifier
        .classify(
            &bash("make"),
            || Some(target(stream.clone())),
            60.0,
            &signal,
        )
        .await;
    assert!(answer.cancelled && !answer.failure);
    assert_eq!(
        (answer.reason, answer.rule_id.as_str()),
        (Reason::CheckerUnavailable, "model.cancelled")
    );
    assert_eq!(classifier.stats().cancelled, 1);
    // `cancel()` ends a request in flight too.
    let stream = Scripted::new(vec![Reply::Hang]);
    let flying = classifier.clone();
    let task = tokio::spawn(async move {
        flying
            .classify(
                &bash("make"),
                || Some(target(stream)),
                60.0,
                &CancellationToken::new(),
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    classifier.cancel();
    let answer = task.await.unwrap();
    assert_eq!(answer.rule_id, "model.cancelled");
}

#[tokio::test]
async fn thinking_length_cutoff_retries_once_with_headroom_and_caches() {
    let stream = Scripted::new(vec![
        Reply::ThinkingLengthCutoff,
        Reply::Text("ALLOW"),
        Reply::Text("ASK DESTRUCTIVE"),
    ]);
    let classifier = ModelClassifier::default();
    let first = classifier
        .classify(
            &bash("ls"),
            || Some(target(stream.clone())),
            60.0,
            &CancellationToken::new(),
        )
        .await;
    assert!(first.allows());
    assert_eq!(stream.calls.load(Ordering::SeqCst), 2);
    assert_eq!(classifier.stats().calls, 2);
    {
        let seen = stream.seen.lock().unwrap();
        assert_eq!(seen[0].1.max_tokens, Some(16));
        assert_eq!(
            seen[1].1.max_tokens,
            Some(zycode_safety::classifier::THINKING_RETRY_MAX_OUTPUT_TOKENS)
        );
    }

    // Second call uses cached headroom directly in one request.
    let second = classifier
        .classify(
            &bash("rm -rf /"),
            || Some(target(stream.clone())),
            60.0,
            &CancellationToken::new(),
        )
        .await;
    assert!(!second.allows());
    assert_eq!(second.reason, Reason::Destructive);
    assert_eq!(stream.calls.load(Ordering::SeqCst), 3);
    assert_eq!(classifier.stats().calls, 3);
    let seen = stream.seen.lock().unwrap();
    assert_eq!(
        seen[2].1.max_tokens,
        Some(zycode_safety::classifier::THINKING_RETRY_MAX_OUTPUT_TOKENS)
    );
}

#[tokio::test]
async fn visible_text_length_cutoff_does_not_retry() {
    let stream = Scripted::new(vec![Reply::Stop(StopReason::Length, "ALLOW")]);
    let classifier = ModelClassifier::default();
    let answer = classifier
        .classify(
            &bash("ls"),
            || Some(target(stream.clone())),
            60.0,
            &CancellationToken::new(),
        )
        .await;
    assert!(!answer.allows());
    assert_eq!(answer.rule_id, "model.unparseable");
    assert_eq!(stream.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn failed_retry_preserves_first_attempt_tokens_and_call_count() {
    let stream = Scripted::new(vec![Reply::ThinkingLengthCutoff, Reply::Empty]);
    let classifier = ModelClassifier::default();
    let answer = classifier
        .classify(
            &bash("ls"),
            || Some(target(stream.clone())),
            60.0,
            &CancellationToken::new(),
        )
        .await;
    assert!(!answer.allows());
    assert_eq!(answer.rule_id, "model.request_failed");
    assert_eq!(stream.calls.load(Ordering::SeqCst), 2);
    assert_eq!(classifier.stats().calls, 2);
    assert_eq!(answer.tokens_in, 500);
    assert_eq!(answer.tokens_out, 16);
    assert!((answer.cost_usd - 0.0002).abs() < 1e-9);
    let stats = classifier.stats();
    assert_eq!(stats.tokens_in, 500);
    assert_eq!(stats.tokens_out, 16);
    assert!((stats.cost_usd - 0.0002).abs() < 1e-9);
}
