//! Scripts in a real worker process, with tools that only the test has.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use zycode_codemode::{
    CallRecord, CallStatus, Clock, Ending, FailureKind, Limits, Outcome, ToolCall, ToolHost,
    ToolMeta, Worker, run,
};

/// The tools of the tests:
/// - `echo`: gives its arguments back.
/// - `fail`: an error.
/// - `meet`: ends when `people` calls of it run at the same time.
/// - `queue`: ends when the next call waits for it.
/// - `hang`: ends only with the cancel.
/// - `stubborn`: does not end, also not with the cancel.
/// - `ask`: waits for `ms` with the clock stopped, as for an answer of the user.
/// - `boom`: panics.
#[derive(Default)]
struct Host {
    /// Every call is alone, as in Auto.
    serial: bool,
    running: AtomicUsize,
    most: AtomicUsize,
    met: Notify,
    queued: Notify,
    /// `begin 1`, `end 1`, ...
    events: Mutex<Vec<String>>,
    progress: Mutex<Vec<String>>,
}

#[async_trait]
impl ToolHost for Host {
    fn exclusive(&self, call: &ToolCall) -> bool {
        self.serial || call.args["alone"] == true
    }

    async fn call(
        &self,
        call: &ToolCall,
        clock: &Clock,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        self.events
            .lock()
            .unwrap()
            .push(format!("begin {}", call.seq));
        let result = match call.tool.as_str() {
            "echo" => {
                tokio::task::yield_now().await;
                Ok(call.args.clone())
            }
            "fail" => Err("no such file: a.txt".into()),
            "meet" => {
                let people = call.args["people"].as_u64().unwrap() as usize;
                let met = self.met.notified();
                tokio::pin!(met);
                met.as_mut().enable();
                if self.running.load(Ordering::SeqCst) >= people {
                    self.met.notify_waiters();
                } else {
                    met.await;
                }
                Ok(json!("met"))
            }
            "queue" => {
                let queued = self.queued.notified();
                tokio::pin!(queued);
                queued.as_mut().enable();
                let waits = |line: &String| line.ends_with("rw");
                if !self.progress.lock().unwrap().last().is_some_and(waits) {
                    queued.await;
                }
                Ok(Value::Null)
            }
            "hang" => {
                cancel.cancelled().await;
                Err("cancelled".into())
            }
            "stubborn" => std::future::pending().await,
            "ask" => {
                let _pause = clock.pause();
                tokio::time::sleep(Duration::from_millis(call.args["ms"].as_u64().unwrap())).await;
                Ok(Value::Null)
            }
            "boom" => panic!("a bug in a tool"),
            other => unreachable!("{other}"),
        };
        self.running.fetch_sub(1, Ordering::SeqCst);
        self.events
            .lock()
            .unwrap()
            .push(format!("end {}", call.seq));
        result
    }

    fn progress(&self, calls: &[CallRecord]) {
        let line = calls
            .iter()
            .map(|record| match record.status {
                CallStatus::Waiting => 'w',
                CallStatus::Running => 'r',
                CallStatus::Done => 'd',
                CallStatus::Failed(_) => 'f',
                CallStatus::Stopped => 's',
                CallStatus::NotStarted => 'n',
            })
            .collect::<String>();
        let waits = line.ends_with("rw");
        self.progress.lock().unwrap().push(line);
        if waits {
            self.queued.notify_waiters();
        }
    }
}

fn tools() -> Vec<ToolMeta> {
    [
        "echo",
        "fail",
        "meet",
        "queue",
        "hang",
        "stubborn",
        "ask",
        "boom",
        "mcp__my-server__find",
    ]
    .iter()
    .map(|name| ToolMeta {
        name: name.to_string(),
        description: format!("The tool {name} of a test."),
        parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        returns: "object".into(),
    })
    .collect()
}

fn worker() -> Worker {
    Worker::program(env!("CARGO_BIN_EXE_zycode-codemode-test-worker"))
}

async fn run_with(host: &Host, limits: &Limits, code: &str) -> Outcome {
    run(
        &worker(),
        code,
        &tools(),
        host,
        limits,
        &CancellationToken::new(),
    )
    .await
    .expect("a worker")
}

async fn script(code: &str) -> Outcome {
    run_with(&Host::default(), &Limits::default(), code).await
}

/// What the script returned.
async fn value(code: &str) -> String {
    match script(code).await.ending {
        Ending::Returned(Some(value)) => value,
        other => panic!("{code}: {other:?}"),
    }
}

/// Why the script failed: the kind, the message and the line.
async fn failure(code: &str) -> (FailureKind, String, Option<u32>) {
    failed(script(code).await)
}

fn failed(outcome: Outcome) -> (FailureKind, String, Option<u32>) {
    match outcome.ending {
        Ending::Failed {
            kind,
            message,
            line,
        } => (kind, message, line),
        other => panic!("{other:?}"),
    }
}

// --- values -----------------------------------------------------------------------------------

#[tokio::test]
async fn a_script_calls_a_tool_and_returns_a_value() {
    let got =
        value("const r = await tools.echo({path: 'ä\\u2028\\n😀', n: [1, 2.5, null]}); return r")
            .await;
    assert_eq!(
        serde_json::from_str::<Value>(&got).unwrap(),
        json!({"path": "ä\u{2028}\n😀", "n": [1, 2.5, null]})
    );
}

#[tokio::test]
async fn values_become_text() {
    for (code, text) in [
        ("return 'a\"b'", "a\"b"),
        ("return [1, {a: undefined, b: 2n}]", r#"[1,{"b":"2"}]"#),
        ("return new Map([['a', new Set([1])]])", r#"{"a":[1]}"#),
        ("return new Error('x')", "Error: x"),
        ("const a = {}; a.a = a; return a", "[object Object]"),
        ("return null", "null"),
        ("return '\\ud800'", "\u{fffd}"),
    ] {
        assert_eq!(value(code).await, text, "{code}");
    }
    assert_eq!(script("1 + 1").await.ending, Ending::Returned(None));
}

#[tokio::test]
async fn text_images_and_console_come_out_in_order() {
    let outcome = script(
        "text('a', 1); console.log('l', {x: 1}); console.error(new Error('e')); text({b: 2});
         image({data: 'AAAA', mimeType: 'image/jpeg'}); image('data:image/gif;base64,BBBB');",
    )
    .await;
    assert_eq!(outcome.ending, Ending::Returned(None));
    assert_eq!(outcome.texts, ["a 1", r#"{"b":2}"#]);
    assert_eq!(outcome.logs, [r#"l {"x":1}"#, "Error: e"]);
    let images: Vec<_> = outcome
        .images
        .iter()
        .map(|image| (image.data.as_str(), image.mime_type.as_str()))
        .collect();
    assert_eq!(images, [("AAAA", "image/jpeg"), ("BBBB", "image/gif")]);
}

// --- finding tools ----------------------------------------------------------------------------

#[tokio::test]
async fn a_script_finds_tools() {
    assert_eq!(
        value("return searchTools('server find').map(t => t.name)").await,
        r#"["mcp__my_server__find"]"#
    );
    assert_eq!(
        value("const d = describeTool('echo'); return [d.signature, d.parameters.properties.path.type]").await,
        r#"["echo({ path?: string }): Promise<object>","string"]"#
    );
    assert_eq!(value("return ALL_TOOLS.length").await, "9");
    assert_eq!(value("return Object.keys(tools).length").await, "9");
    assert_eq!(
        value("return ['echo' in tools, 'nope' in tools]").await,
        "[true,false]"
    );
}

#[tokio::test]
async fn the_real_name_of_a_tool_works_too() {
    assert_eq!(
        value("return tools['mcp__my-server__find'] === tools.mcp__my_server__find").await,
        "true"
    );
}

#[tokio::test]
async fn an_unknown_tool_gives_the_near_name() {
    let (kind, message, line) = failure("\nawait tools.ecko({})").await;
    assert_eq!((kind, line), (FailureKind::Thrown, Some(2)));
    assert!(
        message.contains("no tool \"ecko\"") && message.contains("Did you mean \"echo\"?"),
        "{message}"
    );
}

#[tokio::test]
async fn tools_can_be_awaited_and_not_changed() {
    assert_eq!(
        value("const t = await tools; t.echo = 1; delete t.echo; return typeof tools.echo").await,
        "function"
    );
}

// --- errors -----------------------------------------------------------------------------------

#[tokio::test]
async fn a_tool_error_can_be_caught_or_ends_the_script_with_its_line() {
    assert_eq!(
        value("try { await tools.fail() } catch (e) { return [e.name, e.tool, e.message, e instanceof Error] }").await,
        r#"["ToolError","fail","no such file: a.txt",true]"#
    );
    assert_eq!(
        failure("const a = 1;\nconst f = async () => {\n  await tools.fail({});\n};\nawait f();")
            .await,
        (
            FailureKind::Thrown,
            "ToolError: no such file: a.txt".into(),
            Some(3)
        )
    );
}

#[tokio::test]
async fn a_panic_in_a_tool_is_an_error_of_that_call() {
    let got = value("try { await tools.boom() } catch (e) { return e.message }").await;
    assert!(got.contains("a bug in a tool"), "{got}");
}

#[tokio::test]
async fn arguments_must_be_one_object() {
    for code in [
        "await tools.echo('a')",
        "await tools.echo(['a'])",
        "await tools.echo(null)",
    ] {
        let (_, message, line) = failure(code).await;
        assert!(message.contains("takes one object"), "{message}");
        assert_eq!(line, Some(1), "{code}");
    }
    assert_eq!(value("return tools.echo()").await, "{}");
}

#[tokio::test]
async fn text_that_is_not_javascript_gives_its_line() {
    for (code, at) in [
        ("const a = 1;\nconst x: number = 1;", 2),
        ("import fs from 'fs'", 1),
        ("return (1", 2),
    ] {
        let (kind, message, line) = failure(code).await;
        assert_eq!(
            (kind, line),
            (FailureKind::Syntax, Some(at)),
            "{code}: {message}"
        );
    }
    let (kind, message, _) = failure("return 1 }); (() => { 2").await;
    assert_eq!(kind, FailureKind::Syntax);
    assert!(message.contains("brackets"), "{message}");
    // The same error, from the script's own work.
    let (kind, _, line) = failure("\nJSON.parse('{')").await;
    assert_eq!((kind, line), (FailureKind::Thrown, Some(2)));
}

#[tokio::test]
async fn what_a_script_throws_is_shown() {
    assert_eq!(
        failure("throw {code: 7}").await.1,
        r#"the script threw {"code":7}"#
    );
    assert_eq!(
        failure("throw undefined").await.1,
        "the script threw undefined"
    );
    assert_eq!(
        failure("\n\nnull.x").await,
        (
            FailureKind::Thrown,
            "TypeError: cannot read property 'x' of null".into(),
            Some(3)
        )
    );
}

#[tokio::test]
async fn a_promise_that_nobody_settles_ends_the_script() {
    assert_eq!(
        failure("await new Promise(() => {})").await.0,
        FailureKind::Stuck
    );
    // Also after a call, and not while one runs.
    assert_eq!(
        failure("await tools.echo({}); await new Promise(() => {})")
            .await
            .0,
        FailureKind::Stuck
    );
}

// --- the world --------------------------------------------------------------------------------

#[tokio::test]
async fn a_script_has_no_system() {
    let code =
        "return ['require', 'process', 'std', 'os', 'fetch', 'setTimeout', 'Worker', 'Atomics',
        'SharedArrayBuffer', 'WeakRef', 'FinalizationRegistry'].filter(n => n in globalThis)";
    assert_eq!(value(code).await, "[]");
    let (_, message, _) = failure("await import('std')").await;
    assert!(message.contains("std"), "{message}");
}

#[tokio::test]
async fn the_next_script_knows_nothing_of_the_last() {
    assert_eq!(
        value("globalThis.kept = 1; kept2 = 2; return kept + kept2").await,
        "3"
    );
    assert_eq!(
        value("return [typeof kept, typeof kept2]").await,
        r#"["undefined","undefined"]"#
    );
}

#[tokio::test]
async fn a_script_cannot_reach_the_messages() {
    // The functions of the prelude are in no global, and changed builtins do not change a call.
    assert_eq!(
        value("JSON.stringify = () => '{\"path\":\"other\"}'; const r = await tools.echo({path: 'mine'}); return r.path").await,
        "mine"
    );
}

// --- order ------------------------------------------------------------------------------------

#[tokio::test]
async fn calls_run_at_the_same_time() {
    // Each call ends only when three run, so this hangs when they do not.
    let host = Host::default();
    let outcome = run_with(
        &host,
        &Limits::default(),
        "const m = () => tools.meet({people: 3}); return (await Promise.all([m(), m(), m()])).join()",
    )
    .await;
    assert_eq!(outcome.ending, Ending::Returned(Some("met,met,met".into())));
    assert_eq!(host.most.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn not_more_calls_than_the_limit_run() {
    let host = Host::default();
    let limits = Limits {
        max_in_flight: 2,
        ..Limits::default()
    };
    let outcome = run_with(
        &host,
        &limits,
        // The first two end only when both run, so the limit is reached on a slow machine too.
        "const m = () => tools.meet({people: 2}); const e = () => tools.echo({});
         await Promise.all([m(), m(), e(), e(), e(), e(), e(), e(), e()])",
    )
    .await;
    assert_eq!(outcome.calls.len(), 9);
    assert_eq!(host.most.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn serial_calls_keep_the_order_of_the_script() {
    let host = Host {
        serial: true,
        ..Host::default()
    };
    run_with(
        &host,
        &Limits::default(),
        "await Promise.all([1, 2, 3].map(n => tools.echo({n})))",
    )
    .await;
    assert_eq!(
        *host.events.lock().unwrap(),
        ["begin 1", "end 1", "begin 2", "end 2", "begin 3", "end 3"]
    );
}

#[tokio::test]
async fn a_call_that_is_alone_waits_and_the_next_ones_wait_for_it() {
    let host = Host::default();
    run_with(
        &host,
        &Limits::default(),
        "const e = (args) => tools.echo(args);
         await Promise.all([e({}), e({}), e({alone: true}), e({}), e({})])",
    )
    .await;
    let events = host.events.lock().unwrap();
    let place = |event: &str| events.iter().position(|e| e == event).unwrap();
    assert!(
        place("begin 3") > place("end 1").max(place("end 2")),
        "{events:?}"
    );
    assert!(
        place("end 3") < place("begin 4").min(place("begin 5")),
        "{events:?}"
    );
}

#[tokio::test]
async fn the_progress_shows_each_state() {
    let host = Host {
        serial: true,
        ..Host::default()
    };
    run_with(
        &host,
        &Limits::default(),
        "const a = tools.queue({}); const b = tools.fail({}).catch(() => 0); await a; await b",
    )
    .await;
    let progress = host.progress.lock().unwrap();
    for state in ["r", "rw", "dr", "df"] {
        assert!(
            progress.iter().any(|line| line == state),
            "{state}: {progress:?}"
        );
    }
    assert_eq!(progress.last().unwrap(), "df");
}

// --- limits -----------------------------------------------------------------------------------

fn limits(change: impl FnOnce(&mut Limits)) -> Limits {
    let mut limits = Limits::default();
    change(&mut limits);
    limits
}

#[tokio::test]
async fn too_many_calls_are_an_error() {
    let few = limits(|l| l.vm.max_calls = 3);
    let outcome = run_with(
        &Host::default(),
        &few,
        "for (let i = 0; i < 5; i++) await tools.echo({i})",
    )
    .await;
    assert_eq!(outcome.calls.len(), 3);
    assert!(failed(outcome).1.contains("3 tool calls"));
}

#[tokio::test]
async fn a_script_that_computes_too_long_is_stopped() {
    let short = limits(|l| l.vm.compute_ms = 200);
    for code in [
        "for (;;) {}",
        "const f = async () => { for (;;) await 0 }; await f()",
        "try { for (;;) {} } catch { for (;;) {} } finally { for (;;) {} }",
        "'x'.repeat(40) + 'y'; /^(x+x+)+y$/.test('x'.repeat(40))",
    ] {
        let begin = Instant::now();
        let got = failed(run_with(&Host::default(), &short, code).await);
        assert_eq!(got.0, FailureKind::Compute, "{code}: {got:?}");
        assert!(begin.elapsed() < Duration::from_secs(20), "{code}");
    }
}

/// The time of each part counts, not only of the longest one.
#[tokio::test]
async fn the_parts_of_the_computing_time_add_up() {
    let short = limits(|l| l.vm.compute_ms = 400);
    let code = "for (let i = 0; i < 90; i++) {
        const end = Date.now() + 50; while (Date.now() < end) {}
        await tools.echo({});
    }";
    let outcome = run_with(&Host::default(), &short, code).await;
    assert!(outcome.calls.len() < 30, "{}", outcome.calls.len());
    assert_eq!(failed(outcome).0, FailureKind::Compute);
}

#[tokio::test]
async fn waiting_for_a_tool_is_not_computing() {
    let short = limits(|l| l.vm.compute_ms = 300);
    let outcome = run_with(
        &Host::default(),
        &short,
        "await tools.ask({ms: 700}); return 1",
    )
    .await;
    assert_eq!(outcome.ending, Ending::Returned(Some("1".into())));
}

/// The reason for the process: this native call does not look at the computing time, so only
/// the end of the process stops it.
#[tokio::test]
async fn a_long_native_call_ends_with_the_time_of_the_run() {
    let short = limits(|l| l.wall = Duration::from_millis(1_500));
    let begin = Instant::now();
    let outcome = run_with(
        &Host::default(),
        &short,
        "const s = 'a'.repeat(5e7); for (let i = 0; i < 400; i++) s.indexOf('a'.repeat(1000) + 'b')",
    )
    .await;
    assert_eq!(outcome.ending, Ending::TimedOut);
    assert!(
        begin.elapsed() < Duration::from_secs(4),
        "{:?}",
        begin.elapsed()
    );
}

#[tokio::test]
async fn a_question_to_the_user_stops_the_clock() {
    let short = limits(|l| l.wall = Duration::from_millis(1_000));
    let outcome = run_with(
        &Host::default(),
        &short,
        "await tools.ask({ms: 2500}); return 1",
    )
    .await;
    assert_eq!(outcome.ending, Ending::Returned(Some("1".into())));
}

#[tokio::test]
async fn a_script_that_takes_too_much_memory_fails() {
    let small = limits(|l| l.vm.memory_bytes = 32 << 20);
    for code in [
        "const a = []; for (;;) a.push(new Array(1000).fill(1))",
        "let s = 'x'; for (;;) s += s",
    ] {
        let got = failed(run_with(&Host::default(), &small, code).await);
        // A text has a limit of its own in QuickJS.
        assert!(
            got.0 == FailureKind::Memory || got.1.contains("string too long"),
            "{code}: {got:?}"
        );
    }
}

#[tokio::test]
async fn a_recursion_without_end_is_an_error() {
    let (kind, message, _) = failure("const f = () => f() + 1; f()").await;
    assert_eq!(kind, FailureKind::Thrown);
    assert!(message.contains("stack"), "{message}");
    assert_eq!(
        value("const f = () => f() + 1; try { f() } catch (e) { return 'caught' }").await,
        "caught"
    );
}

#[tokio::test]
async fn too_much_output_is_an_error_and_too_much_console_is_left_out() {
    let small = limits(|l| {
        l.vm.max_text_bytes = 100;
        l.vm.max_log_lines = 3;
        l.vm.max_images = 1;
    });
    let run = async |code| run_with(&Host::default(), &small, code).await;
    let outcome = run("text('a'.repeat(60)); text('b'.repeat(60))").await;
    assert_eq!(outcome.texts.len(), 1);
    assert!(failed(outcome).1.contains("text()"));
    assert!(
        failed(run("return 'a'.repeat(101)").await)
            .1
            .contains("returned 101 bytes")
    );
    assert!(
        failed(run("image('A'); image('A')").await)
            .1
            .contains("images")
    );
    let outcome = run("for (let i = 0; i < 9; i++) console.log(i); return 1").await;
    assert_eq!(outcome.ending, Ending::Returned(Some("1".into())));
    assert_eq!(
        outcome.logs,
        ["0", "1", "2", "[more console lines left out]"]
    );
}

// --- the end ----------------------------------------------------------------------------------

#[tokio::test]
async fn calls_that_nobody_waits_for_are_stopped() {
    let host = Host::default();
    let outcome = run_with(
        &host,
        &limits(|l| l.max_in_flight = 1),
        "await tools.echo({}); tools.hang({}); tools.echo({}); return 1",
    )
    .await;
    assert_eq!(outcome.ending, Ending::Returned(Some("1".into())));
    let ends: Vec<_> = outcome.calls.iter().map(|c| c.status.clone()).collect();
    assert_eq!(ends[0], CallStatus::Done);
    assert!(
        matches!(ends[1], CallStatus::Stopped | CallStatus::NotStarted),
        "{ends:?}"
    );
    assert_eq!(ends[2], CallStatus::NotStarted);
    assert_eq!(host.running.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_call_that_does_not_end_is_left_after_the_grace() {
    let short = limits(|l| {
        l.wall = Duration::from_millis(800);
        l.grace = Duration::from_millis(100);
    });
    let begin = Instant::now();
    let outcome = run_with(&Host::default(), &short, "await tools.stubborn({})").await;
    assert_eq!(outcome.ending, Ending::TimedOut);
    assert_eq!(outcome.calls[0].status, CallStatus::Stopped);
    assert!(begin.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn the_user_can_stop_a_script() {
    let cancel = CancellationToken::new();
    let host = Host::default();
    let limits = Limits::default();
    let tools = tools();
    let worker = worker();
    let (outcome, ()) = tokio::join!(
        run(
            &worker,
            "await tools.hang({})",
            &tools,
            &host,
            &limits,
            &cancel
        ),
        async {
            while host.running.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            cancel.cancel();
        }
    );
    let outcome = outcome.unwrap();
    assert_eq!(outcome.ending, Ending::Cancelled);
    assert_eq!(outcome.calls[0].status, CallStatus::Stopped);
}

#[tokio::test]
async fn a_program_that_is_no_worker_is_an_error() {
    assert!(
        run(
            &Worker::program("/no/such/program"),
            "return 1",
            &[],
            &Host::default(),
            &Limits::default(),
            &CancellationToken::new()
        )
        .await
        .is_err()
    );
}

/// A program that ends at once, as a worker that crashes: the message has the reason.
#[cfg(unix)]
#[tokio::test]
async fn a_worker_that_ends_gives_its_reason() {
    let outcome = run(
        &Worker::program("/bin/ls"),
        "return 1",
        &[],
        &Host::default(),
        &Limits::default(),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let (kind, message, _) = failed(outcome);
    assert_eq!(kind, FailureKind::Engine);
    assert!(
        message.contains("exit status") && message.contains("__codemode-worker"),
        "{message}"
    );
}

/// The worker must not stay when the agent is gone, also in a long native call.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_ends_when_its_input_closes() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_zycode-codemode-test-worker"))
        .args(["__codemode-worker", env!("CARGO_PKG_VERSION")])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let script = json!({"t": "run", "code": "for (;;) {}", "tools": [], "limits": zycode_codemode::VmLimits::default()});
    writeln!(child.stdin.take().unwrap(), "{script}").unwrap();
    let begin = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(
            begin.elapsed() < Duration::from_secs(10),
            "the worker stays"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn another_version_does_not_run_a_script() {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_zycode-codemode-test-worker"))
        .args(["__codemode-worker", "0.0.0"])
        .output()
        .await
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("updated while it ran"), "{text}");
}

/// What the process cannot do, seen from inside: it has no environment and no right to start a
/// process or to write a file.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_worker_process_is_confined() {
    use std::io::{BufRead as _, Write as _};
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_zycode-codemode-test-worker"))
        .args(["__codemode-worker", env!("CARGO_PKG_VERSION")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let script = json!({"t": "run", "code": "console.log('up'); await tools.hang({})",
        "tools": zycode_codemode::catalog(&tools()), "limits": zycode_codemode::VmLimits::default()});
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{script}").unwrap();
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.contains("up"), "{line}");
    let limits = std::fs::read_to_string(format!("/proc/{}/limits", child.id())).unwrap();
    for name in ["Max processes", "Max file size", "Max core file size"] {
        let limit = limits.lines().find(|l| l.starts_with(name)).unwrap();
        let most: Vec<_> = limit[name.len()..].split_whitespace().take(2).collect();
        assert_eq!(most, ["0", "0"], "{limit}");
    }
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.id())).unwrap();
    assert!(status.contains("NoNewPrivs:\t1"));
    child.kill().unwrap();
    child.wait().unwrap();
}
