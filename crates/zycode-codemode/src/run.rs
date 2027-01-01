//! One run of a script: its tool calls, their order, the limits and the clock.
//!
//! The order of the calls is the order in the script. A call that must be alone
//! ([`ToolHost::exclusive`]) waits for the calls before it, and the calls after it wait for it.
//! So in Auto, where every call is alone, each decision sees what the calls before it did.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use zycode_core::panic_scope;

use crate::catalog::{ToolMeta, catalog};
use crate::protocol::{FailureKind, FromVm, Image, Script, ToVm, VmLimits};
use crate::worker::Worker;

/// The limits of a run. [`VmLimits`] has those that the script's world holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The longest run, without the time in which the user answers a question ([`Clock`]).
    pub wall: Duration,
    /// The most calls that run at the same time.
    pub max_in_flight: usize,
    /// How long the calls that run may take to end after the script ended or was stopped.
    pub grace: Duration,
    pub vm: VmLimits,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            wall: Duration::from_secs(120),
            max_in_flight: 16,
            grace: Duration::from_secs(5),
            vm: VmLimits::default(),
        }
    }
}

/// A tool call of the script.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// From 1, in the order of the script.
    pub seq: u64,
    /// The real name of the tool, which the script's world took from the catalog. The host checks
    /// it all the same: the world is not trusted.
    pub tool: String,
    pub args: Value,
}

/// What runs the tool calls of a script. It checks each call before it runs it.
#[async_trait]
pub trait ToolHost: Send + Sync {
    /// `true` when no other call of the script may run at the same time. It is asked when the
    /// call's turn comes, because the answer can depend on the mode of the session.
    fn exclusive(&self, call: &ToolCall) -> bool;

    /// Check and run a call. An error becomes an exception in the script. `clock` stops while
    /// the user decides. After `cancel` the call ends soon.
    async fn call(
        &self,
        call: &ToolCall,
        clock: &Clock,
        cancel: &CancellationToken,
    ) -> Result<Value, String>;

    /// The calls changed: one came, started or ended.
    fn progress(&self, _calls: &[CallRecord]) {}
}

/// A call and what became of it.
#[derive(Debug, Clone, PartialEq)]
pub struct CallRecord {
    pub call: ToolCall,
    pub status: CallStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallStatus {
    Waiting,
    Running,
    Done,
    /// It failed, or it was not allowed.
    Failed(String),
    /// It ran when the script ended, and was stopped. It may have done a part of its work.
    Stopped,
    /// The script ended before its turn came.
    NotStarted,
}

/// How the script ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// With the value that it returned, as text.
    Returned(Option<String>),
    Failed {
        kind: FailureKind,
        message: String,
        line: Option<u32>,
    },
    /// [`Limits::wall`] is over.
    TimedOut,
    /// The user stopped the turn.
    Cancelled,
}

/// What a run gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub ending: Ending,
    /// Each `text()`.
    pub texts: Vec<String>,
    pub images: Vec<Image>,
    /// Each line of `console`.
    pub logs: Vec<String>,
    /// In the order of the script.
    pub calls: Vec<CallRecord>,
}

/// The time of a run. It stands still while somebody holds a [`Pause`].
#[derive(Clone)]
pub struct Clock(Arc<watch::Sender<Time>>);

#[derive(Clone, Copy)]
struct Time {
    used: Duration,
    /// Since when it runs; `None` while it stands still.
    since: Option<Instant>,
    pauses: usize,
}

impl Time {
    fn now(&self) -> Duration {
        self.used + self.since.map_or(Duration::ZERO, |since| since.elapsed())
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(Time {
            used: Duration::ZERO,
            since: Some(Instant::now()),
            pauses: 0,
        })))
    }
}

impl Clock {
    /// Stop the clock until the guard is dropped. Pauses can overlap.
    #[must_use = "the clock runs again when the guard is dropped"]
    pub fn pause(&self) -> Pause {
        self.0.send_modify(|time| {
            time.used = time.now();
            time.since = None;
            time.pauses += 1;
        });
        Pause(self.clone())
    }

    /// Wait until `limit` is over.
    async fn reached(&self, limit: Duration) {
        let mut changes = self.0.subscribe();
        loop {
            let time = *changes.borrow_and_update();
            let over = async {
                match time.since {
                    Some(since) => {
                        tokio::time::sleep_until(since + limit.saturating_sub(time.used)).await;
                    }
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = over => return,
                // `self` has the sender, so the channel is open.
                _ = changes.changed() => {}
            }
        }
    }
}

/// See [`Clock::pause`].
pub struct Pause(Clock);

impl Drop for Pause {
    fn drop(&mut self) {
        self.0.0.send_modify(|time| {
            time.pauses -= 1;
            if time.pauses == 0 {
                time.since = Some(Instant::now());
            }
        });
    }
}

/// Run `code` in a new worker. `tools` is what the script can call.
///
/// The error is one of the system: no worker started, and nothing ran.
pub async fn run(
    worker: &Worker,
    code: &str,
    tools: &[ToolMeta],
    host: &dyn ToolHost,
    limits: &Limits,
    cancel: &CancellationToken,
) -> std::io::Result<Outcome> {
    let mut world = worker.start()?;
    let script = Script {
        code: without_fence(code).into(),
        tools: catalog(tools),
        limits: limits.vm,
    };
    let _ = world.inbox.send(ToVm::Run(Box::new(script)));
    let clock = Clock::default();
    let stop_calls = cancel.child_token();
    let mut calls = Calls {
        host,
        clock: &clock,
        cancel: &stop_calls,
        max_in_flight: limits.max_in_flight.max(1),
        max_calls: limits.vm.max_calls,
        names: tools.iter().map(|tool| tool.name.as_str()).collect(),
        records: Vec::new(),
        waiting: VecDeque::new(),
        running: FuturesUnordered::new(),
        alone: false,
    };
    let (mut texts, mut images, mut logs) = (Vec::new(), Vec::new(), Vec::new());
    let over = clock.reached(limits.wall);
    tokio::pin!(over);
    let ending = loop {
        calls.start();
        tokio::select! {
            // A stop comes first, and an answer comes before more work.
            biased;
            () = cancel.cancelled() => break Ending::Cancelled,
            () = &mut over => break Ending::TimedOut,
            Some((index, result)) = calls.running.next() => {
                let id = calls.records[index].call.seq;
                let answer = match calls.ended(index, result) {
                    Ok(value) => ToVm::Value { id, value },
                    Err(message) => ToVm::Error { id, message },
                };
                let _ = world.inbox.send(answer);
            }
            message = world.outbox.recv() => match message {
                Some(FromVm::Call { id, tool, args }) => {
                    if let Err(message) = calls.add(ToolCall { seq: id, tool, args }) {
                        break Ending::Failed {
                            kind: FailureKind::Engine,
                            message,
                            line: None,
                        };
                    }
                }
                Some(FromVm::Text { text }) => texts.push(text),
                Some(FromVm::Image { image }) => images.push(image),
                Some(FromVm::Log { line }) => logs.push(line),
                Some(FromVm::Done { value }) => break Ending::Returned(value),
                Some(FromVm::Failed { kind, message, line }) => {
                    break Ending::Failed { kind, message, line };
                }
                None => break Ending::Failed {
                    kind: FailureKind::Engine,
                    message: "the process of the script is gone".into(),
                    line: None,
                },
            },
        }
    };
    // The script first: it must not go on while its calls end.
    drop(world);
    stop_calls.cancel();
    calls.finish(limits.grace).await;
    Ok(Outcome {
        ending,
        texts,
        images,
        logs,
        calls: calls.records,
    })
}

type Ended = (usize, Result<Value, String>);

/// The calls of one script.
struct Calls<'a> {
    host: &'a dyn ToolHost,
    clock: &'a Clock,
    cancel: &'a CancellationToken,
    max_in_flight: usize,
    max_calls: u64,
    names: Vec<&'a str>,
    records: Vec<CallRecord>,
    /// Places in `records`, in the order of the script.
    waiting: VecDeque<usize>,
    running: FuturesUnordered<BoxFuture<'a, Ended>>,
    /// The call that runs must be alone.
    alone: bool,
}

impl Calls<'_> {
    /// A call came. An error says that the worker does not keep to the protocol.
    fn add(&mut self, call: ToolCall) -> Result<(), String> {
        let index = self.records.len();
        if call.seq != index as u64 + 1 || call.seq > self.max_calls {
            return Err(format!("a call with the number {} came", call.seq));
        }
        if !self.names.contains(&call.tool.as_str()) {
            return Err("a call of a tool that is not in the list came".into());
        }
        self.records.push(CallRecord {
            call,
            status: CallStatus::Waiting,
        });
        self.waiting.push_back(index);
        self.host.progress(&self.records);
        Ok(())
    }

    /// Start the calls whose turn it is.
    fn start(&mut self) {
        let mut started = false;
        while !self.alone
            && self.running.len() < self.max_in_flight
            && let Some(&index) = self.waiting.front()
        {
            let call = self.records[index].call.clone();
            let alone = self.host.exclusive(&call);
            if alone && !self.running.is_empty() {
                break;
            }
            self.waiting.pop_front();
            self.alone = alone;
            self.records[index].status = CallStatus::Running;
            started = true;
            let (host, clock, cancel) = (self.host, self.clock, self.cancel);
            self.running.push(Box::pin(async move {
                let result = panic_scope::catch_future(host.call(&call, clock, cancel))
                    .await
                    .unwrap_or_else(|payload| {
                        Err(format!(
                            "{} stopped with an internal error: {}",
                            call.tool,
                            panic_scope::panic_text(payload.as_ref())
                        ))
                    });
                (index, result)
            }));
        }
        if started {
            self.host.progress(&self.records);
        }
    }

    fn ended(&mut self, index: usize, result: Result<Value, String>) -> Result<Value, String> {
        self.alone = false;
        self.records[index].status = match &result {
            Ok(_) => CallStatus::Done,
            Err(message) => CallStatus::Failed(message.clone()),
        };
        self.host.progress(&self.records);
        result
    }

    /// The script ended and the calls are cancelled: wait for them, but not for ever.
    async fn finish(&mut self, grace: Duration) {
        let _ = tokio::time::timeout(grace, async {
            while let Some((index, result)) = self.running.next().await {
                // A call that came to its end is done, also when nobody waits for it. An error
                // now is most often the cancel.
                self.records[index].status = match result {
                    Ok(_) => CallStatus::Done,
                    Err(_) => CallStatus::Stopped,
                };
            }
        })
        .await;
        self.running.clear();
        for record in &mut self.records {
            match record.status {
                CallStatus::Running => record.status = CallStatus::Stopped,
                CallStatus::Waiting => record.status = CallStatus::NotStarted,
                _ => {}
            }
        }
        self.host.progress(&self.records);
    }
}

/// `code` without the Markdown fence that models put around it. The empty line that stays keeps
/// the line numbers.
fn without_fence(code: &str) -> &str {
    let trimmed = code.trim();
    let Some(inner) = trimmed
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
    else {
        return code;
    };
    match inner.find('\n') {
        Some(end)
            if inner[..end]
                .trim()
                .chars()
                .all(|c| c.is_ascii_alphanumeric()) =>
        {
            &inner[end..]
        }
        _ => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fence_goes_and_the_lines_stay() {
        assert_eq!(without_fence("return 1"), "return 1");
        assert_eq!(without_fence("```js\nreturn 1\n```"), "\nreturn 1\n");
        assert_eq!(without_fence("  ```\nreturn 1\n```\n"), "\nreturn 1\n");
        // Not a fence: a template text of JavaScript.
        assert_eq!(without_fence("```a b`\n```"), "```a b`\n```");
        assert_eq!(without_fence("``````"), "``````");
    }

    #[tokio::test(start_paused = true)]
    async fn the_clock_stands_still_in_a_pause() {
        let clock = Clock::default();
        let begin = Instant::now();
        let other = clock.clone();
        let question = async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            let first = other.pause();
            let second = other.pause();
            tokio::time::sleep(Duration::from_secs(60)).await;
            drop(first);
            tokio::time::sleep(Duration::from_secs(60)).await;
            drop(second);
        };
        tokio::join!(clock.reached(Duration::from_secs(10)), question);
        assert_eq!(begin.elapsed().as_secs(), 130);
    }
}
