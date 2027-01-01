//! The JavaScript world of one script: QuickJS, the globals of `prelude.js`, and the limits that
//! only the engine can hold (computing time, memory, stack).
//!
//! [`serve`] blocks its thread until the script ends. It reads the answers of the tool calls
//! from a queue and gives each message to a function, so the same code serves a thread and a
//! process of its own.
//!
//! What it does not hold: a native function of the engine that runs long (`indexOf` on a text
//! of many MB) does not look at the limit of the computing time or at `stop` before it returns.
//! Only the end of the process stops such a call.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use rquickjs::context::EvalOptions;
use rquickjs::promise::PromiseState;
use rquickjs::{
    CatchResultExt, CaughtError, Context, Ctx, Exception, Function, Object, Persistent, Promise,
    Runtime, Value,
};

use crate::protocol::{FailureKind, FromVm, Image, Script, ToVm, VmLimits};

const PRELUDE: &str = include_str!("prelude.js");
/// The name of the script in a stack.
const SCRIPT: &str = "program.js";

/// A script that did not end: the message for the model, and the line.
struct Failure {
    kind: FailureKind,
    message: String,
    line: Option<u32>,
}

impl Failure {
    fn engine(error: impl std::fmt::Display) -> Self {
        Self {
            kind: FailureKind::Engine,
            message: error.to_string(),
            line: None,
        }
    }
}

/// Run the script that the first message of `inbox` gives, and end with [`FromVm::Done`] or
/// [`FromVm::Failed`]. It ends with no message when `inbox` closes: then nobody waits for it.
pub fn serve(inbox: &Receiver<ToVm>, stop: &Arc<AtomicBool>, outbox: impl Fn(FromVm) + 'static) {
    let Ok(ToVm::Run(script)) = inbox.recv() else {
        return;
    };
    let outbox: Outbox = Rc::new(outbox);
    let end = match evaluate(*script, inbox, stop, &outbox) {
        Ok(Some(value)) => FromVm::Done { value },
        Ok(None) => return,
        Err(Failure {
            kind,
            message,
            line,
        }) => FromVm::Failed {
            kind,
            message,
            line,
        },
    };
    outbox(end);
}

type Outbox = Rc<dyn Fn(FromVm)>;

/// The computing time of the script: it runs only while the engine runs.
struct Meter {
    budget: Duration,
    used: Cell<Duration>,
    since: Cell<Option<Instant>>,
    /// The engine was interrupted. Every later error of the engine comes from that.
    hit: Cell<bool>,
    stop: Arc<AtomicBool>,
}

impl Meter {
    /// Run a part of the script's work.
    fn run<R>(&self, work: impl FnOnce() -> R) -> R {
        self.since.set(Some(Instant::now()));
        let result = work();
        self.used.set(self.now());
        self.since.set(None);
        result
    }

    fn now(&self) -> Duration {
        self.used.get()
            + self
                .since
                .get()
                .map_or(Duration::ZERO, |since| since.elapsed())
    }

    fn over(&self) -> bool {
        let over = self.stop.load(Ordering::Relaxed) || self.now() > self.budget;
        if over {
            self.hit.set(true);
        }
        over
    }

    fn check(&self) -> Result<(), Failure> {
        if !self.hit.get() && !self.over() {
            return Ok(());
        }
        Err(Failure {
            kind: FailureKind::Compute,
            message: format!(
                "the script computed for more than {} s",
                self.budget.as_secs_f64()
            ),
            line: None,
        })
    }
}

/// `Ok(None)`: the inbox closed.
#[allow(
    clippy::type_complexity,
    reason = "the value of the script inside 'did anybody wait for it'"
)]
fn evaluate(
    script: Script,
    inbox: &Receiver<ToVm>,
    stop: &Arc<AtomicBool>,
    outbox: &Outbox,
) -> Result<Option<Option<String>>, Failure> {
    let limits = script.limits;
    let meter = Rc::new(Meter {
        budget: Duration::from_millis(limits.compute_ms),
        used: Cell::default(),
        since: Cell::default(),
        hit: Cell::default(),
        stop: stop.clone(),
    });
    let runtime = Runtime::new().map_err(Failure::engine)?;
    runtime.set_memory_limit(usize::try_from(limits.memory_bytes).unwrap_or(usize::MAX));
    runtime.set_max_stack_size(usize::try_from(limits.stack_bytes).unwrap_or(usize::MAX));
    let watched = meter.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || watched.over())));
    let context = Context::full(&runtime).map_err(Failure::engine)?;

    let sent = Rc::new(Sent {
        outbox: outbox.clone(),
        limits,
        calls: Cell::default(),
        text_bytes: Cell::default(),
        log_bytes: Cell::default(),
        log_lines: Cell::default(),
        images: Cell::default(),
    });
    let started = meter.run(|| context.with(|ctx| start(&ctx, &script, &sent)));
    meter.check()?;
    let (settle, show, promise) = started?;

    // The calls that wait for an answer.
    let mut answered = 0;
    loop {
        // A job that throws does not end the script: its promise has the error.
        while meter.run(|| context.with(|ctx| ctx.drain_jobs().is_err())) {
            meter.check()?;
        }
        meter.check()?;
        let ended = meter.run(|| {
            context.with(|ctx| {
                let promise = promise.clone().restore(&ctx).map_err(Failure::engine)?;
                if promise.state() == PromiseState::Pending {
                    return Ok(None);
                }
                let value: Value = match promise.result().unwrap_or(Ok(Value::new_undefined(ctx.clone()))).catch(&ctx) {
                    Ok(value) => value,
                    Err(error) => return Err(thrown(error)),
                };
                if value.is_undefined() {
                    return Ok(Some(None));
                }
                let show = show.clone().restore(&ctx).map_err(Failure::engine)?;
                let shown: String = show.call((value,)).catch(&ctx).map_err(thrown)?;
                if shown.len() as u64 > limits.max_text_bytes {
                    return Err(Failure {
                        kind: FailureKind::Thrown,
                        message: format!(
                            "the script returned {} bytes, and {} is the most. Return less, or write it to a file with a tool.",
                            shown.len(),
                            limits.max_text_bytes
                        ),
                        line: None,
                    });
                }
                Ok(Some(Some(shown)))
            })
        });
        meter.check()?;
        if let Some(value) = ended? {
            return Ok(Some(value));
        }
        if sent.calls.get() == answered {
            return Err(Failure {
                kind: FailureKind::Stuck,
                message: "the script waits for a promise that nothing will settle: no tool call is running".into(),
                line: None,
            });
        }
        let (id, ok, payload) = match inbox.recv() {
            Ok(ToVm::Value { id, value }) => (id, true, value.to_string()),
            Ok(ToVm::Error { id, message }) => (id, false, message),
            Ok(ToVm::Run(_)) => continue,
            Err(_) => return Ok(None),
        };
        answered += 1;
        let settled = meter.run(|| {
            context.with(|ctx| {
                let settle = settle.clone().restore(&ctx).map_err(Failure::engine)?;
                settle
                    .call::<_, ()>((id as f64, ok, payload))
                    .catch(&ctx)
                    .map_err(thrown)
            })
        });
        meter.check()?;
        settled?;
    }
}

/// What the script sent so far, and where it goes.
struct Sent {
    outbox: Outbox,
    limits: VmLimits,
    calls: Cell<u64>,
    text_bytes: Cell<u64>,
    log_bytes: Cell<u64>,
    log_lines: Cell<u64>,
    images: Cell<u64>,
}

impl Sent {
    fn call(&self, tool: String, args: &str) -> Result<u64, String> {
        if self.calls.get() >= self.limits.max_calls {
            return Err(format!(
                "the script made {} tool calls, and that is the most for one script",
                self.calls.get()
            ));
        }
        let args = serde_json::from_str(args)
            .map_err(|error| format!("the arguments of {tool} cannot be sent: {error}"))?;
        let id = self.calls.get() + 1;
        self.calls.set(id);
        (self.outbox)(FromVm::Call { id, tool, args });
        Ok(id)
    }

    fn text(&self, text: String) -> Result<(), String> {
        let bytes = self.text_bytes.get() + text.len() as u64;
        if bytes > self.limits.max_text_bytes {
            return Err(format!(
                "text() got more than {} bytes in all. Give less, or write it to a file with a tool.",
                self.limits.max_text_bytes
            ));
        }
        self.text_bytes.set(bytes);
        (self.outbox)(FromVm::Text { text });
        Ok(())
    }

    /// A line too many is left out: `console` never ends a script.
    fn log(&self, line: String) {
        let lines = self.log_lines.get();
        let bytes = self.log_bytes.get() + line.len() as u64;
        if lines > self.limits.max_log_lines {
            return;
        }
        if lines == self.limits.max_log_lines || bytes > self.limits.max_log_bytes {
            self.log_lines.set(self.limits.max_log_lines + 1);
            (self.outbox)(FromVm::Log {
                line: "[more console lines left out]".into(),
            });
            return;
        }
        self.log_lines.set(lines + 1);
        self.log_bytes.set(bytes);
        (self.outbox)(FromVm::Log { line });
    }

    fn image(&self, data: String, mime_type: String) -> Result<(), String> {
        if self.images.get() >= self.limits.max_images {
            return Err(format!(
                "a script can give {} images at most",
                self.limits.max_images
            ));
        }
        self.images.set(self.images.get() + 1);
        (self.outbox)(FromVm::Image {
            image: Image { data, mime_type },
        });
        Ok(())
    }
}

type Kept = (
    Persistent<Function<'static>>,
    Persistent<Function<'static>>,
    Persistent<Promise<'static>>,
);

/// Set up the globals and start the script. Gives `settle` and `show` of the prelude and the
/// promise of the script.
fn start(ctx: &Ctx<'_>, script: &Script, sent: &Rc<Sent>) -> Result<Kept, Failure> {
    let native = natives(ctx, sent).catch(ctx).map_err(engine_error)?;
    let catalog = serde_json::to_string(&script.tools).map_err(Failure::engine)?;
    let prelude: Function = ctx.eval(PRELUDE).catch(ctx).map_err(engine_error)?;
    let made: Object = prelude
        .call((native, catalog))
        .catch(ctx)
        .map_err(engine_error)?;
    let settle: Function = made.get("settle").catch(ctx).map_err(engine_error)?;
    let show: Function = made.get("show").catch(ctx).map_err(engine_error)?;

    // The code starts on the first line of the source, so a line in a stack is its line.
    let source = format!("(async () => {{{}\n}})()", script.code);
    let mut options = EvalOptions::default();
    options.strict = false;
    options.filename = Some(SCRIPT.into());
    let promise: Promise = ctx
        .eval_with_options(source, options)
        .catch(ctx)
        .map_err(|error| match error {
            // Not a promise: the code closed the function around it and opened another.
            CaughtError::Error(_) => Failure {
                kind: FailureKind::Syntax,
                message: "the brackets of the code do not match".into(),
                line: None,
            },
            error => thrown(error),
        })?;
    Ok((
        Persistent::save(ctx, settle),
        Persistent::save(ctx, show),
        Persistent::save(ctx, promise),
    ))
}

fn natives<'js>(ctx: &Ctx<'js>, sent: &Rc<Sent>) -> rquickjs::Result<Object<'js>> {
    fn throw<T>(ctx: &Ctx<'_>, result: Result<T, String>) -> rquickjs::Result<T> {
        result.map_err(|message| Exception::throw_message(ctx, &message))
    }
    let native = Object::new(ctx.clone())?;
    let to = sent.clone();
    native.set(
        "call",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'_>, tool: String, args: String| {
                throw(&ctx, to.call(tool, &args)).map(|id| id as f64)
            },
        )?,
    )?;
    let to = sent.clone();
    native.set(
        "text",
        Function::new(ctx.clone(), move |ctx: Ctx<'_>, text: String| {
            throw(&ctx, to.text(text))
        })?,
    )?;
    let to = sent.clone();
    native.set(
        "log",
        Function::new(ctx.clone(), move |line: String| to.log(line))?,
    )?;
    let to = sent.clone();
    native.set(
        "image",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'_>, data: String, mime: String| throw(&ctx, to.image(data, mime)),
        )?,
    )?;
    Ok(native)
}

fn engine_error(error: CaughtError<'_>) -> Failure {
    Failure {
        kind: FailureKind::Engine,
        ..thrown(error)
    }
}

/// What the script threw.
fn thrown(error: CaughtError<'_>) -> Failure {
    let (message, stack) = match &error {
        CaughtError::Exception(exception) => {
            let name: String = exception
                .as_object()
                .get("name")
                .unwrap_or_else(|_| "Error".into());
            let message = exception.message().unwrap_or_default();
            (
                if message.is_empty() {
                    name
                } else {
                    format!("{name}: {message}")
                },
                exception.stack().unwrap_or_default(),
            )
        }
        CaughtError::Value(value) if value.is_null() => {
            // QuickJS throws `null` when there is no memory left for an error object.
            ("out of memory".into(), String::new())
        }
        CaughtError::Value(value) => (
            value
                .ctx()
                .json_stringify(value.clone())
                .ok()
                .flatten()
                .and_then(|text| text.to_string().ok())
                .map_or("the script threw undefined".into(), |text| {
                    format!("the script threw {text}")
                }),
            String::new(),
        ),
        CaughtError::Error(error) => (error.to_string(), String::new()),
    };
    // A script can throw a `SyntaxError` too (`JSON.parse`), but that one has a frame of a
    // function in its stack; an error of the text has only the place.
    let in_text = stack.lines().count() <= 1;
    let kind = if message.contains("out of memory") {
        FailureKind::Memory
    } else if message.starts_with("SyntaxError") && in_text {
        FailureKind::Syntax
    } else {
        FailureKind::Thrown
    };
    Failure {
        kind,
        line: line_of(&stack),
        message,
    }
}

/// The line of the first frame that is in the script (`at f (program.js:3:5)`).
fn line_of(stack: &str) -> Option<u32> {
    let marker = format!("{SCRIPT}:");
    stack.lines().find_map(|frame| {
        let at = frame.find(&marker)? + marker.len();
        let digits: String = frame[at..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    })
}
